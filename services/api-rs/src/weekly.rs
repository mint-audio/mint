//! New for you: every Monday, songs a listener never played, by artists close to the ones they love.
//!
//! The list is only catalog entries. A song is downloaded when someone plays or adds it.
use super::browser_catalog_search::{catalog_origin, in_background};
use super::browser_home::{self, MIX_SONGS};
use super::catalog_pages::{library_refs, normalize, valid_artist_browse_id, PageRow};
use super::{music_state_routes as routes, *};
use chrono::{Datelike, Duration as Span, NaiveDate, Utc};
use serde_json::{json, Value};
use std::collections::HashSet;

const SONGS: usize = 30;
const PER_ARTIST: usize = 3;
/// Artists each mix starts from, out of this many favourites, and how many like each it looks at.
const SEEDS: i64 = 6;
const FAVOURITES: i64 = 24;
const RELATED: usize = 4;
/// Earlier songs remembered. They come back only when an artist has nothing else left.
const OFFERED: i32 = 600;
const FIRST_RUN: Duration = Duration::from_secs(90);
const IDLE: Duration = Duration::from_secs(600);
/// The catalog asks its provider at most once a second; this leaves room for others.
const PAUSE: Duration = Duration::from_millis(1200);

pub(super) fn spawn(state: State) {
    let Some(origin) = catalog_origin() else { return };
    tokio::spawn(async move {
        tokio::time::sleep(FIRST_RUN).await;
        loop {
            let made = linked::watch(state.links.clone(), None, in_background(next(&state.db, origin, Utc::now().date_naive()))).await;
            tokio::time::sleep(if matches!(made, Ok(true)) { PAUSE } else { IDLE }).await;
        }
    });
}

fn monday(date: NaiveDate) -> NaiveDate {
    date - Span::days(i64::from(date.weekday().num_days_from_monday()))
}

/// Makes one mix that is due. False when there is none. A mix that can't be made now keeps last
/// week's songs and is tried again later that day.
async fn next(db: &PgPool, origin: &url::Url, today: NaiveDate) -> Result<bool, sqlx::Error> {
    let week = monday(today);
    let due: Option<Uuid> = sqlx::query_scalar(
        "INSERT INTO music_weekly_mixes(user_id) SELECT u.id FROM users u LEFT JOIN music_weekly_mixes w ON w.user_id=u.id \
         WHERE u.status='active' AND w.week IS DISTINCT FROM $1 AND (w.tried_at IS NULL OR w.tried_at<now()-interval '6 hours') \
           AND (EXISTS (SELECT 1 FROM music_history h WHERE h.user_id=u.id AND h.created_at>now()-interval '30 days') \
             OR EXISTS (SELECT 1 FROM music_artist_picks p WHERE p.user_id=u.id)) \
         ORDER BY w.tried_at NULLS FIRST,u.id LIMIT 1 \
         ON CONFLICT (user_id) DO UPDATE SET tried_at=now() RETURNING user_id",
    )
    .bind(week)
    .fetch_optional(db)
    .await?;
    let Some(user) = due else { return Ok(false) };
    let songs = find(db, origin, user, week).await?;
    if songs.len() >= MIX_SONGS as usize {
        let videos: Vec<&str> = songs.iter().filter_map(|song| song["videoId"].as_str()).collect();
        sqlx::query(
            "UPDATE music_weekly_mixes SET week=$2,songs=$3,offered=($4::text[]||offered)[1:$5] WHERE user_id=$1",
        )
        .bind(user)
        .bind(week)
        .bind(Value::Array(songs.clone()))
        .bind(&videos)
        .bind(OFFERED)
        .execute(db)
        .await?;
        happened::note(happened::Happened::Mixed { user });
    }
    Ok(true)
}

/// A song and its lead artist, for telling whether the listener already had it under another id.
fn key(title: &str, artist: &str) -> (String, String) {
    (normalize(title), normalize(artist.split(", ").next().unwrap_or(artist)))
}

