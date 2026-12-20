//! Storage for locally playable queues. Route authentication is the caller's responsibility.
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use regex::Regex;
use serde::{Deserialize, Serialize};
use sqlx::{PgPool, Postgres, Row, Transaction};
use std::{collections::HashSet, path::Path, sync::OnceLock, time::Duration};
use tokio::time::timeout;
use unicode_normalization::UnicodeNormalization;
use uuid::Uuid;

use super::song_sort::{entry_order, SongSort};

const DEADLINE: Duration = Duration::from_secs(30);
const MAX_QUEUE: i64 = 50_000;
const INCONSISTENT: &str =
    "Songs in this queue were removed or are incompatible. Select the collection again.";

// Keep this predicate aligned with the native original-audio endpoint.
const LOCAL: &str = r#"t.stage IN ('ready','analyzing')
 AND t.existing_library_key LIKE 'mint-fs:%'
 AND t.existing_file_path IS NOT NULL
 AND coalesce(t.file_path,t.existing_file_path)=t.existing_file_path
 AND t.existing_file_path=$1 || '/' || substring(t.existing_library_key from 9)
 AND substring(t.existing_library_key from 9) !~ '(^/|//|(^|/)\.{1,2}(/|$)|\\|[[:cntrl:]])'
 AND octet_length(substring(t.existing_library_key from 9)) BETWEEN 1 AND 4096
 AND NOT EXISTS (SELECT 1 FROM unnest(string_to_array(substring(t.existing_library_key from 9), '/')) AS component WHERE octet_length(component)>255)
 AND lower(substring(t.existing_library_key from '[.]([^./]+)$')) IN ('mp3','flac','m4a','mp4','aac','ogg','oga','opus','wav','wave','aif','aiff')"#;

// $1 is the indexed root and $2 the optional acquired root in every query.
// The selected path is never replaced with an indexed fallback if invalid.
/// The artist an album belongs to: credits are stored as "Main, Feature", so features must not
/// split or rename an album. Names that contain commas are matched first.
pub(super) fn album_artist(column: &str) -> String {
    format!("COALESCE(substring({column} from '^(Tyler, The Creator|Earth, Wind & Fire|Crosby, Stills, Nash(?: & Young)?)(?:, |$)'),split_part({column},', ',1))")
}

pub(super) fn playable() -> String {
    fn valid_id(id: &str) -> String {
        format!(
            r#"({id} !~ '(^/|//|/$|(^|/)\.{{1,2}}(/|$)|\\)'
 AND {id} !~ ('[' || chr(1) || '-' || chr(31) || chr(127) || '-' || chr(159) || ']')
 AND octet_length({id}) BETWEEN 1 AND 4096
 AND (octet_length({id})<=255 OR NOT EXISTS (SELECT 1 FROM unnest(string_to_array({id}, '/')) AS component WHERE octet_length(component)>255))
 AND lower(split_part('/' || {id},'.',-1)) IN ('mp3','flac','m4a','mp4','aac','ogg','oga','opus','wav','wave','aif','aiff'))"#
        )
    }
    let indexed_id = valid_id("substring(t.existing_library_key from 9)");
    let acquired_id = valid_id(
        "substring(coalesce(t.file_path,t.existing_file_path) from char_length($2::text)+2)",
    );
    format!(
        r#"($2::text IS NULL AND ({LOCAL}))
 OR ($2::text IS NOT NULL AND t.stage IN ('ready','analyzing')
 AND octet_length(coalesce(t.file_path,t.existing_file_path)) <= 4097
 AND ((t.existing_library_key LIKE 'mint-fs:%' AND t.existing_file_path IS NOT NULL
       AND coalesce(t.file_path,t.existing_file_path)=t.existing_file_path
       AND t.existing_file_path=$1 || '/' || substring(t.existing_library_key from 9)
       AND {indexed_id})
   OR (left(coalesce(t.file_path,t.existing_file_path),char_length($2::text)+1)=$2::text || '/'
       AND {acquired_id})))"#
    )
}

#[derive(Debug)]
pub struct QueueError {
    pub status: u16,
    pub message: &'static str,
}

impl std::fmt::Display for QueueError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message)
    }
}
impl std::error::Error for QueueError {}
impl From<sqlx::Error> for QueueError {
    fn from(_: sqlx::Error) -> Self {
        error(503, "Playback queue storage unavailable.")
    }
}
fn error(status: u16, message: &'static str) -> QueueError {
    QueueError { status, message }
}

/// How a shuffled queue is ordered: spread keeps one artist's songs apart and pushes recent plays later.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ShuffleMode {
    #[default]
    Spread,
    Random,
    /// Each song flows into the next, by tempo, key and sound.
    Mix,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QueueOpen {
    pub collection: Collection,
    pub shuffle: bool,
    #[serde(default)]
    pub shuffle_mode: ShuffleMode,
    pub track_id: Option<Uuid>,
    pub occurrence_id: Option<Uuid>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[allow(dead_code)]
pub struct QueueEditRequest {
    pub revision: i32,
    pub current_id: Uuid,
    pub edit: QueueEdit,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "action", rename_all = "kebab-case", deny_unknown_fields)]
#[allow(dead_code)]
pub enum QueueEdit {
    Shuffle {
        enabled: bool,
        #[serde(default)]
        mode: ShuffleMode,
    },
    Remove {
        #[serde(rename = "entryId")]
        entry_id: Uuid,
    },
    Move {
        #[serde(rename = "entryId")]
        entry_id: Uuid,
        before: Uuid,
        /// Lands behind `before` instead, so a song can become the last one.
        #[serde(default)]
        after: bool,
    },
    /// The page that comes back names what was `cleared`, for `Restore`.
    Clear {},
    /// Puts cleared songs back behind the current one, ahead of any added since.
    Restore {
        from: Uuid,
    },
    Append {
        #[serde(rename = "trackIds")]
        track_ids: Vec<Uuid>,
        next: bool,
    },
    AppendCollection {
        collection: Collection,
        next: bool,
    },
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Collection {
    pub kind: String,
    #[serde(default, deserialize_with = "present_value")]
    pub query: Option<serde_json::Value>,
    #[serde(default, deserialize_with = "present_value")]
    pub filters: Option<serde_json::Value>,
    #[serde(default, deserialize_with = "present_value")]
    pub id: Option<serde_json::Value>,
    /// The order the listener sees Liked Songs or a playlist in.
    pub sort: Option<SongSort>,
}

fn present_value<'de, D>(deserializer: D) -> Result<Option<serde_json::Value>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    serde_json::Value::deserialize(deserializer).map(Some)
}

enum Scope {
    Library(LibrarySelection),
    Liked,
    NativeLiked(Option<Uuid>),
    Playlist(Uuid),
    Artist(String),
    Album(String, String),
}

pub(super) struct LibrarySelection {
    pub(super) filters: serde_json::Value,
    pub(super) terms: Vec<String>,
    pub(super) prefix: String,
    pub(super) text: String,
    pub(super) searching: bool,
}

pub(super) fn js_trim(input: &str) -> &str {
    input.trim_matches(|c| {
        matches!(c, '\u{0009}'..='\u{000d}' | '\u{0020}' | '\u{00a0}' | '\u{1680}' |
        '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' |
        '\u{205f}' | '\u{3000}' | '\u{feff}')
    })
}

pub(super) fn library_selection(collection: &Collection) -> Result<LibrarySelection, QueueError> {
    parse_library_selection(collection, 10)
}

