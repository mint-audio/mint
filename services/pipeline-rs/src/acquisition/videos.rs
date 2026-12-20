//! Music videos, as something to switch to. A song always plays its album audio, so a video's
//! intro and sound effects never reach the music; the video is a separate file beside it.

use std::time::Duration;

use anyhow::Result;
use sqlx::{PgPool, Row};
use tokio::{sync::watch, time::sleep};

use super::{database, db::QUEUED, import_resolution, stopped, Worker, Songs, DownloadError};

/// A video nobody has watched for this long is fetched again when someone wants it.
const KEEP_DAYS: i32 = 60;
/// New videos come out, so "none" is asked again now and then.
const RECHECK_DAYS: i32 = 30;
/// How often to look without being woken.
const IDLE: Duration = Duration::from_secs(60);

/// Off unless the server's owner turned them on, because of the storage they take.
pub fn enabled() -> bool {
    std::env::var("MINT_MUSIC_VIDEOS").is_ok_and(|value| value == "true")
}

/// `none`, `available`, `preparing` or `ready`. Asks the catalog the first time.
pub async fn state(
    pool: &PgPool,
    catalog: &str,
    track_id: &str,
    title: &str,
    artist: &str,
    seconds: i32,
) -> Result<String> {
    let known: Option<String> = sqlx::query_scalar(
        "select state from music_videos where track_id=$1::uuid
         and not (state='none' and checked_at<now()-make_interval(days=>$2))",
    )
    .bind(track_id)
    .bind(RECHECK_DAYS)
    .fetch_optional(pool)
    .await?;
    if let Some(known) = known {
        return Ok(known);
    }
    let seconds = u32::try_from(seconds).unwrap_or(0);
    let video = import_resolution::music_video(catalog, title, artist, seconds)
        .await
        .map_err(|()| anyhow::anyhow!("The catalog could not be asked for a music video"))?;
    Ok(sqlx::query_scalar(
        "insert into music_videos(track_id,video_id,state)
         values($1::uuid,$2,case when $2::text is null then 'none' else 'available' end)
         on conflict (track_id) do update set checked_at=now(),
           video_id=case when music_videos.state='none' then excluded.video_id else music_videos.video_id end,
           state=case when music_videos.state='none' then excluded.state else music_videos.state end
         returning state",
    )
    .bind(track_id)
    .bind(video)
    .fetch_one(pool)
    .await?)
}

/// Someone switched to the video: fetches it if it isn't here yet. `None` when never looked up.
pub async fn want(pool: &PgPool, track_id: &str) -> Result<Option<String>> {
    let state: Option<String> = sqlx::query_scalar(
        "update music_videos set watched_at=now(),
           claimed_at=case when state='available' then null else claimed_at end,
           state=case when state='available' then 'preparing' else state end
         where track_id=$1::uuid returning state",
    )
    .bind(track_id)
    .fetch_optional(pool)
    .await?;
    if state.as_deref() == Some("preparing") {
        sqlx::query("select pg_notify($1,'')")
            .bind(QUEUED)
            .execute(pool)
            .await?;
    }
    Ok(state)
}

impl Worker {
    pub(super) async fn videos(
        &self,
        pool: &PgPool,
        mut stop: watch::Receiver<bool>,
        mut woken: watch::Receiver<()>,
    ) {
        if !self.songs.as_ref().is_some_and(Songs::has_videos) {
            return;
        }
        if !self.music_videos {
            match self.drop_all(pool).await {
                Ok(0) => {}
                Ok(count) => eprintln!("Music videos are off: deleted {count} saved videos"),
                Err(error) => eprintln!("Saved music videos could not be deleted: {error}"),
            }
            return;
        }
        loop {
            woken.borrow_and_update();
            let worked = tokio::select! {
                worked = self.video_one(pool) => worked,
                _ = stopped(&mut stop) => return,
            };
            match worked {
                Ok(true) => continue,
                Ok(false) => {}
                Err(error) => eprintln!("Music video failed: {error}"),
            }
            tokio::select! {
                _ = stopped(&mut stop) => return,
                _ = woken.changed() => {}
                _ = sleep(IDLE) => {}
            }
        }
    }

    /// Fetches one wanted video, or drops one nobody watches any more. False when there is neither.
    pub async fn video_one(&self, pool: &PgPool) -> Result<bool> {
        let Some(provider) = &self.songs else {
            return Ok(false);
        };
        // A claim outlives any download, so only one interrupted by a restart is taken up again.
        let wanted = database(async {
            Ok(sqlx::query(
                "update music_videos set claimed_at=now() where track_id=(
                   select track_id from music_videos where state='preparing'
                     and (claimed_at is null or claimed_at<now()-interval '15 minutes')
                   order by watched_at limit 1 for update skip locked)
                 returning track_id::text,video_id,gen_random_uuid()::text token",
            )
            .fetch_optional(pool)
            .await?)
        })
        .await?;
        let Some(row) = wanted else {
            return self.drop_unwatched(pool, KEEP_DAYS).await;
        };
        let (id, video): (String, String) = (row.try_get("track_id")?, row.try_get("video_id")?);
        let name = format!("{id}-{}.mp4", row.try_get::<String, _>("token")?);
        let fetched = if self.has_room().await {
            Some(provider.video(&video).await)
        } else {
            None
        };
        let path = match fetched {
            Some(Ok((picture, soundtrack))) => self
                .roots
                .join_video(&picture, &soundtrack, &name, &self.tools)
                .await
                .ok(),
            // It can't be played here, so it isn't offered again.
            Some(Err(
                DownloadError::AgeRestricted
                | DownloadError::Unavailable
                | DownloadError::Unplayable
                | DownloadError::NoAudioFormat
                | DownloadError::TooLarge,
            )) => {
                sqlx::query(
                    "update music_videos set state='none',video_id=null,checked_at=now() where track_id=$1::uuid",
                )
                .bind(&id)
                .execute(pool)
                .await?;
                return Ok(true);
            }
            Some(Err(_)) | None => None,
        };
        // Back to `available` when it failed this time; pressing the switch tries again.
        let saved = sqlx::query(
            "update music_videos set file_path=$2,
               state=case when $2::text is null then 'available' else 'ready' end
             where track_id=$1::uuid and state='preparing'",
        )
        .bind(&id)
        .bind(&path)
        .execute(pool)
        .await?
        .rows_affected();
        if let (0, Some(path)) = (saved, &path) {
            self.roots.discard(path);
        }
        Ok(true)
    }

    /// Frees the space of every saved video; which songs have one stays known.
    pub async fn drop_all(&self, pool: &PgPool) -> Result<usize> {
        let mut count = 0;
        while self.drop_unwatched(pool, 0).await? {
            count += 1;
        }
        Ok(count)
    }

    async fn drop_unwatched(&self, pool: &PgPool, days: i32) -> Result<bool> {
        let old: Option<String> = sqlx::query_scalar(
            "with old as (select track_id,file_path from music_videos
               where state='ready' and watched_at<=now()-make_interval(days=>$1)
               limit 1 for update skip locked)
             update music_videos v set state='available',file_path=null from old
             where v.track_id=old.track_id returning old.file_path",
        )
        .bind(days)
        .fetch_optional(pool)
        .await?;
        if let Some(path) = &old {
            self.roots.discard(path);
        }
        Ok(old.is_some())
    }
}
