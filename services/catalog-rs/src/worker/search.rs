use super::{discography, fetch_json, CrawlJob, CrawlTask, FetchError, MusicBrainz};
use icu_casemap::CaseMapper;

fn python_whitespace(c: char) -> bool {
    c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}')
}

fn normalize_query(raw: &str) -> Option<String> {
    let spaced = raw
        .split(python_whitespace)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    // ICU4X 1.4 uses Unicode 15.1; Python 3.12 uses 15.0, with the same case folds.
    let normalized = CaseMapper::new().fold_string(&spaced);
    if normalized.contains('\0') || !(2..=200).contains(&normalized.chars().count()) {
        return None;
    }
    Some(normalized)
}

pub(super) fn validate_query(raw: &str) -> bool {
    raw.len() <= 800 && normalize_query(raw).is_some_and(|normalized| normalized == raw)
}

fn literal_query(raw: &str) -> Result<String, FetchError> {
    if !validate_query(raw) {
        return Err(FetchError::Failed("Invalid MusicBrainz search query"));
    }
    let mut result = String::new();
    for c in raw.chars() {
        if matches!(
            c,
            '+' | '-'
                | '&'
                | '|'
                | '!'
                | '('
                | ')'
                | '{'
                | '}'
                | '['
                | ']'
                | '^'
                | '"'
                | '~'
                | '*'
                | '?'
                | ':'
                | '\\'
                | '/'
        ) {
            result.push('\\');
        }
        result.push(c);
    }
    Ok(result)
}

pub(super) async fn fetch_page(
    provider: &MusicBrainz,
    job: &CrawlJob,
) -> Result<discography::Page, FetchError> {
    if job.task != CrawlTask::Search || job.page != 0 {
        return Err(FetchError::Failed("Invalid MusicBrainz search job"));
    }
    let query = literal_query(&job.id)?;
    let request = provider
        .client
        .get(format!("{}/recording", provider.base))
        .header(axum::http::header::ACCEPT, "application/json")
        .query(&[("query", query.as_str()), ("limit", "25"), ("fmt", "json")]);
    discography::parse_search_page(&fetch_json(request).await?, job)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{extract::OriginalUri, http::StatusCode, routing::get, Json, Router};
    use serde_json::json;
    use tokio::{net::TcpListener, sync::oneshot};
    use uuid::Uuid;

    fn job(query: &str) -> CrawlJob {
        CrawlJob {
            key: "mb-search:global:song:0123456789abcdef0123456789abcdef".into(),
            entity_key: String::new(),
            id: query.into(),
            task: CrawlTask::Search,
            page: 0,
            token: Uuid::new_v4(),
            attempts: 0,
            admission: String::new(),
        }
    }

    #[test]
    fn listener_terms_cannot_inject_lucene_operators() {
        assert_eq!(
            literal_query(r#"title:love or artist:"x" +rock -(bad) \ * ?"#).unwrap(),
            r#"title\:love or artist\:\"x\" \+rock \-\(bad\) \\ \* \?"#
        );
        assert_eq!(literal_query("red blue").unwrap(), "red blue");
        assert!(literal_query("  red   blue ").is_err());
        assert!(literal_query("red OR blue").is_err());
        assert_eq!(literal_query("café").unwrap(), "café");
        assert!(literal_query("a").is_err());
        assert!(literal_query(&"a".repeat(201)).is_err());
        assert!(literal_query("ab\u{0}cd").is_err());
    }

    #[test]
    fn python_search_text_parity_and_boundaries() {
        // Expected values are from Python's split()/casefold().
        for (input, expected) in [
            ("  STRAẞE\t", "strasse"),
            ("ΟΣ  ς Σ", "οσ σ σ"),
            ("CAFÉ École", "café école"),
            ("東京　音楽", "東京 音楽"),
            ("ПрИвЕт\u{a0}МИР", "привет мир"),
            ("\u{1c}one\u{1f}two\u{85}", "one two"),
            ("İSTANBUL", "i\u{307}stanbul"),
            ("\u{1fd3} \u{fb05}", "\u{3b9}\u{308}\u{301} st"),
        ] {
            assert_eq!(normalize_query(input).as_deref(), Some(expected), "{input}");
            assert!(validate_query(expected), "{expected}");
            assert!(!validate_query(input), "{input}");
        }
        assert_eq!(normalize_query("ß").as_deref(), Some("ss"));
        assert!(normalize_query("a").is_none());
        assert!(normalize_query(" \t\u{1c} ").is_none());
        assert!(normalize_query(&"界".repeat(200)).is_some());
        assert!(validate_query(&"界".repeat(200)));
        assert!(!validate_query(&"界".repeat(201)));
        assert!(normalize_query(&"ß".repeat(100)).is_some());
        assert!(normalize_query(&"ß".repeat(101)).is_none());
        assert!(!validate_query("ab\0cd"));
    }

    #[tokio::test]
    async fn search_fetch_encodes_literal_query_and_respects_page_zero() {
        let (sender, receiver) = oneshot::channel();
        let sender = std::sync::Arc::new(std::sync::Mutex::new(Some(sender)));
        let app = Router::new().route(
            "/ws/2/recording",
            get(move |OriginalUri(uri): OriginalUri| {
                let sender = sender.clone();
                async move {
                    if let Some(sender) = sender.lock().unwrap().take() {
                        let _ = sender.send(uri);
                    }
                    Json(json!({"count":1,"offset":0,"recordings":[{
                        "id":"11111111-1111-4111-8111-111111111111", "title":"Song"
                    }]}))
                }
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let provider = MusicBrainz {
            client: reqwest::Client::new(),
            base: format!("http://{address}/ws/2"),
            next: tokio::sync::Mutex::new(None),
        };
        assert!(fetch_page(&provider, &job("artist:café or 東京"))
            .await
            .is_ok());
        let uri = receiver.await.unwrap();
        let parsed = reqwest::Url::parse(&format!("http://localhost{uri}")).unwrap();
        let pairs = parsed
            .query_pairs()
            .collect::<std::collections::HashMap<_, _>>();
        assert_eq!(pairs.get("query").unwrap(), r#"artist\:café or 東京"#);
        assert_eq!(pairs.get("limit").unwrap(), "25");
        assert_eq!(pairs.get("fmt").unwrap(), "json");
        assert!(!pairs.contains_key("offset"));
        let mut wrong_page = job("valid");
        wrong_page.page = 1;
        assert!(fetch_page(&provider, &wrong_page).await.is_err());
        server.abort();
    }

    #[tokio::test]
    async fn search_fetch_propagates_upstream_backoff() {
        let app = Router::new().route(
            "/ws/2/recording",
            get(|| async { (StatusCode::TOO_MANY_REQUESTS, [("retry-after", "120")]) }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let provider = MusicBrainz {
            client: reqwest::Client::new(),
            base: format!("http://{address}/ws/2"),
            next: tokio::sync::Mutex::new(None),
        };
        assert!(matches!(
            fetch_page(&provider, &job("valid search")).await,
            Err(FetchError::Deferred(_, seconds)) if seconds == 120.0
        ));
        server.abort();
    }
}
