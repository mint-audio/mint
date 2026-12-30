//! Native playlist storage. Authentication and request-size limits belong to the caller.
use chrono::{DateTime, SecondsFormat, Utc};
use futures_util::TryStreamExt;
use serde_json::{json, Map, Value};
use sqlx::{postgres::PgRow, PgPool, Postgres, Row, Transaction};
use std::{collections::HashSet, time::Duration};
use tokio::time::timeout;
use uuid::Uuid;

use super::{happened::{self, Happened}, song_sort::{entry_order, SongSort}};

const DEADLINE: Duration = Duration::from_secs(30);
const MAX_ENTRIES: usize = 5000;
const MAX_COLLABORATORS: usize = 1000;
const MAX_TEXT: usize = 16_384;
const MAX_DETAIL_TEXT: usize = 8 * 1024 * 1024;

#[derive(Debug)]
pub struct CollectionError {
    pub status: u16,
    pub message: &'static str,
}
impl std::fmt::Display for CollectionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message)
    }
}
impl std::error::Error for CollectionError {}
impl From<sqlx::Error> for CollectionError {
    fn from(_: sqlx::Error) -> Self {
        error(503, "Playlist storage unavailable.")
    }
}
fn error(status: u16, message: &'static str) -> CollectionError {
    CollectionError { status, message }
}
fn invalid() -> CollectionError {
    error(400, "Invalid or unsupported playlist request.")
}
fn missing() -> CollectionError {
    error(404, "Playlist not found or invitation not accepted.")
}
fn unavailable_data() -> CollectionError {
    error(503, "Playlist data exceeds supported limits or is invalid.")
}
async fn limits(tx: &mut Transaction<'_, Postgres>) -> Result<(), CollectionError> {
    sqlx::query("SET LOCAL statement_timeout = '25s'")
        .execute(&mut **tx)
        .await?;
    sqlx::query("SET LOCAL lock_timeout = '3s'")
        .execute(&mut **tx)
        .await?;
    Ok(())
}
fn add_text(total: &mut usize, text: Option<&str>) -> Result<(), CollectionError> {
    let len = text.map_or(0, str::len);
    if len > MAX_TEXT || total.saturating_add(len) > MAX_DETAIL_TEXT {
        return Err(unavailable_data());
    }
    *total += len;
    Ok(())
}
fn object(input: &Value) -> Result<&Map<String, Value>, CollectionError> {
    input.as_object().ok_or_else(invalid)
}
fn fields(input: &Map<String, Value>, allowed: &[&str]) -> Result<(), CollectionError> {
    if input.keys().any(|key| !allowed.contains(&key.as_str())) {
        return Err(invalid());
    }
    Ok(())
}
fn string<'a>(input: &'a Map<String, Value>, key: &str) -> Result<&'a str, CollectionError> {
    input.get(key).and_then(Value::as_str).ok_or_else(invalid)
}
fn text_length(s: &str) -> usize {
    s.encode_utf16().count()
}
fn title(s: &str) -> Result<String, CollectionError> {
    let value = s.trim();
    if value.is_empty() || text_length(value) > 200 {
        return Err(invalid());
    }
    Ok(value.to_owned())
}
fn description(s: &str) -> Result<String, CollectionError> {
    if text_length(s) > 2000 {
        return Err(invalid());
    }
    Ok(s.to_owned())
}
fn uuid(value: &Value) -> Result<Uuid, CollectionError> {
    let s = value.as_str().ok_or_else(invalid)?;
    let id = Uuid::parse_str(s).map_err(|_| invalid())?;
    if !id.hyphenated().to_string().eq_ignore_ascii_case(s) {
        return Err(invalid());
    }
    Ok(id)
}
fn ids(value: &Value, min: usize, max: usize) -> Result<Vec<Uuid>, CollectionError> {
    let values = value.as_array().ok_or_else(invalid)?;
    if values.len() < min || values.len() > max {
        return Err(invalid());
    }
    values.iter().map(uuid).collect()
}
fn date(row: &PgRow, field: &str) -> Result<String, CollectionError> {
    Ok(row
        .try_get::<DateTime<Utc>, _>(field)?
        .to_rfc3339_opts(SecondsFormat::Millis, true))
}
fn record(row: &PgRow) -> Result<Value, CollectionError> {
    if row.get::<bool, _>("oversized") || row.get::<bool, _>("rules_oversized") {
        return Err(unavailable_data());
    }
    let rules: Option<String> = row.try_get("rules")?;
    let rules: Value = match rules {
        Some(r) => {
            serde_json::from_str(&r).map_err(|_| error(503, "Playlist storage unavailable."))?
        }
        None => Value::Null,
    };
    Ok(
        json!({"id":row.get::<Uuid,_>("id"), "ownerId":row.get::<Uuid,_>("owner_id"),
        "title":row.get::<String,_>("title"), "description":row.get::<String,_>("description"),
        "artworkUrl":row.get::<Option<String>,_>("artwork_url"), "rules":rules,
        "revision":row.get::<i32,_>("revision"), "createdAt":date(row,"created_at")?, "updatedAt":date(row,"updated_at")?}),
    )
}
// Never transfer unbounded legacy text or rule JSON from PostgreSQL.
const RECORD: &str = "id,owner_id,on_profile,\
    CASE WHEN octet_length(title)<=16384 THEN title END AS title,\
    CASE WHEN octet_length(description)<=16384 THEN description END AS description,\
    CASE WHEN octet_length(artwork_url)<=16384 THEN artwork_url END AS artwork_url,\
    (octet_length(title)>16384 OR octet_length(description)>16384 OR coalesce(octet_length(artwork_url)>16384,false)) AS oversized,\
    (rules IS NOT NULL AND rules <> 'null'::jsonb) AS smart,\
    coalesce(octet_length(rules::text)>8192,false) AS rules_oversized,\
    CASE WHEN rules IS NOT NULL AND rules <> 'null'::jsonb AND octet_length(rules::text)<=8192 THEN rules::text END AS rules,\
    revision,created_at,updated_at";
