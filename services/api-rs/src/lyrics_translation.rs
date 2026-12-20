//! Optional lyrics translation through a LibreTranslate server named by `MINT_TRANSLATE_URL`.
//! Without that address listeners never see the button. Only the words of the lyrics are sent there.
use super::*;
use redis::AsyncCommands;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};
use std::sync::{Mutex, OnceLock};
use tokio::time::Instant;
use url::Url;

/// How long a listener waits. Phones give up after 25 seconds, and reading the lyrics takes some of that.
const WAIT: Duration = Duration::from_secs(15);
/// A small machine can need longer than that for a long song. It finishes in the background for the next try.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(120);
const CACHE_TTL_SEC: u64 = 30 * 24 * 60 * 60;
const MAX_RUNNING: usize = 16;
const MAX_LINES: usize = 400;
const MAX_TEXT: usize = 20_000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Translation {
    /// What the lyrics are in, when the server could tell.
    language: Option<String>,
    /// Each line and its translation; empty when the lyrics already are in the listener's language.
    lines: BTreeMap<String, String>,
}

#[derive(Debug, PartialEq)]
pub(super) struct Unavailable;

fn parse_base(value: &str) -> Option<Url> {
    let value = value.trim();
    let url = Url::parse(&format!("{}/", value.trim_end_matches('/'))).ok()?;
    (matches!(url.scheme(), "http" | "https")
        && url.has_host()
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none())
    .then_some(url)
}

fn base() -> Option<&'static Url> {
    static BASE: OnceLock<Option<Url>> = OnceLock::new();
    BASE.get_or_init(|| {
        let value = std::env::var("MINT_TRANSLATE_URL").ok()?;
        parse_base(&value)
    })
    .as_ref()
}

pub(super) fn enabled() -> bool {
    base().is_some()
}

/// `pt-BR` and the like become `pt`, the form LibreTranslate uses.
pub(super) fn language(value: &str) -> Option<String> {
    let code = value.split(['-', '_']).next()?.to_ascii_lowercase();
    ((2..=3).contains(&code.len()) && code.bytes().all(|b| b.is_ascii_lowercase())).then_some(code)
}

/// Each different line once, as clients show it: without the timestamps of lines and words.
pub(super) fn lines(lyrics: &Value) -> Vec<String> {
    static STAMP: OnceLock<regex::Regex> = OnceLock::new();
    let stamp = STAMP.get_or_init(|| {
        regex::Regex::new(r"\[\d{1,3}:\d{2}(?:\.\d{1,3})?\]|<\d{1,3}:\d{2}(?:\.\d{1,3})?>").unwrap()
    });
    if lyrics["instrumental"] == true {
        return Vec::new();
    }
    let text = |key: &str| lyrics[key].as_str().filter(|text| !text.trim().is_empty());
    let timed = text("syncedLyrics").filter(|text| stamp.is_match(text));
    let mut seen = HashSet::new();
    let mut room = MAX_TEXT;
    timed
        .or_else(|| text("plainLyrics"))
        .unwrap_or_default()
        .lines()
        .filter(|line| timed.is_none() || stamp.is_match(line))
        .map(|line| stamp.replace_all(line, "").trim().to_owned())
        .filter(|line| line.chars().any(char::is_alphabetic) && seen.insert(line.clone()))
        .take(MAX_LINES)
        .take_while(|line| {
            let fits = line.len() <= room;
            room = room.saturating_sub(line.len());
            fits
        })
        .collect()
}