async fn find(db: &PgPool, origin: &url::Url, user: Uuid, week: NaiveDate) -> Result<Vec<Value>, sqlx::Error> {
    let loved: Vec<(String, bool)> = sqlx::query_as(&format!(
        "WITH top AS (SELECT {lead} AS name,count(*) AS songs FROM ({}) k JOIN tracks t ON t.id=k.track_id \
           WHERE {} GROUP BY 1 ORDER BY songs DESC,name LIMIT {FAVOURITES}) \
         SELECT name,row_number() OVER (ORDER BY md5($2::text||$1::text||name))<={SEEDS} FROM top",
        taste::known("$1"),
        taste::allowed("=$1"),
        lead = playback_queue::album_artist("t.artist"),
    ))
    .bind(user)
    .bind(week)
    .fetch_all(db)
    .await?;
    let mut known: HashSet<String> = loved.iter().map(|(name, _)| normalize(name)).collect();
    known.extend(browser_home::blocked_artists(db, user).await?);
    let mut seeds: Vec<(String, Option<String>)> =
        loved.into_iter().filter(|(_, seed)| *seed).map(|(name, _)| (name, None)).collect();
    if seeds.len() < SEEDS as usize {
        // Someone new has only the artists they picked.
        for pick in starters::picked(db, user).await? {
            if known.insert(normalize(&pick.name)) {
                seeds.push((pick.name, Some(pick.id)));
            }
        }
        seeds.truncate(SEEDS as usize);
    }
    let deadline = tokio::time::Instant::now() + Duration::from_secs(600);
    let mut near: Vec<Vec<String>> = Vec::new();
    for (name, id) in seeds {
        let id = match id {
            Some(id) => Some(id),
            None => browser_home::resolve_artist(db, origin, &name, deadline).await,
        };
        tokio::time::sleep(PAUSE).await;
        let Some(id) = id else { continue };
        let Some(page) = browser_home::artist_page(origin, id, deadline).await else { continue };
        near.push(
            page.items
                .iter()
                .filter(|item| item.kind == "artist" && valid_artist_browse_id(&item.provider_id))
                .filter(|item| known.insert(normalize(&item.title)))
                .take(RELATED)
                .map(|item| item.provider_id.clone())
                .collect(),
        );
    }
    let heard: Vec<(String, String, Option<String>)> = sqlx::query_as(
        "SELECT t.title,t.artist,t.youtube_video_id FROM tracks t WHERE t.id IN (\
           SELECT track_id FROM music_history WHERE user_id=$1 UNION SELECT track_id FROM music_likes WHERE user_id=$1 \
           UNION SELECT track_id FROM user_tracks WHERE user_id=$1)",
    )
    .bind(user)
    .fetch_all(db)
    .await?;
    let offered: Vec<String> = sqlx::query_scalar("SELECT offered FROM music_weekly_mixes WHERE user_id=$1")
        .bind(user)
        .fetch_optional(db)
        .await?
        .unwrap_or_default();
    let mut videos: HashSet<String> = heard.iter().filter_map(|row| row.2.clone()).collect();
    let mut names: HashSet<_> = heard.iter().map(|(title, artist, _)| key(title, artist)).collect();
    let clean = clean_songs::only(db, user).await;
    let mut found: Vec<std::vec::IntoIter<Value>> = Vec::new();
    for id in near.into_iter().flatten() {
        tokio::time::sleep(PAUSE).await;
        let Some(page) = browser_home::artist_page(origin, id, deadline).await else { continue };
        let mut songs: Vec<Value> = page
            .items
            .iter()
            .filter(|item| browser_home::importable(&page, item) && !(clean && item.explicit))
            .filter_map(|item| {
                let (video, artist) = (item.video_id.clone()?, browser_home::song_artist(&page, item));
                (names.insert(key(&item.title, artist)) && videos.insert(video.clone())).then(|| {
                    json!({
                        "title": item.title, "artist": artist, "album": item.album, "artworkUrl": item.thumbnail_url,
                        "durationSec": item.duration_seconds, "artistIds": item.artist_ids, "videoId": video,
                        "importable": true, "explicit": item.explicit, "context": {"artistId": page.browse_id},
                    })
                })
            })
            .collect();
        songs.sort_by_key(|song| offered.iter().any(|video| song["videoId"] == video.as_str()));
        songs.truncate(PER_ARTIST);
        found.push(songs.into_iter());
    }
    // One song from each artist, then another round.
    let mut mix = Vec::with_capacity(SONGS);
    for _ in 0..PER_ARTIST {
        mix.extend(found.iter_mut().filter_map(Iterator::next));
    }
    mix.truncate(SONGS);
    Ok(mix)
}

