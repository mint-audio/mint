use super::song_sort::SongSort;
use super::*;
use serde_json::{json, Value};

const FILTER_KEYS: &[&str] = &[
    "artist",
    "album",
    "codec",
    "minYear",
    "maxYear",
    "genre",
    "mood",
    "minBpm",
    "maxBpm",
    "camelotKey",
    "vocalType",
];

pub(super) fn artist_id(artist: &str) -> String {
    format!("ar_{}", URL_SAFE_NO_PAD.encode(artist.as_bytes()))
}
pub(super) fn album_id(artist: &str, album: &str) -> String {
    format!(
        "al_{}",
        URL_SAFE_NO_PAD.encode(serde_json::to_vec(&[artist, album]).expect("string serialization"))
    )
}

pub(super) fn scope(kind: &str, id: Option<&str>) -> Option<(Option<String>, Option<String>)> {
    if kind == "library" && id.is_none_or(str::is_empty) {
        return Some((None, None));
    }
    let id = id?;
    if id.len() > 20_000 {
        return None;
    }
    if kind == "artist" {
        let text = String::from_utf8(URL_SAFE_NO_PAD.decode(id.strip_prefix("ar_")?).ok()?).ok()?;
        if text.is_empty() || text.contains('\0') || artist_id(&text) != id {
            return None;
        }
        return Some((Some(text), None));
    }
    if kind == "album" {
        let raw = URL_SAFE_NO_PAD.decode(id.strip_prefix("al_")?).ok()?;
        let [artist, album]: [String; 2] = serde_json::from_slice(&raw).ok()?;
        if artist.contains('\0') || album.contains('\0') || album_id(&artist, &album) != id {
            return None;
        }
        return Some((Some(artist), Some(album)));
    }
    None
}

fn numeric_filter(value: &str) -> Option<serde_json::Number> {
    let value = playback_queue::js_trim(value);
    let number = if let Some((radix, digits)) = value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))
        .map(|s| (16, s))
        .or_else(|| {
            value
                .strip_prefix("0o")
                .or_else(|| value.strip_prefix("0O"))
                .map(|s| (8, s))
        })
        .or_else(|| {
            value
                .strip_prefix("0b")
                .or_else(|| value.strip_prefix("0B"))
                .map(|s| (2, s))
        }) {
        if digits.is_empty() || !digits.bytes().all(|c| (c as char).is_digit(radix)) {
            return None;
        }
        u64::from_str_radix(digits, radix).ok()? as f64
    } else {
        value.parse::<f64>().ok()?
    };
    serde_json::Number::from_f64(number)
}

fn pagination(value: &str, minimum: i64, maximum: i64) -> Option<i64> {
    let number = if playback_queue::js_trim(value).is_empty() {
        0.0
    } else {
        numeric_filter(value)?.as_f64()?
    };
    if number.fract() != 0.0 || number < minimum as f64 || number > maximum as f64 {
        return None;
    }
    Some(number as i64)
}

pub(super) const BROWSER_HAS_ART: &str = "(coalesce(t.existing_library_key,'') <> '' OR coalesce(t.artwork_url,'') <> '' OR coalesce(t.youtube_video_id,'') <> '' OR coalesce(t.mb_release_group_id,'') <> '')";

/// How many rows there are on all pages; a page past the end has no row to say so.
const TOTAL: &str = "count(*) OVER () AS total";

pub(super) fn browser_track_columns(occurrence: Option<&str>) -> String {
    let occurrence = occurrence
        .map(|column| format!(", {column} AS occurrence_id"))
        .unwrap_or_default();
    format!(
        "t.id,CASE WHEN octet_length(t.title)<=4000 THEN t.title END AS title,\
         CASE WHEN octet_length(t.artist)<=4000 THEN t.artist END AS artist,\
         CASE WHEN octet_length(t.album)<=4000 THEN t.album END AS album,\
         (coalesce(octet_length(t.album)>4000,false)) AS oversized_album,\
         coalesce(t.duration_sec,t.existing_duration_sec,0) AS duration,\
         {BROWSER_HAS_ART} AS browser_has_art,coalesce(t.explicit,false) AS explicit{occurrence}"
    )
}

