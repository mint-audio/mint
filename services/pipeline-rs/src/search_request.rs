//! PostgreSQL-backed search-request metadata enrichment.

use std::{collections::BTreeMap, io, sync::OnceLock, time::Duration};

use anyhow::{anyhow, Result};
use async_compression::tokio::bufread::{BrotliDecoder, DeflateDecoder, GzipDecoder, ZlibDecoder};
use futures_util::TryStreamExt;
use regex::Regex;
use serde_json::{value::RawValue, Value};
use sqlx::{postgres::PgPoolOptions, PgPool, Row};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, BufReader},
    sync::watch,
    time::timeout,
};
use tokio_util::io::StreamReader;
use unicode_normalization::UnicodeNormalization;
use url::Url;

use crate::search_unicode_data as unicode;

const BODY_LIMIT: usize = 1_000_000;
const DB_TIMEOUT: Duration = Duration::from_secs(45);
const POLL: Duration = Duration::from_secs(2);

fn member(table: &[(u32, u32)], c: char) -> bool {
    let c = c as u32;
    let i = table.partition_point(|(_, end)| *end < c);
    table.get(i).is_some_and(|(start, _)| *start <= c)
}

fn whitespace(c: char) -> bool {
    matches!(c, '\u{9}'..='\u{d}' | '\u{20}' | '\u{a0}' | '\u{1680}' |
        '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' |
        '\u{205f}' | '\u{3000}' | '\u{feff}')
}

fn clean(value: &str) -> String {
    value
        .split(whitespace)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn tokens(value: &str) -> Vec<String> {
    let mut decomposed = String::new();
    for c in value.chars() {
        if member(unicode::ASSIGNED, c) {
            decomposed.extend(
                c.to_string()
                    .nfkd()
                    .filter(|ch| !member(unicode::MARK, *ch)),
            );
        } else {
            decomposed.push(c);
        }
    }
    let chars: Vec<char> = decomposed.chars().collect();
    let mut lower = String::new();
    for (index, c) in chars.iter().copied().enumerate() {
        if c == 'Σ' {
            let before = chars[..index]
                .iter()
                .rev()
                .copied()
                .find(|c| !member(unicode::CASE_IGNORABLE, *c));
            let after = chars[index + 1..]
                .iter()
                .copied()
                .find(|c| !member(unicode::CASE_IGNORABLE, *c));
            if before.is_some_and(|c| member(unicode::CASED, c))
                && !after.is_some_and(|c| member(unicode::CASED, c))
            {
                lower.push('ς');
                continue;
            }
        }
        match unicode::LOWER.binary_search_by_key(&(c as u32), |(key, _)| *key) {
            Ok(i) => lower.push_str(unicode::LOWER[i].1),
            Err(_) => lower.push(c),
        }
    }
    lower
        .split(|c| !member(unicode::LETTER, c) && !member(unicode::NUMBER, c))
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

fn folded(value: &str) -> String {
    tokens(value).concat()
}

fn matches(query: &str, title: &str, artist: &str) -> bool {
    let wanted = tokens(query);
    if wanted.is_empty() {
        return false;
    }
    let words = tokens(&format!("{title} {artist}"));
    wanted.iter().all(|word| {
        words.iter().any(|candidate| {
            candidate == word || (word.encode_utf16().count() > 1 && candidate.starts_with(word))
        })
    })
}

fn by_variant(query: &str) -> Option<String> {
    static BY: OnceLock<Regex> = OnceLock::new();
    let re = BY.get_or_init(|| Regex::new(
        r"^([^\n\r\u{2028}\u{2029}]+?)[\x09-\x0d\x20\u{a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}]+(?i:by)[\x09-\x0d\x20\u{a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}]+([^\n\r\u{2028}\u{2029}]+)$"
    ).expect("static regex"));
    let caps = re.captures(query)?;
    Some(format!("{} {}", &caps[1], &caps[2]))
}

fn string<'a>(
    v: &'a Value,
    key: &str,
    min: usize,
    max: usize,
    nullable: bool,
) -> Option<Option<&'a str>> {
    let value = v.get(key);
    if nullable && value.is_none_or(Value::is_null) {
        return Some(None);
    }
    let s = value?.as_str()?;
    let n = s.chars().count();
    (n >= min && n <= max).then_some(Some(s))
}

#[derive(Debug)]
struct Entity {
    id: Option<String>,
    title: String,
    artist: String,
}