async fn ask(base: &Url, path: &str, body: Value) -> Result<Value, Unavailable> {
    static HTTP: OnceLock<Option<reqwest::Client>> = OnceLock::new();
    let http = HTTP
        .get_or_init(|| {
            reqwest::Client::builder()
                .user_agent(lyrics_provider::USER_AGENT)
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(Duration::from_secs(4))
                .timeout(REQUEST_TIMEOUT)
                .build()
                .ok()
        })
        .as_ref()
        .ok_or(Unavailable)?;
    let response = http
        .post(base.join(path).map_err(|_| Unavailable)?)
        .header(header::CONTENT_TYPE, "application/json")
        .body(body.to_string())
        .send()
        .await
        .map_err(|_| Unavailable)?;
    if !response.status().is_success() {
        return Err(Unavailable);
    }
    let body = lyrics_provider::read_body(response)
        .await
        .map_err(|_| Unavailable)?;
    serde_json::from_slice(&body).map_err(|_| Unavailable)
}

async fn fetch(base: &Url, lines: &[String], target: &str) -> Result<Translation, Unavailable> {
    // Asked once for the whole song: single short lines are easily mistaken for another language.
    let detected = ask(base, "detect", json!({"q": lines.join("\n")})).await?;
    let source = detected[0]["language"].as_str().map(str::to_owned);
    if source.as_deref().and_then(language).as_deref() == Some(target) {
        return Ok(Translation {
            language: source,
            lines: BTreeMap::new(),
        });
    }
    let answer = ask(
        base,
        "translate",
        json!({"q": lines, "source": source.as_deref().unwrap_or("auto"), "target": target, "format": "text"}),
    )
    .await?;
    let translated = answer["translatedText"].as_array().ok_or(Unavailable)?;
    if translated.len() != lines.len() {
        return Err(Unavailable);
    }
    let lines = lines
        .iter()
        .zip(translated)
        .filter_map(|(line, text)| {
            let text = text.as_str()?.trim();
            (!text.is_empty()).then(|| (line.clone(), text.to_owned()))
        })
        .collect();
    Ok(Translation {
        language: source,
        lines,
    })
}

fn running() -> std::sync::MutexGuard<'static, HashSet<String>> {
    static RUNNING: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    RUNNING
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

struct Running(String);
impl Drop for Running {
    fn drop(&mut self) {
        running().remove(&self.0);
    }
}

pub(super) async fn translate(
    state: &State,
    lines: Vec<String>,
    target: &str,
) -> Result<Translation, Unavailable> {
    let base = base().ok_or(Unavailable)?;
    translate_with(state, base.clone(), lines, target).await
}

async fn translate_with(
    state: &State,
    base: Url,
    lines: Vec<String>,
    target: &str,
) -> Result<Translation, Unavailable> {
    static SLOTS: Semaphore = Semaphore::const_new(2);
    let hash = hex::encode(Sha256::digest(lines.join("\n")));
    let key = format!("mint:lyrics-translation:v1:{target}:{hash}");
    if let Some(saved) = cache_get(state, &key).await {
        return Ok(saved);
    }
    let start = {
        let mut running = running();
        if !running.contains(&key) && running.len() >= MAX_RUNNING {
            return Err(Unavailable);
        }
        running.insert(key.clone())
    };
    if start {
        let (state, target, done) = (state.clone(), target.to_owned(), Running(key.clone()));
        tokio::spawn(async move {
            let Ok(_slot) = SLOTS.acquire().await else {
                return;
            };
            if let Ok(translation) = fetch(&base, &lines, &target).await {
                cache_set(&state, &done.0, &translation).await;
            }
        });
    }
    let deadline = Instant::now() + WAIT;
    while running().contains(&key) && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    cache_get(state, &key).await.ok_or(Unavailable)
}

async fn cache_get(state: &State, key: &str) -> Option<Translation> {
    let mut conn = timeout(IO_TIMEOUT, state.redis.get_multiplexed_async_connection())
        .await
        .ok()?
        .ok()?;
    let value: Option<String> = timeout(IO_TIMEOUT, conn.get(key)).await.ok()?.ok()?;
    serde_json::from_str(&value?).ok()
}

