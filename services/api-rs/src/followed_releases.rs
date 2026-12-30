//! Keeps up with followed artists: remembers their releases and adds new ones to each follower's
//! library in the background. Followers who asked for everything get the older releases too.
use super::browser_catalog_search::{catalog_origin, in_background, query_artist, YtItem};
use super::catalog_pages::{query_artist_releases, valid_album_browse_id};
use super::library_growth::{queue_album, AlbumQueued};
use super::*;
use chrono::Datelike;

#[cfg(test)]
#[path = "followed_releases_tests.rs"]
mod tests;

const FIRST_RUN_DELAY: Duration = Duration::from_secs(90);
const CYCLE: Duration = Duration::from_secs(600);
/// The catalog answers with a page it already has and refreshes it for next time, so looking twice
/// a day is what finds a release within a day.
const RECHECK_HOURS: i32 = 12;
const ARTISTS_PER_CYCLE: i64 = 20;
const ALBUMS_PER_CYCLE: i64 = 6;
const LOOKUP_TIMEOUT: Duration = Duration::from_secs(60);
const TRACKS_PER_ALBUM: usize = 100;
/// Above the library grower's own limit, so growing never keeps new releases waiting.
const QUEUE_CAP: i64 = 80;

static FOLLOWED: tokio::sync::Notify = tokio::sync::Notify::const_new();

/// Looks up a newly followed artist now instead of on the next round, and one whose older music is
/// wanted once more.
pub(super) async fn followed(db: &PgPool, artist: &str, everything: bool) {
    if everything {
        // If this fails the artist is still looked up within the usual time.
        let _ = sqlx::query(
            "UPDATE followed_artist_checks SET checked_at='-infinity' WHERE artist_id=$1",
        )
        .bind(artist)
        .execute(db)
        .await;
    }
    FOLLOWED.notify_one();
}

pub(super) fn spawn(state: State) {
    let Some(origin) = catalog_origin() else {
        return;
    };
    tokio::spawn(async move {
        tokio::time::sleep(FIRST_RUN_DELAY).await;
        loop {
            // A failed round is simply repeated on the next one.
            let _ = in_background(async {
                check_artists(&state.db, origin, &state.links).await?;
                if super::song_requests::enabled() {
                    add_releases(&state).await?;
                }
                Ok::<_, sqlx::Error>(())
            })
            .await;
            let _ = timeout(CYCLE, FOLLOWED.notified()).await;
        }
    });
}

/// The oldest year a release can carry and still count as new. Only years are known, so early in
/// January last year's still counts.
pub(super) fn recent_year(today: DateTime<Utc>) -> String {
    (today - chrono::Duration::days(60)).year().to_string()
}

async fn check_artists(db: &PgPool, origin: &url::Url, links: &linked::Links) -> Result<(), sqlx::Error> {
    // Dropping an artist nobody follows also means that a later follow starts afresh.
    sqlx::query(
        "DELETE FROM followed_artist_checks c
         WHERE NOT EXISTS(SELECT 1 FROM music_followed_artists f WHERE f.artist_id=c.artist_id)",
    )
    .execute(db)
    .await?;
    let due: Vec<(String, bool)> = sqlx::query_as(
        "SELECT f.artist_id,bool_or(f.everything) FROM music_followed_artists f
         JOIN users u ON u.id=f.user_id AND u.status::text='active'
         LEFT JOIN followed_artist_checks c ON c.artist_id=f.artist_id
         WHERE c.checked_at IS NULL OR c.checked_at<now()-make_interval(hours=>$1)
         GROUP BY f.artist_id ORDER BY min(c.checked_at) NULLS FIRST LIMIT $2",
    )
    .bind(RECHECK_HOURS)
    .bind(ARTISTS_PER_CYCLE)
    .fetch_all(db)
    .await?;
    for (id, everything) in due {
        // A catalog that never answers must not stop the rounds.
        let page = timeout(LOOKUP_TIMEOUT, query_artist(origin, &id)).await;
        let mut read = false;
        if let Ok(Ok(page)) = page {
            linked::watch(links.clone(), None, record(db, &id, &page.items, true)).await?;
            read = true;
            if everything {
                // The artist page only has the latest few of each kind.
                let all = timeout(LOOKUP_TIMEOUT, query_artist_releases(origin, &id)).await;
                read = matches!(all, Ok(Ok(_)));
                if let Ok(Ok((all, _))) = all {
                    record(db, &id, &all.items, false).await?;
                }
            }
        }
        if !read {
            // Asked again in an hour, after the artists that can be read.
            sqlx::query(
                "INSERT INTO followed_artist_checks(artist_id,checked_at)
                 VALUES($1,now()-make_interval(hours=>$2-1))
                 ON CONFLICT (artist_id) DO UPDATE SET checked_at=EXCLUDED.checked_at",
            )
            .bind(&id)
            .bind(RECHECK_HOURS)
            .execute(db)
            .await?;
        }
    }
    Ok(())
}