async fn access(
    tx: &mut Transaction<'_, Postgres>,
    user: Uuid,
    id: Uuid,
    lock: bool,
) -> Result<(PgRow, &'static str), CollectionError> {
    let query = format!(
        "SELECT {RECORD} FROM music_collections WHERE id=$1{}",
        if lock { " FOR UPDATE" } else { "" }
    );
    let row = sqlx::query(&query)
        .bind(id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or_else(missing)?;
    if row.get::<Uuid, _>("owner_id") == user {
        return Ok((row, "owner"));
    }
    let can_edit: Option<bool> = sqlx::query_scalar(
        "SELECT can_edit FROM music_members WHERE collection_id=$1 AND user_id=$2 AND accepted",
    )
    .bind(id)
    .bind(user)
    .fetch_optional(&mut **tx)
    .await?;
    match can_edit {
        Some(can_edit) => Ok((row, member_role(can_edit))),
        // Anyone may open and play a public playlist. The rules of a smart one are its owner's own.
        None if row.get::<bool, _>("on_profile") && !row.get::<bool, _>("smart") => Ok((row, "viewer")),
        None => Err(missing()),
    }
}
pub(super) fn member_role(can_edit: bool) -> &'static str {
    if can_edit {
        "editor"
    } else {
        "viewer"
    }
}
async fn validate_tracks(
    tx: &mut Transaction<'_, Postgres>,
    user: Uuid,
    ids: &[Uuid],
) -> Result<(), CollectionError> {
    let unique: HashSet<_> = ids.iter().copied().collect();
    let found: i64 = sqlx::query_scalar(&format!(
        "SELECT count(*) FROM tracks t WHERE t.id=ANY($1) AND {}",
        super::local_track::upload_access("$2")
    ))
    .bind(ids)
    .bind(user)
    .fetch_one(&mut **tx)
    .await?;
    if found != unique.len() as i64 {
        return Err(error(
            400,
            "One or more songs no longer exist. Reload and try again.",
        ));
    }
    Ok(())
}
/// With `skipMissing`, songs that are gone or private to someone else are left out instead of refused.
async fn chosen_tracks(
    tx: &mut Transaction<'_, Postgres>,
    user: Uuid,
    ids: Vec<Uuid>,
    skip_missing: bool,
) -> Result<Vec<Uuid>, CollectionError> {
    if !skip_missing {
        validate_tracks(tx, user, &ids).await?;
        return Ok(ids);
    }
    let found: HashSet<Uuid> = sqlx::query_scalar(&format!(
        "SELECT t.id FROM tracks t WHERE t.id=ANY($1) AND {}",
        super::local_track::upload_access("$2")
    ))
    .bind(&ids)
    .bind(user)
    .fetch_all(&mut **tx)
    .await?
    .into_iter()
    .collect();
    Ok(ids.into_iter().filter(|id| found.contains(id)).collect())
}
fn skip_missing(input: &Map<String, Value>) -> Result<bool, CollectionError> {
    input.get("skipMissing").map_or(Ok(false), |value| value.as_bool().ok_or_else(invalid))
}
async fn insert_tracks(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
    ids: &[Uuid],
    start: i32,
) -> Result<(), CollectionError> {
    sqlx::query("INSERT INTO music_entries(collection_id,track_id,position) SELECT $1, track_id, ($3::bigint + ord - 1)::int FROM unnest($2::uuid[]) WITH ORDINALITY AS x(track_id,ord)")
        .bind(id).bind(ids).bind(start).execute(&mut **tx).await?;
    Ok(())
}