/// Whether the listener has a mix for Home to show.
pub(super) async fn ready(tx: &mut sqlx::Transaction<'_, sqlx::Postgres>, user: Uuid) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM music_weekly_mixes WHERE user_id=$1 AND week IS NOT NULL)")
        .bind(user)
        .fetch_one(&mut **tx)
        .await
}

/// The listener's mix, without what they blocked or may no longer hear since it was made.
async fn songs(db: &PgPool, user: Uuid) -> Result<Vec<Value>, sqlx::Error> {
    let songs: Option<Value> = sqlx::query_scalar("SELECT songs FROM music_weekly_mixes WHERE user_id=$1")
        .bind(user)
        .fetch_optional(db)
        .await?;
    let mut songs: Vec<Value> = songs.and_then(|value| serde_json::from_value(value).ok()).unwrap_or_default();
    let blocked = browser_home::blocked_artists(db, user).await?;
    songs.retain(|song| !browser_home::is_blocked(&blocked, song["artist"].as_str().unwrap_or_default()));
    clean_songs::keep(db, user, &mut songs, |song| song["explicit"] == true).await;
    let rows: Vec<PageRow> = songs
        .iter()
        .map(|song| PageRow {
            video_id: song["videoId"].as_str(),
            title: song["title"].as_str().unwrap_or_default(),
            artist: song["artist"].as_str(),
            album: song["album"].as_str(),
            explicit: song["explicit"].as_bool().unwrap_or(false),
        })
        .collect();
    let library = library_refs(db, user, &rows).await?;
    let unwanted = taste::blocked_songs(db, user, library.iter().flatten().map(|found| found.track_id)).await?;
    Ok(songs
        .into_iter()
        .zip(library)
        .filter(|(_, found)| !found.as_ref().is_some_and(|found| unwanted.contains(&found.track_id)))
        .map(|(mut song, found)| {
            song["library"] = json!(found);
            song
        })
        .collect())
}