pub(super) fn browser_group_columns(item_type: &str) -> String {
    let artist = super::playback_queue::album_artist("t.artist");
    let album = if item_type == "album" {
        "CASE WHEN octet_length(coalesce(t.album,''))<=4000 THEN coalesce(t.album,'') END"
    } else {
        "''::text"
    };
    format!(
        "CASE WHEN octet_length({artist})<=4000 THEN {artist} END AS artist,\
         {album} AS album,\
         coalesce(min(t.id::text) FILTER (WHERE t.existing_library_key IS NOT NULL),min(t.id::text))::uuid AS representative,\
         coalesce(min(CASE WHEN t.existing_library_key LIKE 'mint-fs:%' AND nullif(t.existing_file_path,'') IS NOT NULL AND coalesce(t.file_path,t.existing_file_path)=t.existing_file_path AND {BROWSER_HAS_ART} THEN '/api/artwork/' || t.id::text END),\
                  min(CASE WHEN {BROWSER_HAS_ART} THEN '/api/artwork/' || t.id::text END)) AS browser_thumb"
    )
}

fn browser_uuid(value: &str) -> bool {
    let Ok(id) = Uuid::parse_str(value) else {
        return false;
    };
    if !id.hyphenated().to_string().eq_ignore_ascii_case(value) {
        return false;
    }
    let bytes = id.as_bytes();
    id.is_nil()
        || id.as_u128() == u128::MAX
        || ((1..=8).contains(&(bytes[6] >> 4)) && bytes[8] & 0xc0 == 0x80)
}