fn parse_library_selection(
    collection: &Collection,
    camelot_limit: usize,
) -> Result<LibrarySelection, QueueError> {
    let query = match &collection.query {
        None => "",
        Some(value) => value.as_str().ok_or_else(invalid_collection)?,
    };
    if query.chars().count() > 100 || query.contains('\0') {
        return Err(invalid_collection());
    }
    let mut filters = serde_json::Map::new();
    if let Some(value) = &collection.filters {
        for (key, value) in value.as_object().ok_or_else(invalid_collection)? {
            match key.as_str() {
                "artist" | "album" | "codec" | "genre" | "mood" | "camelotKey" | "vocalType" => {
                    let text = value.as_str().ok_or_else(invalid_collection)?;
                    let limit = match key.as_str() {
                        "artist" | "album" => 200,
                        "camelotKey" => camelot_limit,
                        _ => 100,
                    };
                    if text.chars().count() > limit
                        || text.contains('\0')
                        || (key == "vocalType"
                            && !["vocal", "instrumental", "spoken-word"].contains(&text))
                    {
                        return Err(invalid_collection());
                    }
                    let text = js_trim(text);
                    if !text.is_empty() {
                        if key == "camelotKey" {
                            filters.insert("camelotKeyUpper".into(), text.to_uppercase().into());
                        }
                        let text = if key == "artist" || key == "album" {
                            text.replace('\\', "\\\\")
                                .replace('%', "\\%")
                                .replace('_', "\\_")
                        } else {
                            text.to_lowercase()
                        };
                        filters.insert(key.clone(), text.into());
                    }
                }
                "minYear" | "maxYear" => {
                    let n = value.as_f64().ok_or_else(invalid_collection)?;
                    if !(1000.0..=3000.0).contains(&n) || n.fract() != 0.0 {
                        return Err(invalid_collection());
                    }
                    filters.insert(key.clone(), (n as i32).into());
                }
                "minBpm" | "maxBpm" => {
                    let n = value.as_f64().ok_or_else(invalid_collection)?;
                    if !(40.0..=240.0).contains(&n) {
                        return Err(invalid_collection());
                    }
                    filters.insert(key.clone(), value.clone());
                }
                _ => return Err(invalid_collection()),
            }
        }
    }
    for (min, max) in [("minYear", "maxYear"), ("minBpm", "maxBpm")] {
        if let (Some(a), Some(b)) = (filters.get(min), filters.get(max)) {
            if a.as_f64() > b.as_f64() {
                return Err(invalid_collection());
            }
        }
    }
    static MARKS: OnceLock<Regex> = OnceLock::new();
    static OTHER: OnceLock<Regex> = OnceLock::new();
    static UNASSIGNED: OnceLock<Regex> = OnceLock::new();
    // catalogSearch slices by JavaScript UTF-16 code units after Zod validation.
    let slice = String::from_utf16_lossy(&query.encode_utf16().take(100).collect::<Vec<_>>());
    let compatible = UNASSIGNED
        .get_or_init(|| Regex::new(r"\p{Cn}").unwrap())
        .replace_all(&slice, "\u{fffd}");
    let normalized: String = compatible.nfkd().collect();
    let unmarked = MARKS
        .get_or_init(|| Regex::new(r"\p{M}").unwrap())
        .replace_all(&normalized, "")
        .to_lowercase();
    let words = OTHER
        .get_or_init(|| Regex::new(r"[^\p{L}\p{N}]+").unwrap())
        .replace_all(&unmarked, " ");
    let mut seen = HashSet::new();
    let terms: Vec<String> = words
        .split_whitespace()
        .map(str::to_owned)
        .filter(|s| seen.insert(s.clone()))
        .take(12)
        .collect();
    Ok(LibrarySelection {
        filters: filters.into(),
        prefix: terms
            .iter()
            .map(|t| format!("{t}:*"))
            .collect::<Vec<_>>()
            .join(" & "),
        text: terms.join(" "),
        searching: !js_trim(query).is_empty(),
        terms,
    })
}

fn invalid_collection() -> QueueError {
    error(400, "Invalid or unsupported queue collection or filter.")
}

fn uuid_id(value: &serde_json::Value) -> Result<Uuid, QueueError> {
    let text = value.as_str().ok_or_else(invalid_collection)?;
    let id = Uuid::parse_str(text).map_err(|_| invalid_collection())?;
    if !id.hyphenated().to_string().eq_ignore_ascii_case(text) {
        return Err(invalid_collection());
    }
    Ok(id)
}

