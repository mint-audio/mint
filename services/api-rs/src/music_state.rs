//! User-owned music state. Authentication and HTTP handling belong to the caller.
//! Successful history writes do not emit the Node catalog-demand hint.
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use chrono::{DateTime, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{postgres::PgRow, PgPool, Postgres, Row, Transaction};
use std::{error::Error, fmt, future::Future, time::Duration};
use uuid::Uuid;

#[derive(Debug)]
pub enum MusicStateError {
    Invalid(&'static str),
    NotFound(&'static str),
    Unavailable,
}
impl fmt::Display for MusicStateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(s) | Self::NotFound(s) => f.write_str(s),
            Self::Unavailable => f.write_str("Music state is unavailable."),
        }
    }
}
impl Error for MusicStateError {}
impl From<sqlx::Error> for MusicStateError {
    fn from(_: sqlx::Error) -> Self {
        Self::Unavailable
    }
}
pub type Result<T> = std::result::Result<T, MusicStateError>;

const PROFILE_MAX_IDS: usize = 10_000;

async fn bounded<T>(future: impl Future<Output = Result<T>>) -> Result<T> {
    tokio::time::timeout(Duration::from_secs(5), future)
        .await
        .map_err(|_| MusicStateError::Unavailable)?
}

async fn begin(pool: &PgPool) -> Result<Transaction<'_, Postgres>> {
    let mut tx = pool.begin().await?;
    sqlx::query("SET LOCAL lock_timeout = '1s'")
        .execute(&mut *tx)
        .await?;
    sqlx::query("SET LOCAL statement_timeout = '4s'")
        .execute(&mut *tx)
        .await?;
    Ok(tx)
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Profile {
    pub private_session: bool,
    pub likes: Vec<Uuid>,
    pub exclusions: Vec<Uuid>,
    /// Blocked artists, as `taste::artist_key` names them.
    pub excluded_artists: Vec<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackView {
    pub id: Uuid,
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub year: Option<i32>,
    pub duration_sec: Option<i32>,
    pub stage: String,
    pub progress: f32,
    pub detail: Option<String>,
    pub source: Option<String>,
    pub artwork_url: String,
    pub youtube_video_id: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub explicit: bool,
    pub updated_at: DateTime<Utc>,
}

const TRACK_SIZE_JOIN: &str = "CROSS JOIN LATERAL (SELECT octet_length(t.title)+octet_length(t.artist)+octet_length(coalesce(t.album,''))+octet_length(coalesce(t.detail,''))+octet_length(coalesce(t.youtube_video_id,''))+octet_length(coalesce(t.existing_library_key,''))+octet_length(coalesce(t.artwork_url,''))+octet_length(coalesce(t.mb_release_group_id,'')) <= 16384 AS safe) size";
const TRACK_COLUMNS: &str = "t.id,size.safe AS track_safe,CASE WHEN size.safe THEN t.title END AS title,CASE WHEN size.safe THEN t.artist END AS artist,CASE WHEN size.safe THEN t.album END AS album,t.year,t.duration_sec,t.stage::text AS stage,t.progress,CASE WHEN size.safe THEN t.detail END AS detail,t.source::text AS source,CASE WHEN size.safe THEN t.youtube_video_id END AS youtube_video_id,t.updated_at,CASE WHEN size.safe THEN t.existing_library_key END AS existing_library_key,CASE WHEN size.safe THEN t.artwork_url END AS artwork_url,CASE WHEN size.safe THEN t.mb_release_group_id END AS mb_release_group_id,coalesce(t.explicit,false) AS explicit";

fn track(row: &PgRow) -> Result<TrackView> {
    if !row.try_get::<bool, _>("track_safe")? {
        return Err(MusicStateError::Unavailable);
    }
    let progress: f32 = row.try_get("progress")?;
    if !progress.is_finite() {
        return Err(MusicStateError::Unavailable);
    }
    let id: Uuid = row.try_get("id")?;
    let video: Option<String> = row.try_get("youtube_video_id")?;
    let artwork = ["existing_library_key", "artwork_url", "mb_release_group_id"]
        .iter()
        .map(|column| row.try_get::<Option<String>, _>(*column))
        .collect::<std::result::Result<Vec<_>, _>>()?
        .iter()
        .any(|v| v.as_ref().is_some_and(|s| !s.is_empty()))
        || video.as_ref().is_some_and(|s| !s.is_empty());
    Ok(TrackView {
        id,
        title: row.try_get("title")?,
        artist: row.try_get("artist")?,
        album: row.try_get("album")?,
        year: row.try_get("year")?,
        duration_sec: row.try_get("duration_sec")?,
        stage: row.try_get("stage")?,
        progress,
        detail: row.try_get("detail")?,
        source: row.try_get("source")?,
        artwork_url: if artwork {
            format!("/api/artwork/{id}")
        } else {
            String::new()
        },
        youtube_video_id: video,
        explicit: row.try_get("explicit")?,
        updated_at: row.try_get("updated_at")?,
    })
}

async fn music_profile_inner(pool: &PgPool, user_id: Uuid) -> Result<Profile> {
    let mut tx = begin(pool).await?;
    let private_session =
        sqlx::query_scalar("SELECT private_session FROM music_preferences WHERE user_id=$1")
            .bind(user_id)
            .fetch_optional(&mut *tx)
            .await?
            .unwrap_or(false);
    let likes: Vec<Uuid> =
        sqlx::query_scalar(&format!("SELECT l.track_id FROM music_likes l JOIN tracks t ON t.id=l.track_id WHERE l.user_id=$1 AND {} LIMIT 10001", super::local_track::upload_access("$1")))
            .bind(user_id)
            .fetch_all(&mut *tx)
            .await?;
    let exclusions: Vec<Uuid> =
        sqlx::query_scalar(&format!("SELECT e.track_id FROM music_exclusions e JOIN tracks t ON t.id=e.track_id WHERE e.user_id=$1 AND {} LIMIT 10001", super::local_track::upload_access("$1")))
            .bind(user_id)
            .fetch_all(&mut *tx)
            .await?;
    let excluded_artists: Vec<String> = sqlx::query_scalar(
        "SELECT artist FROM music_artist_exclusions WHERE user_id=$1 ORDER BY artist LIMIT 10000",
    )
    .bind(user_id)
    .fetch_all(&mut *tx)
    .await?;
    if likes.len() > PROFILE_MAX_IDS || exclusions.len() > PROFILE_MAX_IDS {
        return Err(MusicStateError::Unavailable);
    }
    tx.commit().await?;
    Ok(Profile {
        private_session,
        likes,
        exclusions,
        excluded_artists,
    })
}

/// Uses the caller's transaction; the caller must bound and commit or roll it back.
pub async fn set_like_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    user_id: Uuid,
    track_id: Uuid,
    liked: bool,
) -> Result<()> {
    let changed = if liked {
        let inserted = sqlx::query(&format!("INSERT INTO music_likes(user_id,track_id) SELECT $1,t.id FROM tracks t WHERE t.id=$2 AND {} ON CONFLICT DO NOTHING", super::local_track::upload_access("$1")))
            .bind(user_id).bind(track_id).execute(&mut **tx).await?;
        if inserted.rows_affected() == 0 {
            let exists: bool = sqlx::query_scalar(&format!(
                "SELECT EXISTS(SELECT 1 FROM tracks t WHERE t.id=$1 AND {})",
                super::local_track::upload_access("$2")
            ))
            .bind(track_id)
            .bind(user_id)
            .fetch_one(&mut **tx)
            .await?;
            if !exists {
                return Err(MusicStateError::NotFound("Song not found."));
            }
        }
        inserted
    } else {
        sqlx::query("DELETE FROM music_likes WHERE user_id=$1 AND track_id=$2")
            .bind(user_id)
            .bind(track_id)
            .execute(&mut **tx)
            .await?
    };
    if changed.rows_affected() > 0 {
        let kind = if liked { "liked" } else { "unliked" };
        super::heard::note(tx, user_id, kind, track_id, serde_json::json!({})).await?;
        if liked {
            super::happened::note(super::happened::Happened::Liked { user: user_id, song: track_id });
        }
    }
    Ok(())
}

