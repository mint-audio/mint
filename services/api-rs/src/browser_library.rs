//! Public library search with explicit opt-in proxy IP trust.
use super::*;
use regex::Regex;
use serde_json::{json, Value};
use std::{collections::HashSet, sync::OnceLock};
use unicode_normalization::UnicodeNormalization;

const QUERY_BYTES: usize = 65_536;
const FIELD_BYTES: i32 = 4096;
const RESPONSE_BYTES: usize = 1_048_576;
static LIBRARY_SLOTS: Semaphore = Semaphore::const_new(8);
static UNASSIGNED: OnceLock<Regex> = OnceLock::new();

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct LibraryIpPolicy {
    pub(super) trust_forwarded_for: bool,
}

pub(super) fn client_ip(
    policy: LibraryIpPolicy,
    headers: &HeaderMap,
    peer: Option<SocketAddr>,
) -> Result<std::net::IpAddr, StatusCode> {
    let peer = peer.ok_or(StatusCode::SERVICE_UNAVAILABLE)?.ip();
    if !policy.trust_forwarded_for {
        return Ok(peer.to_canonical());
    }
    let mut values = headers.get_all("x-forwarded-for").iter();
    let value = values.next().ok_or(StatusCode::BAD_REQUEST)?;
    if values.next().is_some() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let ip = value
        .to_str()
        .ok()
        .and_then(|v| v.trim().parse::<std::net::IpAddr>().ok())
        .ok_or(StatusCode::BAD_REQUEST)?;
    Ok(ip.to_canonical())
}

fn unassigned() -> &'static Regex {
    UNASSIGNED.get_or_init(|| Regex::new(r"\p{Cn}").expect("valid regex"))
}

fn request_error(status: StatusCode, code: &'static str) -> Response {
    (status, Json(json!({"error": code}))).into_response()
}

fn js_trim(input: &str) -> &str {
    input.trim_matches(|c| {
        matches!(c, '\u{0009}'..='\u{000d}' | '\u{0020}' | '\u{00a0}' | '\u{1680}' |
            '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' |
            '\u{205f}' | '\u{3000}' | '\u{feff}')
    })
}

fn search_terms(input: &str) -> Vec<String> {
    static MARKS: OnceLock<Regex> = OnceLock::new();
    static OTHER: OnceLock<Regex> = OnceLock::new();
    let slice =
        String::from_utf16_lossy(&js_trim(input).encode_utf16().take(100).collect::<Vec<_>>());
    // Search terms are pinned to regex-syntax's Unicode 16 assignments, the
    // same table as packages/core/test-fixtures/catalog/catalog-search-terms.ts: newer code
    // points become U+FFFD whatever the Node or normalization crate Unicode
    // version (the compiler must provide at least Unicode 16).
    let compatible = unassigned().replace_all(&slice, "\u{fffd}");
    let normalized: String = compatible.nfkd().collect();
    let marks = MARKS.get_or_init(|| Regex::new(r"\p{M}").expect("valid regex"));
    let other = OTHER.get_or_init(|| Regex::new(r"[^\p{L}\p{N}]+").expect("valid regex"));
    let unmarked = marks.replace_all(&normalized, "").to_lowercase();
    let words = other.replace_all(&unmarked, " ");
    let mut seen = HashSet::new();
    words
        .split_whitespace()
        .map(str::to_owned)
        .filter(|s| seen.insert(s.clone()))
        .take(12)
        .collect()
}

fn cursor(input: &str) -> Option<(String, String, Uuid)> {
    if input.len() > QUERY_BYTES {
        return None;
    }
    let bytes = URL_SAFE_NO_PAD
        .decode(input)
        .or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(input))
        .ok()?;
    let [artist, title, id]: [String; 3] = serde_json::from_slice(&bytes).ok()?;
    if artist.len() > FIELD_BYTES as usize * 3
        || title.len() > FIELD_BYTES as usize * 3
        || artist.contains('\0')
        || title.contains('\0')
    {
        return None;
    }
    let parsed = Uuid::parse_str(&id).ok()?;
    if !parsed.hyphenated().to_string().eq_ignore_ascii_case(&id) {
        return None;
    }
    Some((artist, title, parsed))
}