fn scope(collection: &Collection) -> Result<Scope, QueueError> {
    if collection.kind != "library" && (collection.query.is_some() || collection.filters.is_some())
    {
        return Err(invalid_collection());
    }
    if collection.sort.is_some() && !matches!(collection.kind.as_str(), "native-liked" | "playlist")
    {
        return Err(invalid_collection());
    }
    match (collection.kind.as_str(), collection.id.as_ref()) {
        ("library", None) => Ok(Scope::Library(library_selection(collection)?)),
        ("liked", None) => Ok(Scope::Liked),
        ("native-liked", None | Some(serde_json::Value::Null)) => Ok(Scope::NativeLiked(None)),
        ("native-liked", Some(serde_json::Value::String(id))) if id.is_empty() => {
            Ok(Scope::NativeLiked(None))
        }
        ("native-liked", Some(id)) => Ok(Scope::NativeLiked(Some(uuid_id(id)?))),
        ("playlist", Some(id)) => Ok(Scope::Playlist(uuid_id(id)?)),
        ("artist" | "album", Some(serde_json::Value::String(id))) if id.len() <= 20_000 => {
            let prefix = if collection.kind == "artist" {
                "ar_"
            } else {
                "al_"
            };
            let encoded = id.strip_prefix(prefix).ok_or_else(invalid_collection)?;
            let raw = URL_SAFE_NO_PAD
                .decode(encoded)
                .map_err(|_| invalid_collection())?;
            if collection.kind == "artist" {
                let artist = String::from_utf8(raw).map_err(|_| invalid_collection())?;
                if artist.is_empty()
                    || format!("ar_{}", URL_SAFE_NO_PAD.encode(artist.as_bytes())) != *id
                {
                    return Err(invalid_collection());
                }
                Ok(Scope::Artist(artist))
            } else {
                let [artist, album]: [String; 2] =
                    serde_json::from_slice(&raw).map_err(|_| invalid_collection())?;
                let canonical = serde_json::to_vec(&[artist.as_str(), album.as_str()])
                    .map_err(|_| invalid_collection())?;
                if format!("al_{}", URL_SAFE_NO_PAD.encode(canonical)) != *id {
                    return Err(invalid_collection());
                }
                Ok(Scope::Album(artist, album))
            }
        }
        _ => Err(invalid_collection()),
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QueueContext {
    pub id: Uuid,
    pub revision: i32,
    pub total: i32,
    pub shuffle: bool,
    pub offset: i32,
    pub position: i32,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QueueItem {
    pub id: Uuid,
    pub title: String,
    #[serde(rename = "type")]
    pub item_type: &'static str,
    pub artist: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub album: Option<String>,
    pub thumb: String,
    #[serde(skip)]
    #[allow(dead_code)]
    pub browser_has_artwork: bool,
    pub album_id: String,
    pub artist_id: String,
    pub duration: i64,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub explicit: bool,
    pub queue_id: Uuid,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub occurrence_id: Option<Uuid>,
}

#[derive(Debug, Serialize)]
pub struct QueuePage {
    pub context: QueueContext,
    pub items: Vec<QueueItem>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cleared: Option<Uuid>,
}

fn root_string(root: &Path) -> Result<&str, QueueError> {
    let value = root
        .to_str()
        .filter(|_| root.is_absolute())
        .ok_or_else(|| error(400, "Invalid local music root."))?;
    Ok(value.trim_end_matches('/'))
}

#[derive(Clone, Copy)]
struct Roots<'a> {
    indexed: &'a str,
    acquired: Option<&'a str>,
}

fn roots<'a>(indexed: &'a Path, acquired: Option<&'a Path>) -> Result<Roots<'a>, QueueError> {
    let indexed_string = root_string(indexed)?;
    let Some(acquired) = acquired else {
        return Ok(Roots {
            indexed: indexed_string,
            acquired: None,
        });
    };
    fn valid_root(path: &Path) -> bool {
        path.to_str().is_some_and(|s| {
            s == "/"
                || s.strip_prefix('/').is_some_and(|id| {
                    !id.is_empty()
                        && id.len() <= 4096
                        && !id.contains('\\')
                        && !id.chars().any(char::is_control)
                        && id
                            .split('/')
                            .all(|c| !c.is_empty() && c != "." && c != ".." && c.len() <= 255)
                })
        })
    }
    if !valid_root(indexed)
        || !valid_root(acquired)
        || indexed.starts_with(acquired)
        || acquired.starts_with(indexed)
    {
        return Err(error(400, "Invalid local music root."));
    }
    Ok(Roots {
        indexed: indexed_string,
        acquired: Some(root_string(acquired)?),
    })
}

async fn begin(pool: &PgPool) -> Result<Transaction<'_, Postgres>, QueueError> {
    let mut tx = pool.begin().await?;
    sqlx::query("SET LOCAL statement_timeout = '20s'")
        .execute(&mut *tx)
        .await?;
    sqlx::query("SET LOCAL lock_timeout = '10s'")
        .execute(&mut *tx)
        .await?;
    Ok(tx)
}

enum PlaylistSource {
    Imported,
    Fixed,
    Smart(SmartSelection),
}

pub(super) struct SmartSelection {
    raw: serde_json::Value,
    pub(super) filters: serde_json::Value,
    order: &'static str,
    history: bool,
}

pub(super) fn smart_selection(raw: serde_json::Value) -> Result<SmartSelection, QueueError> {
    let invalid = || error(400, "Invalid or unsupported smart playlist rules.");
    if serde_json::to_vec(&raw).map_err(|_| invalid())?.len() > 8192 {
        return Err(invalid());
    }
    let rules = raw.as_object().ok_or_else(invalid)?;
    let order = match rules.get("order").and_then(|v| v.as_str()) {
        Some("artist") => "t.artist,t.title,t.id",
        Some("newest") => "t.created_at DESC,t.id",
        Some("least-played") => "coalesce(h.plays,0),t.id",
        _ => return Err(invalid()),
    };
    let integer = |key: &str, low: f64, high: f64| -> Result<Option<i32>, QueueError> {
        rules
            .get(key)
            .map(|v| {
                let n = v.as_f64().ok_or_else(invalid)?;
                if !(low..=high).contains(&n) || n.fract() != 0.0 {
                    return Err(invalid());
                }
                Ok(n as i32)
            })
            .transpose()
    };
    let limit = integer("limit", 1.0, 1000.0)?.ok_or_else(invalid)?;
    let days = integer("addedWithinDays", 1.0, 3650.0)?;
    let not_played_days = integer("notPlayedWithinDays", 1.0, 3650.0)?;
    for key in ["liked", "neverPlayed"] {
        if rules.get(key).is_some_and(|v| !v.is_boolean()) {
            return Err(invalid());
        }
    }
    let mut shared = serde_json::Map::new();
    let mut title = None;
    for (key, value) in rules {
        match key.as_str() {
            "artist" | "album" | "title" | "codec" | "genre" | "camelotKey" => {
                let text = value.as_str().ok_or_else(invalid)?;
                let max = match key.as_str() {
                    "artist" | "album" | "title" => 200,
                    "camelotKey" => 20,
                    _ => 100,
                };
                if text.contains('\0') || text.encode_utf16().count() > max || text != js_trim(text)
                {
                    return Err(invalid());
                }
                if key == "title" {
                    if !text.is_empty() {
                        title = Some(
                            text.replace('\\', "\\\\")
                                .replace('%', "\\%")
                                .replace('_', "\\_"),
                        );
                    }
                } else {
                    shared.insert(key.clone(), value.clone());
                }
            }
            "mood" => {
                if !value.as_str().is_some_and(|v| {
                    [
                        "energetic",
                        "chill",
                        "dark",
                        "uplifting",
                        "melancholic",
                        "aggressive",
                        "acoustic",
                        "party",
                        "focus",
                    ]
                    .contains(&v)
                }) {
                    return Err(invalid());
                }
                shared.insert(key.clone(), value.clone());
            }
            "vocalType" | "minYear" | "maxYear" => {
                shared.insert(key.clone(), value.clone());
            }
            "minBpm" | "maxBpm" => {
                if !value.as_f64().is_some_and(|v| (40.0..=220.0).contains(&v)) {
                    return Err(invalid());
                }
                shared.insert(key.clone(), value.clone());
            }
            "order" | "limit" | "addedWithinDays" | "notPlayedWithinDays" | "liked"
            | "neverPlayed" => {}
            _ => return Err(invalid()),
        }
    }
    let collection = Collection {
        kind: "library".into(),
        query: None,
        filters: Some(shared.into()),
        id: None,
        sort: None,
    };
    let mut filters = parse_library_selection(&collection, 20)
        .map_err(|_| invalid())?
        .filters;
    let map = filters.as_object_mut().ok_or_else(invalid)?;
    map.insert("limit".into(), limit.into());
    if let Some(days) = days {
        map.insert("addedWithinDays".into(), days.into());
    }
    if let Some(days) = not_played_days {
        map.insert("notPlayedWithinDays".into(), days.into());
    }
    if let Some(title) = title {
        map.insert("title".into(), title.into());
    }
    if let Some(value) = rules.get("liked") {
        map.insert("liked".into(), value.clone());
    }
    let history = rules
        .get("neverPlayed")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
        || not_played_days.is_some()
        || order == "coalesce(h.plays,0),t.id";
    if rules
        .get("neverPlayed")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
    {
        map.insert("neverPlayed".into(), true.into());
    }
    Ok(SmartSelection {
        raw,
        filters,
        order,
        history,
    })
}

impl SmartSelection {
    pub(super) fn source(&self) -> String {
        let history_cte = if self.history {
            "WITH counts AS MATERIALIZED (SELECT track_id,count(*) AS plays,max(created_at) AS last_played FROM music_history WHERE user_id=(SELECT owner_id FROM music_collections c WHERE c.id=$6 AND (c.owner_id=$5 OR EXISTS(SELECT 1 FROM music_members m WHERE m.collection_id=c.id AND m.user_id=$5 AND m.accepted))) GROUP BY track_id)"
        } else {
            ""
        };
        let history_join = if self.history {
            "LEFT JOIN counts h ON h.track_id=t.id"
        } else {
            ""
        };
        let never_played = if self.history {
            "AND ($7::jsonb->>'neverPlayed' IS NULL OR h.track_id IS NULL) \
             AND ($7::jsonb->>'notPlayedWithinDays' IS NULL OR h.last_played IS NULL OR h.last_played < now() - ($7::jsonb->>'notPlayedWithinDays')::int * interval '1 day')"
        } else {
            ""
        };
        let shared_condition = LIBRARY_FILTER_CONDITION;
        let visible = super::local_track::upload_access("$5");
        format!(
            r#"( {history_cte} SELECT t.*, row_number() OVER (ORDER BY {order}) AS smart_position
          FROM tracks t CROSS JOIN music_collections c CROSS JOIN (SELECT $7::jsonb AS filters) f {history_join}
          WHERE c.id=$6 AND c.rules=$8::jsonb AND (c.owner_id=$5 OR EXISTS(SELECT 1 FROM music_members m WHERE m.collection_id=c.id AND m.user_id=$5 AND m.accepted))
          AND t.stage IN ('ready','analyzing') AND (t.file_path IS NOT NULL OR t.existing_file_path IS NOT NULL)
          AND ({shared_condition}) AND ({visible})
          AND ($7::jsonb->>'title' IS NULL OR t.title ILIKE '%' || ($7::jsonb->>'title') || '%')
          AND ($7::jsonb->>'liked' IS NULL OR (($7::jsonb->>'liked')::boolean = EXISTS(SELECT 1 FROM music_likes l WHERE l.user_id=c.owner_id AND l.track_id=t.id)))
          AND ($7::jsonb->>'addedWithinDays' IS NULL OR t.created_at >= now() - ($7::jsonb->>'addedWithinDays')::int * interval '1 day')
          {never_played} ORDER BY {order} LIMIT ($7::jsonb->>'limit')::int ) t"#,
            order = self.order
        )
    }
}

