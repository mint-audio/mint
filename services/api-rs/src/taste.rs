//! What a listener's plays and blocks say about their taste, as SQL shared by Home, mixes, Blends and the DJ.
use super::playback_queue::album_artist;
use serde::Serialize;
use sqlx::{types::chrono::{DateTime, Utc}, PgPool, Row};
use std::collections::HashSet;
use uuid::Uuid;

/// A play that says something good about a song: finished, or heard for half a minute.
/// Anything shorter is a skip. Bind history rows as `h`.
pub const HEARD: &str = "(h.completed OR h.listened_ms>=30000)";

/// The name an artist is blocked under. `artistKey` in `packages/client/src/taste.ts` matches it.
pub fn artist_key(column: &str) -> String {
    format!("lower(btrim({}))", album_artist(column))
}

/// True for a track `t` that nobody matching `who` (such as `=$1`) blocked, by song or by artist.
/// For anything Mint chooses; what a listener opens themselves always plays in full.
/// `NOT IN` reads the blocks once. As `NOT EXISTS`, PostgreSQL goes through all of them for every song of a big library.
pub fn allowed(who: &str) -> String {
    format!(
        "t.id NOT IN (SELECT e.track_id FROM music_exclusions e WHERE e.user_id{who}) \
         AND {} NOT IN (SELECT e.artist FROM music_artist_exclusions e WHERE e.user_id{who})",
        artist_key("t.artist")
    )
}

/// Joins `tracks t` to a list of songs by `id`, looking up one song at a time. PostgreSQL expects next to nothing to pass
/// all the checks on a song, so with a plain join it goes through the whole list again for every song of a big library.
pub fn song(id: &str) -> String {
    format!("CROSS JOIN LATERAL (SELECT * FROM tracks WHERE id={id} OFFSET 0) t")
}

/// Which of these library songs the listener blocked, for lists put together outside the database.
pub async fn blocked_songs(
    db: &PgPool,
    user: Uuid,
    songs: impl Iterator<Item = Uuid>,
) -> Result<HashSet<Uuid>, sqlx::Error> {
    let songs: Vec<Uuid> = songs.collect();
    let blocked: Vec<Uuid> = sqlx::query_scalar(
        "SELECT track_id FROM music_exclusions WHERE user_id=$1 AND track_id=ANY($2)",
    )
    .bind(user)
    .bind(&songs)
    .fetch_all(db)
    .await?;
    Ok(blocked.into_iter().collect())
}

/// Songs the listener knows and likes: liked, or heard more often than skipped.
pub fn known(user: &str) -> String {
    format!(
        "SELECT track_id FROM music_likes WHERE user_id={user} UNION \
         SELECT track_id FROM (SELECT track_id,completed,listened_ms FROM music_history WHERE user_id={user} \
           ORDER BY created_at DESC LIMIT 5000) h \
         GROUP BY track_id HAVING count(*) FILTER (WHERE {HEARD})>count(*) FILTER (WHERE NOT {HEARD})"
    )
}

/// Songs heard before but not played at all in the last week.
pub fn shelved(user: &str) -> String {
    format!(
        "SELECT track_id,max(created_at) AS last_played FROM music_history h WHERE user_id={user} \
         GROUP BY track_id HAVING max(created_at)<now()-interval '7 days' AND bool_or({HEARD})"
    )
}

/// Songs heard in the week around this day last year.
pub fn year_ago(user: &str) -> String {
    let day = "((now() AT TIME ZONE 'UTC')::date-interval '1 year')";
    format!(
        "SELECT track_id,max(created_at) AS last_played,count(*) AS plays FROM music_history h WHERE user_id={user} AND {HEARD} \
         AND created_at>=({day}-interval '3 days') AT TIME ZONE 'UTC' AND created_at<({day}+interval '4 days') AT TIME ZONE 'UTC' \
         GROUP BY track_id"
    )
}

/// Songs heard this month or last.
pub fn lately(user: &str) -> String {
    format!(
        "SELECT DISTINCT track_id FROM music_history h WHERE user_id={user} AND {HEARD} \
         AND created_at>=(date_trunc('month',now() AT TIME ZONE 'UTC')-interval '1 month') AT TIME ZONE 'UTC'"
    )
}

/// How one song went down with the listener. A play counts only once it was heard.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SongTaste {
    id: Uuid,
    artist: String,
    year: Option<i32>,
    plays: i64,
    completed: i64,
    skips: i64,
    last_played: DateTime<Utc>,
}

/// What the DJ on every device learns from: the listener's latest songs, newest first.
pub async fn songs(db: &PgPool, user: Uuid) -> Result<Vec<SongTaste>, sqlx::Error> {
    sqlx::query(&format!(
        "SELECT t.id,t.artist,t.year,count(*) FILTER (WHERE {HEARD}) AS plays, \
           count(*) FILTER (WHERE h.completed) AS completed, \
           count(*) FILTER (WHERE NOT {HEARD}) AS skips,max(h.created_at) AS last_played \
         FROM (SELECT track_id,completed,listened_ms,created_at FROM music_history WHERE user_id=$1 \
           ORDER BY created_at DESC LIMIT 5000) h JOIN tracks t ON t.id=h.track_id \
         WHERE octet_length(t.artist)<=1000 GROUP BY t.id ORDER BY last_played DESC,t.id LIMIT 2000"
    ))
    .bind(user)
    .fetch_all(db)
    .await?
    .iter()
    .map(|row| {
        Ok(SongTaste {
            id: row.try_get("id")?,
            artist: row.try_get("artist")?,
            year: row.try_get("year")?,
            plays: row.try_get("plays")?,
            completed: row.try_get("completed")?,
            skips: row.try_get("skips")?,
            last_played: row.try_get("last_played")?,
        })
    })
    .collect()
}
