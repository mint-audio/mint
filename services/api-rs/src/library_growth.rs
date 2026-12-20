//! Background library growth: slowly acquires the rest of albums members listen to, the full
//! catalogues of their favourite artists (re-checked for new releases) and a few similar artists.
//!
//! Everything it queues is flagged `acquisition_jobs.background`, which the acquisition worker
//! claims only when no member or DJ job is due; any member request for the same song clears the flag.
use super::browser_catalog_search::{catalog_origin, in_background, query_artist, YtItem};
use super::catalog_pages::{self, AlbumCandidate, Picked};
use super::song_requests::{background_in, enabled, AdmissionError};
use super::*;
use serde_json::{json, Value};

const FIRST_RUN_DELAY: Duration = Duration::from_secs(120);
const CYCLE: Duration = Duration::from_secs(600);
const ALBUMS_PER_CYCLE: usize = 3;
const TRACKS_PER_ALBUM: usize = 30;
const BACKGROUND_QUEUE_CAP: i64 = 40;
const FULL_ARTIST_PLAYS: i64 = 5;
const PROBE_ALBUMS: i32 = 2;
const PROBES_PENDING_CAP: i64 = 12;
const RECHECK_DAYS: i32 = 7;

async fn setting(state: &State, key: &str) -> Result<Option<Value>, ()> {
    let raw: Option<String> = sqlx::query_scalar("SELECT value FROM djx_settings WHERE key=$1")
        .bind(key)
        .fetch_optional(&state.db)
        .await
        .map_err(|_| ())?;
    Ok(raw.and_then(|text| serde_json::from_str(&text).ok()))
}

async fn save(state: &State, key: &str, value: &Value) -> Result<(), ()> {
    sqlx::query(
        "INSERT INTO djx_settings (key,value,updated_at) VALUES ($1,$2,now())
         ON CONFLICT (key) DO UPDATE SET value=EXCLUDED.value, updated_at=now()",
    )
    .bind(key)
    .bind(value.to_string())
    .execute(&state.db)
    .await
    .map(|_| ())
    .map_err(|_| ())
}

async fn is_enabled(state: &State) -> Result<bool, ()> {
    Ok(setting(state, "growth")
        .await?
        .and_then(|value| value.get("enabled").and_then(Value::as_bool))
        .unwrap_or(false))
}

/// Starts the periodic grower. It idles unless an administrator turns growth on.
pub(super) fn spawn(state: State) {
    if !enabled() {
        return;
    }
    tokio::spawn(async move {
        tokio::time::sleep(FIRST_RUN_DELAY).await;
        loop {
            if is_enabled(&state).await == Ok(true) {
                let _ = in_background(cycle(&state, false)).await;
            }
            tokio::time::sleep(CYCLE).await;
        }
    });
}

struct Budget {
    albums: usize,
    queued: usize,
    notes: Vec<String>,
}

/// What queueing one album came to.
pub(super) struct AlbumQueued {
    /// Songs that will be downloaded.
    pub(super) queued: usize,
    /// Songs that can't be played yet, as on an album that isn't fully out.
    pub(super) missing: usize,
    /// The database gave way on some songs, so they are worth asking for again.
    pub(super) failed: bool,
}

/// Adds an album's songs for `user` as background jobs. `None` means the album could not be read.
/// With `skip_known`, songs Mint already has are left alone instead of joining the user's library.
pub(super) async fn queue_album(
    state: &State,
    user: Uuid,
    album_id: &str,
    limit: usize,
    skip_known: bool,
) -> Option<AlbumQueued> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(40);
    let candidates = catalog_pages::verified_album_candidates(album_id, deadline, clean_songs::only(&state.db, user).await)
        .await
        .ok()?;
    let mut result = AlbumQueued {
        queued: 0,
        missing: 0,
        failed: false,
    };
    for AlbumCandidate { video_id, source, explicit } in candidates.into_iter().take(limit) {
        let Some((source, artwork)) = source else {
            result.missing += 1;
            continue;
        };
        if skip_known {
            let known: Result<Option<i32>, _> =
                sqlx::query_scalar("SELECT 1 FROM tracks WHERE youtube_video_id=$1 LIMIT 1")
                    .bind(&video_id)
                    .fetch_optional(&state.db)
                    .await;
            if !matches!(known, Ok(None)) {
                continue;
            }
        }
        let Ok(mut tx) = state.db.begin().await else {
            result.failed = true;
            continue;
        };
        let accepted = match clean_songs::admit_picked(&mut tx, user, Picked { source, artwork, explicit }).await {
            Ok(accepted) => accepted,
            // Asking again would end the same way.
            Err(AdmissionError::Conflict | AdmissionError::Explicit) => continue,
            Err(AdmissionError::Storage) => {
                result.failed = true;
                continue;
            }
        };
        if (accepted.needs_queue && background_in(&mut tx, accepted.track_id).await.is_err())
            || tx.commit().await.is_err()
        {
            result.failed = true;
            continue;
        }
        result.queued += usize::from(accepted.needs_queue);
    }
    Some(result)
}