pub(super) async fn show(AxumState(state): AxumState<State>, request: Request) -> Response {
    let answer = async {
        let session = routes::browser_authorize(&state, request.headers(), request.method()).await?;
        routes::empty_body(&state, &session, request).await?;
        routes::checked(&state, &session, async {
            songs(&state.db, session.user_id).await.map_err(|_| unavailable())
        })
        .await
    };
    let mut response = match answer.await {
        Ok(songs) => Json(json!({"songs": songs})).into_response(),
        Err(response) => response,
    };
    response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("private, no-store"));
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis_read::tests::{isolated_database, uuid};
    use anyhow::ensure;

    fn browse(artist: usize) -> String {
        format!("UCweekly{artist:016}")
    }

    /// Artist 0 is loved; 1 to 4 are like them and have five songs each.
    async fn catalog() -> (url::Url, tokio::task::JoinHandle<()>) {
        let page = |Path(id): Path<String>| async move {
            let artist = (0..5).find(|artist| browse(*artist) == id).unwrap_or(9);
            let song = |n: usize| json!({"source":"ytmusic","kind":"song","provider_id":format!("weekly_{artist}__{n}"),
                "title":format!("Song {artist}-{n}"),"artist":null,"album":null,"video_id":format!("weekly_{artist}__{n}"),
                "music_video_type":"MUSIC_VIDEO_TYPE_ATV","duration_seconds":null,"artist_ids":[id]});
            let like = |n: usize| json!({"source":"ytmusic","kind":"artist","provider_id":browse(n),"title":format!("Artist {n}"),
                "artist":null,"album":null});
            let items: Vec<Value> = (0..5).map(song).chain((1..5).map(like)).collect();
            Json(json!({"source":"ytmusic","browse_id":id,"name":format!("Artist {artist}"),"complete":false,"items":items}))
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = browser_catalog_search::origin(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        let app = axum::Router::new().route("/v1/ytmusic/artists/{id}", get(page));
        (origin, tokio::spawn(async move { axum::serve(listener, app).await.unwrap() }))
    }

    #[tokio::test]
    async fn every_monday_brings_songs_never_played_or_offered() -> anyhow::Result<()> {
        let (_scratch, _postgres, pool) = isolated_database().await?;
        let user = uuid(1);
        sqlx::query("INSERT INTO users(id,email,name,password_hash,status) VALUES($1,'weekly@example.test','Fixture','unused','active')")
            .bind(user).execute(&pool).await?;
        let (origin, task) = catalog().await;
        let friday = NaiveDate::from_ymd_opt(2026, 12, 18).unwrap();
        ensure!(!next(&pool, &origin, friday).await?, "nothing to start from");
        sqlx::query("INSERT INTO music_artist_picks(user_id,artist_id,name,position) VALUES($1,$2,'Artist 0',0)")
            .bind(user).bind(browse(0)).execute(&pool).await?;
        let heard: Uuid = sqlx::query_scalar("INSERT INTO tracks(title,artist,stage) VALUES(' song  1-0','Artist 1, Guest','ready') RETURNING id")
            .fetch_one(&pool).await?;
        sqlx::query("INSERT INTO music_history(user_id,track_id,listened_ms,completed) VALUES($1,$2,900,false)")
            .bind(user).bind(heard).execute(&pool).await?;
        let (made, noted) = happened::noted(next(&pool, &origin, friday)).await;
        ensure!(made? && noted == [happened::Happened::Mixed { user }]);
        let first = songs(&pool, user).await?;
        let titles = |songs: &[Value]| songs.iter().map(|song| song["title"].as_str().unwrap().to_owned()).collect::<Vec<_>>();
        // Three songs from each of four artists, taking turns.
        ensure!(titles(&first)[..5] == ["Song 1-1", "Song 2-0", "Song 3-0", "Song 4-0", "Song 1-2"], "{first:?}");
        ensure!(first.len() == 12 && first[0]["library"].is_null() && first[0]["context"]["artistId"] == browse(1));
        let (made, noted) = happened::noted(next(&pool, &origin, friday + Span::days(2))).await;
        ensure!(!made? && noted.is_empty(), "the same list all week");
        // A block made since then counts at once.
        sqlx::query("INSERT INTO music_artist_exclusions(user_id,artist) VALUES($1,'artist 2')").bind(user).execute(&pool).await?;
        ensure!(songs(&pool, user).await?.len() == 9);
        // So does a switch to clean songs.
        sqlx::query("UPDATE music_weekly_mixes SET songs=jsonb_set(songs::jsonb,'{0,explicit}','true')").execute(&pool).await?;
        ensure!(songs(&pool, user).await?.len() == 9);
        sqlx::query("UPDATE users SET clean_only=true").execute(&pool).await?;
        ensure!(songs(&pool, user).await?.len() == 8);
        sqlx::query("UPDATE users SET clean_only=false").execute(&pool).await?;
        sqlx::query("UPDATE music_weekly_mixes SET tried_at=now()-interval '1 day'").execute(&pool).await?;
        ensure!(next(&pool, &origin, friday + Span::days(3)).await?);
        // The two songs left of each artist, then one again.
        let second = titles(&songs(&pool, user).await?);
        ensure!(second[..4] == ["Song 1-4", "Song 3-3", "Song 4-3", "Song 1-1"], "{second:?}");
        ensure!(second.len() == 9 && !next(&pool, &origin, friday + Span::days(3)).await?, "{second:?}");
        // Without an answer from the catalog, or anything to start from, the list stays.
        sqlx::query("DELETE FROM music_artist_picks").execute(&pool).await?;
        sqlx::query("UPDATE music_weekly_mixes SET tried_at=now()-interval '1 day'").execute(&pool).await?;
        ensure!(next(&pool, &origin, friday + Span::days(10)).await?);
        ensure!(titles(&songs(&pool, user).await?) == second);
        ensure!(!next(&pool, &origin, friday + Span::days(10)).await?, "asked again only later");
        task.abort();
        pool.close().await;
        Ok(())
    }
}