async fn native_playlist(
    tx: &mut Transaction<'_, Postgres>,
    user: Uuid,
    scope: &Scope,
) -> Result<PlaylistSource, QueueError> {
    let Scope::Playlist(collection_id) = scope else {
        return Ok(PlaylistSource::Imported);
    };
    let imported = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM playlists WHERE id=$1 AND user_id=$2)",
    )
    .bind(collection_id)
    .bind(user)
    .fetch_one(&mut **tx)
    .await?;
    if imported {
        return Ok(PlaylistSource::Imported);
    }
    let row = sqlx::query("SELECT rules IS NOT NULL AND rules <> 'null'::jsonb AS smart, CASE WHEN octet_length(rules::text) <= 8192 THEN rules END AS rules FROM music_collections c WHERE c.id=$1 AND (c.owner_id=$2 OR EXISTS(SELECT 1 FROM music_members m WHERE m.collection_id=c.id AND m.user_id=$2 AND m.accepted) OR (c.on_profile AND (c.rules IS NULL OR c.rules='null'::jsonb))) FOR SHARE OF c")
        .bind(collection_id).bind(user).fetch_optional(&mut **tx).await?
        .ok_or_else(|| error(404, "Playlist not found or invitation not accepted."))?;
    if row.try_get::<bool, _>("smart")? {
        let rules: Option<serde_json::Value> = row.try_get("rules")?;
        return Ok(PlaylistSource::Smart(smart_selection(rules.ok_or_else(
            || error(400, "Invalid or unsupported smart playlist rules."),
        )?)?));
    }
    Ok(PlaylistSource::Fixed)
}

fn source_parts(
    scope: &Scope,
    native_playlist: bool,
    sort: Option<SongSort>,
) -> (&'static str, String, String, &'static str) {
    let (from, condition, ordering, occurrence) = default_source_parts(scope, native_playlist);
    let ordering = match (scope, sort) {
        (Scope::NativeLiked(_), Some(sort)) => sort.order("(SELECT l.created_at FROM music_likes l WHERE l.track_id=t.id AND l.user_id=$5) DESC,t.id"),
        (Scope::Playlist(_), Some(_)) if native_playlist => {
            entry_order(sort)
        }
        _ => ordering.to_owned(),
    };
    (from, condition, ordering, occurrence)
}

fn default_source_parts(
    scope: &Scope,
    native_playlist: bool,
) -> (&'static str, String, &'static str, &'static str) {
    match scope {
        Scope::Library(_) => (LIBRARY_FROM, library_condition(), LIBRARY_ORDER, "NULL::uuid"),
        Scope::Liked => ("tracks t", "EXISTS(SELECT 1 FROM user_tracks u WHERE u.track_id=t.id AND u.user_id=$5 AND u.origin='youtube')".into(), "t.artist,t.album,t.title,t.id", "NULL::uuid"),
        Scope::NativeLiked(_) => ("tracks t", "EXISTS(SELECT 1 FROM music_likes l WHERE l.track_id=t.id AND l.user_id=$5) AND ($6::uuid IS NULL OR t.id=$6)".into(), "t.artist,t.album,t.title,t.id", "NULL::uuid"),
        Scope::Artist(_) => ("tracks t", "t.artist=$5".into(), "t.artist,t.album,t.title,t.id", "NULL::uuid"),
        Scope::Album(_, _) => ("tracks t", format!("{}={} AND coalesce(t.album,'')=$6", album_artist("t.artist"), album_artist("$5::text")), "t.artist,t.album,t.title,t.id", "NULL::uuid"),
        Scope::Playlist(_) if native_playlist => ("music_entries e JOIN music_collections c ON c.id=e.collection_id JOIN LATERAL (SELECT * FROM tracks WHERE id=e.track_id OFFSET 0) t ON true", "c.id=$6 AND (c.rules IS NULL OR c.rules='null'::jsonb) AND (c.owner_id=$5 OR EXISTS(SELECT 1 FROM music_members m WHERE m.collection_id=c.id AND m.user_id=$5 AND m.accepted) OR c.on_profile)".into(), "e.position,e.id", "e.id"),
        Scope::Playlist(_) => ("playlist_tracks e JOIN playlists p ON p.id=e.playlist_id JOIN LATERAL (SELECT * FROM tracks WHERE id=e.track_id OFFSET 0) t ON true", "p.id=$6 AND p.user_id=$5".into(), "e.position,t.id", "NULL::uuid"),
    }
}

// The caller binds its filter JSON as f.filters, so library and smart sources
// can share this predicate without changing their positional parameters.
pub(super) const LIBRARY_FROM: &str = "tracks t CROSS JOIN (SELECT $5::jsonb AS filters) f";
// An analysis is about 22 kB and unpacked on every read, so a filter reads it once; without OFFSET 0
// PostgreSQL would put the expression back in each place.
const LIBRARY_FILTER_CONDITION: &str = r#"
 (f.filters->>'artist' IS NULL OR t.artist ILIKE '%' || (f.filters->>'artist') || '%')
 AND (f.filters->>'album' IS NULL OR t.album ILIKE '%' || (f.filters->>'album') || '%')
 AND (f.filters->>'codec' IS NULL OR lower(coalesce(t.codec,t.existing_codec,''))=f.filters->>'codec')
 AND (f.filters->>'minYear' IS NULL OR t.year >= (f.filters->>'minYear')::int)
 AND (f.filters->>'maxYear' IS NULL OR t.year <= (f.filters->>'maxYear')::int)
 AND (f.filters->>'genre' IS NULL OR EXISTS (
   SELECT 1 FROM track_analysis ta CROSS JOIN LATERAL (SELECT ta.result->'classification'->'genres' AS list OFFSET 0) r
     CROSS JOIN LATERAL jsonb_array_elements(CASE WHEN jsonb_typeof(r.list)='array' THEN r.list ELSE '[]'::jsonb END) item
   WHERE ta.track_id=t.id AND (lower(coalesce(item->>'name',''))=f.filters->>'genre'
     OR lower(coalesce(item->>'subgenre',''))=f.filters->>'genre')))
 AND (f.filters->>'mood' IS NULL OR EXISTS (
   SELECT 1 FROM track_analysis ta CROSS JOIN LATERAL (SELECT ta.result->'classification'->'moods' AS list OFFSET 0) r
     CROSS JOIN LATERAL jsonb_array_elements(CASE WHEN jsonb_typeof(r.list)='array' THEN r.list ELSE '[]'::jsonb END) item
   WHERE ta.track_id=t.id AND lower(coalesce(item->>'name',''))=f.filters->>'mood'))
 AND (f.filters->>'minBpm' IS NULL OR EXISTS (
   SELECT 1 FROM track_analysis ta CROSS JOIN LATERAL (SELECT ta.result->'tempo'->>'bpm' AS bpm OFFSET 0) r WHERE ta.track_id=t.id
   AND CASE WHEN length(r.bpm) <= 100
     AND r.bpm ~ '^[+-]?([0-9]+([.][0-9]*)?|[.][0-9]+)([eE][+-]?[0-9]{1,3})?$'
     THEN CASE WHEN abs(r.bpm::numeric) BETWEEN 1e-300::numeric AND 1e300::numeric OR r.bpm::numeric = 0
       THEN r.bpm::double precision >= (f.filters->>'minBpm')::double precision
       ELSE r.bpm::numeric >= (f.filters->>'minBpm')::numeric END ELSE false END))
 AND (f.filters->>'maxBpm' IS NULL OR EXISTS (
   SELECT 1 FROM track_analysis ta CROSS JOIN LATERAL (SELECT ta.result->'tempo'->>'bpm' AS bpm OFFSET 0) r WHERE ta.track_id=t.id
   AND CASE WHEN length(r.bpm) <= 100
     AND r.bpm ~ '^[+-]?([0-9]+([.][0-9]*)?|[.][0-9]+)([eE][+-]?[0-9]{1,3})?$'
     THEN CASE WHEN abs(r.bpm::numeric) BETWEEN 1e-300::numeric AND 1e300::numeric OR r.bpm::numeric = 0
       THEN r.bpm::double precision <= (f.filters->>'maxBpm')::double precision
       ELSE r.bpm::numeric <= (f.filters->>'maxBpm')::numeric END ELSE false END))
 AND (f.filters->>'camelotKey' IS NULL OR EXISTS (
   SELECT 1 FROM track_analysis ta CROSS JOIN LATERAL (SELECT ta.result->'key' AS key OFFSET 0) r WHERE ta.track_id=t.id
   AND (upper(coalesce(r.key->>'camelot',''))=f.filters->>'camelotKeyUpper'
     OR lower(coalesce(r.key->>'name',''))=f.filters->>'camelotKey')))
 AND (f.filters->>'vocalType' IS NULL OR EXISTS (
   SELECT 1 FROM track_analysis ta WHERE ta.track_id=t.id
   AND lower(coalesce(ta.result->'classification'->'voiceInstrumental'->>'label',''))=f.filters->>'vocalType'))