/// Returns collection detail for an owner or accepted member.
pub async fn collection_detail(
    pool: &PgPool,
    user: Uuid,
    id: Uuid,
) -> Result<Value, CollectionError> {
    collection_detail_page(pool, user, id, None, None).await
}
/// With `page`, returns 100 entries starting at `page * 100` plus the full entry count and duration.
/// `sort` only changes how they are listed; a smart playlist keeps the order its rules give.
pub async fn collection_detail_page(
    pool: &PgPool,
    user: Uuid,
    id: Uuid,
    page: Option<i64>,
    sort: Option<SongSort>,
) -> Result<Value, CollectionError> {
    timeout(
        DEADLINE,
        collection_detail_inner(pool, user, id, page, sort),
    )
    .await
    .map_err(|_| error(503, "Playlist storage unavailable."))?
}
async fn collection_detail_inner(
    pool: &PgPool,
    user: Uuid,
    id: Uuid,
    page: Option<i64>,
    sort: Option<SongSort>,
) -> Result<Value, CollectionError> {
    let mut tx = pool.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .execute(&mut *tx)
        .await?;
    limits(&mut tx).await?;
    let (row, role) = access(&mut tx, user, id, false).await?;
    let mut result = record(&row)?;
    let smart = if !result["rules"].is_null() {
        Some(
            super::playback_queue::smart_selection(result["rules"].clone())
                .map_err(|_| error(400, "Invalid or unsupported smart playlist rules."))?,
        )
    } else {
        None
    };
    let owner = role == "owner";
    let mut total = 0;
    for key in ["title", "description", "artworkUrl"] {
        add_text(&mut total, result[key].as_str())?;
    }
    let mut entries = Vec::new();
    let mut totals = None;
    let mut has_more = false;
    {
        let limit = match page {
            Some(p) => format!("LIMIT 101 OFFSET {}", p.clamp(0, 100_000) * 100),
            None => "LIMIT 5001".to_owned(),
        };
        let from = if let Some(selection) = &smart {
            // Queue selection uses $5–$8; detail has no queue parameters.
            selection
                .source()
                .replace("$5", "$1")
                .replace("$6", "$2")
                .replace("$7", "$3")
                .replace("$8", "$4")
        } else {
            "music_entries e JOIN tracks t ON t.id=e.track_id".to_owned()
        };
        let (entry, position, condition, ordering) = if smart.is_some() {
            (
                "t.id",
                "(t.smart_position-1)::int",
                "true",
                "t.smart_position".to_owned(),
            )
        } else {
            (
                "e.id",
                "e.position",
                "e.collection_id=$1",
                entry_order(sort),
            )
        };
        let visible = super::local_track::upload_access(if smart.is_some() { "$1" } else { "$2" });
        let sql = format!("SELECT {entry} AS entry_id,{position} AS position,t.id,\
        CASE WHEN octet_length(t.title)<=16384 THEN t.title END AS title,\
        CASE WHEN octet_length(t.artist)<=16384 THEN t.artist END AS artist,\
        CASE WHEN octet_length(t.album)<=16384 THEN t.album END AS album,\
        CASE WHEN octet_length(t.detail)<=16384 THEN t.detail END AS detail,\
        CASE WHEN octet_length(t.youtube_video_id)<=16384 THEN t.youtube_video_id END AS youtube_video_id,coalesce(t.explicit,false) AS explicit,\
        (octet_length(t.title)>16384 OR octet_length(t.artist)>16384 OR coalesce(octet_length(t.album)>16384,false) OR coalesce(octet_length(t.detail)>16384,false) OR coalesce(octet_length(t.youtube_video_id)>16384,false)) AS oversized,\
        t.year,t.duration_sec,t.stage::text AS stage,t.progress,t.source::text AS source,t.updated_at,\
        (coalesce(t.existing_library_key,'') <> '' OR coalesce(t.artwork_url,'') <> '' OR coalesce(t.youtube_video_id,'') <> '' OR coalesce(t.mb_release_group_id,'') <> '') AS has_art \
        FROM {from} WHERE {condition} AND {visible} ORDER BY {ordering} {limit}");
        if page.is_some() {
            let count_sql = format!("SELECT count(*) AS n,coalesce(sum(t.duration_sec),0)::bigint AS seconds FROM {from} WHERE {condition} AND {visible}");
            let count = sqlx::query(&count_sql);
            let count = if let Some(selection) = &smart {
                count
                    .bind(user)
                    .bind(id)
                    .bind(&selection.filters)
                    .bind(&result["rules"])
            } else {
                count.bind(id).bind(user)
            };
            let row = count.fetch_one(&mut *tx).await?;
            totals = Some((row.get::<i64, _>("n"), row.get::<i64, _>("seconds")));
        }
        let query = sqlx::query(&sql);
        let query = if let Some(selection) = &smart {
            query
                .bind(user)
                .bind(id)
                .bind(&selection.filters)
                .bind(&result["rules"])
        } else {
            query.bind(id).bind(user)
        };
        let mut rows = query.fetch(&mut *tx);
        while let Some(r) = rows.try_next().await? {
            if page.is_some() && entries.len() == 100 {
                has_more = true;
                break;
            }
            if (page.is_none() && entries.len() == MAX_ENTRIES)
                || r.get::<bool, _>("oversized")
                || !r.get::<f32, _>("progress").is_finite()
            {
                return Err(unavailable_data());
            }
            for key in ["title", "artist", "album", "detail", "youtube_video_id"] {
                add_text(&mut total, r.get::<Option<&str>, _>(key))?;
            }
            let track_id: Uuid = r.get("id");
            entries.push(json!({"entryId":r.get::<Uuid,_>("entry_id"),"position":r.get::<i32,_>("position"),"track":{
            "id":track_id,"title":r.get::<String,_>("title"),"artist":r.get::<String,_>("artist"),"album":r.get::<Option<String>,_>("album"),
            "year":r.get::<Option<i32>,_>("year"),"durationSec":r.get::<Option<i32>,_>("duration_sec"),"stage":r.get::<String,_>("stage"),
            "progress":f64::from(r.get::<f32,_>("progress")),"detail":r.get::<Option<String>,_>("detail"),"source":r.get::<Option<String>,_>("source"),
            "artworkUrl":if r.get::<bool,_>("has_art") { format!("/api/artwork/{track_id}") } else { String::new() },
            "youtubeVideoId":r.get::<Option<String>,_>("youtube_video_id"),"explicit":r.get::<bool,_>("explicit"),"updatedAt":date(&r,"updated_at")?}}));
        }
    }
    let collaborators = if owner {
        let mut result = Vec::new();
        let mut rows = sqlx::query("SELECT m.user_id,m.accepted,m.can_edit,\
            CASE WHEN octet_length(u.name)<=16384 THEN u.name END AS name,\
            CASE WHEN octet_length(u.email)<=16384 THEN u.email END AS email,\
            (octet_length(u.name)>16384 OR octet_length(u.email)>16384) AS oversized \
            FROM music_members m JOIN users u ON u.id=m.user_id WHERE m.collection_id=$1 ORDER BY m.user_id LIMIT 1001")
            .bind(id).fetch(&mut *tx);
        while let Some(r) = rows.try_next().await? {
            if result.len() == MAX_COLLABORATORS || r.get::<bool, _>("oversized") {
                return Err(unavailable_data());
            }
            add_text(&mut total, r.get::<Option<&str>, _>("name"))?;
            add_text(&mut total, r.get::<Option<&str>, _>("email"))?;
            result.push(json!({"userId":r.get::<Uuid,_>("user_id"),"accepted":r.get::<bool,_>("accepted"),"canEdit":r.get::<bool,_>("can_edit"),"name":r.get::<String,_>("name"),"email":r.get::<String,_>("email")}));
        }
        result
    } else {
        vec![]
    };
    let owner_name = sqlx::query_scalar::<_, Option<String>>(
        "SELECT CASE WHEN octet_length(name)<=16384 THEN name END FROM users WHERE id=$1",
    )
    .bind(row.get::<Uuid, _>("owner_id"))
    .fetch_optional(&mut *tx)
    .await?
    .flatten()
    .unwrap_or_default();
    add_text(&mut total, Some(&owner_name))?;
    let mut members = Vec::new();
    {
        let mut rows = sqlx::query(
            "SELECT m.user_id,m.can_edit,\
            CASE WHEN octet_length(u.name)<=16384 THEN u.name END AS name \
            FROM music_members m JOIN users u ON u.id=m.user_id \
            WHERE m.collection_id=$1 AND m.accepted ORDER BY lower(u.name),m.user_id LIMIT 1001",
        )
        .bind(id)
        .fetch(&mut *tx);
        while let Some(r) = rows.try_next().await? {
            let name = r.get::<Option<String>, _>("name");
            if members.len() == MAX_COLLABORATORS || name.is_none() {
                return Err(unavailable_data());
            }
            add_text(&mut total, name.as_deref())?;
            members.push(json!({"userId":r.get::<Uuid,_>("user_id"),"name":name,"canEdit":r.get::<bool,_>("can_edit")}));
        }
    }
    let obj = result.as_object_mut().expect("record is object");
    obj.insert("ownerName".into(), json!(owner_name));
    // False for someone who only found it, as a public playlist.
    let saved = owner || members.iter().any(|member| member["userId"] == json!(user));
    obj.insert("saved".into(), json!(saved));
    obj.insert("onProfile".into(), json!(row.get::<bool, _>("on_profile")));
    if saved {
        let place: Option<(bool, Option<Uuid>)> =
            sqlx::query_as("SELECT pinned,folder_id FROM music_organization WHERE collection_id=$1 AND user_id=$2").bind(id).bind(user).fetch_optional(&mut *tx).await?;
        let (pinned, folder) = place.unwrap_or_default();
        obj.insert("pinned".into(), json!(pinned));
        obj.insert("folderId".into(), json!(folder));
    }
    obj.insert("members".into(), json!(members));
    obj.insert("role".into(), json!(role));
    obj.insert("entries".into(), json!(entries));
    if let Some((count, seconds)) = totals {
        obj.insert("entryTotal".into(), json!(count));
        obj.insert("durationTotal".into(), json!(seconds));
        obj.insert("hasMore".into(), json!(has_more));
    }
    obj.insert("collaborators".into(), json!(collaborators));
    if owner && smart.is_none() {
        let share: Option<(String, bool)> = sqlx::query_as(
            "SELECT share_code,share_edit FROM music_collections WHERE id=$1 AND share_code IS NOT NULL",
        )
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
        obj.insert(
            "share".into(),
            share.map_or(Value::Null, |(code, edit)| json!({"code":code,"canEdit":edit})),
        );
    }
    tx.commit().await?;
    Ok(result)
}