/// Queues one album's missing songs as background jobs; returns how many songs were queued.
async fn grow_album(
    state: &State,
    user: Uuid,
    album_id: &str,
    label: &str,
    budget: &mut Budget,
) -> usize {
    let Some(AlbumQueued { queued, .. }) =
        queue_album(state, user, album_id, TRACKS_PER_ALBUM, true).await
    else {
        return 0;
    };
    let _ = sqlx::query(
        "INSERT INTO growth_albums(album_id,title,artist,queued) VALUES($1,$2,'',$3) ON CONFLICT (album_id) DO NOTHING",
    )
    .bind(album_id)
    .bind(label)
    .bind(queued as i32)
    .execute(&state.db)
    .await;
    budget.albums = budget.albums.saturating_sub(1);
    budget.queued += queued;
    if queued > 0 {
        budget.notes.push(format!("{label} ({queued} songs)"));
    }
    queued
}

async fn album_known(state: &State, id: &str) -> bool {
    sqlx::query_scalar::<_, i32>("SELECT 1 FROM growth_albums WHERE album_id=$1")
        .bind(id)
        .fetch_optional(&state.db)
        .await
        .map(|row| row.is_some())
        .unwrap_or(true)
}

/// Finishes albums members have been listening to.
async fn complete_listened_albums(state: &State, origin: &url::Url, budget: &mut Budget) {
    let rows: Vec<(Uuid, String, String)> = sqlx::query_as(
        "SELECT (array_agg(h.user_id ORDER BY h.created_at DESC))[1], t.artist, t.album
         FROM music_history h JOIN tracks t ON t.id=h.track_id
         WHERE h.created_at>now()-interval '60 days' AND (h.completed OR h.listened_ms>=60000)
           AND coalesce(t.album,'')<>'' AND coalesce(t.artist,'')<>''
         GROUP BY t.artist,t.album ORDER BY max(h.created_at) DESC LIMIT 25",
    )
    .fetch_all(&state.db)
    .await
    .unwrap_or_default();
    for (user, artist, album) in rows {
        if budget.albums == 0 {
            break;
        }
        let miss = format!(
            "miss:{}|{}",
            catalog_pages::normalize(&artist),
            catalog_pages::normalize(&album)
        );
        if album_known(state, &miss).await {
            continue;
        }
        // A lookup that failed, or gave way to listeners for too long, is asked again next time.
        let Ok(found) = catalog_pages::search_album_id(origin, &artist, &album).await else {
            continue;
        };
        let Some(id) = found else {
            let _ = sqlx::query("INSERT INTO growth_albums(album_id,title,artist) VALUES($1,$2,$3) ON CONFLICT DO NOTHING")
                .bind(&miss)
                .bind(&album)
                .bind(&artist)
                .execute(&state.db)
                .await;
            continue;
        };
        let _ = sqlx::query("INSERT INTO growth_albums(album_id,title,artist) VALUES($1,$2,$3) ON CONFLICT DO NOTHING")
            .bind(&miss)
            .bind(&album)
            .bind(&artist)
            .execute(&state.db)
            .await;
        if album_known(state, &id).await {
            continue;
        }
        grow_album(state, user, &id, &format!("{album} by {artist}"), budget).await;
    }
}

