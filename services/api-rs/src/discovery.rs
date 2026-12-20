//! Local-library discovery. The caller authenticates and revalidates the session.
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use chrono::{DateTime, SecondsFormat, Utc};
use serde::Serialize;
use sqlx::{PgPool, Row};
use std::{path::Path, time::Duration};
use uuid::Uuid;

use super::{
    recommend,
    taste::{self, HEARD},
};

#[derive(Debug)]
pub struct DiscoveryError {
    pub status: u16,
    pub message: &'static str,
}

impl std::fmt::Display for DiscoveryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message)
    }
}
impl std::error::Error for DiscoveryError {}
impl From<sqlx::Error> for DiscoveryError {
    fn from(_: sqlx::Error) -> Self {
        err(503, "Discovery storage unavailable.")
    }
}
fn err(status: u16, message: &'static str) -> DiscoveryError {
    DiscoveryError { status, message }
}

/// A shuffle that stays the same all day.
pub const DAILY_ORDER: &str = "md5((now() AT TIME ZONE 'UTC')::date::text || $2::text || t.id::text)";
/// Songs a mix is chosen from.
const MIX_POOL: i64 = 1000;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Discovery {
    pub explanation: String,
    pub items: Vec<DiscoveryItem>,
}

#[derive(Debug, Serialize)]
pub struct DiscoveryItem {
    pub item: PlayerItem,
    pub track: TrackView,
    pub reason: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayerItem {
    pub id: Uuid,
    pub title: String,
    #[serde(rename = "type")]
    pub kind: &'static str,
    pub artist: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub album: Option<String>,
    pub artist_id: String,
    pub album_id: String,
    pub duration: i64,
    pub thumb: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub explicit: bool,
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
    pub updated_at: String,
}

fn root_string(root: &Path) -> Result<String, DiscoveryError> {
    let value = root
        .to_str()
        .ok_or_else(|| err(400, "Invalid media root."))?;
    if !value.starts_with('/')
        || value.contains('\\')
        || value.chars().any(char::is_control)
        || value.split('/').any(|part| part == "." || part == "..")
        || value.contains("//")
    {
        return Err(err(400, "Invalid media root."));
    }
    Ok(value.trim_end_matches('/').to_owned())
}

fn item(row: &sqlx::postgres::PgRow, reason: String) -> Result<DiscoveryItem, sqlx::Error> {
    let id: Uuid = row.try_get("id")?;
    let artist: String = row.try_get("artist")?;
    let album: Option<String> = row.try_get("album")?;
    let title: String = row.try_get("title")?;
    let duration: Option<i32> = row.try_get("duration_sec")?;
    let fallback: Option<i32> = row.try_get("existing_duration_sec")?;
    let updated: DateTime<Utc> = row.try_get("updated_at")?;
    let artwork = format!("/api/artwork/{id}");
    let artist_id = format!("ar_{}", URL_SAFE_NO_PAD.encode(artist.as_bytes()));
    let album_id = format!(
        "al_{}",
        URL_SAFE_NO_PAD.encode(
            serde_json::to_vec(&[artist.as_str(), album.as_deref().unwrap_or("")])
                .expect("string serialization")
        )
    );
    Ok(DiscoveryItem {
        item: PlayerItem {
            id,
            title: title.clone(),
            kind: "track",
            artist: artist.clone(),
            album: album.clone(),
            artist_id,
            album_id,
            duration: i64::from(duration.or(fallback).unwrap_or(0).max(0)) * 1000,
            thumb: artwork.clone(),
            explicit: row.try_get("explicit")?,
        },
        track: TrackView {
            id,
            title,
            artist,
            album,
            year: row.try_get("year")?,
            duration_sec: duration,
            stage: row.try_get("stage")?,
            progress: row.try_get("progress")?,
            detail: row.try_get("detail")?,
            source: row.try_get("source")?,
            artwork_url: artwork,
            youtube_video_id: row.try_get("youtube_video_id")?,
            explicit: row.try_get("explicit")?,
            updated_at: updated.to_rfc3339_opts(SecondsFormat::Millis, true),
        },
        reason,
    })
}

const COLUMNS: &str = "t.id,t.title,t.artist,t.album,t.year,t.duration_sec,t.existing_duration_sec,t.stage::text AS stage,t.progress,\
    CASE WHEN $3::text IS NOT NULL AND left(coalesce(t.file_path,t.existing_file_path),char_length($3::text)+1)=$3::text || '/' THEN NULL ELSE t.detail END AS detail,\
    CASE WHEN $3::text IS NOT NULL AND left(coalesce(t.file_path,t.existing_file_path),char_length($3::text)+1)=$3::text || '/' THEN NULL ELSE t.source::text END AS source,\
    CASE WHEN $3::text IS NOT NULL AND left(coalesce(t.file_path,t.existing_file_path),char_length($3::text)+1)=$3::text || '/' THEN NULL ELSE t.youtube_video_id END AS youtube_video_id,t.updated_at,coalesce(t.explicit,false) AS explicit";

/// Songs `t` Mint can play and may pick for a listener. Binds the music folder, the listener and the acquired folder.
fn local() -> String {
    format!(
        "({}) AND octet_length(t.title)<=1000 AND octet_length(t.artist)<=1000 \
         AND octet_length(coalesce(t.album,''))<=1000 \
         AND t.progress NOT IN ('NaN'::real,'Infinity'::real,'-Infinity'::real) \
         AND {} AND {}",
        super::playback_queue::playable().replace("$2::text", "$3::text"),
        taste::allowed("=$2"),
        super::local_track::upload_access("$2")
    )
}

/// The playable ones of these songs, in this order, each with its reason.
pub async fn pick(
    pool: &PgPool,
    user_id: Uuid,
    media_root: &Path,
    acquired_root: Option<&Path>,
    songs: Vec<(Uuid, String)>,
) -> Result<Vec<DiscoveryItem>, DiscoveryError> {
    let ids: Vec<Uuid> = songs.iter().map(|(id, _)| *id).collect();
    let rows = sqlx::query(&format!("SELECT {COLUMNS} FROM tracks t WHERE t.id=ANY($4) AND {}", local()))
        .bind(root_string(media_root)?)
        .bind(user_id)
        .bind(acquired_root.map(root_string).transpose()?)
        .bind(ids)
        .fetch_all(pool)
        .await?;
    let mut found = std::collections::HashMap::new();
    for row in &rows {
        found.insert(row.try_get::<Uuid, _>("id")?, row);
    }
    let picked = songs.into_iter().filter_map(|(id, reason)| Some(item(found.remove(&id)?, reason)));
    Ok(picked.collect::<Result<_, _>>()?)
}

/// Returns at most 50 local tracks. Seeds are track UUIDs. Sonic and radio rank
/// stored analysis (learned v3 embeddings, else DSP vectors) over a bounded
/// candidate scan and require seeds; radio falls back to the seeded for-you mix
/// when the seeds have no usable analysis. Daily blends songs the listener knows
/// with unheard ones by the same artists, and changes each day.
/// Authentication and session revalidation belong to the caller; no provider
/// data or private-session events are fetched here.
pub async fn discover(
    pool: &PgPool,
    user_id: Uuid,
    media_root: &Path,
    acquired_root: Option<&Path>,
    mode: &str,
    seeds: &[Uuid],
    limit: usize,
) -> Result<Discovery, DiscoveryError> {
    if !matches!(
        mode,
        "recent" | "rediscover" | "last-year" | "daily" | "for-you" | "radio" | "sonic"
    ) {
        return Err(err(400, "Unsupported discovery mode."));
    }
    if !(1..=50).contains(&limit)
        || seeds.len() > 20
        || (matches!(mode, "recent" | "rediscover" | "last-year" | "daily") && !seeds.is_empty())
    {
        return Err(err(400, "Invalid discovery request."));
    }
    if matches!(mode, "sonic" | "radio") && seeds.is_empty() {
        return Err(err(400, "Choose one or more songs first."));
    }
    let root = root_string(media_root)?;
    let acquired = acquired_root.map(root_string).transpose()?;
    if let Some(path) = acquired_root {
        let valid = |root: &Path| {
            root.to_str().is_some_and(|value| {
                value == "/"
                    || value.strip_prefix('/').is_some_and(|id| {
                        !id.is_empty()
                            && id.len() <= 4096
                            && !id.contains('\\')
                            && !id.chars().any(char::is_control)
                            && id.split('/').all(|part| {
                                !part.is_empty() && part != "." && part != ".." && part.len() <= 255
                            })
                    })
            })
        };
        if !valid(media_root)
            || !valid(path)
            || media_root.starts_with(path)
            || path.starts_with(media_root)
        {
            return Err(err(400, "Invalid media root."));
        }
    }
    let local = local();
    let result = tokio::time::timeout(Duration::from_secs(30), async {
        let mut tx = pool.begin().await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY").execute(&mut *tx).await?;
        let columns = COLUMNS;
        let mut mode = mode;
        if matches!(mode, "sonic" | "radio") {
            if let Some(found) = similar(&mut tx, &local, columns, &root, user_id, &acquired, seeds, limit, mode == "radio").await? {
                tx.commit().await?;
                return Ok(found);
            }
            if mode == "sonic" {
                tx.commit().await?;
                return Ok(Discovery { explanation: "Sonic matches aren’t ready for these songs yet. Try different songs or check back later.".into(), items: Vec::new() });
            }
        }
        if mode == "radio" { mode = "for-you"; }
        let (sql, explanation) = match mode {
            "recent" => (format!("SELECT {columns},NULL::timestamptz AS last_played,false AS same_artist,false AS same_album,false AS unheard FROM tracks t WHERE {local} ORDER BY t.created_at DESC,t.id LIMIT $4"),
                "The newest songs in your library."),
            "rediscover" => (format!("SELECT {columns},h.last_played,false AS fresh FROM (SELECT * FROM ({}) s ORDER BY last_played,track_id LIMIT $4) h {} WHERE {local} ORDER BY h.last_played,t.id", taste::shelved("$2"), taste::song("h.track_id")),
                "Music you played before, ordered by how long it has been away."),
            "last-year" => (format!("SELECT {columns},h.last_played,false AS fresh FROM ({}) h {} WHERE {local} ORDER BY h.plays DESC,h.last_played DESC,t.id LIMIT $4", taste::year_ago("$2"), taste::song("h.track_id")),
                "What you played this week a year ago."),
            // Whether each song can play is checked last, because that is slow for a whole library.
            "daily" => (format!(r#"WITH known AS MATERIALIZED (
                  SELECT t.id,t.artist FROM ({}) k JOIN tracks t ON t.id=k.track_id WHERE t.stage IN ('ready','analyzing') AND {}),
                picks AS MATERIALIZED (
                  (SELECT t.id,false AS fresh FROM known t ORDER BY {DAILY_ORDER} LIMIT $4)
                  UNION ALL
                  (SELECT t.id,true FROM tracks t WHERE t.stage IN ('ready','analyzing') AND t.artist IN (SELECT artist FROM known)
                    AND t.id NOT IN (SELECT id FROM known)
                    AND NOT EXISTS (SELECT 1 FROM music_history h WHERE h.user_id=$2 AND h.track_id=t.id)
                    ORDER BY {DAILY_ORDER} LIMIT $4))
                SELECT {columns},p.fresh FROM picks p {} WHERE {local} ORDER BY {DAILY_ORDER}"#, taste::known("$2"), taste::allowed("=$2"), taste::song("p.id")),
                "Songs you love and a few you haven’t heard yet. New every day."),
            _ => (format!(r#"WITH history AS MATERIALIZED (
                  SELECT track_id,max(created_at) AS last_played,bool_or({HEARD}) AS heard FROM music_history h WHERE user_id=$2
                  AND NOT EXISTS (SELECT 1 FROM music_exclusions e WHERE e.user_id=$2 AND e.track_id=h.track_id)
                  GROUP BY track_id ORDER BY max(created_at) DESC,track_id LIMIT 2000),
                seed_ids AS MATERIALIZED (
                  SELECT id FROM (
                    SELECT id,min(priority) AS priority,max(at) AS at FROM (
                    SELECT unnest($5::uuid[]) AS id,0 AS priority,now() AS at
                    UNION ALL SELECT track_id,1,created_at FROM (SELECT track_id,created_at FROM music_likes WHERE user_id=$2
                      AND NOT EXISTS (SELECT 1 FROM music_exclusions e WHERE e.user_id=$2 AND e.track_id=music_likes.track_id)
                      ORDER BY created_at DESC,track_id LIMIT 100) liked WHERE cardinality($5::uuid[])=0
                    UNION ALL SELECT track_id,2,last_played FROM (SELECT * FROM history WHERE heard ORDER BY last_played DESC,track_id LIMIT 30) h WHERE cardinality($5::uuid[])=0
                    ) raw GROUP BY id
                  ) s WHERE NOT EXISTS (SELECT 1 FROM music_exclusions e WHERE e.user_id=$2 AND e.track_id=s.id)
                  ORDER BY priority,at DESC,id LIMIT 100),
                seeds AS MATERIALIZED (SELECT t.id,t.artist,t.album FROM tracks t JOIN seed_ids s ON s.id=t.id WHERE {local}),
                candidates AS MATERIALIZED (
                  (SELECT t.id FROM tracks t WHERE {local} AND EXISTS (SELECT 1 FROM seeds s WHERE s.artist=t.artist)
                    AND NOT EXISTS (SELECT 1 FROM seed_ids s WHERE s.id=t.id) ORDER BY t.id LIMIT 2000)
                  UNION
                  (SELECT t.id FROM tracks t WHERE {local} AND NOT EXISTS (SELECT 1 FROM seed_ids s WHERE s.id=t.id)
                    ORDER BY t.created_at DESC,t.id LIMIT 500))
                SELECT {columns},NULL::timestamptz AS last_played,
                  EXISTS(SELECT 1 FROM seeds s WHERE s.artist=t.artist) AS same_artist,
                  EXISTS(SELECT 1 FROM seeds s WHERE s.artist=t.artist AND s.album=t.album AND s.album IS NOT NULL AND s.album<>'') AS same_album,
                  NOT EXISTS(SELECT 1 FROM history h WHERE h.track_id=t.id) AS unheard,
                  EXISTS(SELECT 1 FROM seeds) AS has_seeds
                FROM candidates c JOIN tracks t ON t.id=c.id
                ORDER BY (CASE WHEN EXISTS(SELECT 1 FROM seeds s WHERE s.artist=t.artist) THEN 4 ELSE 0 END
                  + CASE WHEN EXISTS(SELECT 1 FROM seeds s WHERE s.artist=t.artist AND s.album=t.album AND s.album IS NOT NULL AND s.album<>'') THEN 2 ELSE 0 END
                  + CASE WHEN NOT EXISTS(SELECT 1 FROM history h WHERE h.track_id=t.id) THEN 1 ELSE 0 END) DESC,
                  md5((now() AT TIME ZONE 'UTC')::date::text || $2::text || t.id::text),t.id LIMIT $4"#),
                "A local mix based on your likes and listening history."),
        };
        let mut query = sqlx::query(&sql).bind(&root).bind(user_id).bind(&acquired)
            .bind(if matches!(mode, "daily" | "rediscover" | "last-year") { MIX_POOL } else { limit as i64 });
        if mode == "for-you" { query = query.bind(seeds); }
        let rows = query.fetch_all(&mut *tx).await?;
        let has_seeds = mode == "for-you" && rows.first().map(|r| r.try_get::<bool,_>("has_seeds")).transpose()?.unwrap_or(false);
        let order: Vec<usize> = if matches!(mode, "daily" | "rediscover" | "last-year") {
            let picks = rows.iter().map(|row| Ok((row.try_get("artist")?, row.try_get("fresh")?)))
                .collect::<Result<Vec<(String, bool)>, sqlx::Error>>()?;
            blend(&picks, limit)
        } else {
            (0..rows.len()).collect()
        };
        let mut items = Vec::with_capacity(order.len());
        for row in order.iter().map(|index| &rows[*index]) {
            let reason = match mode {
                "daily" => (if row.try_get("fresh")? { "New to you" } else { "One of your songs" }).to_owned(),
                "recent" => "Recently added".to_owned(),
                "last-year" => "Played a year ago".to_owned(),
                "rediscover" => format!("Last played {}", row.try_get::<DateTime<Utc>,_>("last_played")?.format("%Y-%m-%d")),
                _ if row.try_get::<bool,_>("same_album")? => format!("From the same album by {}", row.try_get::<String,_>("artist")?),
                _ if row.try_get::<bool,_>("same_artist")? => format!("More {}, based on {}", row.try_get::<String,_>("artist")?, if seeds.is_empty() { "what you like" } else { "your picks" }),
                _ if row.try_get::<bool, _>("unheard")? => "Not in your recent listening history".to_owned(),
                _ => "From elsewhere in your library".to_owned(),
            };
            items.push(item(row, reason)?);
        }
        tx.commit().await?;
        let explanation = if mode == "for-you" && !has_seeds { "Like songs and keep listening to make this mix yours." } else if mode == "daily" && items.is_empty() { "Like songs and keep listening, and your mix will show up here." } else if mode == "rediscover" && items.is_empty() { "Songs you haven’t played in a while will show up here." } else if mode == "last-year" && items.is_empty() { "Songs from this week last year will show up here." } else { explanation };
        Ok::<_,sqlx::Error>(Discovery { explanation: explanation.into(), items })
    }).await;
    result
        .map_err(|_| err(503, "Discovery storage unavailable."))?
        .map_err(Into::into)
}

/// Chooses `limit` songs from `(artist, fresh)` picks, in their order: two the listener knows, then
/// a fresh one, with no artist twice in a row or taking over while there are others to play.
pub fn blend(picks: &[(String, bool)], limit: usize) -> Vec<usize> {
    let mut chosen: Vec<usize> = Vec::with_capacity(limit);
    let mut used = vec![false; picks.len()];
    let mut counts = std::collections::HashMap::<&str, usize>::new();
    let mut cap = 3;
    while chosen.len() < limit.min(picks.len()) {
        let fresh = chosen.len() % 3 == 2;
        let last = chosen.last().map(|index| picks[*index].0.as_str());
        let find = |fresh: bool, repeat: bool| {
            picks.iter().enumerate().position(|(index, (artist, new))| {
                !used[index]
                    && *new == fresh
                    && counts.get(artist.as_str()).is_none_or(|count| *count < cap)
                    && (repeat || last != Some(artist))
            })
        };
        let next = find(fresh, false)
            .or_else(|| find(!fresh, false))
            .or_else(|| find(fresh, true))
            .or_else(|| find(!fresh, true));
        match next {
            Some(index) => {
                used[index] = true;
                *counts.entry(&picks[index].0).or_default() += 1;
                chosen.push(index);
            }
            None => cap *= 2,
        }
    }
    chosen
}

const PROFILE_SQL: &str = "SELECT t.id,t.artist,(a.result->'similarity')::text AS similarity,\
    (a.result->'embedding')::text AS embedding,(a.result->'tempo'->>'bpm')::float8 AS bpm,\
    a.result->'key'->>'camelot' AS camelot,\
    coalesce((a.result->'attributes'->>'energy')::float8,(a.result->'classification'->>'arousal')::float8) AS energy \
    FROM track_analysis a JOIN tracks t ON t.id=a.track_id \
    WHERE a.result IS NOT NULL AND a.status NOT IN ('failed','cancelled') AND a.version>=2";
/// Bounded brute-force scan; deterministic per seed set so results are stable.
const SCAN_LIMIT: i64 = 2000;

fn profile(row: &sqlx::postgres::PgRow) -> Result<recommend::Profile, sqlx::Error> {
    let parse = |column: &str| -> Result<Option<serde_json::Value>, sqlx::Error> {
        Ok(row
            .try_get::<Option<String>, _>(column)?
            .and_then(|text| serde_json::from_str(&text).ok()))
    };
    let similarity = parse("similarity")?;
    let embedding = parse("embedding")?;
    Ok(recommend::Profile::new(
        row.try_get("id")?,
        row.try_get("artist")?,
        similarity.as_ref(),
        embedding.as_ref(),
        row.try_get("bpm")?,
        row.try_get::<Option<String>, _>("camelot")?.as_deref(),
        row.try_get("energy")?,
    ))
}

/// The most songs one request puts in order.
pub const ARRANGE_LIMIT: usize = 500;

/// Puts these songs in the order their measured sound suggests, keeping `size` of them.
pub async fn arrange(
    db: impl sqlx::PgExecutor<'_>,
    user_id: Uuid,
    ids: &[Uuid],
    flow: recommend::Flow,
    size: usize,
) -> Result<Vec<Uuid>, sqlx::Error> {
    let rows = sqlx::query(&format!(
        "{PROFILE_SQL} AND {} AND t.id=any($2)",
        super::local_track::upload_access("$1")
    ))
    .bind(user_id)
    .bind(ids)
    .fetch_all(db)
    .await?;
    let profiles = rows.iter().map(profile).collect::<Result<Vec<_>, _>>()?;
    let ids = ids.to_vec();
    // Comparing hundreds of songs with each other takes a moment.
    tokio::task::spawn_blocking(move || recommend::arrange(&ids, &profiles, flow, size))
        .await
        .map_err(|_| sqlx::Error::WorkerCrashed)
}

/// At most `size` of these songs, in the order a DJ would play them. With `first` the first one starts the set.
pub async fn mix(db: &PgPool, user_id: Uuid, ids: &[Uuid], size: usize, vibe: recommend::Vibe, first: bool) -> Result<Vec<Uuid>, sqlx::Error> {
    let rows = sqlx::query(&format!("{PROFILE_SQL} AND {} AND t.id=any($2)", super::local_track::upload_access("$1"))).bind(user_id).bind(ids).fetch_all(db).await?;
    let profiles = rows.iter().map(profile).collect::<Result<Vec<_>, _>>()?;
    let ids = ids.to_vec();
    let pick = (Uuid::new_v4().as_u128() % 100_000) as usize;
    tokio::task::spawn_blocking(move || recommend::mix(&recommend::choose(&ids, &profiles, size, first, pick), &profiles, vibe, first)).await.map_err(|_| sqlx::Error::WorkerCrashed)
}

#[allow(clippy::too_many_arguments)]
async fn similar(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    local: &str,
    columns: &str,
    root: &str,
    user_id: Uuid,
    acquired: &Option<String>,
    seeds: &[Uuid],
    limit: usize,
    radio: bool,
) -> Result<Option<Discovery>, sqlx::Error> {
    let seed_rows = sqlx::query(&format!("{PROFILE_SQL} AND {local} AND t.id=any($4)"))
        .bind(root)
        .bind(user_id)
        .bind(acquired)
        .bind(seeds)
        .fetch_all(&mut **tx)
        .await?;
    let mut seed_profiles = Vec::with_capacity(seed_rows.len());
    for row in &seed_rows {
        seed_profiles.push(profile(row)?);
    }
    // Keep caller order so radio starts from the first pick.
    seed_profiles.sort_by_key(|p| seeds.iter().position(|s| *s == p.id));
    let Some(start) = seed_profiles.first().cloned() else {
        return Ok(None);
    };
    let key = seeds
        .iter()
        .map(Uuid::to_string)
        .collect::<Vec<_>>()
        .join(",");
    // Chosen by id first: the measurements of a whole library take seconds to read.
    let rows = sqlx::query(&format!(
        "{PROFILE_SQL} AND t.id IN (SELECT t.id FROM track_analysis a JOIN tracks t ON t.id=a.track_id \
           WHERE a.result IS NOT NULL AND a.status NOT IN ('failed','cancelled') AND a.version>=2 AND {local} AND NOT (t.id=any($4)) \
           ORDER BY md5(t.id::text || $5),t.id LIMIT {SCAN_LIMIT}) ORDER BY md5(t.id::text || $5),t.id"
    ))
        .bind(root).bind(user_id).bind(acquired).bind(seeds).bind(&key)
        .fetch_all(&mut **tx).await?;
    let mut candidates = Vec::with_capacity(rows.len());
    for row in &rows {
        candidates.push(profile(row)?);
    }
    let picks = recommend::rank(
        &seed_profiles,
        &candidates,
        limit,
        if radio { 0.05 } else { 0.0 },
    );
    if picks.is_empty() {
        return Ok(None);
    }
    let picks = if radio {
        recommend::sequence(&start, picks, &candidates)
    } else {
        picks
    };
    let ids: Vec<Uuid> = picks.iter().map(|p| p.id).collect();
    let rows = sqlx::query(&format!("SELECT {columns},NULL::timestamptz AS last_played FROM tracks t WHERE {local} AND t.id=any($4)"))
        .bind(root).bind(user_id).bind(acquired).bind(&ids)
        .fetch_all(&mut **tx).await?;
    let mut items = Vec::with_capacity(picks.len());
    for pick in &picks {
        let Some(row) = rows
            .iter()
            .find(|r| r.try_get::<Uuid, _>("id").is_ok_and(|id| id == pick.id))
        else {
            continue;
        };
        let reason = match (radio, pick.learned) {
            (true, _) => "Flows on in tempo, key and sound",
            (false, true) => "Sounds like your picks",
            (false, false) => "Similar measured timbre and energy",
        };
        items.push(item(row, reason.to_owned())?);
    }
    Ok(Some(Discovery {
        explanation: if radio {
            "A radio station that flows from your picks by sound, tempo and key."
        } else {
            "Songs that sound like your picks."
        }
        .into(),
        items,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mixes_vary_artists_and_add_new_songs() {
        let pick = |artist: &str, fresh| (artist.to_owned(), fresh);
        let mut picks = vec![pick("A", false); 10];
        picks.extend(vec![pick("B", false); 4]);
        picks.extend(vec![pick("C", true); 4]);
        let mix = blend(&picks, 9);
        let artists: Vec<&str> = mix.iter().map(|i| picks[*i].0.as_str()).collect();
        assert_eq!(artists, ["A", "B", "C", "A", "B", "C", "A", "B", "C"]);
        // One artist is all there is: the mix still fills up, each song once.
        let mut one = blend(&vec![pick("A", false); 20], 15);
        one.dedup();
        assert_eq!(one.len(), 15);
        assert!(blend(&[], 50).is_empty());
    }
    #[test]
    fn validates_root() {
        assert_eq!(root_string(Path::new("/music/")).unwrap(), "/music");
        assert_eq!(root_string(Path::new("/")).unwrap(), "");
        for path in ["music", "/music/../outside", "/music//bad", "/music\\bad"] {
            assert!(root_string(Path::new(path)).is_err());
        }
    }
}