/// Uses the caller's transaction; the caller must bound and commit or roll it back.
pub async fn set_exclusion_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    user_id: Uuid,
    track_id: Uuid,
    excluded: bool,
) -> Result<()> {
    if excluded {
        let exists: bool = sqlx::query_scalar(&format!(
            "SELECT EXISTS(SELECT 1 FROM tracks t WHERE t.id=$2 AND {})",
            super::local_track::upload_access("$1")
        ))
        .bind(user_id)
        .bind(track_id)
        .fetch_one(&mut **tx)
        .await?;
        if !exists {
            return Err(MusicStateError::NotFound("Song not found."));
        }
        sqlx::query(
            "INSERT INTO music_exclusions(user_id,track_id) VALUES($1,$2) ON CONFLICT DO NOTHING",
        )
        .bind(user_id)
        .bind(track_id)
        .execute(&mut **tx)
        .await?;
    } else {
        sqlx::query("DELETE FROM music_exclusions WHERE user_id=$1 AND track_id=$2")
            .bind(user_id)
            .bind(track_id)
            .execute(&mut **tx)
            .await?;
    }
    Ok(())
}

/// Blocks or allows every song that is in a playlist now. Uses the caller's transaction; the caller must
/// bound and commit or roll it back.
pub async fn set_playlist_exclusion_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    user_id: Uuid,
    playlist: Uuid,
    excluded: bool,
) -> Result<()> {
    let open: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM music_collections c WHERE c.id=$2 AND (c.owner_id=$1 OR EXISTS( \
           SELECT 1 FROM music_members m WHERE m.collection_id=c.id AND m.user_id=$1 AND m.accepted) OR c.on_profile))",
    )
    .bind(user_id)
    .bind(playlist)
    .fetch_one(&mut **tx)
    .await?;
    if !open {
        return Err(MusicStateError::NotFound("Playlist not found."));
    }
    if !excluded {
        sqlx::query("DELETE FROM music_exclusions WHERE user_id=$1 AND track_id IN (SELECT track_id FROM music_entries WHERE collection_id=$2)")
            .bind(user_id)
            .bind(playlist)
            .execute(&mut **tx)
            .await?;
        return Ok(());
    }
    sqlx::query(&format!(
        "INSERT INTO music_exclusions(user_id,track_id) SELECT DISTINCT $1::uuid,t.id FROM music_entries e \
         JOIN tracks t ON t.id=e.track_id WHERE e.collection_id=$2 AND {} ON CONFLICT DO NOTHING",
        super::local_track::upload_access("$1")
    ))
    .bind(user_id)
    .bind(playlist)
    .execute(&mut **tx)
    .await?;
    let total: i64 = sqlx::query_scalar("SELECT count(*) FROM music_exclusions WHERE user_id=$1")
        .bind(user_id)
        .fetch_one(&mut **tx)
        .await?;
    // More than this and the listener's preferences can't be read any more.
    if total > PROFILE_MAX_IDS as i64 {
        return Err(MusicStateError::Invalid("That’s more songs than Mint can keep out."));
    }
    Ok(())
}