// PostgreSQL cannot store lone UTF-16 surrogates, but JSON can contain them.
// In catalog text they act as separators in JavaScript's Unicode regexes.
fn json_surrogates(body: &str) -> String {
    let bytes = body.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut inside = false;
    let mut i = 0;
    fn unit(bytes: &[u8]) -> Option<u16> {
        if bytes.len() < 6 || bytes[0] != b'\\' || bytes[1] != b'u' {
            return None;
        }
        std::str::from_utf8(&bytes[2..6])
            .ok()
            .and_then(|s| u16::from_str_radix(s, 16).ok())
    }
    while i < bytes.len() {
        if bytes[i] == b'"' {
            inside = !inside;
            out.push(bytes[i]);
            i += 1;
            continue;
        }
        if inside && bytes[i] == b'\\' && i + 1 < bytes.len() {
            if let Some(first) = unit(&bytes[i..]) {
                if (0xd800..=0xdbff).contains(&first)
                    && unit(&bytes[i + 6..])
                        .is_some_and(|second| (0xdc00..=0xdfff).contains(&second))
                {
                    out.extend_from_slice(&bytes[i..i + 12]);
                    i += 12;
                    continue;
                }
                if (0xd800..=0xdfff).contains(&first) {
                    out.extend_from_slice(b"\\ufffd");
                    i += 6;
                    continue;
                }
            }
            out.extend_from_slice(&bytes[i..i + 2]);
            i += 2;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).expect("input was valid UTF-8")
}

fn entity(value: &Value) -> Option<Entity> {
    string(value, "key", 1, 150, false)?;
    let source = string(value, "source", 1, 50, false)??;
    string(value, "origin", 0, 100, true)?;
    string(value, "country", 0, 10, true)?;
    let kind = string(value, "kind", 1, 10, false)??;
    if !matches!(kind, "artist" | "album" | "song") {
        return None;
    }
    let provider = string(value, "provider_id", 1, 300, false)??;
    let title = clean(string(value, "title", 0, 1000, false)??);
    let artist = clean(string(value, "artist", 0, 1000, true)?.unwrap_or(""));
    string(value, "album", 0, 1000, true)?;
    string(value, "url", 0, 2048, true)?;
    string(value, "observed_at", 0, 64, true)?;
    string(value, "updated_at", 0, 64, true)?;
    if let Some(pop) = value.get("popularity").filter(|v| !v.is_null()) {
        if pop.as_f64().is_none_or(|n| !n.is_finite()) {
            return None;
        }
    }
    if let Some(genres) = value.get("genres").filter(|v| !v.is_null()) {
        let genres = genres.as_array()?;
        if genres.len() > 50
            || genres
                .iter()
                .any(|g| g.as_str().is_none_or(|s| s.chars().count() > 100))
        {
            return None;
        }
    }
    if title.is_empty() {
        return None;
    }
    static UUID: OnceLock<Regex> = OnceLock::new();
    let uuid = UUID
        .get_or_init(|| Regex::new(r"(?i)^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$").unwrap());
    let id = (source == "musicbrainz" && kind == "song" && uuid.is_match(provider))
        .then(|| provider.to_ascii_lowercase());
    Some(Entity { id, title, artist })
}

#[derive(Debug, PartialEq, Eq)]
pub enum Resolution {
    Complete(String),
    NotFound,
    Ambiguous,
}

fn parse_search(body: &str) -> Option<Vec<Entity>> {
    let fields: BTreeMap<String, Box<RawValue>> = serde_json::from_str(body).ok()?;
    let mode: String = serde_json::from_str(fields.get("mode")?.get()).ok()?;
    if mode != "hybrid" && mode != "lexical" {
        return None;
    }
    if let Some(has_more) = fields.get("has_more") {
        serde_json::from_str::<bool>(has_more.get()).ok()?;
    }
    let rows: Vec<Box<RawValue>> = serde_json::from_str(fields.get("results")?.get()).ok()?;
    if rows.len() > 50 {
        return None;
    }
    let mut entities = Vec::new();
    for row in &rows {
        let Ok(fields) = serde_json::from_str::<BTreeMap<String, Box<RawValue>>>(row.get()) else {
            continue;
        };
        let mut known = serde_json::Map::new();
        let mut valid = true;
        for key in [
            "key",
            "source",
            "origin",
            "country",
            "kind",
            "provider_id",
            "title",
            "artist",
            "album",
            "genres",
            "url",
            "popularity",
            "observed_at",
            "updated_at",
        ] {
            if let Some(raw) = fields.get(key) {
                match serde_json::from_str(raw.get()) {
                    Ok(value) => {
                        known.insert(key.to_owned(), value);
                    }
                    Err(_) => {
                        valid = false;
                        break;
                    }
                }
            }
        }
        if valid {
            if let Some(entity) = entity(&Value::Object(known)) {
                entities.push(entity);
            }
        }
    }
    if !rows.is_empty() && entities.is_empty() {
        return None;
    }
    Some(entities)
}

pub struct Catalog {
    base: Option<Url>,
    client: reqwest::Client,
}

impl Catalog {
    pub fn new(origin: Option<&str>) -> Result<Self> {
        let base = match origin
            .map(|s| s.trim_matches(whitespace))
            .filter(|s| !s.is_empty())
        {
            None => None,
            Some(value) => Url::parse(value)
                .ok()
                .filter(|url| {
                    matches!(url.scheme(), "http" | "https")
                        && url.host().is_some()
                        && url.username().is_empty()
                        && url.password().is_none_or(str::is_empty)
                        && url.path() == "/"
                        && url.query().is_none_or(str::is_empty)
                        && url.fragment().is_none_or(str::is_empty)
                })
                .map(|mut url| {
                    url.set_query(None);
                    url.set_fragment(None);
                    url
                }),
        };
        let client = reqwest::Client::builder()
            .no_proxy()
            .no_gzip()
            .no_deflate()
            .no_brotli()
            .no_zstd()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(5))
            .build()
            .map_err(|_| anyhow!("catalog client initialization failed"))?;
        Ok(Self { base, client })
    }

    async fn attempt(&self, query: &str, mode: &str) -> std::result::Result<Vec<Entity>, bool> {
        let mut url = self.base.clone().ok_or(false)?;
        url.set_path("/v1/search");
        url.query_pairs_mut()
            .append_pair("q", query)
            .append_pair("limit", "30")
            .append_pair("mode", mode)
            .append_pair("kind", "song")
            .append_pair("group_artists", "false");
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        let response = self
            .client
            .get(url)
            .header("accept", "application/json")
            .header("accept-encoding", "gzip, deflate")
            .send()
            .await
            .map_err(|e| e.is_timeout())?;
        let status = response.status();
        let limit = if status.is_success() {
            BODY_LIMIT
        } else {
            4096
        };
        let mut body = Vec::new();
        if response
            .headers()
            .get(reqwest::header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<f64>().ok())
            .is_some_and(|size| size.is_finite() && size > limit as f64)
        {
            return Err(status.as_u16() == 503);
        }
        let encodings = response
            .headers()
            .get_all(reqwest::header::CONTENT_ENCODING)
            .iter()
            .map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned())
            .collect::<Vec<_>>()
            .join(",")
            .to_ascii_lowercase();
        if encodings.len() > 16_384 {
            return Err(false);
        }
        let encodings: Vec<_> = if encodings.is_empty() {
            Vec::new()
        } else {
            encodings.split(',').map(str::trim).collect()
        };
        // Node's HTTP parser rejects headers above 16 KiB; even the shortest
        // supported coding cannot reach this many entries within that limit.
        if encodings.len() > 8192 {
            return Err(false);
        }
        let stream = response.bytes_stream().map_err(|error| {
            io::Error::from(if error.is_timeout() {
                io::ErrorKind::TimedOut
            } else {
                io::ErrorKind::Other
            })
        });
        let mut reader: Box<dyn AsyncRead + Unpin + Send> = Box::new(StreamReader::new(stream));
        let decoded = !encodings.is_empty()
            && encodings
                .iter()
                .all(|v| matches!(*v, "gzip" | "x-gzip" | "deflate" | "br"));
        let mut stages = tokio::task::JoinSet::new();
        if decoded {
            for coding in encodings.iter().rev() {
                let coding = (*coding).to_owned();
                let (next, mut output) = tokio::io::duplex(8192);
                stages.spawn(async move {
                    let mut buffered = BufReader::new(reader);
                    let mut decoder: Box<dyn AsyncRead + Unpin + Send> = match coding.as_str() {
                        "gzip" | "x-gzip" => {
                            let mut decoder = GzipDecoder::new(buffered);
                            decoder.multiple_members(true);
                            Box::new(decoder)
                        }
                        "br" => Box::new(BrotliDecoder::new(buffered)),
                        "deflate" => {
                            let first = buffered.fill_buf().await?.first().copied();
                            match first {
                                Some(value) if value & 15 == 8 => {
                                    Box::new(ZlibDecoder::new(buffered))
                                }
                                Some(_) => Box::new(DeflateDecoder::new(buffered)),
                                None => Box::new(buffered),
                            }
                        }
                        _ => unreachable!(),
                    };
                    match tokio::io::copy(&mut decoder, &mut output).await {
                        Ok(_) => Ok(()),
                        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Ok(()),
                        Err(error) => Err(error),
                    }
                });
                reader = Box::new(next);
            }
        }
        let mut chunk = [0; 8192];
        loop {
            let n = match tokio::time::timeout_at(deadline, reader.read(&mut chunk))
                .await
                .map_err(|_| status.is_success() || status.as_u16() == 503)?
            {
                Ok(n) => n,
                Err(e) => {
                    return Err(status.as_u16() == 503
                        || (status.is_success() && e.kind() == io::ErrorKind::TimedOut))
                }
            };
            if n == 0 {
                break;
            }
            if body.len() + n > limit {
                return Err(status.as_u16() == 503);
            }
            body.extend_from_slice(&chunk[..n]);
        }
        while let Some(stage) = tokio::time::timeout_at(deadline, stages.join_next())
            .await
            .map_err(|_| status.is_success() || status.as_u16() == 503)?
        {
            match stage {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    return Err(status.as_u16() == 503
                        || (status.is_success() && error.kind() == io::ErrorKind::TimedOut))
                }
                Err(_) => return Err(false),
            }
        }
        if !status.is_success() {
            return Err(status.as_u16() == 503
                && !String::from_utf8_lossy(&body)
                    .to_lowercase()
                    .contains("capacity"));
        }
        parse_search(&json_surrogates(&String::from_utf8_lossy(&body))).ok_or(false)
    }

    async fn search(&self, query: &str) -> Result<Vec<Entity>> {
        let query = clean(query);
        match self.attempt(&query, "hybrid").await {
            Ok(value) => Ok(value),
            Err(true) => self
                .attempt(&query, "lexical")
                .await
                .map_err(|_| anyhow!("catalog unavailable")),
            Err(false) => Err(anyhow!("catalog unavailable")),
        }
    }

    pub async fn resolve(&self, query: &str) -> Result<Resolution> {
        let query = query.trim_matches(whitespace);
        if !(2..=100).contains(&query.chars().count()) {
            return Err(anyhow!("invalid request"));
        }
        let mut candidates = BTreeMap::new();
        let mut queries = vec![query.to_owned()];
        if let Some(variant) = by_variant(query) {
            queries.push(variant);
        }
        for text in queries {
            for item in self.search(&text).await? {
                if matches(&clean(&text), &item.title, &item.artist) {
                    if let Some(id) = &item.id {
                        candidates.insert(id.clone(), item);
                    }
                }
            }
        }
        if candidates.is_empty() {
            return Ok(Resolution::NotFound);
        }
        let wanted = folded(query);
        let mut identities = BTreeMap::new();
        for (id, item) in candidates {
            let title = folded(&item.title);
            let artist = folded(&item.artist);
            if artist.is_empty()
                || ![
                    format!("{title}{artist}"),
                    format!("{artist}{title}"),
                    format!("{title}by{artist}"),
                ]
                .contains(&wanted)
            {
                continue;
            }
            identities.entry((title, artist)).or_insert(id);
        }
        if identities.len() != 1 {
            return Ok(Resolution::Ambiguous);
        }
        Ok(Resolution::Complete(
            identities.into_values().next().unwrap(),
        ))
    }
}