fn browser_artist_profile(row: &sqlx::postgres::PgRow) -> Value {
    let status: Option<String> = row.get("status");
    let Some(status) = status.filter(|status| {
        [
            "queued",
            "fetching",
            "ready",
            "not_found",
            "ambiguous",
            "failed",
        ]
        .contains(&status.as_str())
    }) else {
        return Value::Null;
    };
    let musicbrainz_id: Option<String> = row.get("musicbrainz_artist_id");
    let musicbrainz_id = musicbrainz_id.filter(|id| browser_uuid(id));
    let raw: Option<String> = row.get("profile");
    let profile = raw
        .and_then(|value| serde_json::from_str::<Value>(&value).ok())
        .filter(Value::is_object)
        .filter(|_| status != "not_found" && status != "ambiguous")
        .map(|value| {
            let related: Vec<Value> = value["relatedArtists"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|artist| {
                    let name = artist["name"].as_str()?;
                    let id = artist["musicBrainzArtistId"].as_str()?;
                    (artist["source"] == "musicbrainz" && browser_uuid(id)).then(
                        || json!({"name":name,"musicBrainzArtistId":id,"source":"musicbrainz"}),
                    )
                })
                .collect();
            json!({
                "artistType": value["artistType"].as_str(),
                "area": value["area"].as_str(),
                "biography": null,
                "biographyUrl": null,
                "relatedArtists": related,
                "listenCount": null,
                "listenerCount": null,
                "unavailableSources": ["wikipedia","listenbrainz-popularity","listenbrainz-related"]
            })
        });
    let fetched: Option<DateTime<Utc>> = row.get("fetched_at");
    json!({
        "status": status,
        "musicBrainzArtistId": musicbrainz_id,
        "profile": profile,
        "fetchedAt": fetched.map(|value| value.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
    })
}

fn catalog_items(
    rows: Vec<sqlx::postgres::PgRow>,
    item_type: &str,
    occurrence: bool,
) -> Option<Vec<Value>> {
    rows.into_iter()
        .map(|row| {
            let name: String = row.try_get("artist").ok()?;
            if name.encode_utf16().count() > 1000 {
                return None;
            }
            if item_type == "track" {
                let id: Uuid = row.try_get("id").ok()?;
                let title: String = row.try_get("title").ok()?;
                let album: Option<String> = row.try_get("album").ok()?;
                let duration: i32 = row.try_get("duration").ok()?;
                if title.encode_utf16().count() > 1000
                        || row.try_get::<bool, _>("oversized_album").ok()?
                        || album.as_ref().is_some_and(|s| s.encode_utf16().count() > 1000)
                {
                    return None;
                }
                let mut item = json!({"id":id,"type":"track","title":title,"artist":name,
                    "artistId":artist_id(&name),"albumId":album_id(&name,album.as_deref().unwrap_or("")),
                    "duration":i64::from(duration.max(0))*1000,"thumb":format!("/api/artwork/{id}")});
                if let Some(album) = album {
                    item["album"] = album.into();
                }
                if row.try_get::<bool, _>("explicit").ok()? {
                    item["explicit"] = json!(true);
                }
                if !row.try_get::<bool, _>("browser_has_art").ok()? {
                    item.as_object_mut()?.remove("thumb");
                }
                if occurrence {
                    if let Some(id) = row.try_get::<Option<Uuid>, _>("occurrence_id").ok()? {
                        item["occurrenceId"] = json!(id);
                    }
                }
                Some(item)
            } else {
                let album: String = row.try_get("album").ok()?;
                if album.encode_utf16().count() > 1000 {
                    return None;
                }
                let track: Uuid = row.try_get("representative").ok()?;
                let id = if item_type == "album" {
                    album_id(&name, &album)
                } else {
                    artist_id(&name)
                };
                let title = if item_type == "album" {
                    album
                } else {
                    name.clone()
                };
                let variant = if item_type == "artist" { "?variant=artist" } else { "" };
                let mut item = json!({"id":id,"title":title,"type":item_type,"artist":name,
                    "artistId":artist_id(&name),"thumb":format!("/api/artwork/{track}{variant}")});
                if item_type == "album" {
                    match row.try_get::<Option<String>, _>("browser_thumb").ok()? {
                        Some(thumb) => item["thumb"] = thumb.into(),
                        None => {
                            item.as_object_mut()?.remove("thumb");
                        }
                    }
                }
                Some(item)
            }
        })
        .collect()
}

async fn browser_playlists(state: &State, user: Uuid, start: i64, size: i64) -> Response {
    let result = timeout(IO_TIMEOUT, async {
        let mut tx = state.db.begin().await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .execute(&mut *tx)
            .await?;
        sqlx::query("SET LOCAL statement_timeout = '20s'")
            .execute(&mut *tx)
            .await?;
        let rows = sqlx::query(
            "SELECT id,CASE WHEN octet_length(title)<=4000 THEN title END AS title,\
             CASE WHEN octet_length(artwork_url)<=8192 THEN artwork_url END AS artwork_url,\
             coalesce(octet_length(artwork_url)>8192,false) AS oversized_art \
             FROM playlists WHERE user_id=$1 ORDER BY updated_at DESC,id LIMIT $2 OFFSET $3",
        )
        .bind(user)
        .bind(size)
        .bind(start)
        .fetch_all(&mut *tx)
        .await?;
        let total: i64 = sqlx::query_scalar("SELECT count(*) FROM playlists WHERE user_id=$1")
            .bind(user)
            .fetch_one(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok::<_, sqlx::Error>((rows, total))
    })
    .await;
    let (rows, total) = match result {
        Ok(Ok(result)) => result,
        _ => return unavailable(),
    };
    if !(0..=9_007_199_254_740_991).contains(&total) {
        return unavailable();
    }
    let mut items = Vec::with_capacity(rows.len());
    for row in rows {
        let Some(title) = row.get::<Option<String>, _>("title") else {
            return unavailable();
        };
        let thumb: Option<String> = row.get("artwork_url");
        if title.encode_utf16().count() > 1000
            || row.get::<bool, _>("oversized_art")
            || thumb
                .as_ref()
                .is_some_and(|s| s.encode_utf16().count() > 2048)
        {
            return unavailable();
        }
        let mut item = json!({"id":row.get::<Uuid,_>("id"),"title":title,"type":"playlist"});
        if let Some(thumb) = thumb {
            item["thumb"] = thumb.into();
        }
        items.push(item);
    }
    Json(json!({"items":items,"total":total,"start":start})).into_response()
}

#[derive(Clone, Copy)]
enum PlaylistSource {
    Imported,
    Fixed,
}

enum PlaylistError {
    Missing,
    Smart,
    Unavailable,
}

impl From<sqlx::Error> for PlaylistError {
    fn from(_: sqlx::Error) -> Self {
        Self::Unavailable
    }
}

async fn browser_playlist(
    state: &State,
    user: Uuid,
    id: Uuid,
    item_type: &str,
    sort: &str,
    selection: &playback_queue::LibrarySelection,
    window: (i64, i64),
) -> Response {
    let (start, size) = window;
    let root = state
        .music_dir
        .to_string_lossy()
        .trim_end_matches('/')
        .to_owned();
    let acquired = state
        .acquired_dir
        .as_ref()
        .and_then(|path| path.to_str())
        .map(|path| path.trim_end_matches('/'));
    let result = timeout(IO_TIMEOUT, async {
        let mut tx = state.db.begin().await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .execute(&mut *tx)
            .await?;
        sqlx::query("SET LOCAL statement_timeout = '20s'")
            .execute(&mut *tx)
            .await?;
        let imported = sqlx::query(
            "SELECT CASE WHEN octet_length(title)<=4000 THEN title END AS title \
             FROM playlists WHERE id=$1 AND user_id=$2",
        )
        .bind(id)
        .bind(user)
        .fetch_optional(&mut *tx)
        .await?;
        let (source, title) = if let Some(row) = imported {
            (PlaylistSource::Imported, row.get::<Option<String>, _>("title"))
        } else {
            let row = sqlx::query(
                "SELECT CASE WHEN octet_length(c.title)<=4000 THEN c.title END AS title,\
                 c.rules IS NOT NULL AND c.rules <> 'null'::jsonb AS smart \
                 FROM music_collections c WHERE c.id=$1 AND \
                 (c.owner_id=$2 OR EXISTS(SELECT 1 FROM music_members m WHERE m.collection_id=c.id AND m.user_id=$2 AND m.accepted) OR c.on_profile)",
            )
            .bind(id)
            .bind(user)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(PlaylistError::Missing)?;
            if row.get::<bool, _>("smart") {
                return Err(PlaylistError::Smart);
            }
            (PlaylistSource::Fixed, row.get::<Option<String>, _>("title"))
        };
        let title = title.ok_or(PlaylistError::Unavailable)?;
        let (from, ownership, occurrence, track_order) = match source {
            PlaylistSource::Imported => (
                "playlist_tracks e JOIN playlists p ON p.id=e.playlist_id JOIN tracks t ON t.id=e.track_id CROSS JOIN (SELECT $5::jsonb AS filters) f",
                "p.id=$4::text::uuid AND p.user_id=$3::text::uuid",
                "NULL::uuid",
                "e.position,t.id".to_owned(),
            ),
            PlaylistSource::Fixed => (
                "music_entries e JOIN music_collections c ON c.id=e.collection_id JOIN tracks t ON t.id=e.track_id CROSS JOIN (SELECT $5::jsonb AS filters) f",
                "c.id=$4::text::uuid AND (c.rules IS NULL OR c.rules='null'::jsonb) AND (c.owner_id=$3::text::uuid OR EXISTS(SELECT 1 FROM music_members m WHERE m.collection_id=c.id AND m.user_id=$3::text::uuid AND m.accepted) OR c.on_profile)",
                "e.id",
                super::song_sort::entry_order(match sort {
                    "newest" => Some(SongSort::Recent),
                    sort => SongSort::parse(sort),
                }),
            ),
        };
        let playable = playback_queue::playable();
        let filters = playback_queue::library_condition();
        let visible = super::local_track::upload_access("$3::text::uuid");
        let predicate = if item_type == "album" {
            format!("({playable}) AND ({ownership}) AND ({filters}) AND ({visible}) AND coalesce(nullif(trim(t.album),''),'') <> ''")
        } else {
            format!("({playable}) AND ({ownership}) AND ({filters}) AND ({visible})")
        };
        let (select, order, count_sql) = if item_type == "track" {
            (
                format!("SELECT {},{TOTAL} FROM {from} WHERE {predicate}", browser_track_columns(Some(occurrence))),
                track_order,
                format!("SELECT count(*) FROM {from} WHERE {predicate}"),
            )
        } else {
            let group = if item_type == "album" { format!("{},coalesce(t.album,'')", super::playback_queue::album_artist("t.artist")) } else { super::playback_queue::album_artist("t.artist") };
            let order = match (item_type, sort) {
                (_, "newest") => "max(t.ready_at) DESC,artist,album",
                ("album", "title" | "album") => "album,artist",
                _ => "artist,album",
            };
            (
                format!("SELECT {},{TOTAL} FROM {from} WHERE {predicate} GROUP BY {group}", browser_group_columns(item_type)),
                order.to_owned(),
                format!("SELECT count(*) FROM (SELECT 1 FROM {from} WHERE {predicate} GROUP BY {group}) grouped"),
            )
        };
        let sql = format!("{select} ORDER BY {order} LIMIT $10 OFFSET $11");
        let user = user.to_string();
        let id = id.to_string();
        let rows = sqlx::query(&sql)
            .bind(&root).bind(acquired).bind(&user).bind(&id)
            .bind(&selection.filters).bind(&selection.terms).bind(&selection.prefix).bind(&selection.text).bind(selection.searching)
            .bind(size).bind(start).fetch_all(&mut *tx).await?;
        let total: i64 = match rows.first() {
            Some(row) => row.try_get("total")?,
            None if start == 0 => 0,
            None => sqlx::query_scalar(&count_sql)
                .bind(&root).bind(acquired).bind(&user).bind(&id)
                .bind(&selection.filters).bind(&selection.terms).bind(&selection.prefix).bind(&selection.text).bind(selection.searching)
                .fetch_one(&mut *tx).await?,
        };
        tx.commit().await?;
        Ok::<_, PlaylistError>((rows, total, title, source))
    })
    .await;
    let (rows, total, title, source) = match result {
        Ok(Ok(result)) => result,
        Ok(Err(PlaylistError::Missing)) => {
            return error(
                StatusCode::NOT_FOUND,
                "Playlist not found or invitation not accepted.",
            )
        }
        Ok(Err(PlaylistError::Smart)) => {
            return error(
                StatusCode::BAD_REQUEST,
                "Smart playlist catalog is not supported.",
            )
        }
        _ => return unavailable(),
    };
    let check = match source {
        PlaylistSource::Imported => {
            "SELECT EXISTS(SELECT 1 FROM playlists WHERE id=$1 AND user_id=$2)"
        }
        PlaylistSource::Fixed => {
            "SELECT EXISTS(SELECT 1 FROM music_collections c WHERE c.id=$1 AND \
             (c.rules IS NULL OR c.rules='null'::jsonb) AND \
             (c.owner_id=$2 OR EXISTS(SELECT 1 FROM music_members m WHERE m.collection_id=c.id AND m.user_id=$2 AND m.accepted) OR c.on_profile))"
        }
    };
    match timeout(
        IO_TIMEOUT,
        sqlx::query_scalar::<_, bool>(check)
            .bind(id)
            .bind(user)
            .fetch_one(&state.db),
    )
    .await
    {
        Ok(Ok(true)) => {}
        Ok(Ok(false)) => {
            return error(
                StatusCode::NOT_FOUND,
                "Playlist not found or invitation not accepted.",
            )
        }
        _ => return unavailable(),
    }
    if !(0..=9_007_199_254_740_991).contains(&total) || title.encode_utf16().count() > 1000 {
        return unavailable();
    }
    let Some(items) = catalog_items(rows, item_type, item_type == "track") else {
        return unavailable();
    };
    Json(json!({"items":items,"total":total,"start":start,"title":title})).into_response()
}

pub(super) async fn browser_catalog(
    AxumState(state): AxumState<State>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> Response {
    let message = "Approved membership required";
    let session = match browser_session(&state, &headers, message).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    match checked_playback_operation(
        &state,
        &session,
        async { Ok::<_, ()>(catalog_for(&state, query, session.user_id).await) },
        |_| unavailable(),
        message,
    )
    .await
    {
        Ok(response) => response,
        Err(response) => response,
    }
}

fn valid_browser_query(query: &str) -> bool {
    let bytes = query.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len()
                || !bytes[i + 1].is_ascii_hexdigit()
                || !bytes[i + 2].is_ascii_hexdigit()
            {
                return false;
            }
            i += 3;
        } else {
            i += 1;
        }
    }
    percent_encoding::percent_decode_str(query)
        .decode_utf8()
        .is_ok()
}

async fn catalog_for(state: &State, query: Option<String>, user_id: Uuid) -> Response {
    let query = query.as_deref().unwrap_or("");
    if query.len() > 65_536 || !valid_browser_query(query) {
        return error(StatusCode::BAD_REQUEST, "Invalid catalog request");
    }
    let pairs: Vec<(String, String)> = url::form_urlencoded::parse(query.as_bytes())
        .into_owned()
        .collect();
    {
        let mut keys = std::collections::HashSet::new();
        if pairs.iter().any(|(key, _)| !keys.insert(key)) {
            return error(StatusCode::BAD_REQUEST, "Invalid catalog request");
        }
    }
    if pairs.iter().any(|(k, _)| {
        !["type", "kind", "id", "q", "start", "size", "sort"].contains(&k.as_str())
            && !FILTER_KEYS.contains(&k.as_str())
    }) {
        return error(StatusCode::BAD_REQUEST, "Unsupported catalog filter.");
    }
    let value = |key: &str| {
        pairs
            .iter()
            .rev()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    };
    let first = |key: &str| {
        pairs
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    };
    let item_type = value("type").unwrap_or("track");
    if !["track", "artist", "album"].contains(&item_type) && item_type != "playlist" {
        return error(StatusCode::BAD_REQUEST, "Unsupported catalog type.");
    }
    if !["library", "artist", "album"].contains(&value("kind").unwrap_or("library"))
        && !["liked", "native-liked", "playlist"].contains(&value("kind").unwrap_or("library"))
    {
        return error(
            StatusCode::BAD_REQUEST,
            "Invalid or unsupported catalog collection.",
        );
    }
    let kind = first("kind").unwrap_or("library");
    let (artist, album, personal_track, playlist) = match kind {
        "liked" if first("id").is_none_or(str::is_empty) => (None, None, None, None),
        "native-liked" => {
            let id = match first("id") {
                None | Some("") => None,
                Some(id) => match queue_id(id) {
                    Some(id) => Some(id),
                    None => {
                        return error(
                            StatusCode::BAD_REQUEST,
                            "Invalid or unsupported catalog collection.",
                        )
                    }
                },
            };
            (None, None, id, None)
        }
        "playlist" => match first("id").and_then(queue_id) {
            Some(id) => (None, None, None, Some(id)),
            None => {
                return error(
                    StatusCode::BAD_REQUEST,
                    "Invalid or unsupported catalog collection.",
                )
            }
        },
        _ => match scope(kind, first("id")) {
            Some((artist, album)) => (artist, album, None, None),
            None => {
                return error(
                    StatusCode::BAD_REQUEST,
                    "Invalid or unsupported catalog collection.",
                )
            }
        },
    };
    let start = match pagination(value("start").unwrap_or("0"), 0, 1_000_000) {
        Some(v) => v,
        _ => return error(StatusCode::BAD_REQUEST, "Invalid catalog request"),
    };
    let size = match pagination(value("size").unwrap_or("100"), 1, 2000) {
        Some(v) => v,
        _ => return error(StatusCode::BAD_REQUEST, "Invalid catalog request"),
    };
    let sort = value("sort").unwrap_or("artist");
    if !["artist", "title", "album", "newest"].contains(&sort) {
        return error(StatusCode::BAD_REQUEST, "Invalid catalog request");
    }
    let mut filters = serde_json::Map::new();
    if first("q").is_some_and(|q| q.encode_utf16().count() > 100 || q.contains('\0')) {
        return error(StatusCode::BAD_REQUEST, "Invalid catalog request");
    }
    if kind == "library" && first("q").is_some_and(|q| q.chars().count() > 100 || q.contains('\0'))
    {
        return error(StatusCode::BAD_REQUEST, "Invalid catalog request");
    }
    for key in FILTER_KEYS {
        if let Some((_, text)) = pairs.iter().find(|(k, _)| k == key) {
            if text.is_empty() {
                continue;
            }
            if kind != "library" {
                return error(StatusCode::BAD_REQUEST, "Unsupported catalog filter.");
            }
            {
                let max = match *key {
                    "artist" | "album" => 200,
                    "camelotKey" => 10,
                    _ => 100,
                };
                if !["minYear", "maxYear", "minBpm", "maxBpm"].contains(key)
                    && text.encode_utf16().count() > max
                {
                    return error(StatusCode::BAD_REQUEST, "Invalid catalog filter.");
                }
            }
            let filter = if ["minYear", "maxYear", "minBpm", "maxBpm"].contains(key) {
                let Some(number) = numeric_filter(text) else {
                    return error(StatusCode::BAD_REQUEST, "Invalid catalog filter.");
                };
                Value::Number(number)
            } else {
                Value::String(text.clone())
            };
            filters.insert((*key).to_owned(), filter);
        }
    }
    let collection = playback_queue::Collection {
        kind: "library".into(),
        query: value("q").map(|q| Value::String(q.to_owned())),
        filters: Some(filters.into()),
        id: None,
        sort: None,
    };
    let selection = match playback_queue::library_selection(&collection) {
        Ok(selection) => selection,
        Err(_) => {
            return error(
                StatusCode::BAD_REQUEST,
                "Invalid catalog request or filter.",
            )
        }
    };
    if item_type == "playlist" {
        if playlist.is_some() {
            return error(
                StatusCode::BAD_REQUEST,
                "Unsupported catalog type for playlist.",
            );
        }
        return browser_playlists(state, user_id, start, size).await;
    }
    if let Some(playlist) = playlist {
        return browser_playlist(
            state,
            user_id,
            playlist,
            item_type,
            // Without one, a playlist has its own order.
            value("sort").unwrap_or(""),
            &selection,
            (start, size),
        )
        .await;
    }
    let root = state
        .music_dir
        .to_string_lossy()
        .trim_end_matches('/')
        .to_owned();
    let acquired = state
        .acquired_dir
        .as_ref()
        .and_then(|path| path.to_str())
        .map(|path| path.trim_end_matches('/'));
    let playable = playback_queue::playable();
    let filters = playback_queue::library_condition();
    let from = playback_queue::LIBRARY_FROM;
    let (scope_artist, scope_album, scope_condition) = match kind {
        "liked" => (
            Some(user_id.to_string()),
            None,
            "EXISTS(SELECT 1 FROM user_tracks u WHERE u.track_id=t.id AND u.user_id=$3::text::uuid AND u.origin='youtube') AND $4::text IS NULL".to_owned(),
        ),
        "native-liked" => (
            Some(user_id.to_string()),
            personal_track.map(|id| id.to_string()),
            "EXISTS(SELECT 1 FROM music_likes l WHERE l.track_id=t.id AND l.user_id=$3::text::uuid) AND ($4::text IS NULL OR t.id=$4::text::uuid)".to_owned(),
        ),
        _ => (
            artist.clone(),
            album.clone(),
            format!("($3::text IS NULL OR t.artist=$3 OR ($4::text IS NOT NULL AND {}={})) AND ($4::text IS NULL OR coalesce(t.album,'')=$4)",
                playback_queue::album_artist("t.artist"), playback_queue::album_artist("$3::text")),
        ),
    };
    let visible = super::local_track::upload_access("$10");
    let playable = format!("({playable}) AND ({scope_condition}) AND ({filters}) AND ({visible})");
    let predicate = if item_type == "album" {
        format!("{playable} AND coalesce(nullif(trim(album),''),'') <> ''")
    } else {
        playable
    };
    let group = match item_type {
        "artist" => super::playback_queue::album_artist("artist"),
        "album" => format!(
            "{},coalesce(album,'')",
            super::playback_queue::album_artist("artist")
        ),
        _ => String::new(),
    };
    let (select, order, count_sql) = match item_type {
        "track" => {
            let order = if !selection.terms.is_empty() {
                playback_queue::LIBRARY_ORDER
            } else {
                match sort {
                    "title" => "title,artist,album,id",
                    "album" => "album,artist,title,id",
                    "newest" => "ready_at DESC,artist,title,id",
                    _ => "artist,album,title,id",
                }
            };
            let columns = browser_track_columns(None);
            (
                format!("SELECT {columns},{TOTAL} FROM {from} WHERE {predicate}"),
                order,
                format!("SELECT count(*) FROM {from} WHERE {predicate}"),
            )
        }
        _ => {
            let order = match (item_type, sort) {
                (_, "newest") => "max(ready_at) DESC,artist,album",
                ("album", "title" | "album") => "album,artist",
                _ => "artist,album",
            };
            let columns = browser_group_columns(item_type);
            (format!("SELECT {columns},{TOTAL} FROM {from} WHERE {predicate} GROUP BY {group}"),
             order, format!("SELECT count(*) FROM (SELECT 1 FROM {from} WHERE {predicate} GROUP BY {group}) grouped"))
        }
    };
    let sql = format!("{select} ORDER BY {order} LIMIT $11 OFFSET $12");
    let result = timeout(IO_TIMEOUT, async {
        let mut tx = state.db.begin().await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY").execute(&mut *tx).await?;
        sqlx::query("SET LOCAL statement_timeout = '20s'").execute(&mut *tx).await?;
        let rows = sqlx::query(&sql).bind(&root).bind(acquired).bind(&scope_artist).bind(&scope_album)
            .bind(&selection.filters).bind(&selection.terms).bind(&selection.prefix).bind(&selection.text).bind(selection.searching)
            .bind(user_id).bind(size).bind(start).fetch_all(&mut *tx).await?;
        let total: i64 = match rows.first() {
            Some(row) => row.try_get("total")?,
            None if start == 0 => 0,
            None => sqlx::query_scalar(&count_sql).bind(&root).bind(acquired).bind(&scope_artist).bind(&scope_album)
                .bind(&selection.filters).bind(&selection.terms).bind(&selection.prefix).bind(&selection.text).bind(selection.searching)
                .bind(user_id)
                .fetch_one(&mut *tx).await?,
        };
        let profile = if kind == "artist" && item_type != "track" {
            let profile_sql =
                "SELECT CASE WHEN octet_length(status)<=100 THEN status END AS status,\
                 CASE WHEN octet_length(musicbrainz_artist_id)<=36 THEN musicbrainz_artist_id END AS musicbrainz_artist_id,\
                 CASE WHEN octet_length(profile::text)<=65536 THEN profile::text END AS profile,fetched_at \
                 FROM artist_metadata WHERE artist_name=$1";
            let row = sqlx::query(profile_sql)
                .bind(&artist).fetch_optional(&mut *tx).await?;
            Some(row.as_ref().map(browser_artist_profile))
        } else { None };
        tx.commit().await?;
        Ok::<_,sqlx::Error>((rows,total,profile))
    }).await;
    let (rows, total, profile) = match result {
        Ok(Ok(v)) => v,
        _ => return unavailable(),
    };
    if !(0..=9_007_199_254_740_991).contains(&total) {
        return unavailable();
    }
    let Some(items) = catalog_items(rows, item_type, false) else {
        return unavailable();
    };
    let mut page = json!({"items":items,"total":total,"start":start});
    if kind == "artist" {
        page["title"] = artist.unwrap_or_default().into();
    }
    if kind == "album" {
        let title = album.unwrap_or_default();
        page["title"] = if title.is_empty() {
            "Unknown album".into()
        } else {
            title.into()
        };
    }
    if let Some(profile) = profile {
        page["artistProfile"] = json!(profile);
    }
    Json(page).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn canonical_scopes() {
        let artist = "Bj\u{f6}rk & Co";
        assert_eq!(
            scope("artist", Some(&artist_id(artist))),
            Some((Some(artist.into()), None))
        );
        assert_eq!(
            scope("album", Some(&album_id(artist, "First"))),
            Some((Some(artist.into()), Some("First".into())))
        );
        assert!(scope("artist", Some("ar_")).is_none());
        assert!(scope("album", Some("al_WyJhIiwgImIiXQ")).is_none());
        assert!(scope("artist", Some(&format!("{}=", artist_id(artist)))).is_none());
    }

    #[tokio::test]
    async fn every_page_counts_all_its_songs_and_odd_files_or_tempos_stay_out() -> anyhow::Result<()> {
        let (scratch, _postgres, pool) = crate::analysis_read::tests::isolated_database().await?;
        let state = crate::analysis_read::tests::state(pool.clone(), &scratch.0);
        let folder = scratch.0.join("acquired");
        for (file, artist, bpm) in [
            ("a/1.mp3", "A", "120"),
            ("a.b/2.MP3", "A", "\"1.2e2\""),
            (".mp3", "B", "\"fast\""),
            ("a..opus", "C", "null"),
            ("mp3", "D", "120"),
            ("a.mp3/x", "D", "120"),
            ("x.", "D", "120"),
            ("x.txt", "D", "120"),
        ] {
            sqlx::query("WITH t AS (INSERT INTO tracks(title,artist,album,stage,file_path) VALUES($1,$2,'Album','ready',$3) RETURNING id) \
                 INSERT INTO track_analysis(track_id,result) SELECT id,jsonb_build_object('tempo',jsonb_build_object('bpm',$4::jsonb)) FROM t")
                .bind(file).bind(artist).bind(format!("{}/{file}", folder.display())).bind(bpm).execute(&pool).await?;
        }
        for (query, items, total) in [
            ("size=3", 3, 4),
            ("size=3&start=3", 1, 4),
            ("start=9", 0, 4),
            ("type=artist&size=2", 2, 3),
            ("type=album&start=9", 0, 3),
            ("minBpm=119&maxBpm=121&size=1", 1, 2),
            ("genre=none", 0, 0),
        ] {
            let response = catalog_for(&state, Some(query.into()), Uuid::nil()).await;
            let page: Value = serde_json::from_slice(&axum::body::to_bytes(response.into_body(), 100_000).await?)?;
            assert_eq!((page["items"].as_array().unwrap().len(), page["total"].as_i64()), (items, Some(total)), "{query}");
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "catalog_contract_tests.rs"]
mod contract_tests;