/// Creates a fixed or smart playlist; imports are handled separately.
#[allow(dead_code)]
pub async fn create_collection(
    pool: &PgPool,
    user: Uuid,
    input: Value,
) -> Result<Value, CollectionError> {
    timeout(DEADLINE, async {
        let mut tx = pool.begin().await?;
        let result = create_collection_in(&mut tx, user, input).await?;
        tx.commit().await?;
        Ok(result)
    })
    .await
    .map_err(|_| error(503, "Playlist storage unavailable."))?
}

/// Uses the caller's transaction and locks; the caller must roll back on every
/// error or cancellation, and enforce a deadline around the complete transaction.
pub async fn create_collection_in(
    tx: &mut Transaction<'_, Postgres>,
    user: Uuid,
    input: Value,
) -> Result<Value, CollectionError> {
    let input = object(&input)?;
    fields(
        input,
        &[
            "title",
            "description",
            "trackIds",
            "rules",
            "skipMissing",
            "sourcePlaylistId",
            "sourceCollectionId",
            "shown",
        ],
    )?;
    // Every member can open a new playlist, unless whoever makes it says otherwise.
    let shown = input.get("shown").map_or(Ok(true), |shown| shown.as_bool().ok_or_else(invalid))?;
    if input.contains_key("sourcePlaylistId") || input.contains_key("sourceCollectionId") {
        return Err(invalid());
    }
    let title = title(string(input, "title")?)?;
    let description = match input.get("description") {
        Some(v) => description(v.as_str().ok_or_else(invalid)?)?,
        None => String::new(),
    };
    let tracks = match input.get("trackIds") {
        Some(v) => ids(v, 0, 1000)?,
        None => vec![],
    };
    let rules = input.get("rules").filter(|v| !v.is_null());
    if let Some(rules) = rules {
        if !tracks.is_empty() {
            return Err(invalid());
        }
        super::playback_queue::smart_selection(rules.clone())
            .map_err(|_| error(400, "Invalid or unsupported smart playlist rules."))?;
    }
    let skip = skip_missing(input)?;
    limits(tx).await?;
    let tracks = chosen_tracks(tx, user, tracks, skip).await?;
    let row = sqlx::query(&format!("INSERT INTO music_collections(owner_id,title,description,rules,on_profile) VALUES($1,$2,$3,$4,$5) RETURNING {RECORD}"))
        .bind(user).bind(title).bind(description).bind(rules).bind(shown).fetch_one(&mut **tx).await?;
    insert_tracks(tx, row.get("id"), &tracks, 0).await?;
    happened::note(Happened::Made { user, playlist: row.get("id") });
    record(&row)
}