/// Remembers an artist's releases. Once some are known, a release from this year that wasn't there
/// before is fresh; `watched` is false for older releases that are only now being listed.
async fn record(
    db: &PgPool,
    artist: &str,
    items: &[YtItem],
    watched: bool,
) -> Result<(), sqlx::Error> {
    let recent = recent_year(Utc::now());
    let mut tx = db.begin().await?;
    sqlx::query(
        "INSERT INTO followed_artist_checks(artist_id) VALUES($1)
         ON CONFLICT (artist_id) DO UPDATE SET checked_at=now()",
    )
    .bind(artist)
    .execute(&mut *tx)
    .await?;
    let known: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM artist_releases WHERE artist_id=$1)")
            .bind(artist)
            .fetch_one(&mut *tx)
            .await?;
    let (mut albums, mut singles) = (0, 0);
    for item in items
        .iter()
        .filter(|item| item.kind == "album" && valid_album_browse_id(&item.provider_id))
    {
        let position = match item.album_type.as_deref() {
            Some("single" | "ep") => &mut singles,
            _ => &mut albums,
        };
        let fresh = watched && known && item.year.as_ref().is_some_and(|year| *year >= recent);
        let new: bool = sqlx::query_scalar(
            "INSERT INTO artist_releases(artist_id,album_id,title,release_type,year,thumbnail_url,position,fresh)
             VALUES($1,$2,$3,$4,$5,$6,$7,$8)
             ON CONFLICT (artist_id,album_id) DO UPDATE SET title=EXCLUDED.title,
               release_type=EXCLUDED.release_type,year=EXCLUDED.year,
               thumbnail_url=EXCLUDED.thumbnail_url,position=EXCLUDED.position
             RETURNING xmax=0",
        )
        .bind(artist)
        .bind(&item.provider_id)
        .bind(&item.title)
        .bind(&item.album_type)
        .bind(&item.year)
        .bind(&item.thumbnail_url)
        .bind(*position)
        .bind(fresh)
        .fetch_one(&mut *tx)
        .await?;
        if new && fresh {
            happened::note(happened::Happened::Released { artist: artist.into(), album: item.provider_id.clone() });
        }
        *position += 1;
    }
    tx.commit().await
}

/// What followers are still missing, new releases first: (follower, album, found recently).
async fn missing_releases(db: &PgPool) -> Result<Vec<(Uuid, String, bool)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT f.user_id,r.album_id,r.found_at>now()-interval '14 days'
         FROM music_followed_artists f
         JOIN users u ON u.id=f.user_id AND u.status::text='active'
         JOIN artist_releases r ON r.artist_id=f.artist_id
         LEFT JOIN followed_release_adds d ON d.user_id=f.user_id AND d.album_id=r.album_id
         WHERE (f.everything OR (r.fresh AND r.found_at>f.created_at))
           AND (d.user_id IS NULL OR d.retry_at<now())
         ORDER BY (r.fresh AND r.found_at>f.created_at) DESC,r.found_at,r.position,f.user_id,r.album_id
         LIMIT $1",
    )
    .bind(ALBUMS_PER_CYCLE)
    .fetch_all(db)
    .await
}

/// Marks a release as added, or as one to try again after `retry_hours`.
async fn added(
    db: &PgPool,
    user: Uuid,
    album: &str,
    retry_hours: Option<i32>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO followed_release_adds(user_id,album_id,retry_at)
         VALUES($1,$2,now()+make_interval(hours=>$3))
         ON CONFLICT (user_id,album_id) DO UPDATE SET retry_at=EXCLUDED.retry_at",
    )
    .bind(user)
    .bind(album)
    .bind(retry_hours)
    .execute(db)
    .await
    .map(|_| ())
}

async fn add_releases(state: &State) -> Result<(), sqlx::Error> {
    let waiting: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM acquisition_jobs WHERE state='queued' AND background",
    )
    .fetch_one(&state.db)
    .await?;
    if waiting >= QUEUE_CAP || storage_space(state).await.is_some_and(|space| space.low()) {
        return Ok(());
    }
    for (user, album, recent) in missing_releases(&state.db).await? {
        let retry = match queue_album(state, user, &album, TRACKS_PER_ALBUM, false).await {
            None | Some(AlbumQueued { failed: true, .. }) => Some(6),
            // An album can be announced before all of it is out.
            Some(AlbumQueued { missing, .. }) => (recent && missing > 0).then_some(24),
        };
        added(&state.db, user, &album, retry).await?;
    }
    Ok(())
}