"#;

// Candidates use Node's broader PLAYABLE predicate before native path checks.
const LIBRARY_SEARCH_CONDITION: &str = r#"
 CASE WHEN NOT $9::boolean THEN true WHEN cardinality($6::text[])=0 THEN false ELSE t.id IN (
   SELECT id FROM tracks WHERE to_tsvector('simple',mint_search_text(title || ' ' || artist || ' ' || coalesce(album,''))) @@ to_tsquery('simple',$7)
   UNION SELECT candidate.id FROM (
     SELECT id,mint_search_text(title || ' ' || artist || ' ' || coalesce(album,'')) AS document
     FROM tracks WHERE stage IN ('ready','analyzing') AND (file_path IS NOT NULL OR existing_file_path IS NOT NULL)
     ORDER BY mint_search_text(title || ' ' || artist || ' ' || coalesce(album,'')) OPERATOR(public.<->) $8 LIMIT 200
   ) candidate WHERE NOT EXISTS (SELECT 1 FROM unnest($6::text[]) term
     WHERE NOT (candidate.document LIKE '%' || term || '%' OR public.word_similarity(term,candidate.document)>=0.38))
 ) END
"#;

pub(super) fn library_condition() -> String {
    format!("({LIBRARY_FILTER_CONDITION}) AND ({LIBRARY_SEARCH_CONDITION})")
}

pub(super) const LIBRARY_ORDER: &str = r#"CASE WHEN cardinality($6::text[])>0 THEN
 (CASE WHEN mint_search_text(t.title)=$8 THEN 8 ELSE 0 END)
 + (CASE WHEN to_tsvector('simple',mint_search_text(t.title || ' ' || t.artist || ' ' || coalesce(t.album,''))) @@ to_tsquery('simple',$7) THEN 4 ELSE 0 END)
 + public.word_similarity($8,mint_search_text(t.title || ' ' || t.artist || ' ' || coalesce(t.album,'')))
 END DESC, t.artist,t.album,t.title,t.id"#;

/// Opens a queue from a supported collection, containing only native-playable local files.
#[allow(dead_code)]
pub async fn open_queue(
    pool: &PgPool,
    user: Uuid,
    music_root: &Path,
    acquired_root: Option<&Path>,
    input: QueueOpen,
) -> Result<QueuePage, QueueError> {
    // Preserve validation before acquiring a connection in the pool-based API.
    roots(music_root, acquired_root)?;
    scope(&input.collection)?;
    if input.occurrence_id.is_some() && input.track_id.is_none() {
        return Err(invalid_collection());
    }
    timeout(DEADLINE, async {
        let mut tx = begin(pool).await?;
        let page = open_queue_in(&mut tx, user, music_root, acquired_root, input).await?;
        tx.commit().await?;
        Ok(page)
    })
    .await
    .map_err(|_| error(503, "Playback queue storage timed out."))?
}

/// The songs of a collection in its order, as a queue of it would have them. No queue is kept.
pub(super) async fn songs_of(pool: &PgPool, user: Uuid, music_root: &Path, acquired_root: Option<&Path>, collection: Collection) -> Result<Vec<Uuid>, QueueError> {
    timeout(DEADLINE, async {
        let mut tx = begin(pool).await?;
        let input = QueueOpen { collection, track_id: None, occurrence_id: None, shuffle: false, shuffle_mode: Default::default() };
        let queue = open_queue_in(&mut tx, user, music_root, acquired_root, input).await?.context.id;
        let songs = sqlx::query_scalar("SELECT track_id FROM playback_queue_entries WHERE queue_id=$1 ORDER BY position,id").bind(queue).fetch_all(&mut *tx).await?;
        tx.rollback().await?;
        Ok(songs)
    })
    .await
    .map_err(|_| error(503, "Playback queue storage timed out."))?
}

/// Opens a queue within the caller's transaction.
///
/// The caller must enforce a deadline, commit on success, and roll back on error.
pub async fn open_queue_in(
    tx: &mut Transaction<'_, Postgres>,
    user: Uuid,
    music_root: &Path,
    acquired_root: Option<&Path>,
    input: QueueOpen,
) -> Result<QueuePage, QueueError> {
    let roots = roots(music_root, acquired_root)?;
    let scope = scope(&input.collection)?;
    if input.occurrence_id.is_some() && input.track_id.is_none() {
        return Err(invalid_collection());
    }
    sqlx::query("SET LOCAL statement_timeout = '20s'")
        .execute(&mut **tx)
        .await?;
    sqlx::query("SET LOCAL lock_timeout = '10s'")
        .execute(&mut **tx)
        .await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 782))")
        .bind(user.to_string())
        .execute(&mut **tx)
        .await?;
    let native_playlist = native_playlist(tx, user, &scope).await?;
    sqlx::query("DELETE FROM playback_queues WHERE user_id=$1 AND expires_at <= now()")
        .bind(user)
        .execute(&mut **tx)
        .await?;
    sqlx::query("DELETE FROM playback_queues WHERE id IN (SELECT id FROM playback_queues WHERE user_id=$1 ORDER BY created_at DESC, id DESC OFFSET 9)")
            .bind(user).execute(&mut **tx).await?;
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO playback_queues (user_id,shuffled) VALUES ($1,$2) RETURNING id",
    )
    .bind(user)
    .bind(input.shuffle)
    .fetch_one(&mut **tx)
    .await?;
    // The lateral lookup prevents stale track statistics from producing a
    // quadratic join for large playlists with repeated occurrences.
    let smart_source = match &native_playlist {
        PlaylistSource::Smart(selection) => Some(selection.source()),
        _ => None,
    };
    let (from, condition, ordering, occurrence) = match &smart_source {
        Some(source) => (
            source.as_str(),
            "true".to_owned(),
            "t.smart_position".to_owned(),
            "t.id",
        ),
        None => source_parts(
            &scope,
            matches!(native_playlist, PlaylistSource::Fixed),
            input.collection.sort,
        ),
    };
    let playable = playable();
    let user_parameter = match &scope {
        Scope::Library(_) => "$10",
        Scope::Liked | Scope::Artist(_) => "$6",
        Scope::NativeLiked(_) | Scope::Playlist(_) | Scope::Album(_, _) => {
            if matches!(&native_playlist, PlaylistSource::Smart(_)) {
                "$9"
            } else {
                "$7"
            }
        }
    };
    let visible = super::local_track::upload_access(user_parameter);
    let sql = format!(
        r#"WITH source AS MATERIALIZED (
            SELECT t.id, {occurrence} AS source_occurrence_id,
                (row_number() OVER (ORDER BY {ordering})-1)::int AS original_position
            FROM {from} WHERE ({playable}) AND ({condition}) AND ({visible}) ORDER BY {ordering} LIMIT 50001
        )
        INSERT INTO playback_queue_entries(queue_id,track_id,position,original_position,source_occurrence_id)
        SELECT $3, id, (row_number() OVER (ORDER BY CASE WHEN $4 THEN random() END, original_position)-1)::int, original_position,source_occurrence_id FROM source"#
    );
    let mut query = sqlx::query(&sql)
        .bind(roots.indexed)
        .bind(roots.acquired)
        .bind(id)
        .bind(input.shuffle);
    query = match &scope {
        Scope::Library(selection) => query
            .bind(&selection.filters)
            .bind(&selection.terms)
            .bind(&selection.prefix)
            .bind(&selection.text)
            .bind(selection.searching),
        Scope::Liked => query.bind(user),
        Scope::NativeLiked(track) => query.bind(user).bind(track),
        Scope::Playlist(collection_id) => {
            let query = query.bind(user).bind(collection_id);
            match &native_playlist {
                PlaylistSource::Smart(selection) => {
                    query.bind(&selection.filters).bind(&selection.raw)
                }
                _ => query,
            }
        }
        Scope::Artist(artist) => query.bind(artist),
        Scope::Album(artist, album) => query.bind(artist).bind(album),
    };
    let count = query.bind(user).execute(&mut **tx).await?.rows_affected();
    if count == 0 {
        return Err(error(
            400,
            "No downloaded songs are available for this selection.",
        ));
    }
    let total = i64::try_from(count).map_err(|_| error(400, "Queue is too large."))?;
    if total > MAX_QUEUE {
        return Err(error(400, "Queue exceeds the 50000 song limit."));
    }
    let total = i32::try_from(total).map_err(|_| error(400, "Queue is too large."))?;
    sqlx::query("UPDATE playback_queues SET total=$2 WHERE id=$1")
        .bind(id)
        .bind(total)
        .execute(&mut **tx)
        .await?;
    if input.shuffle {
        order_entries(tx, user, id, -1, input.shuffle_mode).await?;
    }
    let position = if let Some(track) = input.track_id {
        sqlx::query_scalar::<_, i32>("SELECT position FROM playback_queue_entries WHERE queue_id=$1 AND track_id=$2 AND ($3::uuid IS NULL OR source_occurrence_id=$3) ORDER BY position,id LIMIT 1")
                .bind(id).bind(track).bind(input.occurrence_id).fetch_optional(&mut **tx).await?
                .ok_or_else(|| error(409, "This song is no longer in the selected collection."))?
    } else {
        0
    };
    page_in_transaction(tx, user, roots, id, i64::from(position)).await
}