/// Browser copies are new private fixed playlists, never edits to their source.
pub async fn create_browser_collection_in(
    tx: &mut Transaction<'_, Postgres>,
    user: Uuid,
    input: Value,
) -> Result<Value, CollectionError> {
    let data = object(&input)?;
    if !["sourceCollectionId", "sourcePlaylistId", "sourceQueueId"]
        .iter()
        .any(|key| data.contains_key(*key))
    {
        return create_collection_in(tx, user, input).await;
    }
    fields(
        data,
        &[
            "title",
            "description",
            "trackIds",
            "rules",
            "sourcePlaylistId",
            "sourceCollectionId",
            "sourceQueueId",
        ],
    )?;
    if data.get("rules").is_some_and(|value| !value.is_null()) {
        return Err(error(400, "Smart playlists are not supported."));
    }
    let title = title(string(data, "title")?)?;
    let description = match data.get("description") {
        Some(value) => description(value.as_str().ok_or_else(invalid)?)?,
        None => String::new(),
    };
    if let Some(value) = data.get("trackIds") {
        ids(value, 0, 1000)?;
    }
    let source_collection = data.get("sourceCollectionId").map(uuid).transpose()?;
    let source_playlist = data.get("sourcePlaylistId").map(uuid).transpose()?;
    let source_queue = data.get("sourceQueueId").map(uuid).transpose()?;
    limits(tx).await?;
    let mut tracks = Vec::new();
    if let Some(source) = source_collection {
        let (row, _) = access(tx, user, source, true).await?;
        if row.get::<bool, _>("smart") {
            return Err(error(400, "Copying smart playlists is not supported."));
        }
        tracks = sqlx::query_scalar(&format!(
            "SELECT e.track_id FROM music_entries e JOIN tracks t ON t.id=e.track_id WHERE e.collection_id=$1 AND {} ORDER BY e.position,e.id LIMIT 50001", super::local_track::upload_access("$2")
        ))
        .bind(source)
        .bind(user)
        .fetch_all(&mut **tx)
        .await?;
    }
    if let Some(source) = source_playlist {
        let owned = sqlx::query_scalar::<_, Uuid>(
            "SELECT id FROM playlists WHERE id=$1 AND user_id=$2 FOR SHARE",
        )
        .bind(source)
        .bind(user)
        .fetch_optional(&mut **tx)
        .await?;
        if owned.is_none() {
            return Err(error(404, "Source playlist not found."));
        }
        tracks = sqlx::query_scalar(&format!(
            "SELECT e.track_id FROM playlist_tracks e JOIN tracks t ON t.id=e.track_id WHERE e.playlist_id=$1 AND {} ORDER BY e.position,e.track_id LIMIT 50001", super::local_track::upload_access("$2")
        ))
        .bind(source)
        .bind(user)
        .fetch_all(&mut **tx)
        .await?;
    }
    if let Some(source) = source_queue {
        let owned = sqlx::query_scalar::<_, Uuid>(
            "SELECT id FROM playback_queues WHERE id=$1 AND user_id=$2 AND expires_at > now() FOR SHARE",
        )
        .bind(source)
        .bind(user)
        .fetch_optional(&mut **tx)
        .await?;
        if owned.is_none() {
            return Err(error(404, "This queue is no longer available. Play it again first."));
        }
        tracks = sqlx::query_scalar(&format!(
            "SELECT e.track_id FROM playback_queue_entries e JOIN tracks t ON t.id=e.track_id WHERE e.queue_id=$1 AND {} ORDER BY e.position,e.id LIMIT 50001", super::local_track::upload_access("$2")
        ))
        .bind(source)
        .bind(user)
        .fetch_all(&mut **tx)
        .await?;
    }
    if tracks.len() > 50_000 {
        return Err(error(
            400,
            "Mint playlists support up to 50,000 entries. Copy a smaller selection.",
        ));
    }
    let row = sqlx::query(&format!("INSERT INTO music_collections(owner_id,title,description) VALUES($1,$2,$3) RETURNING {RECORD}"))
        .bind(user).bind(title).bind(description).fetch_one(&mut **tx).await?;
    insert_tracks(tx, row.get("id"), &tracks, 0).await?;
    happened::note(Happened::Made { user, playlist: row.get("id") });
    record(&row)
}

fn member_email(email: &str) -> bool {
    if email.len() > 320 || !email.is_ascii() {
        return false;
    }
    let Some((local, domain)) = email.split_once('@') else {
        return false;
    };
    let local_char = |c: u8| c.is_ascii_alphanumeric() || b"_'+-".contains(&c);
    if local.is_empty()
        || !local
            .split('.')
            .all(|part| !part.is_empty() && part.bytes().all(local_char))
        || !local
            .as_bytes()
            .last()
            .is_some_and(|c| c.is_ascii_alphanumeric() || b"_+-".contains(c))
    {
        return false;
    }
    let mut labels: Vec<_> = domain.split('.').collect();
    let Some(tld) = labels.pop() else {
        return false;
    };
    !labels.is_empty()
        && tld.len() >= 2
        && tld.bytes().all(|c| c.is_ascii_alphabetic())
        && labels.iter().all(|label| {
            !label.is_empty()
                && label.as_bytes()[0].is_ascii_alphanumeric()
                && label
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        })
}

/// Owner-only membership edits use the same playlist row and revision fence as fixed edits.
pub async fn mutate_browser_collection_in(
    tx: &mut Transaction<'_, Postgres>,
    user: Uuid,
    id: Uuid,
    input: Value,
) -> Result<Value, CollectionError> {
    let data = object(&input)?;
    let action = string(data, "action")?;
    if action == "leave" {
        fields(data, &["action"])?;
        return leave_collection_in(tx, user, id).await;
    }
    if action == "save" {
        fields(data, &["action"])?;
        return save_shown_in(tx, user, id).await;
    }
    if action == "profile" {
        fields(data, &["action", "shown"])?;
        let shown = data.get("shown").and_then(Value::as_bool).ok_or_else(invalid)?;
        return show_in(tx, user, id, shown).await;
    }
    if !matches!(action, "invite" | "revoke" | "role" | "share") {
        return mutate_collection_in(tx, user, id, input).await;
    }
    let allowed: &[&str] = if action == "invite" && data.contains_key("userId") {
        &["action", "revision", "userId"]
    } else if action == "invite" {
        &["action", "revision", "email"]
    } else if action == "role" {
        &["action", "revision", "userId", "access"]
    } else if action == "share" {
        &["action", "revision", "access"]
    } else {
        &["action", "revision", "userId"]
    };
    fields(data, allowed)?;
    let revision = data
        .get("revision")
        .and_then(Value::as_i64)
        .filter(|value| *value > 0 && *value <= i64::from(i32::MAX))
        .ok_or_else(invalid)? as i32;
    let next = revision.checked_add(1).ok_or_else(invalid)?;
    let invite_user = if action == "invite" && data.contains_key("userId") {
        Some(uuid(data.get("userId").ok_or_else(invalid)?)?)
    } else {
        None
    };
    let email = if action == "invite" && invite_user.is_none() {
        let value = string(data, "email")?;
        if !member_email(value) {
            return Err(invalid());
        }
        Some(value)
    } else {
        None
    };
    // None stops the link.
    let can_edit = match (action, data.get("access").and_then(Value::as_str)) {
        ("invite" | "revoke", _) | ("share", Some("off")) => None,
        (_, Some("listen")) => Some(false),
        (_, Some("edit")) => Some(true),
        _ => return Err(invalid()),
    };
    let member = if matches!(action, "revoke" | "role") {
        Some(uuid(data.get("userId").ok_or_else(invalid)?)?)
    } else {
        None
    };
    limits(tx).await?;
    let (row, role) = access(tx, user, id, true).await?;
    if role != "owner" {
        return Err(error(
            403,
            "Only the owner can manage access or delete this playlist.",
        ));
    }
    if row.get::<i32, _>("revision") != revision {
        return Err(error(
            409,
            "This playlist changed in another session. Reload it before saving your changes.",
        ));
    }
    if matches!(action, "role" | "share") && row.get::<bool, _>("smart") {
        return Err(error(400, "Smart playlists can't be shared with a link."));
    }
    if action == "share" {
        // Changing what the link allows keeps the link; only turning it off and on makes a new one.
        sqlx::query("UPDATE music_collections SET share_edit=coalesce($2,false),share_code=CASE WHEN $2 IS NULL THEN NULL ELSE coalesce(share_code,$3) END WHERE id=$1")
            .bind(id)
            .bind(can_edit)
            .bind(super::blends::new_code(SHARE_CODE_LEN))
            .execute(&mut **tx)
            .await?;
    } else if action == "role" {
        let changed = sqlx::query("UPDATE music_members SET can_edit=$3 WHERE collection_id=$1 AND user_id=$2")
            .bind(id)
            .bind(member)
            .bind(can_edit)
            .execute(&mut **tx)
            .await?;
        if changed.rows_affected() == 0 {
            return Err(error(404, "That person is no longer on this playlist."));
        }
        if can_edit == Some(false) {
            replace_share_code(tx, id, true).await?;
        }
    } else if action == "invite" {
        let invitee = if let Some(invite_user) = invite_user {
            sqlx::query_scalar::<_, Uuid>(
                "SELECT id FROM users WHERE id=$1 AND status='active' LIMIT 1",
            )
            .bind(invite_user)
            .fetch_optional(&mut **tx)
            .await?
        } else {
            sqlx::query_scalar::<_, Uuid>(
                "SELECT id FROM users WHERE lower(email)=lower($1) AND status='active' LIMIT 1",
            )
            .bind(email)
            .fetch_optional(&mut **tx)
            .await?
        };
        let Some(invitee) = invitee.filter(|invitee| *invitee != user) else {
            return Err(error(
                400,
                if invite_user.is_some() {
                    "Choose another approved Mint member."
                } else {
                    "Enter another approved Mint member's email."
                },
            ));
        };
        let invited = sqlx::query(
            "INSERT INTO music_members(collection_id,user_id) VALUES($1,$2) ON CONFLICT DO NOTHING",
        )
        .bind(id)
        .bind(invitee)
        .execute(&mut **tx)
        .await?;
        if invited.rows_affected() > 0 {
            happened::note(Happened::Shared { user, playlist: id, with: invitee });
        }
    } else {
        let removed = sqlx::query("DELETE FROM music_members WHERE collection_id=$1 AND user_id=$2")
            .bind(id)
            .bind(member)
            .execute(&mut **tx)
            .await?;
        if removed.rows_affected() > 0 {
            replace_share_code(tx, id, false).await?;
        }
    }
    sqlx::query("UPDATE music_collections SET revision=$2,updated_at=now() WHERE id=$1")
        .bind(id)
        .bind(next)
        .execute(&mut **tx)
        .await?;
    Ok(json!({"id":id,"revision":next}))
}