/// Promotes artists a member plays a lot, counting features and collaborations, to full-catalogue tracking.
async fn track_favourite_artists(state: &State, origin: &url::Url) {
    let rows: Vec<(String, i64, Uuid)> = sqlx::query_as(
        "SELECT a.id, count(*) AS plays, (array_agg(h.user_id ORDER BY h.created_at DESC))[1]
         FROM music_history h JOIN tracks t ON t.id=h.track_id JOIN acquisition_jobs j ON j.track_id=t.id
         CROSS JOIN LATERAL jsonb_array_elements_text(
           CASE WHEN jsonb_typeof(j.source_snapshot->'artist_ids')='array' THEN j.source_snapshot->'artist_ids' ELSE '[]'::jsonb END) a(id)
         WHERE h.created_at>now()-interval '90 days' AND (h.completed OR h.listened_ms>=60000)
         GROUP BY a.id HAVING count(*)>=$1 ORDER BY plays DESC LIMIT 6",
    )
    .bind(FULL_ARTIST_PLAYS)
    .fetch_all(&state.db)
    .await
    .unwrap_or_default();
    for (artist_id, _, user) in rows {
        let existing: Option<String> =
            sqlx::query_scalar("SELECT tier FROM growth_artists WHERE artist_id=$1")
                .bind(&artist_id)
                .fetch_optional(&state.db)
                .await
                .ok()
                .flatten();
        match existing.as_deref() {
            Some("full") => continue,
            Some(_) => {
                let _ = sqlx::query(
                    "UPDATE growth_artists SET tier='full',completed_at=NULL WHERE artist_id=$1",
                )
                .bind(&artist_id)
                .execute(&state.db)
                .await;
            }
            None => {
                let Ok(artist) = query_artist(origin, &artist_id).await else {
                    continue;
                };
                let _ = sqlx::query(
                    "INSERT INTO growth_artists(artist_id,name,tier,user_id) VALUES($1,$2,'full',$3) ON CONFLICT DO NOTHING",
                )
                .bind(&artist_id)
                .bind(&artist.name)
                .bind(user)
                .execute(&state.db)
                .await;
            }
        }
    }
}

fn albums_of(items: &[YtItem]) -> Vec<&YtItem> {
    items
        .iter()
        .filter(|item| {
            item.kind == "album" && catalog_pages::valid_album_browse_id(&item.provider_id)
        })
        .collect()
}

/// Queues an artist's missing albums/EPs and records similar artists as probes.
async fn grow_artist(
    state: &State,
    origin: &url::Url,
    artist_id: &str,
    name: &str,
    tier: &str,
    user: Uuid,
    budget: &mut Budget,
) {
    let Ok(page) = query_artist(origin, artist_id).await else {
        let _ = sqlx::query("UPDATE growth_artists SET last_checked=now() WHERE artist_id=$1")
            .bind(artist_id)
            .execute(&state.db)
            .await;
        return;
    };
    let mut remaining = 0;
    let mut done = 0;
    for album in albums_of(&page.items) {
        if tier == "probe" && done >= PROBE_ALBUMS {
            break;
        }
        if album_known(state, &album.provider_id).await {
            done += 1;
            continue;
        }
        if budget.albums == 0 {
            remaining += 1;
            continue;
        }
        grow_album(
            state,
            user,
            &album.provider_id,
            &format!("{} by {name}", album.title),
            budget,
        )
        .await;
        done += 1;
    }
    let finished = remaining == 0;
    let _ = sqlx::query(
        "UPDATE growth_artists SET last_checked=now(),albums_done=$2,
           completed_at=CASE WHEN $3 THEN coalesce(completed_at,now()) ELSE NULL END WHERE artist_id=$1",
    )
    .bind(artist_id)
    .bind(done)
    .bind(finished)
    .execute(&state.db)
    .await;
    if tier == "full" {
        let pending: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM growth_artists WHERE tier='probe' AND completed_at IS NULL",
        )
        .fetch_one(&state.db)
        .await
        .unwrap_or(PROBES_PENDING_CAP);
        let mut room = (PROBES_PENDING_CAP - pending).clamp(0, 3);
        for related in page.items.iter().filter(|item| item.kind == "artist") {
            if room == 0 {
                break;
            }
            if !browser_catalog_search::valid_yt_artist_id(&related.provider_id) {
                continue;
            }
            let added = sqlx::query(
                "INSERT INTO growth_artists(artist_id,name,tier,discovered_from,user_id) VALUES($1,$2,'probe',$3,$4) ON CONFLICT DO NOTHING",
            )
            .bind(&related.provider_id)
            .bind(&related.title)
            .bind(name)
            .bind(user)
            .execute(&state.db)
            .await
            .map(|done| done.rows_affected())
            .unwrap_or(0);
            room -= added as i64;
        }
    }
}