struct Claim {
    id: String,
    query: String,
    revision: i64,
}

async fn claim(pool: &PgPool) -> Result<Option<Claim>> {
    timeout(DB_TIMEOUT, async {
        let mut tx = pool.begin().await?;
        sqlx::query("set local lock_timeout = '5s'").execute(&mut *tx).await?;
        sqlx::query("set local statement_timeout = '30s'").execute(&mut *tx).await?;
        let row = sqlx::query("with candidate as (
            select id from search_requests where status = 'active' and
            (enrichment_status = 'queued' or (enrichment_status = 'running' and updated_at < now() - interval '2 minutes'))
            order by updated_at, id limit 1 for update skip locked
          ) update search_requests r set enrichment_status = 'running', updated_at = now()
          from candidate where r.id = candidate.id
          returning r.id::text, case when octet_length(r.query) <= 400 then r.query else '' end as query, r.enrichment_revision")
            .fetch_optional(&mut *tx).await?;
        let claim = row.map(|row| Claim { id: row.get(0), query: row.get(1), revision: row.get(2) });
        tx.commit().await?;
        Ok::<_, sqlx::Error>(claim)
    }).await.map_err(|_| anyhow!("search request claim timed out"))?
        .map_err(|_| anyhow!("search request claim failed"))
}