const SHARE_CODE_LEN: usize = 12;

/// Otherwise the old link gives someone back what the owner just took away.
async fn replace_share_code(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
    only_if_it_edits: bool,
) -> Result<(), CollectionError> {
    sqlx::query("UPDATE music_collections SET share_code=$2 WHERE id=$1 AND share_code IS NOT NULL AND (share_edit OR NOT $3)")
        .bind(id)
        .bind(super::blends::new_code(SHARE_CODE_LEN))
        .bind(only_if_it_edits)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// What a share link opens, shown before someone joins. `role` is null until they are on the playlist.
pub(super) async fn shared_collection(
    pool: &PgPool,
    user: Uuid,
    code: &str,
) -> Result<Value, CollectionError> {
    let code = share_code(code)?;
    let row = sqlx::query(
        "SELECT c.id,left(c.title,200) AS title,c.artwork_url,c.revision,left(u.name,200) AS owner,c.share_edit,c.owner_id=$2 AS own,\
           (SELECT can_edit FROM music_members m WHERE m.collection_id=c.id AND m.user_id=$2 AND m.accepted) AS can_edit,\
           (SELECT count(*) FROM music_entries e WHERE e.collection_id=c.id) AS songs \
         FROM music_collections c JOIN users u ON u.id=c.owner_id WHERE c.share_code=$1",
    )
    .bind(code)
    .bind(user)
    .fetch_optional(pool)
    .await?
    .ok_or_else(stopped)?;
    let role = if row.get("own") {
        Some("owner")
    } else {
        row.get::<Option<bool>, _>("can_edit").map(member_role)
    };
    Ok(json!({"id":row.get::<Uuid,_>("id"),"title":row.get::<String,_>("title"),"ownerName":row.get::<String,_>("owner"),
        "songs":row.get::<i64,_>("songs"),"canEdit":row.get::<bool,_>("share_edit"),"role":role,
        "artworkUrl":row.get::<Option<String>,_>("artwork_url"),"rules":null,"revision":row.get::<i32,_>("revision")}))
}

/// Puts the caller on the playlist. A link never takes editing away from someone who already has it.
pub(super) async fn join_shared_in(
    tx: &mut Transaction<'_, Postgres>,
    user: Uuid,
    code: &str,
) -> Result<Value, CollectionError> {
    let code = share_code(code)?;
    limits(tx).await?;
    let (id, owner, title, edit): (Uuid, Uuid, String, bool) = sqlx::query_as(
        "SELECT id,owner_id,left(title,200),share_edit FROM music_collections WHERE share_code=$1 FOR SHARE",
    )
    .bind(code)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or_else(stopped)?;
    if owner != user {
        sqlx::query(
            "INSERT INTO music_members(collection_id,user_id,accepted,can_edit) VALUES($1,$2,true,$3) \
             ON CONFLICT(collection_id,user_id) DO UPDATE SET accepted=true,can_edit=music_members.can_edit OR excluded.can_edit",
        )
        .bind(id)
        .bind(user)
        .bind(edit)
        .execute(&mut **tx)
        .await?;
    }
    Ok(json!({"id":id,"title":title}))
}
fn stopped() -> CollectionError {
    error(404, "This link doesn't work any more. Ask for a new one.")
}
fn share_code(input: &str) -> Result<String, CollectionError> {
    let code = input.to_ascii_uppercase();
    if code.len() != SHARE_CODE_LEN || !code.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err(stopped());
    }
    Ok(code)
}