async fn cache_set(state: &State, key: &str, translation: &Translation) {
    let Ok(value) = serde_json::to_string(translation) else {
        return;
    };
    let Ok(Ok(mut conn)) =
        timeout(IO_TIMEOUT, state.redis.get_multiplexed_async_connection()).await
    else {
        return;
    };
    let _ = timeout(
        IO_TIMEOUT,
        conn.set_ex::<_, _, ()>(key, value, CACHE_TTL_SEC),
    )
    .await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn addresses_and_languages() {
        assert_eq!(
            parse_base("http://127.0.0.1:5000").unwrap().as_str(),
            "http://127.0.0.1:5000/"
        );
        assert_eq!(
            parse_base(" https://words.example/api/ ").unwrap().as_str(),
            "https://words.example/api/"
        );
        for bad in [
            "",
            "words.example",
            "ftp://words.example",
            "http://a:b@words.example",
            "file:///etc",
        ] {
            assert!(parse_base(bad).is_none(), "{bad}");
        }
        assert_eq!(language("pt-BR").as_deref(), Some("pt"));
        assert_eq!(language("EN").as_deref(), Some("en"));
        for bad in ["", "e", "english", "../", "é"] {
            assert!(language(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn lines_match_what_clients_show() {
        let timed = json!({"syncedLyrics": "[ar:Someone]\n[00:01.00][00:09.00] Hola <00:01.50>mundo \n[00:03.00]♪\n[00:05.00]Hola mundo\n[00:07.00]", "plainLyrics": "No"});
        assert_eq!(lines(&timed), ["Hola mundo"]);
        assert_eq!(
            lines(&json!({"syncedLyrics": null, "plainLyrics": "Uno\r\n\r\n Dos \nUno"})),
            ["Uno", "Dos"]
        );
        assert!(lines(&json!({"instrumental": true, "plainLyrics": "Uno"})).is_empty());
        assert!(lines(&Value::Null).is_empty());
        let long = "palabra ".repeat(200);
        let many = (0..100).map(|i| format!("{long}{i}\n")).collect::<String>();
        assert!(
            lines(&json!({"plainLyrics": many}))
                .iter()
                .map(String::len)
                .sum::<usize>()
                <= MAX_TEXT
        );
    }

    async fn server(detected: &'static str, answer: Value) -> (Url, Arc<Mutex<Vec<Value>>>) {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let seen = asked.clone();
        let app = Router::new()
            .route(
                "/detect",
                axum::routing::post(move || async move {
                    Json(json!([{"language": detected, "confidence": 90.0}]))
                }),
            )
            .route(
                "/translate",
                axum::routing::post(move |Json(body): Json<Value>| async move {
                    seen.lock().unwrap().push(body);
                    Json(answer)
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = parse_base(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (url, asked)
    }

    #[tokio::test]
    async fn each_line_gets_its_own_translation() {
        let (url, asked) = server("es", json!({"translatedText": ["Hello", " Goodbye "]})).await;
        let song = ["Hola".to_owned(), "Adiós".to_owned()];
        let found = fetch(&url, &song, "en").await.unwrap();
        assert_eq!(found.lines["Hola"], "Hello");
        assert_eq!(found.lines["Adiós"], "Goodbye");
        assert_eq!(asked.lock().unwrap()[0]["source"], "es");
    }

    #[tokio::test]
    async fn the_listeners_own_language_is_not_translated() {
        let (url, asked) = server("zh-Hans", json!({})).await;
        let found = fetch(&url, &["你好".to_owned()], "zh").await.unwrap();
        assert!(found.lines.is_empty() && asked.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_broken_answer_is_a_failure_not_an_empty_translation() {
        for answer in [
            json!({"error": "no"}),
            json!({"translatedText": ["only one"]}),
        ] {
            let (url, _) = server("es", answer).await;
            let song = ["Hola".to_owned(), "Adiós".to_owned()];
            assert_eq!(fetch(&url, &song, "en").await, Err(Unavailable));
        }
        let gone = parse_base("http://127.0.0.1:1").unwrap();
        assert_eq!(
            fetch(&gone, &["Hola".to_owned()], "en").await,
            Err(Unavailable)
        );
    }
}