/// Turns the random order of the entries after `after` into the kind of shuffle the listener asked for.
async fn order_entries(
    tx: &mut Transaction<'_, Postgres>,
    user: Uuid,
    queue: Uuid,
    after: i32,
    mode: ShuffleMode,
) -> Result<(), QueueError> {
    if mode == ShuffleMode::Random {
        return Ok(());
    }
    spread_entries(tx, user, queue, after).await?;
    if mode == ShuffleMode::Mix {
        mix_entries(tx, user, queue, after).await?;
    }
    Ok(())
}

/// Orders the songs after `after` so each flows into the next, starting from the one playing there.
/// Only the next few hundred: the rest of a long queue stays shuffled.
async fn mix_entries(
    tx: &mut Transaction<'_, Postgres>,
    user: Uuid,
    queue: Uuid,
    after: i32,
) -> Result<(), QueueError> {
    let from = after.max(0);
    let rows: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT id,track_id FROM playback_queue_entries WHERE queue_id=$1 AND position>=$2 ORDER BY position LIMIT $3",
    )
    .bind(queue)
    .bind(from)
    .bind(super::discovery::ARRANGE_LIMIT as i64)
    .fetch_all(&mut **tx)
    .await?;
    let tracks: Vec<Uuid> = rows.iter().map(|(_, track)| *track).collect();
    let order = super::discovery::arrange(&mut **tx, user, &tracks, super::recommend::Flow::Smooth, tracks.len()).await?;
    // A song can be in the queue more than once.
    let mut entries = std::collections::HashMap::<Uuid, std::collections::VecDeque<Uuid>>::new();
    for (entry, track) in rows {
        entries.entry(track).or_default().push_back(entry);
    }
    let placed: Vec<Uuid> = order
        .iter()
        .filter_map(|track| entries.get_mut(track)?.pop_front())
        .collect();
    sqlx::query(
        "UPDATE playback_queue_entries e SET position=$2+(x.n-1)::int \
         FROM unnest($3::uuid[]) WITH ORDINALITY AS x(id,n) WHERE e.queue_id=$1 AND e.id=x.id",
    )
    .bind(queue)
    .bind(from)
    .bind(&placed)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Reorders the entries after `after` so one artist's songs are evenly spread through the queue (with random
/// jitter inside each slot) and songs the listener played recently land later. Falls back to the random order
/// already stored when the queue is untouched.
async fn spread_entries(
    tx: &mut Transaction<'_, Postgres>,
    user: Uuid,
    queue: Uuid,
    after: i32,
) -> Result<(), QueueError> {
    sqlx::query(
        r#"WITH base AS (
               SELECT e.id, e.track_id,
                      row_number() OVER (PARTITION BY lower(btrim(t.artist)) ORDER BY e.position) AS rn,
                      count(*) OVER (PARTITION BY lower(btrim(t.artist))) AS cnt
               FROM playback_queue_entries e JOIN tracks t ON t.id = e.track_id
               WHERE e.queue_id = $1 AND e.position > $2
           ), recent AS (
               SELECT track_id, max(created_at) AS last_played FROM music_history
               WHERE user_id = $3 AND created_at > now() - interval '14 days' GROUP BY track_id
           ), keyed AS (
               SELECT b.id,
                      (b.rn - 1 + random()) / b.cnt::float8
                      + CASE WHEN r.last_played > now() - interval '3 days' THEN 0.3
                             WHEN r.last_played IS NOT NULL THEN 0.12 ELSE 0 END AS k
               FROM base b LEFT JOIN recent r ON r.track_id = b.track_id
           ), ordered AS (
               SELECT id, ($2 + row_number() OVER (ORDER BY k, id))::int AS next_position FROM keyed
           )
           UPDATE playback_queue_entries e SET position = o.next_position FROM ordered o WHERE e.id = o.id"#,
    )
    .bind(queue)
    .bind(after)
    .bind(user)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Edits an owned queue under a row lock in the caller's transaction.