/// Puts a playlist from someone's page in the caller's library, to listen to.
async fn save_shown_in(tx: &mut Transaction<'_, Postgres>, user: Uuid, id: Uuid) -> Result<Value, CollectionError> {
    limits(tx).await?;
    let (_, role) = access(tx, user, id, true).await?;
    if role != "owner" {
        sqlx::query(
            "INSERT INTO music_members(collection_id,user_id,accepted,can_edit) VALUES($1,$2,true,false) \
             ON CONFLICT(collection_id,user_id) DO UPDATE SET accepted=true",
        )
        .bind(id)
        .bind(user)
        .execute(&mut **tx)
        .await?;
    }
    Ok(json!({"id":id,"saved":true}))
}

/// Makes a playlist public, so that it shows on its owner's page and in search, or private. Its songs stay as they are, so nothing else has to reload.
async fn show_in(tx: &mut Transaction<'_, Postgres>, user: Uuid, id: Uuid, shown: bool) -> Result<Value, CollectionError> {
    limits(tx).await?;
    let (row, role) = access(tx, user, id, true).await?;
    if role != "owner" {
        return Err(error(403, "Only the owner can make a playlist public or private."));
    }
    if shown && row.get::<bool, _>("smart") {
        return Err(error(400, "Smart playlists are always private."));
    }
    sqlx::query("UPDATE music_collections SET on_profile=$2 WHERE id=$1")
        .bind(id)
        .bind(shown)
        .execute(&mut **tx)
        .await?;
    Ok(json!({"id":id,"onProfile":shown}))
}

/// Removes the caller's accepted access; owners delete instead of leaving.
async fn leave_collection_in(
    tx: &mut Transaction<'_, Postgres>,
    user: Uuid,
    id: Uuid,
) -> Result<Value, CollectionError> {
    limits(tx).await?;
    let (_, role) = access(tx, user, id, true).await?;
    if role == "owner" {
        return Err(error(400, "Owners can delete this playlist instead."));
    }
    sqlx::query("DELETE FROM music_members WHERE collection_id=$1 AND user_id=$2")
        .bind(id)
        .bind(user)
        .execute(&mut **tx)
        .await?;
    sqlx::query("DELETE FROM music_organization WHERE collection_id=$1 AND user_id=$2")
        .bind(id)
        .bind(user)
        .execute(&mut **tx)
        .await?;
    Ok(json!({"id":id,"left":true}))
}

/// Applies one revision-fenced edit atomically. Owners alone may delete.
#[allow(dead_code)]
pub async fn mutate_collection(
    pool: &PgPool,
    user: Uuid,
    id: Uuid,
    input: Value,
) -> Result<Value, CollectionError> {
    timeout(DEADLINE, async {
        let mut tx = pool.begin().await?;
        let result = mutate_collection_in(&mut tx, user, id, input).await?;
        tx.commit().await?;
        Ok(result)
    })
    .await
    .map_err(|_| error(503, "Playlist storage unavailable."))?
}