async fn cycle(state: &State, force: bool) -> Result<Value, ()> {
    let origin = catalog_origin().ok_or(())?;
    let counts: (i64, i64, i64) = sqlx::query_as(
        "SELECT count(*) FILTER (WHERE state='queued' AND NOT background),
                count(*) FILTER (WHERE state='running'),
                count(*) FILTER (WHERE state='queued' AND background) FROM acquisition_jobs",
    )
    .fetch_one(&state.db)
    .await
    .map_err(|_| ())?;
    let outcome = if !force && (counts.0 > 0 || counts.1 > 0) {
        json!({ "skipped": "Members' songs are still downloading." })
    } else if super::storage_space(state).await.is_some_and(|space| space.low()) {
        json!({ "skipped": "Storage is getting low." })
    } else if counts.2 >= BACKGROUND_QUEUE_CAP {
        json!({ "skipped": "Plenty of growth is already queued." })
    } else {
        let mut budget = Budget {
            albums: ALBUMS_PER_CYCLE,
            queued: 0,
            notes: Vec::new(),
        };
        track_favourite_artists(state, origin).await;
        complete_listened_albums(state, origin, &mut budget).await;
        let due: Vec<(String, String, String, Uuid)> = sqlx::query_as(
            "SELECT artist_id,name,tier,user_id FROM growth_artists
             WHERE (completed_at IS NULL AND (tier='full' OR albums_done<$1)) OR (tier='full' AND last_checked<now()-make_interval(days=>$2))
             ORDER BY (tier='full') DESC, last_checked NULLS FIRST LIMIT 4",
        )
        .bind(PROBE_ALBUMS)
        .bind(RECHECK_DAYS)
        .fetch_all(&state.db)
        .await
        .map_err(|_| ())?;
        for (artist_id, name, tier, user) in due {
            if budget.albums == 0 {
                break;
            }
            grow_artist(state, origin, &artist_id, &name, &tier, user, &mut budget).await;
        }
        json!({ "queued": budget.queued, "notes": budget.notes })
    };
    let mut result = outcome;
    result["at"] = json!(chrono::Utc::now().to_rfc3339());
    save(state, "growth_last", &result).await?;
    Ok(result)
}

pub(super) async fn get(AxumState(state): AxumState<State>, headers: HeaderMap) -> Response {
    if let Err(response) = library_admin::admin(&state, &headers).await {
        return response;
    }
    let Ok(artists) = sqlx::query_as::<_, (String, String, String, Option<String>, i32, bool, Option<String>)>(
        "SELECT artist_id,name,tier,discovered_from,albums_done,completed_at IS NOT NULL,last_checked::text
         FROM growth_artists ORDER BY (tier='full') DESC, created_at DESC LIMIT 24",
    )
    .fetch_all(&state.db)
    .await else { return unavailable() };
    let Ok(counts) = sqlx::query_as::<_, (i64, i64)>(
        "SELECT count(*) FILTER (WHERE state='queued' AND background), count(*) FILTER (WHERE state='running' AND background) FROM acquisition_jobs",
    )
    .fetch_one(&state.db)
    .await else { return unavailable() };
    let (Ok(enabled), Ok(last)) = (
        is_enabled(&state).await,
        setting(&state, "growth_last").await,
    ) else {
        return unavailable();
    };
    Json(json!({
        "enabled": enabled,
        "queued": counts.0,
        "running": counts.1,
        "last": last,
        "artists": artists.into_iter().map(|(id, name, tier, from, albums, complete, checked)| json!({
            "id": id, "name": name, "tier": tier, "discoveredFrom": from, "albums": albums,
            "complete": complete, "lastChecked": checked,
        })).collect::<Vec<_>>(),
    }))
    .into_response()
}

pub(super) async fn post(AxumState(state): AxumState<State>, request: Request) -> Response {
    let headers = request.headers().clone();
    if let Err(response) = library_admin::admin(&state, &headers).await {
        return response;
    }
    let input = match library_admin::json_input(&state, request).await {
        Ok(input) => input,
        Err(response) => return response,
    };
    match input.get("action").and_then(Value::as_str) {
        Some("toggle") => {
            let Some(on) = input.get("enabled").and_then(Value::as_bool) else {
                return error(StatusCode::BAD_REQUEST, "Invalid request");
            };
            if save(&state, "growth", &json!({ "enabled": on }))
                .await
                .is_err()
            {
                return unavailable();
            }
        }
        Some("run") => {
            match is_enabled(&state).await {
                Ok(true) => {}
                Ok(false) => {
                    return error(StatusCode::CONFLICT, "Turn background growth on first.")
                }
                Err(()) => return unavailable(),
            }
            let background = state.clone();
            tokio::spawn(async move {
                let _ = in_background(cycle(&background, true)).await;
            });
        }
        _ => return error(StatusCode::BAD_REQUEST, "Invalid request"),
    }
    get(AxumState(state), headers).await
}