///
/// The caller must bound the request body and transaction deadline, commit only
/// on success, and roll back the entire transaction on any error.
#[allow(dead_code)]
pub async fn edit_queue_in(
    tx: &mut Transaction<'_, Postgres>,
    user: Uuid,
    music_root: &Path,
    acquired_root: Option<&Path>,
    id: Uuid,
    input: QueueEditRequest,
) -> Result<QueuePage, QueueError> {
    let roots = roots(music_root, acquired_root)?;
    if input.revision < 1
        || matches!(&input.edit, QueueEdit::Append { track_ids, .. } if track_ids.is_empty() || track_ids.len() > 5_000)
    {
        return Err(error(400, "Invalid listening queue request."));
    }
    if let QueueEdit::AppendCollection { collection, .. } = &input.edit {
        scope(collection)?;
    }
    sqlx::query("SET LOCAL statement_timeout = '20s'")
        .execute(&mut **tx)
        .await?;
    sqlx::query("SET LOCAL lock_timeout = '10s'")
        .execute(&mut **tx)
        .await?;
    let queue = sqlx::query("SELECT revision,total FROM playback_queues WHERE id=$1 AND user_id=$2 AND expires_at > now() FOR UPDATE")
        .bind(id).bind(user).fetch_optional(&mut **tx).await?
        .ok_or_else(|| error(404, "This listening queue expired or belongs to another account. Select the collection again."))?;
    let revision: i32 = queue.try_get("revision")?;
    if revision != input.revision {
        return Err(error(
            409,
            "This queue changed on another device. Reopen the collection before editing.",
        ));
    }
    let next_revision = revision
        .checked_add(1)
        .ok_or_else(|| error(409, INCONSISTENT))?;
    let total: i32 = queue.try_get("total")?;
    if total < 0 || i64::from(total) > MAX_QUEUE {
        return Err(error(409, INCONSISTENT));
    }
    let stats = sqlx::query("SELECT count(*)::bigint AS n, count(DISTINCT position)::bigint AS distinct_n, min(position) AS lo, max(position) AS hi, coalesce(max(original_position),-1) AS last FROM playback_queue_entries WHERE queue_id=$1")
        .bind(id).fetch_one(&mut **tx).await?;
    let count: i64 = stats.try_get("n")?;
    let lo: Option<i32> = stats.try_get("lo")?;
    let hi: Option<i32> = stats.try_get("hi")?;
    if count != i64::from(total)
        || stats.try_get::<i64, _>("distinct_n")? != count
        || (count > 0 && (lo != Some(0) || hi != Some(total - 1)))
    {
        return Err(error(409, INCONSISTENT));
    }
    let current = sqlx::query_scalar::<_, i32>(
        "SELECT position FROM playback_queue_entries WHERE queue_id=$1 AND id=$2",
    )
    .bind(id)
    .bind(input.current_id)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or_else(|| error(409, "The current queue entry no longer exists."))?;
    let mut next_position = current;
    let mut next_total = total;
    let mut cleared = None;

    match input.edit {
        QueueEdit::Append { track_ids, next } => {
            let length = i32::try_from(track_ids.len())
                .map_err(|_| error(400, "Invalid listening queue request."))?;
            if i64::from(total) + i64::from(length) > MAX_QUEUE {
                return Err(error(400, "Queue exceeds the 50000 song limit."));
            }
            let playable = playable();
            let sql = format!(
                "SELECT count(*)::bigint FROM tracks t WHERE t.id=ANY($3) AND ({playable}) AND {}",
                super::local_track::upload_access("$4")
            );
            let available = sqlx::query_scalar::<_, i64>(&sql)
                .bind(roots.indexed)
                .bind(roots.acquired)
                .bind(&track_ids)
                .bind(user)
                .fetch_one(&mut **tx)
                .await?;
            let unique = track_ids
                .iter()
                .copied()
                .collect::<std::collections::HashSet<_>>()
                .len();
            if available
                != i64::try_from(unique)
                    .map_err(|_| error(400, "Invalid listening queue request."))?
            {
                return Err(error(400, "One of the selected songs is not available."));
            }
            let last: i32 = stats.try_get("last")?;
            last.checked_add(length)
                .ok_or_else(|| error(409, INCONSISTENT))?;
            let at = if next { current + 1 } else { total };
            sqlx::query("UPDATE playback_queue_entries SET position=position+$3 WHERE queue_id=$1 AND position >= $2")
                .bind(id).bind(at).bind(length).execute(&mut **tx).await?;
            sqlx::query("INSERT INTO playback_queue_entries(queue_id,track_id,position,original_position) SELECT $1,track_id,$3+(ord-1)::int,$4+ord::int FROM unnest($2::uuid[]) WITH ORDINALITY AS x(track_id,ord)")
                .bind(id).bind(&track_ids).bind(at).bind(last).execute(&mut **tx).await?;
            next_total += length;
        }
        QueueEdit::AppendCollection { collection, next } => {
            let scope = scope(&collection)?;
            let native = native_playlist(tx, user, &scope).await?;
            let smart_source = match &native {
                PlaylistSource::Smart(selection) => Some(selection.source()),
                _ => None,
            };
            let (from, condition, ordering, occurrence) = match &smart_source {
                Some(source) => (
                    source.as_str(),
                    "true".to_owned(),
                    "t.smart_position".to_owned(),
                    "t.id",
                ),
                None => source_parts(
                    &scope,
                    matches!(native, PlaylistSource::Fixed),
                    collection.sort,
                ),
            };
            let capacity = i32::try_from(MAX_QUEUE - i64::from(total))
                .map_err(|_| error(409, INCONSISTENT))?;
            let playable = playable();
            let user_parameter = match &scope {
                Scope::Library(_) => "$10",
                Scope::Liked | Scope::Artist(_) => "$6",
                Scope::NativeLiked(_) | Scope::Playlist(_) | Scope::Album(_, _) => {
                    if matches!(&native, PlaylistSource::Smart(_)) {
                        "$9"
                    } else {
                        "$7"
                    }
                }
            };
            let visible = super::local_track::upload_access(user_parameter);
            let sql = format!("SELECT t.id, {occurrence} AS occurrence FROM {from} WHERE ({playable}) AND ({condition}) AND ({visible}) AND $4::boolean ORDER BY {ordering} LIMIT ($3::int + 1)");
            let mut query = sqlx::query(&sql)
                .bind(roots.indexed)
                .bind(roots.acquired)
                .bind(capacity)
                .bind(true);
            query = match &scope {
                Scope::Library(selection) => query
                    .bind(&selection.filters)
                    .bind(&selection.terms)
                    .bind(&selection.prefix)
                    .bind(&selection.text)
                    .bind(selection.searching),
                Scope::Liked => query.bind(user),
                Scope::NativeLiked(track) => query.bind(user).bind(track),
                Scope::Playlist(collection_id) => {
                    let query = query.bind(user).bind(collection_id);
                    match &native {
                        PlaylistSource::Smart(selection) => {
                            query.bind(&selection.filters).bind(&selection.raw)
                        }
                        _ => query,
                    }
                }
                Scope::Artist(artist) => query.bind(artist),
                Scope::Album(artist, album) => query.bind(artist).bind(album),
            };
            let rows = query.bind(user).fetch_all(&mut **tx).await?;
            if rows.is_empty() {
                return Err(error(
                    400,
                    "No downloaded songs are available for this collection.",
                ));
            }
            let length = i32::try_from(rows.len())
                .map_err(|_| error(400, "Queue exceeds the 50000 song limit."))?;
            if length > capacity {
                return Err(error(400, "Queue exceeds the 50000 song limit."));
            }
            let last: i32 = stats.try_get("last")?;
            last.checked_add(length)
                .ok_or_else(|| error(409, INCONSISTENT))?;
            let mut tracks = Vec::with_capacity(rows.len());
            let mut occurrences = Vec::with_capacity(rows.len());
            for row in rows {
                tracks.push(row.try_get::<Uuid, _>("id")?);
                occurrences.push(row.try_get::<Option<Uuid>, _>("occurrence")?);
            }
            let at = if next { current + 1 } else { total };
            sqlx::query("UPDATE playback_queue_entries SET position=position+$3 WHERE queue_id=$1 AND position >= $2")
                .bind(id).bind(at).bind(length).execute(&mut **tx).await?;
            sqlx::query("INSERT INTO playback_queue_entries(queue_id,track_id,position,original_position,source_occurrence_id) SELECT $1,track_id,$4+(ord-1)::int,$5+ord::int,occurrence FROM unnest($2::uuid[],$3::uuid[]) WITH ORDINALITY AS x(track_id,occurrence,ord)")
                .bind(id).bind(&tracks).bind(&occurrences).bind(at).bind(last).execute(&mut **tx).await?;
            next_total += length;
        }
        QueueEdit::Remove { entry_id } => {
            let removed = sqlx::query_scalar::<_, i32>(
                "DELETE FROM playback_queue_entries WHERE queue_id=$1 AND id=$2 RETURNING position",
            )
            .bind(id)
            .bind(entry_id)
            .fetch_optional(&mut **tx)
            .await?
            .ok_or_else(|| error(409, "This queue entry was already removed."))?;
            sqlx::query("UPDATE playback_queue_entries SET position=position-1 WHERE queue_id=$1 AND position>$2")
                .bind(id).bind(removed).execute(&mut **tx).await?;
            if removed < current {
                next_position -= 1;
            }
            next_total -= 1;
        }
        QueueEdit::Clear {} => {
            if total > current + 1 {
                // Set aside for an hour as a queue of their own. Being the oldest, it never pushes out one in use.
                let aside: Uuid = sqlx::query_scalar("INSERT INTO playback_queues(user_id,total,created_at,expires_at) VALUES($1,$2,'epoch',now()+interval '1 hour') RETURNING id")
                    .bind(user).bind(total - current - 1).fetch_one(&mut **tx).await?;
                sqlx::query("UPDATE playback_queue_entries SET queue_id=$3,position=position-$2-1 WHERE queue_id=$1 AND position>$2")
                    .bind(id).bind(current).bind(aside).execute(&mut **tx).await?;
                cleared = Some(aside);
            }
            next_total = current + 1;
        }
        QueueEdit::Restore { from } => {
            let length = sqlx::query_scalar::<_, i32>("SELECT total FROM playback_queues WHERE id=$1 AND id<>$2 AND user_id=$3 AND created_at='epoch' AND expires_at > now() FOR UPDATE")
                .bind(from).bind(id).bind(user).fetch_optional(&mut **tx).await?
                .ok_or_else(|| error(409, "Those songs can’t be brought back any more."))?;
            if i64::from(total) + i64::from(length) > MAX_QUEUE {
                return Err(error(400, "Queue exceeds the 50000 song limit."));
            }
            sqlx::query("UPDATE playback_queue_entries SET queue_id=$1,position=CASE WHEN queue_id=$2 THEN position+$3+1 ELSE position+$4 END WHERE queue_id=$2 OR (queue_id=$1 AND position>$3)")
                .bind(id).bind(from).bind(current).bind(length).execute(&mut **tx).await?;
            sqlx::query("DELETE FROM playback_queues WHERE id=$1")
                .bind(from)
                .execute(&mut **tx)
                .await?;
            next_total += length;
        }
        QueueEdit::Shuffle { enabled, mode } => {
            sqlx::query("WITH ordering AS (SELECT id,(row_number() OVER (ORDER BY CASE WHEN $3 THEN CASE WHEN position <= $2 THEN 0 ELSE 1 END END, CASE WHEN $3 AND position <= $2 THEN position END, CASE WHEN $3 AND position > $2 THEN random() END, CASE WHEN NOT $3 THEN original_position END, id)-1)::int AS next_position FROM playback_queue_entries WHERE queue_id=$1) UPDATE playback_queue_entries e SET position=o.next_position FROM ordering o WHERE e.id=o.id")
                .bind(id).bind(current).bind(enabled).execute(&mut **tx).await?;
            if enabled {
                order_entries(tx, user, id, current, mode).await?;
            }
            sqlx::query("UPDATE playback_queues SET shuffled=$2 WHERE id=$1")
                .bind(id)
                .bind(enabled)
                .execute(&mut **tx)
                .await?;
            next_position = sqlx::query_scalar(
                "SELECT position FROM playback_queue_entries WHERE queue_id=$1 AND id=$2",
            )
            .bind(id)
            .bind(input.current_id)
            .fetch_one(&mut **tx)
            .await?;
        }
        QueueEdit::Move {
            entry_id,
            before,
            after,
        } => {
            let targets = sqlx::query(
                "SELECT id,position FROM playback_queue_entries WHERE queue_id=$1 AND id=ANY($2)",
            )
            .bind(id)
            .bind([entry_id, before].as_slice())
            .fetch_all(&mut **tx)
            .await?;
            let mut from = None;
            let mut to = None;
            for row in targets {
                let entry: Uuid = row.try_get("id")?;
                let position: i32 = row.try_get("position")?;
                if entry == entry_id {
                    from = Some(position);
                }
                if entry == before {
                    to = Some(position);
                }
            }
            let (from, to) = match (from, to) {
                (Some(from), Some(to)) if from > current && to > current => (from, to),
                _ => return Err(error(400, "Only upcoming songs can be moved.")),
            };
            if entry_id != before {
                let to = if after { to + 1 } else { to };
                let destination = if from < to { to - 1 } else { to };
                sqlx::query("UPDATE playback_queue_entries SET position=CASE WHEN id=$2 THEN $5 WHEN $3<$4 AND position>$3 AND position<$4 THEN position-1 WHEN $3>$4 AND position >= $4 AND position<$3 THEN position+1 ELSE position END WHERE queue_id=$1")
                    .bind(id).bind(entry_id).bind(from).bind(to).bind(destination).execute(&mut **tx).await?;
                sqlx::query("UPDATE playback_queue_entries SET original_position=position WHERE queue_id=$1")
                    .bind(id).execute(&mut **tx).await?;
            }
        }
    }
    sqlx::query("UPDATE playback_queues SET revision=$2,total=$3,expires_at=now()+interval '7 days' WHERE id=$1")
        .bind(id).bind(next_revision).bind(next_total).execute(&mut **tx).await?;
    let page = page_in_transaction(tx, user, roots, id, i64::from(next_position)).await?;
    Ok(QueuePage { cleared, ..page })
}