pub(super) async fn library(AxumState(state): AxumState<State>, request: Request) -> Response {
    let Ok(_slot) = LIBRARY_SLOTS.try_acquire() else {
        return request_error(StatusCode::SERVICE_UNAVAILABLE, "unavailable");
    };
    let policy = request
        .extensions()
        .get::<LibraryIpPolicy>()
        .copied()
        .unwrap_or_default();
    let peer = request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|info| info.0);
    let ip = match client_ip(policy, request.headers(), peer) {
        Ok(ip) => ip,
        Err(StatusCode::BAD_REQUEST) => {
            return request_error(StatusCode::BAD_REQUEST, "bad_request")
        }
        Err(_) => return request_error(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    };
    match limit(&state, &format!("library:{ip}"), 120, 60).await {
        Ok(true) => {}
        Ok(false) => {
            let mut response = request_error(StatusCode::TOO_MANY_REQUESTS, "rate_limited");
            response
                .headers_mut()
                .insert(header::RETRY_AFTER, HeaderValue::from_static("60"));
            return response;
        }
        Err(()) => return request_error(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    }
    let query = request.uri().query().unwrap_or("");
    if query.len() > QUERY_BYTES {
        return request_error(StatusCode::BAD_REQUEST, "bad_request");
    }
    let pairs: Vec<_> = url::form_urlencoded::parse(query.as_bytes()).collect();
    let get = |key| {
        pairs
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_ref())
    };
    let q = get("q").unwrap_or("");
    let terms = search_terms(q);
    let search = !js_trim(q).is_empty();
    let prefix = terms
        .iter()
        .map(|t| format!("{t}:*"))
        .collect::<Vec<_>>()
        .join(" & ");
    let text = terms.join(" ");
    let cursor = match get("cursor").filter(|c| !c.is_empty()) {
        Some(c) => match cursor(c) {
            Some(c) => Some(c),
            None => return request_error(StatusCode::BAD_REQUEST, "bad_request"),
        },
        None => None,
    };
    let (artist, title, id) = match &cursor {
        Some((a, t, i)) => (Some(a.as_str()), Some(t.as_str()), Some(*i)),
        None => (None, None, None),
    };
    let result = timeout(IO_TIMEOUT, async {
        let mut tx = state.db.begin().await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY").execute(&mut *tx).await?;
        sqlx::query("SET LOCAL statement_timeout = '3s'").execute(&mut *tx).await?;
        let rows = sqlx::query(r#"
          SELECT id,
            CASE WHEN octet_length(title) <= $7 THEN title END AS title,
            CASE WHEN octet_length(artist) <= $7 THEN artist END AS artist,
            CASE WHEN octet_length(album) <= $7 THEN album END AS album,
            CASE WHEN octet_length(detail) <= $7 THEN detail END AS detail,
            CASE WHEN octet_length(youtube_video_id) <= $7 THEN youtube_video_id END AS youtube_video_id,
            CASE WHEN octet_length(artist) <= $7 THEN lower(artist) END AS cursor_artist,
            CASE WHEN octet_length(title) <= $7 THEN lower(title) END AS cursor_title,
            (octet_length(title)>$7 OR octet_length(artist)>$7 OR coalesce(octet_length(album)>$7,false)
             OR coalesce(octet_length(detail)>$7,false) OR coalesce(octet_length(youtube_video_id)>$7,false)) AS oversized,
            year,duration_sec,stage::text,progress,source::text,updated_at,coalesce(explicit,false) AS explicit,
            (coalesce(existing_library_key <> '',false) OR coalesce(artwork_url <> '',false)
             OR coalesce(youtube_video_id <> '',false) OR coalesce(mb_release_group_id <> '',false)) AS artwork
          FROM tracks t
          WHERE stage IN ('ready','analyzing') AND t.source IS DISTINCT FROM 'upload'
            AND ($1::boolean = false OR (cardinality($2::text[]) > 0 AND t.id IN (
              SELECT id FROM tracks
                WHERE to_tsvector('simple', mint_search_text(title || ' ' || artist || ' ' || coalesce(album, '')))
                    @@ to_tsquery('simple', $3)
              UNION
              SELECT candidate.id FROM (
                SELECT id, mint_search_text(title || ' ' || artist || ' ' || coalesce(album, '')) AS document
                FROM tracks WHERE stage IN ('ready','analyzing') AND (file_path IS NOT NULL OR existing_file_path IS NOT NULL)
                ORDER BY mint_search_text(title || ' ' || artist || ' ' || coalesce(album, '')) OPERATOR(public.<->) $4
                LIMIT 200
              ) candidate WHERE NOT EXISTS (
                SELECT 1 FROM unnest($2::text[]) AS term
                WHERE NOT (candidate.document LIKE '%' || term || '%' OR public.word_similarity(term, candidate.document) >= 0.38)
              )
            )))
            AND ($5::text IS NULL OR (lower(artist),lower(title),id) > ($5,$6,$8::uuid))
          ORDER BY lower(artist),lower(title),id LIMIT 51
        "#).bind(search).bind(&terms).bind(&prefix).bind(&text).bind(artist).bind(title)
            .bind(FIELD_BYTES).bind(id).fetch_all(&mut *tx).await?;
        tx.commit().await?;
        Ok::<_,sqlx::Error>(rows)
    }).await;
    let rows = match result {
        Ok(Ok(rows)) => rows,
        _ => return request_error(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    };
    let mut tracks = Vec::<Value>::new();
    let mut next = None;
    for row in rows.iter().take(50) {
        if !matches!(row.try_get::<bool, _>("oversized"), Ok(false)) {
            return request_error(StatusCode::SERVICE_UNAVAILABLE, "resource_limit");
        }
        let fields = (|| -> Result<_, sqlx::Error> {
            Ok((
                row.try_get::<Uuid, _>("id")?,
                row.try_get::<String, _>("title")?,
                row.try_get::<String, _>("artist")?,
                row.try_get::<Option<String>, _>("album")?,
                row.try_get::<Option<i32>, _>("year")?,
                row.try_get::<Option<i32>, _>("duration_sec")?,
                row.try_get::<String, _>("stage")?,
                row.try_get::<f32, _>("progress")?,
                row.try_get::<Option<String>, _>("detail")?,
                row.try_get::<Option<String>, _>("source")?,
                row.try_get::<Option<String>, _>("youtube_video_id")?,
                row.try_get::<bool, _>("artwork")?,
                row.try_get::<DateTime<Utc>, _>("updated_at")?,
                row.try_get::<String, _>("cursor_artist")?,
                row.try_get::<String, _>("cursor_title")?,
                row.try_get::<bool, _>("explicit")?,
            ))
        })();
        let Ok((
            id,
            title,
            artist,
            album,
            year,
            duration,
            stage,
            progress,
            detail,
            source,
            video,
            artwork,
            updated,
            cursor_artist,
            cursor_title,
            explicit,
        )) = fields
        else {
            return request_error(StatusCode::SERVICE_UNAVAILABLE, "unavailable");
        };
        // Keyset keys come from the ORDER BY expression so they cannot drift
        // from PostgreSQL's case mapping.
        next = Some((cursor_artist, cursor_title, id.to_string()));
        tracks.push(json!({
            "id": id, "title": title, "artist": artist,
            "album": album, "year": year,
            "durationSec": duration, "stage": stage,
            "progress": if progress.is_finite() { Some(f64::from(progress)) } else { None },
            "detail": detail, "source": source,
            "artworkUrl": if artwork { format!("/api/artwork/{id}") } else { String::new() },
            "youtubeVideoId": video, "explicit": explicit,
            "updatedAt": updated.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
        }));
    }
    let next = if rows.len() > 50 {
        next.map(|cursor| {
            URL_SAFE_NO_PAD.encode(serde_json::to_vec(&cursor).expect("cursor serializes"))
        })
    } else {
        None
    };
    let bytes = match serde_json::to_vec(&json!({"tracks":tracks,"nextCursor":next})) {
        Ok(bytes) if bytes.len() <= RESPONSE_BYTES => bytes,
        _ => return request_error(StatusCode::SERVICE_UNAVAILABLE, "resource_limit"),
    };
    ([(header::CONTENT_TYPE, "application/json")], bytes).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_policy_ignores_forged_forwarded_headers() {
        let peer: SocketAddr = "192.0.2.10:12345".parse().unwrap();
        let mut headers = HeaderMap::new();
        headers.append("x-forwarded-for", HeaderValue::from_static("198.51.100.1"));
        headers.append("x-forwarded-for", HeaderValue::from_static("198.51.100.2"));
        assert_eq!(
            client_ip(LibraryIpPolicy::default(), &headers, Some(peer)).unwrap(),
            peer.ip()
        );
        assert_eq!(
            client_ip(LibraryIpPolicy::default(), &headers, None),
            Err(StatusCode::SERVICE_UNAVAILABLE)
        );
    }

    #[test]
    fn trusted_proxy_requires_one_valid_unambiguous_ip() {
        let policy = LibraryIpPolicy {
            trust_forwarded_for: true,
        };
        let peer: SocketAddr = "127.0.0.1:12345".parse().unwrap();
        let mut headers = HeaderMap::new();
        assert_eq!(
            client_ip(policy, &headers, Some(peer)),
            Err(StatusCode::BAD_REQUEST)
        );
        for bad in [
            "",
            "unknown",
            "192.0.2.1, 198.51.100.1",
            "192.0.2.1:80",
            "[::1]",
            "1.2.3.999",
        ] {
            headers.insert("x-forwarded-for", HeaderValue::from_str(bad).unwrap());
            assert_eq!(
                client_ip(policy, &headers, Some(peer)),
                Err(StatusCode::BAD_REQUEST),
                "{bad}"
            );
        }
        headers.insert("x-forwarded-for", HeaderValue::from_bytes(b"\xff").unwrap());
        assert_eq!(
            client_ip(policy, &headers, Some(peer)),
            Err(StatusCode::BAD_REQUEST)
        );
        headers.insert("x-forwarded-for", HeaderValue::from_static(" 2001:db8::1 "));
        assert_eq!(
            client_ip(policy, &headers, Some(peer)).unwrap().to_string(),
            "2001:db8::1"
        );
        headers.insert(
            "x-forwarded-for",
            HeaderValue::from_static("::ffff:192.0.2.1"),
        );
        assert_eq!(
            client_ip(policy, &headers, Some(peer)).unwrap().to_string(),
            "192.0.2.1"
        );
        headers.append("x-forwarded-for", HeaderValue::from_static("192.0.2.2"));
        assert_eq!(
            client_ip(policy, &headers, Some(peer)),
            Err(StatusCode::BAD_REQUEST)
        );
        assert_eq!(
            client_ip(policy, &headers, None),
            Err(StatusCode::SERVICE_UNAVAILABLE)
        );
    }

    #[test]
    fn search_terms_match_browser_rules() {
        assert_eq!(
            search_terms("  Hello, HELLO 123 C++  "),
            ["hello", "123", "c"]
        );
        assert_eq!(search_terms("---"), Vec::<String>::new());
        assert_eq!(search_terms("a b c d e f g h i j k l m").len(), 12);
        assert_eq!(search_terms("café 東京 ①"), ["cafe", "東京", "1"]);
    }

    #[test]
    #[ignore = "requires BROWSER_LIBRARY_TEST_NODE pointing to a local Node binary"]
    fn unicode_terms_match_node() {
        let mut cases = vec![
            "  Café CAFE\u{301}  ".to_owned(),
            "ﬃ ① Ⅳ 𝕬".to_owned(),
            "東京 中文 １２３ 한글".to_owned(),
            "🪩 \u{301} ─ # \u{fe0f}".to_owned(),
            "ΟΣ ΟΣΑ İ I Σ ς ẞ".to_owned(),
            "\u{feff}\u{a0} MIX \u{2003}\u{feff}".to_owned(),
            "\u{85}Foo\u{85}".to_owned(),
            format!("{}😀foo", "a".repeat(99)),
            format!("{}𐐀foo", "a".repeat(98)),
            format!("{}éabc", "x".repeat(99)),
            "one TWO one three four five six seven eight nine ten eleven twelve thirteen"
                .to_owned(),
        ];
        let unassigned = Regex::new(r"\p{Cn}").unwrap();
        let mut newer = 0;
        for ch in (0..=0x10ffff).filter_map(char::from_u32) {
            let value = ch.to_string();
            if unassigned.is_match(&value) && value.nfkd().ne(std::iter::once(ch)) {
                cases.push(format!("a{value}b"));
                cases.push(format!("ΟΣ{value}ΟΣ"));
                cases.push(value);
                newer += 1;
                if newer == 8 {
                    break;
                }
            }
        }
        assert!(newer > 0, "exercise newer Unicode normalization tables");
        for ch in (0..=0x10ffff).filter_map(char::from_u32) {
            let value = ch.to_string();
            if ch.to_lowercase().ne(std::iter::once(ch)) && !unassigned.is_match(&value) {
                cases.push(value);
            }
        }
        for ch in (0..=0x10ffff).filter_map(char::from_u32) {
            if ('\u{ac00}'..='\u{d7a3}').contains(&ch) {
                continue;
            }
            let value = ch.to_string();
            if value.nfkd().ne(std::iter::once(ch)) && !unassigned.is_match(&value) {
                cases.push(value);
            }
        }
        // The oracle is the browser's real helper, which pins the same
        // Unicode 16 unassigned table on every Node runtime. The route trims
        // and caps the query at 100 UTF-16 units before deriving terms.
        let script = r#"import { pathToFileURL } from "node:url";
          const [helper, input] = process.argv.slice(1);
          const { searchTerms, UNICODE_16_UNASSIGNED } = await import(pathToFileURL(helper).href);
          const cases = JSON.parse(input);
          console.log(JSON.stringify({ unicode: process.versions.unicode,
            table: UNICODE_16_UNASSIGNED,
            results: cases.map((value) => searchTerms(value.trim().slice(0, 100))) }));"#;
        let helper = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../packages/core/test-fixtures/catalog/catalog-search-terms.ts");
        let output = std::process::Command::new(
            std::env::var("BROWSER_LIBRARY_TEST_NODE").expect("set BROWSER_LIBRARY_TEST_NODE"),
        )
        .env_clear()
        .arg("--input-type=module")
        .arg("-e")
        .arg(script)
        .arg(helper.canonicalize().expect("browser search helper"))
        .arg(serde_json::to_string(&cases).unwrap())
        .output()
        .expect("run node");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        #[derive(serde::Deserialize)]
        struct Oracle {
            unicode: String,
            table: Vec<(u32, u32)>,
            results: Vec<Vec<String>>,
        }
        let oracle: Oracle = serde_json::from_slice(&output.stdout).unwrap();
        let mut table: Vec<(u32, u32)> = Vec::new();
        for point in 0..=0x10ffff_u32 {
            let assigned = char::from_u32(point)
                .is_none_or(|ch| !unassigned.is_match(ch.encode_utf8(&mut [0; 4])));
            if assigned {
                continue;
            }
            match table.last_mut() {
                Some((_, end)) if *end + 1 == point => *end = point,
                _ => table.push((point, point)),
            }
        }
        assert_eq!(
            oracle.table, table,
            "browser and Rust must pin the same Unicode 16 unassigned ranges"
        );
        assert_eq!(oracle.results.len(), cases.len());
        for (case, expected) in cases.iter().zip(oracle.results) {
            assert_eq!(
                search_terms(case),
                expected,
                "Node Unicode {} input: {case:?}",
                oracle.unicode
            );
        }
    }

    #[test]
    fn compiler_unicode_covers_pinned_search_tables() {
        assert!(char::UNICODE_VERSION >= (16, 0, 0));
        assert_eq!(search_terms("a\u{a7f1}b"), ["a", "b"]);
    }

    #[test]
    fn cursor_validates_shape_and_uuid() {
        let valid =
            URL_SAFE_NO_PAD.encode(br#"["artist","title","00000000-0000-4000-8000-000000000001"]"#);
        assert!(cursor(&valid).is_some());
        for raw in [
            r#"["artist","title","not-a-uuid"]"#,
            r#"["only","two"]"#,
            r#"{}"#,
            r#"["\u0000","title","00000000-0000-4000-8000-000000000001"]"#,
        ] {
            assert!(cursor(&URL_SAFE_NO_PAD.encode(raw)).is_none());
        }
        assert!(cursor(&"x".repeat(QUERY_BYTES + 1)).is_none());
    }
}