async fn finish(pool: &PgPool, claim: Claim, result: Result<Resolution>) -> Result<()> {
    let (state, id) = match result {
        Ok(Resolution::Complete(id)) => ("complete", Some(id)),
        Ok(Resolution::NotFound) => ("not_found", None),
        Ok(Resolution::Ambiguous) => ("ambiguous", None),
        Err(_) => ("failed", None),
    };
    timeout(DB_TIMEOUT, async {
        let mut tx = pool.begin().await?;
        sqlx::query("set local lock_timeout = '5s'").execute(&mut *tx).await?;
        sqlx::query("set local statement_timeout = '30s'").execute(&mut *tx).await?;
        sqlx::query("update search_requests set enrichment_status = $1::search_request_enrichment_status,
            musicbrainz_recording_id = $2, updated_at = now()
            where id = $3::uuid and status = 'active' and enrichment_status = 'running' and enrichment_revision = $4")
            .bind(state).bind(id).bind(claim.id).bind(claim.revision).execute(&mut *tx).await?;
        tx.commit().await
    }).await.map_err(|_| anyhow!("search request completion timed out"))?
        .map_err(|_| anyhow!("search request completion failed"))
}

pub async fn run_scheduler(
    database: &str,
    origin: Option<&str>,
    mut stop: watch::Receiver<bool>,
) -> Result<()> {
    let catalog = Catalog::new(origin)?;
    let pool = PgPoolOptions::new()
        .max_connections(1)
        .acquire_timeout(Duration::from_secs(10))
        .connect_lazy(database)
        .map_err(|_| anyhow!("invalid search request database configuration"))?;
    loop {
        if *stop.borrow() {
            return Ok(());
        }
        if let Some(work) = claim(&pool).await? {
            let resolution = catalog.resolve(&work.query).await;
            finish(&pool, work, resolution).await?;
            continue;
        }
        tokio::select! {
            _ = crate::stopped(&mut stop) => return Ok(()),
            _ = tokio::time::sleep(POLL) => {}
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::FutureExt;
    use sqlx::postgres::PgConnectOptions;
    use std::{str::FromStr, sync::Arc, time::SystemTime};
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    #[test]
    fn javascript_unicode_and_by_rules() {
        assert_eq!(folded("  CAFÉ_İ Straße!  "), "cafeistraße");
        assert_eq!(folded("ΟΣ  ς Σ"), "οςςσ");
        assert_eq!(folded("a \u{a7f1} b"), "ab");
        assert!(matches("ca ar", "Café", "Artist"));
        assert_eq!(
            by_variant("Alpha BY Artist").as_deref(),
            Some("Alpha Artist")
        );
        assert_eq!(by_variant("Alpha\nother by Artist"), None);
        assert_eq!(
            json_surrogates(r#"{"x":"\ud800","y":"\ud83d\ude00"}"#),
            r#"{"x":"\ufffd","y":"\ud83d\ude00"}"#
        );
        let nested = format!("{}0{}", "[".repeat(500), "]".repeat(500));
        let body = format!(
            r#"{{"mode":"hybrid","ignored":{nested},"results":[{{"key":"k","source":"musicbrainz","provider_id":"00000000-0000-0000-0000-000000000001","kind":"song","title":"Alpha","artist":"Artist","extra":{nested}}}]}}"#
        );
        assert_eq!(parse_search(&body).unwrap().len(), 1);
        assert!(parse_search(&format!(
            r#"{{"mode":"hybrid","ignored":{nested},"results":[],}}"#
        ))
        .is_none());
    }

    #[tokio::test]
    async fn astral_schema_boundaries() -> Result<()> {
        let note = "🎵";
        let mut row = item("00000000-0000-0000-0000-000000000001", "Alpha", "Artist");
        row["title"] = note.repeat(1000).into();
        row["genres"] = serde_json::json!([note.repeat(100)]);
        assert!(entity(&row).is_some());
        row["title"] = note.repeat(1001).into();
        assert!(entity(&row).is_none());
        row["title"] = "Alpha".into();
        row["genres"] = serde_json::json!([note.repeat(101)]);
        assert!(entity(&row).is_none());
        assert!(matches("𐐀", "𐐨x", ""));

        let (origin, server, _) = mock_catalog().await?;
        let catalog = Catalog::new(Some(&origin))?;
        assert!(catalog.resolve(note).await.is_err());
        assert_eq!(
            catalog.resolve(&note.repeat(2)).await?,
            Resolution::NotFound
        );
        assert_eq!(
            catalog.resolve(&note.repeat(100)).await?,
            Resolution::NotFound
        );
        assert!(catalog.resolve(&note.repeat(101)).await.is_err());
        server.abort();
        Ok(())
    }

    #[tokio::test]
    #[ignore = "requires Node 22 and installed workspace dependencies"]
    async fn node_zod_code_point_bounds_match() -> Result<()> {
        use std::{
            io::Write,
            process::{Command, Stdio},
        };

        let note = "🎵";
        let queries = vec![
            note.to_owned(),
            note.repeat(2),
            note.repeat(99),
            note.repeat(100),
            note.repeat(101),
        ];
        let base = item("00000000-0000-0000-0000-000000000001", "Alpha", "Artist");
        let mut rows = Vec::new();
        let mut expected = Vec::new();
        let mut empty_key = base.clone();
        empty_key["key"] = "".into();
        rows.push(empty_key);
        expected.push(false);
        let mut single_key = base.clone();
        single_key["key"] = note.into();
        rows.push(single_key);
        expected.push(true);
        for (field, max) in [
            ("key", 150),
            ("source", 50),
            ("origin", 100),
            ("country", 10),
            ("provider_id", 300),
            ("title", 1000),
            ("artist", 1000),
            ("album", 1000),
            ("url", 2048),
            ("observed_at", 64),
            ("updated_at", 64),
        ] {
            for (length, valid) in [(max, true), (max + 1, false)] {
                let mut row = base.clone();
                row[field] = note.repeat(length).into();
                rows.push(row);
                expected.push(valid);
            }
        }
        for (length, valid) in [(100, true), (101, false)] {
            let mut row = base.clone();
            row["genres"] = serde_json::json!([note.repeat(length)]);
            rows.push(row);
            expected.push(valid);
        }
        let fixtures = serde_json::json!({ "queries": queries, "rows": rows });
        let node = std::env::var("PIPELINE_TEST_NODE_BINARY")
            .map_err(|_| anyhow!("missing Node fixture binary"))?;
        let mut process = Command::new(node)
            .args(["--import", "tsx", "tests/search_request_node_reference.mjs"])
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        process
            .stdin
            .take()
            .ok_or_else(|| anyhow!("missing fixture stdin"))?
            .write_all(serde_json::to_string(&fixtures)?.as_bytes())?;
        let output = process.wait_with_output()?;
        if !output.status.success() {
            return Err(anyhow!("Node reference fixture failed"));
        }
        let reference: Value = serde_json::from_slice(&output.stdout)?;
        assert_eq!(
            reference["queries"],
            serde_json::json!(["invalid", "not_found", "not_found", "not_found", "invalid"])
        );
        assert_eq!(reference["entities"], serde_json::json!(expected));
        let rust_entities: Vec<bool> = rows
            .iter()
            .map(|row| {
                let body = serde_json::json!({ "mode": "hybrid", "results": [row] }).to_string();
                parse_search(&body).is_some()
            })
            .collect();
        assert_eq!(reference["entities"], serde_json::json!(rust_entities));
        let (origin, server, _) = mock_catalog().await?;
        let catalog = Catalog::new(Some(&origin))?;
        let mut rust_queries = Vec::new();
        for query in &queries {
            rust_queries.push(match catalog.resolve(query).await {
                Ok(Resolution::NotFound) => "not_found",
                Ok(_) => return Err(anyhow!("unexpected fixture resolution")),
                Err(_) => "invalid",
            });
        }
        server.abort();
        assert_eq!(reference["queries"], serde_json::json!(rust_queries));
        assert_eq!(reference["astralPrefix"], serde_json::json!(true));
        assert_eq!(
            reference["astralPrefix"],
            serde_json::json!(matches("𐐀", "𐐨x", ""))
        );
        let body = r#"{"mode":"hybrid","results":[{"key":"k","source":"musicbrainz","kind":"song","provider_id":"00000000-0000-0000-0000-000000000001","title":"Alpha\ud800","artist":"Artist"}]}"#;
        let entities = parse_search(&json_surrogates(body))
            .ok_or_else(|| anyhow!("invalid surrogate fixture"))?;
        assert_eq!(
            reference["lone"],
            serde_json::json!({
                "folded": folded(&entities[0].title),
                "matched": matches("Alpha Artist", &entities[0].title, &entities[0].artist),
            })
        );
        let mut surrogate_bounds = Vec::new();
        for (field, length, escaped) in [
            ("title", 1000, r"\ud800"),
            ("title", 1001, r"\ud800"),
            ("genres", 100, r"\ud800"),
            ("genres", 101, r"\ud800"),
            ("title", 1000, r"\ud83c\udfb5"),
            ("title", 1001, r"\ud83c\udfb5"),
        ] {
            let title = if field == "title" {
                escaped.repeat(length)
            } else {
                "Alpha".into()
            };
            let genre = if field == "genres" {
                escaped.repeat(length)
            } else {
                "fixture".into()
            };
            let body = format!(
                r#"{{"mode":"hybrid","results":[{{"key":"k","source":"musicbrainz","kind":"song","provider_id":"00000000-0000-0000-0000-000000000001","title":"{title}","artist":"Artist","genres":["{genre}"]}}]}}"#
            );
            surrogate_bounds.push(parse_search(&json_surrogates(&body)).is_some());
        }
        assert_eq!(
            reference["surrogateBounds"],
            serde_json::json!([true, false, true, false, true, false])
        );
        assert_eq!(
            reference["surrogateBounds"],
            serde_json::json!(surrogate_bounds)
        );
        Ok(())
    }

    fn fixture_options(input: &str) -> Result<PgConnectOptions> {
        let (_, rest) = input
            .split_once("://")
            .ok_or_else(|| anyhow!("invalid fixture URL"))?;
        let (authority, path) = rest
            .split_once('/')
            .ok_or_else(|| anyhow!("invalid fixture URL"))?;
        let host = authority.rsplit('@').next().unwrap_or("");
        let valid_host = host == "127.0.0.1"
            || host
                .strip_prefix("127.0.0.1:")
                .is_some_and(|port| port.parse::<u16>().is_ok_and(|p| p != 0));
        let url = Url::parse(input).map_err(|_| anyhow!("invalid fixture URL"))?;
        if !valid_host
            || path != "mint_library_test"
            || !matches!(url.scheme(), "postgres" | "postgresql")
            || url.host_str() != Some("127.0.0.1")
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(anyhow!("invalid fixture URL"));
        }
        PgConnectOptions::from_str(input).map_err(|_| anyhow!("invalid fixture URL"))
    }

    fn item(id: &str, title: &str, artist: &str) -> Value {
        serde_json::json!({"key":id,"source":"musicbrainz","kind":"song",
                    "provider_id":id,"title":title,"artist":artist})
    }

    #[derive(Default)]
    struct SlowResponse {
        started: tokio::sync::Notify,
        release: tokio::sync::Notify,
    }

    async fn mock_catalog() -> Result<(String, tokio::task::JoinHandle<()>, Arc<SlowResponse>)> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let slow = Arc::new(SlowResponse::default());
        let server_slow = Arc::clone(&slow);
        let task = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let slow = Arc::clone(&server_slow);
                tokio::spawn(async move {
                    let mut request = vec![0; 8192];
                    let Ok(n) = stream.read(&mut request).await else {
                        return;
                    };
                    let text = String::from_utf8_lossy(&request[..n]);
                    assert!(text
                        .to_ascii_lowercase()
                        .contains("accept-encoding: gzip, deflate"));
                    let Some(path) = text.split_whitespace().nth(1) else {
                        return;
                    };
                    let Ok(url) = Url::parse(&format!("http://127.0.0.1{path}")) else {
                        return;
                    };
                    let query = url
                        .query_pairs()
                        .find(|(k, _)| k == "q")
                        .map(|(_, v)| v.into_owned())
                        .unwrap_or_default();
                    let mode = url
                        .query_pairs()
                        .find(|(k, _)| k == "mode")
                        .map(|(_, v)| v.into_owned())
                        .unwrap_or_default();
                    if query == "zipped artist" {
                        let body: &[u8] = &[
                            31, 139, 8, 0, 0, 0, 0, 0, 2, 255, 109, 142, 65, 10, 195, 48, 12, 4,
                            255, 162, 115, 11, 237, 53, 95, 41, 165, 36, 177, 104, 23, 39, 182,
                            145, 228, 66, 18, 242, 247, 202, 224, 99, 247, 176, 72, 35, 173, 208,
                            65, 107, 14, 76, 3, 125, 182, 73, 16, 232, 66, 194, 90, 23, 83, 26, 30,
                            7, 69, 222, 124, 20, 157, 106, 174, 50, 183, 189, 181, 42, 230, 73, 70,
                            164, 221, 113, 68, 10, 14, 53, 167, 183, 119, 69, 242, 23, 129, 229,
                            133, 6, 111, 93, 215, 63, 214, 117, 247, 144, 193, 150, 118, 120, 71,
                            41, 220, 30, 24, 197, 160, 230, 164, 23, 231, 243, 252, 1, 236, 2, 185,
                            124, 166, 0, 0, 0,
                        ];
                        let head = format!("HTTP/1.1 200 OK\r\ncontent-encoding: gzip\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", body.len());
                        let _ = stream.write_all(head.as_bytes()).await;
                        let _ = stream.write_all(body).await;
                        return;
                    }
                    if query == "stacked artist" {
                        let payload = serde_json::json!({"mode":"hybrid","results":[
                            item("00000000-0000-0000-0000-000000000001", "stacked", "artist")
                        ]});
                        let mut body = payload.to_string().into_bytes();
                        for _ in 0..6 {
                            let mut encoder =
                                async_compression::tokio::write::GzipEncoder::new(Vec::new());
                            encoder.write_all(&body).await.unwrap();
                            encoder.shutdown().await.unwrap();
                            body = encoder.into_inner();
                        }
                        let header = format!("HTTP/1.1 200 OK\r\ncontent-encoding: gzip,gzip,gzip,gzip,gzip,gzip\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", body.len());
                        let _ = stream.write_all(header.as_bytes()).await;
                        let _ = stream.write_all(&body).await;
                        return;
                    }
                    if query == "oversized artist" {
                        let header = "HTTP/1.1 200 OK\r\ncontent-length: 1000001\r\nconnection: close\r\n\r\n";
                        let _ = stream.write_all(header.as_bytes()).await;
                        return;
                    }
                    assert_eq!(url.path(), "/v1/search");
                    assert_eq!(
                        url.query_pairs().find(|(k, _)| k == "limit").unwrap().1,
                        "30"
                    );
                    assert_eq!(
                        url.query_pairs().find(|(k, _)| k == "kind").unwrap().1,
                        "song"
                    );
                    assert_eq!(
                        url.query_pairs()
                            .find(|(k, _)| k == "group_artists")
                            .unwrap()
                            .1,
                        "false"
                    );
                    if query == "slow artist" {
                        slow.started.notify_one();
                        slow.release.notified().await;
                    }
                    let first = "00000000-0000-0000-0000-000000000001";
                    let second = "00000000-0000-0000-0000-000000000002";
                    let results = match query.as_str() {
                        "Alpha Artist" | "Alpha by Artist" | "Alph Artist" => vec![
                            item(second, "Alpha", "Artist"),
                            item(first, "Alpha", "Artist"),
                        ],
                        "a b c" => vec![item(first, "a b", "c"), item(second, "a", "b c")],
                        "slow artist" => vec![item(first, "slow", "artist")],
                        "fallback artist" => vec![item(first, "fallback", "artist")],
                        "too many" => (0..51).map(|_| item(first, "too", "many")).collect(),
                        _ => vec![],
                    };
                    let (status, body) = if query == "unavailable artist" {
                        ("500 Internal Server Error", "{}".into())
                    } else if query == "unauthorized artist" {
                        ("401 Unauthorized", "{}".into())
                    } else if query == "fallback artist" && mode == "hybrid" {
                        ("503 Service Unavailable", "dependency unavailable".into())
                    } else if query == "capacity artist" {
                        ("503 Service Unavailable", "capacity".into())
                    } else {
                        (
                            "200 OK",
                            serde_json::json!({"mode":"hybrid","results":results}).to_string(),
                        )
                    };
                    let response = format!("HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
                    let _ = stream.write_all(response.as_bytes()).await;
                });
            }
        });
        Ok((format!("http://{address}"), task, slow))
    }

    #[tokio::test]
    #[ignore = "requires disposable loopback PostgreSQL with CREATE DATABASE"]
    async fn isolated_enrichment_contract() -> Result<()> {
        let configured = std::env::var("PIPELINE_TEST_DATABASE_URL")
            .map_err(|_| anyhow!("missing fixture database URL"))?;
        let options = fixture_options(&configured)?;
        let admin = PgPoolOptions::new()
            .max_connections(1)
            .connect_with(options.clone().database("postgres"))
            .await?;
        let nonce = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)?
            .as_nanos();
        let name = format!("mint_sr_{}_{}", std::process::id(), nonce);
        sqlx::query(&format!("create database \"{name}\" template template0"))
            .execute(&admin)
            .await?;
        let result = std::panic::AssertUnwindSafe(async {
            let pool = PgPoolOptions::new()
                .max_connections(8)
                .connect_with(options.database(&name))
                .await?;
            let result = exercise(&pool, &configured, &name).await;
            pool.close().await;
            result
        })
        .catch_unwind()
        .await;
        sqlx::query(&format!("drop database \"{name}\" with (force)"))
            .execute(&admin)
            .await?;
        admin.close().await;
        match result {
            Ok(result) => result,
            Err(panic) => std::panic::resume_unwind(panic),
        }
    }

    async fn exercise(pool: &PgPool, configured: &str, name: &str) -> Result<()> {
        mint_bootstrap::migrate(pool).await?;
        sqlx::query("insert into users (id,email,name,password_hash) values
            ('00000000-0000-0000-0000-000000000099', 'fixture@example.invalid', 'fixture', 'fixture')")
            .execute(pool).await?;
        sqlx::query("insert into search_requests (user_id,query,normalized_query,enrichment_status,musicbrainz_recording_id)
            values ('00000000-0000-0000-0000-000000000099','preserved query','preserved query','complete','fixture-id')")
            .execute(pool).await?;
        let preserved: (String, String, String, i64) = sqlx::query_as(
                    "select query,enrichment_status::text,musicbrainz_recording_id,enrichment_revision from search_requests where query='preserved query'",
        ).fetch_one(pool).await?;
        assert_eq!(
            preserved,
            (
                "preserved query".into(),
                "complete".into(),
                "fixture-id".into(),
                0
            )
        );
        let (origin, server, slow) = mock_catalog().await?;
        let catalog = Catalog::new(Some(&origin))?;
        let first = "00000000-0000-0000-0000-000000000001";
        assert_eq!(
            catalog.resolve("Alpha Artist").await?,
            Resolution::Complete(first.into())
        );
        assert_eq!(
            catalog.resolve("Alpha by Artist").await?,
            Resolution::Complete(first.into())
        );
        assert_eq!(catalog.resolve("a b c").await?, Resolution::Ambiguous);
        assert_eq!(catalog.resolve("Alph Artist").await?, Resolution::Ambiguous);
        assert_eq!(catalog.resolve("no match").await?, Resolution::NotFound);
        assert!(catalog.resolve("unavailable artist").await.is_err());
        assert_eq!(
            catalog.resolve("fallback artist").await?,
            Resolution::Complete(first.into())
        );
        assert_eq!(
            catalog.resolve("zipped artist").await?,
            Resolution::Complete(first.into())
        );
        assert_eq!(
            catalog.resolve("stacked artist").await?,
            Resolution::Complete(first.into())
        );
        assert!(catalog.resolve("capacity artist").await.is_err());
        assert!(catalog.resolve("too many").await.is_err());
        assert!(catalog.resolve("oversized artist").await.is_err());
        assert!(Catalog::new(None)?.resolve("no match").await.is_err());
        async fn insert(pool: &PgPool, query: &str) -> Result<String> {
            Ok(sqlx::query_scalar(
                "insert into search_requests (user_id,query,normalized_query)
                        values ('00000000-0000-0000-0000-000000000099',$1,$1) returning id::text",
            )
            .bind(query)
            .fetch_one(pool)
            .await?)
        }
        let astral_query = "🎵".repeat(100);
        let astral_id = insert(pool, &astral_query).await?;
        let work = claim(pool).await?.unwrap();
        assert_eq!(work.id, astral_id);
        assert_eq!(work.query, astral_query);
        let resolution = catalog.resolve(&work.query).await;
        finish(pool, work, resolution).await?;
        let state: String = sqlx::query_scalar(
            "select enrichment_status::text from search_requests where id=$1::uuid",
        )
        .bind(&astral_id)
        .fetch_one(pool)
        .await?;
        assert_eq!(state, "not_found");

        for (text, expected) in [
            ("no match", "not_found"),
            ("unavailable artist", "failed"),
            ("unauthorized artist", "failed"),
        ] {
            let id = insert(pool, text).await?;
            let work = claim(pool).await?.unwrap();
            let resolution = catalog.resolve(&work.query).await;
            finish(pool, work, resolution).await?;
            let state: String = sqlx::query_scalar(
                "select enrichment_status::text from search_requests where id=$1::uuid",
            )
            .bind(&id)
            .fetch_one(pool)
            .await?;
            assert_eq!(state, expected);
        }
        let id = insert(pool, "Alpha Artist").await?;
        let (a, b) = tokio::join!(claim(pool), claim(pool));
        let mut claims = [a?, b?].into_iter().flatten().collect::<Vec<_>>();
        assert_eq!(claims.len(), 1);
        let first_claim = claims.pop().unwrap();
        assert_eq!(first_claim.id, id);
        sqlx::query("update search_requests set updated_at = now() - interval '3 minutes' where id = $1::uuid")
                    .bind(&id).execute(pool).await?;
        let second_claim = claim(pool).await?.unwrap();
        finish(pool, first_claim, Ok(Resolution::NotFound)).await?;
        let status: String = sqlx::query_scalar(
            "select enrichment_status::text from search_requests where id=$1::uuid",
        )
        .bind(&id)
        .fetch_one(pool)
        .await?;
        assert_eq!(status, "running");
        finish(pool, second_claim, Ok(Resolution::Complete(first.into()))).await?;
        let status: String = sqlx::query_scalar(
            "select enrichment_status::text from search_requests where id=$1::uuid",
        )
        .bind(&id)
        .fetch_one(pool)
        .await?;
        assert_eq!(status, "complete");
        let id = insert(pool, "a b c").await?;
        let claim = claim(pool).await?.unwrap();
        sqlx::query("update search_requests set status = 'cancelled', closed_at=now(), enrichment_status='failed' where id=$1::uuid")
                    .bind(&id).execute(pool).await?;
        finish(pool, claim, Ok(Resolution::Complete(first.into()))).await?;
        let row: (String, String, Option<String>) = sqlx::query_as("select status::text,enrichment_status::text,musicbrainz_recording_id from search_requests where id=$1::uuid")
                    .bind(&id).fetch_one(pool).await?;
        assert_eq!(row, ("cancelled".into(), "failed".into(), None));
        let id = insert(pool, "slow artist").await?;
        let mut url = Url::parse(configured)?;
        url.set_path(&format!("/{name}"));
        let (sender, receiver) = watch::channel(false);
        let database = url.to_string();
        let job =
            tokio::spawn(async move { run_scheduler(&database, Some(&origin), receiver).await });
        timeout(Duration::from_secs(5), async {
            loop {
                let status: String = sqlx::query_scalar(
                    "select enrichment_status::text from search_requests where id=$1::uuid",
                )
                .bind(&id)
                .fetch_one(pool)
                .await?;
                if status == "running" {
                    break Ok::<_, anyhow::Error>(());
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await??;
        timeout(Duration::from_secs(5), slow.started.notified()).await?;
        let pending = insert(pool, "Waiting Artist").await?;
        sender.send(true)?;
        slow.release.notify_one();
        job.await??;
        let status: String = sqlx::query_scalar(
            "select enrichment_status::text from search_requests where id=$1::uuid",
        )
        .bind(&id)
        .fetch_one(pool)
        .await?;
        assert_eq!(status, "complete");
        let status: String = sqlx::query_scalar(
            "select enrichment_status::text from search_requests where id=$1::uuid",
        )
        .bind(&pending)
        .fetch_one(pool)
        .await?;
        assert_eq!(status, "queued");
        server.abort();
        Ok(())
    }
}