/// Uses the caller's transaction and locks; the caller must roll back on every
/// error or cancellation, and enforce a deadline around the complete transaction.
pub async fn mutate_collection_in(
    tx: &mut Transaction<'_, Postgres>,
    user: Uuid,
    id: Uuid,
    input: Value,
) -> Result<Value, CollectionError> {
    let input = object(&input)?;
    let action = string(input, "action")?;
    let allowed: &[&str] = match action {
        "update" => &[
            "action",
            "revision",
            "title",
            "description",
            "artworkUrl",
            "rules",
        ],
        "append" => &["action", "revision", "trackIds", "skipMissing"],
        "remove" => &["action", "revision", "entryId"],
        "reorder" => &["action", "revision", "entryIds"],
        "move" if input.contains_key("before") => &["action", "revision", "entryId", "before"],
        "move" if input.contains_key("after") => &["action", "revision", "entryId", "after"],
        "move" => &["action", "revision", "entryId", "offset"],
        "delete" => &["action", "revision"],
        _ => return Err(invalid()),
    };
    fields(input, allowed)?;
    let revision = input
        .get("revision")
        .and_then(Value::as_i64)
        .filter(|n| *n > 0 && *n <= i32::MAX as i64)
        .ok_or_else(invalid)? as i32;
    let new_title = input
        .get("title")
        .map(|v| title(v.as_str().ok_or_else(invalid)?))
        .transpose()?;
    let new_description = input
        .get("description")
        .map(|v| description(v.as_str().ok_or_else(invalid)?))
        .transpose()?;
    let artwork = match input.get("artworkUrl") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(Value::String(s)) if s.is_empty() => Some(None),
        Some(Value::String(s))
            if text_length(s) <= 2048
                && (s.starts_with("http://") || s.starts_with("https://"))
                && url::Url::parse(s).is_ok() =>
        {
            Some(Some(s.clone()))
        }
        Some(_) => return Err(invalid()),
    };
    let track_ids = if action == "append" {
        ids(input.get("trackIds").ok_or_else(invalid)?, 1, 1000)?
    } else {
        vec![]
    };
    let entry_id = if matches!(action, "remove" | "move") {
        Some(uuid(input.get("entryId").ok_or_else(invalid)?)?)
    } else {
        None
    };
    let order = if action == "reorder" {
        ids(input.get("entryIds").ok_or_else(invalid)?, 0, 10000)?
    } else {
        vec![]
    };
    let skip = skip_missing(input)?;
    limits(tx).await?;
    let (row, role) = access(tx, user, id, true).await?;
    if role == "viewer" {
        return Err(error(403, "You can listen to this playlist, but not change it."));
    }
    if action == "delete" && role != "owner" {
        return Err(error(
            403,
            "Only the owner can manage access or delete this playlist.",
        ));
    }
    if row.get::<i32, _>("revision") != revision {
        return Err(error(
            409,
            "This playlist changed in another session. Reload it before saving your changes.",
        ));
    }
    let smart = row.get::<bool, _>("smart");
    if smart && matches!(action, "append" | "remove" | "reorder" | "move") {
        return Err(error(
            400,
            "Smart playlists cannot be edited as fixed playlists.",
        ));
    }
    if let Some(rules) = input.get("rules").filter(|rules| smart || !rules.is_null()) {
        if !smart || rules.is_null() || row.get::<bool, _>("rules_oversized") {
            return Err(invalid());
        }
        let existing: Value =
            serde_json::from_str(row.get::<Option<&str>, _>("rules").ok_or_else(invalid)?)
                .map_err(|_| invalid())?;
        super::playback_queue::smart_selection(existing)
            .and_then(|_| super::playback_queue::smart_selection(rules.clone()))
            .map_err(|_| error(400, "Invalid or unsupported smart playlist rules."))?;
    }
    match action {
        "update" => {
            sqlx::query("UPDATE music_collections SET title=coalesce($2,title),description=coalesce($3,description),artwork_url=CASE WHEN $4 THEN $5 ELSE artwork_url END,rules=CASE WHEN $6 THEN $7 ELSE rules END WHERE id=$1")
                .bind(id).bind(new_title).bind(new_description).bind(artwork.is_some()).bind(artwork.flatten()).bind(smart && input.contains_key("rules")).bind(input.get("rules")).execute(&mut **tx).await?;
        }
        "append" => {
            let track_ids = chosen_tracks(tx, user, track_ids, skip).await?;
            let (count, max): (i64,i32) = sqlx::query_as("SELECT count(*),coalesce(max(position),-1) FROM music_entries WHERE collection_id=$1").bind(id).fetch_one(&mut **tx).await?;
            if count + track_ids.len() as i64 > 50000 {
                return Err(error(400,"Mint playlists support up to 50,000 entries. Create another playlist for more songs."));
            }
            let start = max
                .checked_add(1)
                .filter(|v| v.checked_add(track_ids.len() as i32 - 1).is_some())
                .ok_or_else(invalid)?;
            insert_tracks(tx, id, &track_ids, start).await?;
            if !track_ids.is_empty() {
                happened::note(Happened::Extended { user, playlist: id, songs: track_ids });
            }
        }
        "remove" => {
            let removed = sqlx::query("DELETE FROM music_entries WHERE collection_id=$1 AND id=$2")
                .bind(id)
                .bind(entry_id)
                .execute(&mut **tx)
                .await?;
            if removed.rows_affected() == 0 {
                return Err(error(404, "That entry no longer exists."));
            }
        }
        "reorder" => {
            let current: Vec<Uuid> = sqlx::query_scalar(
                "SELECT id FROM music_entries WHERE collection_id=$1 LIMIT 10001",
            )
            .bind(id)
            .fetch_all(&mut **tx)
            .await?;
            let set: HashSet<_> = order.iter().copied().collect();
            if set.len() != order.len()
                || set.len() != current.len()
                || current.iter().any(|id| !set.contains(id))
            {
                return Err(error(400, "Reload the playlist before reordering."));
            }
            sqlx::query("UPDATE music_entries e SET position=(x.ord-1)::int FROM unnest($2::uuid[]) WITH ORDINALITY AS x(id,ord) WHERE e.collection_id=$1 AND e.id=x.id")
                .bind(id).bind(&order).execute(&mut **tx).await?;
        }
        "move" if !input.contains_key("offset") => {
            // Named by its new neighbour, not counted: some entries may be hidden from the person moving it.
            let entry_id = entry_id.ok_or_else(invalid)?;
            let (neighbor, side) = match input.get("before") {
                Some(before) => (uuid(before)?, -1),
                None => (uuid(input.get("after").ok_or_else(invalid)?)?, 1),
            };
            if neighbor == entry_id {
                return Err(invalid());
            }
            let known: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM music_entries WHERE collection_id=$1 AND id IN ($2,$3)",
            )
            .bind(id)
            .bind(entry_id)
            .bind(neighbor)
            .fetch_one(&mut **tx)
            .await?;
            if known != 2 {
                return Err(error(404, "That entry no longer exists."));
            }
            sqlx::query("WITH ordered AS (SELECT id,row_number() OVER (ORDER BY position,id)*2 AS n FROM music_entries WHERE collection_id=$1),\
                placed AS (SELECT id,(row_number() OVER (ORDER BY CASE WHEN id=$2 THEN (SELECT n+$4 FROM ordered WHERE id=$3) ELSE n END)-1)::int AS position FROM ordered) \
                UPDATE music_entries e SET position=p.position FROM placed p WHERE e.id=p.id AND e.position<>p.position")
                .bind(id).bind(entry_id).bind(neighbor).bind(side).execute(&mut **tx).await?;
        }
        "move" => {
            let offset = input
                .get("offset")
                .and_then(Value::as_i64)
                .filter(|n| *n == 1 || *n == -1)
                .ok_or_else(invalid)?;
            let entry_id = entry_id.ok_or_else(invalid)?;
            let (cmp, dir) = if offset < 0 {
                ("<", "DESC")
            } else {
                (">", "ASC")
            };
            let neighbor: Option<(Uuid, i32, i32)> = sqlx::query_as(&format!(
                "SELECT n.id,n.position,e.position FROM music_entries e JOIN music_entries n ON n.collection_id=e.collection_id AND (n.position,n.id){cmp}(e.position,e.id) WHERE e.collection_id=$1 AND e.id=$2 ORDER BY n.position {dir},n.id {dir} LIMIT 1"))
                .bind(id).bind(entry_id).fetch_optional(&mut **tx).await?;
            let Some((other, other_position, own_position)) = neighbor else {
                return Err(error(404, "That entry can’t move any further."));
            };
            // Equal positions cannot swap; nudge by one in the direction instead.
            let (own_next, other_next) = if other_position == own_position {
                (own_position + offset as i32, other_position)
            } else {
                (other_position, own_position)
            };
            sqlx::query("UPDATE music_entries SET position=CASE WHEN id=$2 THEN $4 ELSE $5 END WHERE collection_id=$1 AND id IN ($2,$3)")
                .bind(id).bind(entry_id).bind(other).bind(own_next).bind(other_next).execute(&mut **tx).await?;
        }
        "delete" => {
            sqlx::query("DELETE FROM music_collections WHERE id=$1")
                .bind(id)
                .execute(&mut **tx)
                .await?;
        }
        _ => unreachable!(),
    }
    let next = revision.checked_add(1).ok_or_else(invalid)?;
    if action != "delete" {
        sqlx::query("UPDATE music_collections SET revision=$2,updated_at=now() WHERE id=$1")
            .bind(id)
            .bind(next)
            .execute(&mut **tx)
            .await?;
    }
    Ok(json!({"id":id,"revision":next}))
}