/// Reads one consistent page of an owned, unexpired queue.
pub async fn queue_page(
    pool: &PgPool,
    user: Uuid,
    music_root: &Path,
    acquired_root: Option<&Path>,
    id: Uuid,
    position: i64,
) -> Result<QueuePage, QueueError> {
    let roots = roots(music_root, acquired_root)?;
    timeout(DEADLINE, async {
        let mut tx = begin(pool).await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .execute(&mut *tx)
            .await?;
        let result = page_in_transaction(&mut tx, user, roots, id, position).await?;
        tx.commit().await?;
        Ok(result)
    })
    .await
    .map_err(|_| error(503, "Playback queue storage timed out."))?
}

async fn page_in_transaction(
    tx: &mut Transaction<'_, Postgres>,
    user: Uuid,
    roots: Roots<'_>,
    id: Uuid,
    position: i64,
) -> Result<QueuePage, QueueError> {
    let queue = sqlx::query("SELECT revision,total,shuffled FROM playback_queues WHERE id=$1 AND user_id=$2 AND expires_at > now()")
        .bind(id).bind(user).fetch_optional(&mut **tx).await?
        .ok_or_else(|| error(404, "This listening queue expired or belongs to another account. Select the collection again."))?;
    let total: i32 = queue.try_get("total")?;
    let revision: i32 = queue.try_get("revision")?;
    if total < 0 || revision < 1 {
        return Err(error(409, INCONSISTENT));
    }
    let current = position.clamp(0, i64::from((total - 1).max(0)));
    let offset = (current - 20).max(0);
    let playable = playable();
    let visible = super::local_track::upload_access("$5");
    let sql = format!(
        r#"SELECT e.id AS entry_id,e.position,e.source_occurrence_id,
        t.id,t.title,t.artist,t.album,coalesce(t.duration_sec,t.existing_duration_sec,0) AS duration,
        (coalesce(t.existing_library_key,'') <> '' OR coalesce(t.artwork_url,'') <> ''
         OR coalesce(t.youtube_video_id,'') <> '' OR coalesce(t.mb_release_group_id,'') <> '') AS browser_has_artwork,coalesce(t.explicit,false) AS explicit,
        coalesce(({playable}) AND ({visible}),false) AS compatible
        FROM playback_queue_entries e JOIN tracks t ON t.id=e.track_id
        WHERE e.queue_id=$3 AND e.position >= $4 ORDER BY e.position,e.id LIMIT 100"#
    );
    let rows = sqlx::query(&sql)
        .bind(roots.indexed)
        .bind(roots.acquired)
        .bind(id)
        .bind(i32::try_from(offset).map_err(|_| error(409, INCONSISTENT))?)
        .bind(user)
        .fetch_all(&mut **tx)
        .await?;
    let expected = usize::try_from((i64::from(total) - offset).clamp(0, 100))
        .map_err(|_| error(409, INCONSISTENT))?;
    if rows.len() != expected {
        return Err(error(409, INCONSISTENT));
    }
    let mut items = Vec::with_capacity(rows.len());
    for (i, row) in rows.iter().enumerate() {
        if i64::from(row.try_get::<i32, _>("position")?)
            != offset + i64::try_from(i).map_err(|_| error(409, INCONSISTENT))?
            || !row.try_get::<bool, _>("compatible")?
        {
            return Err(error(409, INCONSISTENT));
        }
        let track_id: Uuid = row.try_get("id")?;
        let artist: String = row.try_get("artist")?;
        let album: Option<String> = row.try_get("album")?;
        let album_json = serde_json::to_vec(&[artist.as_str(), album.as_deref().unwrap_or("")])
            .map_err(|_| error(503, "Playback queue storage unavailable."))?;
        items.push(QueueItem {
            id: track_id,
            title: row.try_get("title")?,
            item_type: "track",
            artist_id: format!("ar_{}", URL_SAFE_NO_PAD.encode(artist.as_bytes())),
            album_id: format!("al_{}", URL_SAFE_NO_PAD.encode(album_json)),
            artist,
            album,
            thumb: format!("/api/artwork/{track_id}"),
            browser_has_artwork: row.try_get("browser_has_artwork")?,
            duration: i64::from(row.try_get::<i32, _>("duration")?.max(0)) * 1000,
            explicit: row.try_get("explicit")?,
            queue_id: row.try_get("entry_id")?,
            occurrence_id: row.try_get("source_occurrence_id")?,
        });
    }
    Ok(QueuePage {
        context: QueueContext {
            id,
            revision,
            total,
            shuffle: queue.try_get("shuffled")?,
            offset: i32::try_from(offset).map_err(|_| error(409, INCONSISTENT))?,
            position: i32::try_from(current).map_err(|_| error(409, INCONSISTENT))?,
        },
        items,
        cleared: None,
    })
}