/// Blocks or allows the artist of a song. Uses the caller's transaction; the caller must bound and
/// commit or roll it back.
pub async fn set_artist_exclusion_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    user_id: Uuid,
    track_id: Uuid,
    excluded: bool,
) -> Result<()> {
    let artist: Option<String> = sqlx::query_scalar(&format!(
        "SELECT {} FROM tracks t WHERE t.id=$2 AND {} AND octet_length(t.artist)<=1000",
        super::taste::artist_key("t.artist"),
        super::local_track::upload_access("$1")
    ))
    .bind(user_id)
    .bind(track_id)
    .fetch_optional(&mut **tx)
    .await?;
    let artist = artist
        .filter(|artist| !artist.is_empty())
        .ok_or(MusicStateError::NotFound("Artist not found."))?;
    let sql = if excluded {
        "INSERT INTO music_artist_exclusions(user_id,artist) VALUES($1,$2) ON CONFLICT DO NOTHING"
    } else {
        "DELETE FROM music_artist_exclusions WHERE user_id=$1 AND artist=$2"
    };
    sqlx::query(sql).bind(user_id).bind(artist).execute(&mut **tx).await?;
    Ok(())
}

async fn list_likes_inner(pool: &PgPool, user_id: Uuid) -> Result<Vec<TrackView>> {
    let mut tx = begin(pool).await?;
    let rows = sqlx::query(&format!("SELECT {TRACK_COLUMNS} FROM music_likes l JOIN tracks t ON t.id=l.track_id {TRACK_SIZE_JOIN} WHERE l.user_id=$1 AND {} ORDER BY l.created_at DESC LIMIT 1000", super::local_track::upload_access("$1")))
        .bind(user_id).fetch_all(&mut *tx).await?;
    let result = rows.iter().map(track).collect();
    tx.commit().await?;
    result
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LikesPage {
    pub tracks: Vec<TrackView>,
    pub next_page: Option<i64>,
    pub total: i64,
    /// Liked songs that are still being acquired, across every page.
    pub importing: i64,
}

async fn list_likes_page_inner(
    pool: &PgPool,
    user_id: Uuid,
    page: i64,
    sort: super::song_sort::SongSort,
) -> Result<LikesPage> {
    if !(0..=10_000).contains(&page) {
        return Err(MusicStateError::Invalid("Invalid likes page."));
    }
    let mut tx = begin(pool).await?;
    let access = super::local_track::upload_access("$1");
    let order = sort.order("l.created_at DESC,l.track_id");
    let rows = sqlx::query(&format!("SELECT {TRACK_COLUMNS} FROM music_likes l JOIN tracks t ON t.id=l.track_id {TRACK_SIZE_JOIN} WHERE l.user_id=$1 AND {access} ORDER BY {order} LIMIT 101 OFFSET $2"))
        .bind(user_id).bind(page * 100).fetch_all(&mut *tx).await?;
    let total: i64 = sqlx::query_scalar(&format!("SELECT count(*) FROM music_likes l JOIN tracks t ON t.id=l.track_id WHERE l.user_id=$1 AND {access}"))
        .bind(user_id).fetch_one(&mut *tx).await?;
    let importing: i64 = sqlx::query_scalar(&format!("SELECT count(*) FROM music_likes l JOIN tracks t ON t.id=l.track_id WHERE l.user_id=$1 AND t.stage NOT IN ('ready','analyzing','failed') AND {access}"))
        .bind(user_id).fetch_one(&mut *tx).await?;
    let tracks = rows.iter().take(100).map(track).collect::<Result<_>>()?;
    tx.commit().await?;
    Ok(LikesPage {
        tracks,
        next_page: (rows.len() > 100).then_some(page + 1),
        total,
        importing,
    })
}

pub async fn list_likes_page(
    pool: &PgPool,
    user_id: Uuid,
    page: i64,
    sort: super::song_sort::SongSort,
) -> Result<LikesPage> {
    bounded(list_likes_page_inner(pool, user_id, page, sort)).await
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LikesCursor {
    liked_at: String,
    track_id: Uuid,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportedLikesPage {
    pub tracks: Vec<TrackView>,
    pub next_cursor: Option<String>,
}

async fn imported_like_candidates_inner(
    pool: &PgPool,
    user_id: Uuid,
    cursor: Option<&str>,
) -> Result<ImportedLikesPage> {
    let position = match cursor.filter(|s| !s.is_empty()) {
        Some(s) if s.len() <= 256 => {
            let raw = URL_SAFE_NO_PAD
                .decode(s)
                .map_err(|_| MusicStateError::Invalid("Invalid imported favorites page."))?;
            let parsed: LikesCursor = serde_json::from_slice(&raw)
                .map_err(|_| MusicStateError::Invalid("Invalid imported favorites page."))?;
            if !parsed.liked_at.ends_with('Z') {
                return Err(MusicStateError::Invalid("Invalid imported favorites page."));
            }
            let time = DateTime::parse_from_rfc3339(&parsed.liked_at)
                .map_err(|_| MusicStateError::Invalid("Invalid imported favorites page."))?
                .with_timezone(&Utc);
            Some((time, parsed.track_id))
        }
        Some(_) => return Err(MusicStateError::Invalid("Invalid imported favorites page.")),
        None => None,
    };
    let mut tx = begin(pool).await?;
    let rows = sqlx::query(&format!("SELECT {TRACK_COLUMNS},u.liked_at FROM user_tracks u JOIN tracks t ON t.id=u.track_id {TRACK_SIZE_JOIN} WHERE u.user_id=$1 AND u.origin='youtube' AND {} AND NOT EXISTS (SELECT 1 FROM music_likes l WHERE l.user_id=$1 AND l.track_id=t.id) AND ($2::timestamptz IS NULL OR u.liked_at<$2 OR (u.liked_at=$2 AND t.id>$3)) ORDER BY u.liked_at DESC,t.id ASC LIMIT 101", super::local_track::upload_access("$1")))
        .bind(user_id).bind(position.map(|p| p.0)).bind(position.map(|p| p.1)).fetch_all(&mut *tx).await?;
    let next_cursor = if rows.len() > 100 {
        let row = &rows[99];
        let time: DateTime<Utc> = row.try_get("liked_at")?;
        let position = LikesCursor {
            liked_at: time.to_rfc3339_opts(SecondsFormat::Micros, true),
            track_id: row.try_get("id")?,
        };
        Some(URL_SAFE_NO_PAD.encode(serde_json::to_vec(&position).expect("cursor serialization")))
    } else {
        None
    };
    let tracks = rows.iter().take(100).map(track).collect::<Result<_>>()?;
    tx.commit().await?;
    Ok(ImportedLikesPage {
        tracks,
        next_cursor,
    })
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryInput {
    pub event_id: Uuid,
    pub track_id: Uuid,
    pub listened_ms: i64,
    #[serde(default)]
    pub completed: bool,
    pub started_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryEvent {
    pub id: Uuid,
    pub user_id: Uuid,
    pub track_id: Uuid,
    pub listened_ms: i32,
    pub completed: bool,
    pub created_at: DateTime<Utc>,
}
#[derive(Debug, Serialize)]
pub struct HistoryEntry {
    pub event: HistoryEvent,
    pub track: TrackView,
}

async fn list_history_inner(pool: &PgPool, user_id: Uuid, page: i64) -> Result<Vec<HistoryEntry>> {
    if !(0..=10_000).contains(&page) {
        return Err(MusicStateError::Invalid("Invalid history page."));
    }
    let mut tx = begin(pool).await?;
    let rows = sqlx::query(&format!("SELECT {TRACK_COLUMNS},h.id AS event_id,h.user_id,h.track_id,h.listened_ms,h.completed,h.created_at AS event_created_at FROM music_history h JOIN tracks t ON t.id=h.track_id {TRACK_SIZE_JOIN} WHERE h.user_id=$1 AND {} ORDER BY h.created_at DESC,h.id DESC LIMIT 101 OFFSET $2", super::local_track::upload_access("$1")))
        .bind(user_id).bind(page * 100).fetch_all(&mut *tx).await?;
    let result = rows
        .iter()
        .map(|r| {
            Ok(HistoryEntry {
                track: track(r)?,
                event: HistoryEvent {
                    id: r.try_get("event_id")?,
                    user_id: r.try_get("user_id")?,
                    track_id: r.try_get("track_id")?,
                    listened_ms: r.try_get("listened_ms")?,
                    completed: r.try_get("completed")?,
                    created_at: r.try_get("event_created_at")?,
                },
            })
        })
        .collect();
    tx.commit().await?;
    result
}

/// Uses the caller's transaction; the caller must bound and commit or roll it back.
pub async fn record_history_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    user_id: Uuid,
    input: HistoryInput,
) -> Result<bool> {
    if !(0..=86_400_000).contains(&input.listened_ms) {
        return Err(MusicStateError::Invalid("Invalid listening duration."));
    }
    sqlx::query("INSERT INTO music_preferences(user_id) VALUES($1) ON CONFLICT DO NOTHING")
        .bind(user_id)
        .execute(&mut **tx)
        .await?;
    let pref = sqlx::query(
        "SELECT private_session,history_after FROM music_preferences WHERE user_id=$1 FOR UPDATE",
    )
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    let private: bool = pref.try_get("private_session")?;
    let boundary: Option<DateTime<Utc>> = pref.try_get("history_after")?;
    if private || input.listened_ms < 1000 {
        return Ok(false);
    }
    let started_at = input
        .started_at
        .and_then(|s| DateTime::from_timestamp_millis(s.timestamp_millis()));
    if started_at.is_some_and(|s| s > now_millis()) {
        return Err(MusicStateError::Invalid(
            "Listening episode cannot start in the future.",
        ));
    }
    if boundary.is_some_and(|b| started_at.is_none_or(|s| s < b)) {
        return Ok(false);
    }
    let row = sqlx::query(&format!("SELECT t.duration_sec,t.existing_duration_sec,t.progress FROM tracks t WHERE t.id=$1 AND t.stage IN ('ready','analyzing') AND (t.file_path IS NOT NULL OR t.existing_file_path IS NOT NULL) AND {}", super::local_track::upload_access("$2")))
        .bind(input.track_id).bind(user_id).fetch_optional(&mut **tx).await?;
    let row = row.ok_or(MusicStateError::NotFound("Playable song not found."))?;
    let duration: Option<i32> = row.try_get("duration_sec")?;
    let existing: Option<i32> = row.try_get("existing_duration_sec")?;
    let progress: f32 = row.try_get("progress")?;
    if !progress.is_finite() || duration.is_some_and(|d| d < 0) || existing.is_some_and(|d| d < 0) {
        return Err(MusicStateError::Unavailable);
    }
    let duration_ms = i64::from(duration.or(existing).unwrap_or(86400)) * 1000;
    let listened = i32::try_from(input.listened_ms.min(duration_ms))
        .map_err(|_| MusicStateError::Unavailable)?;
    let completed = input.completed && input.listened_ms as f64 >= duration_ms as f64 * 0.8;
    let result = sqlx::query("INSERT INTO music_history(id,user_id,track_id,listened_ms,completed) VALUES($1,$2,$3,$4,$5) ON CONFLICT DO NOTHING")
        .bind(input.event_id).bind(user_id).bind(input.track_id).bind(listened).bind(completed).execute(&mut **tx).await?;
    let recorded = result.rows_affected() > 0;
    // ListenBrainz counts half a song, or four minutes of a long one. See listenbrainz.rs. Other apps hear of the same.
    if recorded && i64::from(listened) >= (duration_ms / 2).min(240_000) {
        super::happened::note(super::happened::Happened::Played {
            user: user_id,
            song: input.track_id,
            seconds: listened / 1000,
            completed,
            at: started_at.map_or_else(now_millis, |at| (at + chrono::Duration::milliseconds(i64::from(listened))).min(now_millis())),
        });
        sqlx::query("INSERT INTO listenbrainz_plays(event_id,user_id,listened_at) SELECT $1,user_id,$3 FROM listenbrainz_accounts WHERE user_id=$2 AND NOT refused FOR KEY SHARE")
            .bind(input.event_id).bind(user_id)
            .bind(started_at.unwrap_or_else(|| now_millis() - chrono::Duration::milliseconds(i64::from(listened))))
            .execute(&mut **tx).await?;
    }
    if recorded {
        let about = serde_json::json!({"listened": listened / 1000, "completed": completed, "began": started_at.map(|at| at.timestamp_millis())});
        super::heard::note(tx, user_id, "played", input.track_id, about).await?;
    }
    Ok(recorded)
}

fn now_millis() -> DateTime<Utc> {
    DateTime::from_timestamp_millis(Utc::now().timestamp_millis()).expect("current time in range")
}

/// Uses the caller's transaction; the caller must bound and commit or roll it back.
pub async fn set_private_session_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    user_id: Uuid,
    private: bool,
) -> Result<()> {
    sqlx::query("INSERT INTO music_preferences(user_id,private_session,history_after) VALUES($1,$2,$3) ON CONFLICT(user_id) DO UPDATE SET private_session=excluded.private_session,history_after=excluded.history_after")
        .bind(user_id).bind(private)        .bind(now_millis()).execute(&mut **tx).await?;
    Ok(())
}

/// Uses the caller's transaction; the caller must bound and commit or roll it back.
pub async fn delete_history_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    user_id: Uuid,
    event_id: Option<Uuid>,
) -> Result<()> {
    sqlx::query("INSERT INTO music_preferences(user_id,history_after) VALUES($1,$2) ON CONFLICT(user_id) DO UPDATE SET history_after=excluded.history_after")
        .bind(user_id)        .bind(now_millis()).execute(&mut **tx).await?;
    sqlx::query("DELETE FROM music_history WHERE user_id=$1 AND ($2::uuid IS NULL OR id=$2)")
        .bind(user_id)
        .bind(event_id)
        .execute(&mut **tx)
        .await?;
    if event_id.is_none() {
        sqlx::query("DELETE FROM station_opens WHERE user_id=$1").bind(user_id).execute(&mut **tx).await?;
        // Plays still on their way from another service are part of it.
        sqlx::query("UPDATE spotify_import_items SET plays=NULL WHERE plays IS NOT NULL AND import_id IN (SELECT id FROM spotify_imports WHERE user_id=$1)")
            .bind(user_id)
            .execute(&mut **tx)
            .await?;
    }
    Ok(())
}

pub async fn music_profile(pool: &PgPool, user_id: Uuid) -> Result<Profile> {
    bounded(music_profile_inner(pool, user_id)).await
}

#[allow(dead_code)]
pub async fn set_like(pool: &PgPool, user_id: Uuid, track_id: Uuid, liked: bool) -> Result<()> {
    bounded(async {
        let mut tx = begin(pool).await?;
        set_like_in_tx(&mut tx, user_id, track_id, liked).await?;
        tx.commit().await?;
        Ok(())
    })
    .await
}

#[allow(dead_code)]
pub async fn set_exclusion(
    pool: &PgPool,
    user_id: Uuid,
    track_id: Uuid,
    excluded: bool,
) -> Result<()> {
    bounded(async {
        let mut tx = begin(pool).await?;
        set_exclusion_in_tx(&mut tx, user_id, track_id, excluded).await?;
        tx.commit().await?;
        Ok(())
    })
    .await
}

pub async fn list_likes(pool: &PgPool, user_id: Uuid) -> Result<Vec<TrackView>> {
    bounded(list_likes_inner(pool, user_id)).await
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaylistLibraryPage {
    pub tracks: Vec<TrackView>,
    pub next_page: Option<i64>,
}

pub async fn playlist_library_search(
    pool: &PgPool,
    user_id: Uuid,
    query: &str,
    page: i64,
) -> Result<PlaylistLibraryPage> {
    if query.encode_utf16().count() > 100 || query.contains('\0') || !(0..=10_000).contains(&page) {
        return Err(MusicStateError::Invalid("Invalid library search."));
    }
    let query = query.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    let mut pattern = String::with_capacity(query.len() + 2);
    pattern.push('%');
    for ch in query.chars() {
        if matches!(ch, '%' | '_' | '\\') {
            pattern.push('\\');
        }
        pattern.push(ch);
    }
    pattern.push('%');
    bounded(async {
        let mut tx = begin(pool).await?;
        let rows = sqlx::query(&format!(
            "SELECT {TRACK_COLUMNS} FROM tracks t {TRACK_SIZE_JOIN}
             WHERE t.stage IN ('ready','analyzing')
               AND (t.file_path IS NOT NULL OR t.existing_file_path IS NOT NULL)
               AND {}
               AND ($1 OR t.title ILIKE $2 OR t.artist ILIKE $2 OR t.album ILIKE $2)
             ORDER BY t.artist,t.title,t.id LIMIT 101 OFFSET $3",
            super::local_track::upload_access("$4")
        ))
        .bind(query.is_empty())
        .bind(pattern)
        .bind(page * 100)
        .bind(user_id)
        .fetch_all(&mut *tx)
        .await?;
        let next_page = (rows.len() > 100 && page < 10_000).then_some(page + 1);
        let tracks = rows.iter().take(100).map(track).collect::<Result<_>>()?;
        tx.commit().await?;
        Ok(PlaylistLibraryPage { tracks, next_page })
    })
    .await
}

pub async fn imported_like_candidates(
    pool: &PgPool,
    user_id: Uuid,
    cursor: Option<&str>,
) -> Result<ImportedLikesPage> {
    bounded(imported_like_candidates_inner(pool, user_id, cursor)).await
}

pub async fn list_history(pool: &PgPool, user_id: Uuid, page: i64) -> Result<Vec<HistoryEntry>> {
    bounded(list_history_inner(pool, user_id, page)).await
}

#[allow(dead_code)]
pub async fn record_history(pool: &PgPool, user_id: Uuid, input: HistoryInput) -> Result<bool> {
    bounded(async {
        let mut tx = begin(pool).await?;
        let recorded = record_history_in_tx(&mut tx, user_id, input).await?;
        tx.commit().await?;
        Ok(recorded)
    })
    .await
}

#[allow(dead_code)]
pub async fn set_private_session(pool: &PgPool, user_id: Uuid, private: bool) -> Result<()> {
    bounded(async {
        let mut tx = begin(pool).await?;
        set_private_session_in_tx(&mut tx, user_id, private).await?;
        tx.commit().await?;
        Ok(())
    })
    .await
}

#[allow(dead_code)]
pub async fn delete_history(pool: &PgPool, user_id: Uuid, event_id: Option<Uuid>) -> Result<()> {
    bounded(async {
        let mut tx = begin(pool).await?;
        delete_history_in_tx(&mut tx, user_id, event_id).await?;
        tx.commit().await?;
        Ok(())
    })
    .await
}
