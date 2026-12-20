//! Quietly swaps in better audio. While nobody is waiting for a download, songs with thin audio
//! or a music video's soundtrack are compared with what their source offers now.

use std::{
    sync::{atomic::AtomicBool, Arc},
    time::Duration,
};

use anyhow::Result;
use mint_plugin::download::{effective_bitrate, MAX_BYTES};
use sqlx::PgPool;
use tokio::{
    sync::watch,
    time::{sleep, timeout, Instant},
};

use super::{
    database, db, import_resolution, media, stopped, Failure, FailureKind, Identity, Taken, Trail, Worker, PinnedSong,
    CATALOG_TIMEOUT,
};

/// Between songs; the whole library is in no hurry.
const PAUSE: Duration = Duration::from_secs(60);
/// Between looks at the whole music folder.
const TIDY: Duration = Duration::from_secs(15 * 60);
/// Below this many bits per second a song is worth another look.
const THIN: i64 = 110_000;
/// Swapping the upload under a song people know needs a closer match than a failed download does.
const SAME_LENGTH: u32 = 3;

/// Average bits per second, on the scale [`effective_bitrate`] compares codecs with.
fn richness(codec: &str, bytes: u64, seconds: i32) -> u64 {
    effective_bitrate(codec, bytes.saturating_mul(8) / u64::from(seconds.max(1).unsigned_abs()))
}

/// Whether `new` should replace `old`. A clear gain always does; the album's own audio replaces a
/// music video's as long as it isn't noticeably thinner.
fn better(old: u64, new: u64, from_video: bool, to_album: bool) -> bool {
    if from_video && to_album {
        new.saturating_mul(10) >= old.saturating_mul(9)
    } else {
        new.saturating_mul(100) >= old.saturating_mul(115)
    }
}

impl Worker {
    pub(super) async fn upkeep(&self, pool: &PgPool, mut stop: watch::Receiver<bool>) {
        if self.songs.is_none() {
            return;
        }
        if let Err(error) = self.name_saved_songs(pool).await {
            eprintln!("Older songs could not be given their source's name: {error}");
        }
        let mut tidied: Option<Instant> = None;
        loop {
            tokio::select! {
                _ = stopped(&mut stop) => return,
                _ = sleep(PAUSE) => {}
            }
            if tidied.is_none_or(|at| at.elapsed() >= TIDY) {
                tidied = Some(Instant::now());
                if let Err(error) = self.tidy(pool).await {
                    eprintln!("The music folder could not be checked: {error}");
                }
            }
            if let Err(error) = self.upgrade_one(pool, &mut stop).await {
                eprintln!("Audio quality check failed: {error}");
            }
        }
    }

    /// Songs saved before Mint kept the plugin's name get the name of today's plugin. Returns how many.
    pub async fn name_saved_songs(&self, pool: &PgPool) -> Result<u64> {
        match &self.songs {
            Some(provider) => db::name_source(pool, None, provider.name()).await,
            None => Ok(0),
        }
    }

    /// Checks one song, if any is due, and reports whether its audio was replaced.
    pub async fn upgrade_one(
        &self,
        pool: &PgPool,
        stop: &mut watch::Receiver<bool>,
    ) -> Result<bool> {
        let Some(provider) = &self.songs else {
            return Ok(false);
        };
        // For a moment both the old and the new file are there. A song is looked at once a month, so
        // not while nothing could be found out.
        if !self.has_room().await || !provider.answers().await {
            return Ok(false);
        }
        let Some(old) = database(db::recheck(pool, THIN, &provider.source().0)).await? else {
            return Ok(false);
        };
        let current = richness(&old.codec, old.bytes.unsigned_abs(), old.duration);
        let from_video = !old.source.is_album_audio();
        let mut sources: Vec<PinnedSong> = match &self.catalog {
            Some(origin) => timeout(
                CATALOG_TIMEOUT,
                import_resolution::other_uploads(origin, &old.source, SAME_LENGTH, db::keep_clean(pool, &old.track_id).await),
            )
            .await
            .unwrap_or_default(),
            None => Vec::new(),
        };
        sources.retain(|source| source.is_album_audio() && !old.blocked.contains(&source.video_id));
        sources.truncate(2);
        sources.push(old.source.clone());
        let mut chosen = None;
        for source in sources {
            let Ok((codec, bytes)) = provider.offered(&source.video_id).await else {
                continue;
            };
            let offered = richness(&codec, bytes, source.duration);
            if better(current, offered, from_video, source.is_album_audio()) {
                chosen = Some(source);
                break;
            }
        }
        let Some(source) = chosen else {
            return Ok(false);
        };
        let Some(Ok((prepared, taken))) = self.prepare_instead(pool, &old.track_id, &source, stop).await? else {
            return Ok(false);
        };
        // What arrived has to be better too, not only what was announced.
        let arrived = richness(&prepared.codec, prepared.bytes.unsigned_abs(), prepared.duration);
        if !better(current, arrived, from_video, source.is_album_audio()) {
            prepared.remove();
            return Ok(false);
        }
        // A failed commit may have succeeded, so its file is left for `tidy`.
        if !database(db::upgrade(pool, &old, &source, &prepared, false)).await? {
            prepared.remove();
            return Ok(false);
        }
        self.roots.discard(&old.file_path);
        self.publish(pool, &old.track_id).await;
        self.settled(&old.track_id, &Trail { taken: Some(taken), ..Trail::default() }, Some(&prepared)).await;
        Ok(true)
    }

    /// Downloads and checks `source` as a new file for a song that plays from another one.
    /// None when the worker is stopping.
    async fn prepare_instead(
        &self,
        pool: &PgPool,
        track_id: &str,
        source: &PinnedSong,
        stop: &mut watch::Receiver<bool>,
    ) -> Result<Option<std::result::Result<(media::Prepared, Taken), Failure>>> {
        let Some(provider) = &self.songs else {
            return Ok(Some(Err(Failure::review("No plugin here downloads songs."))));
        };
        let limit = self.limits.max_input_bytes.min(MAX_BYTES);
        let downloaded = tokio::select! {
            _ = stopped(stop) => return Ok(None),
            result = async {
                let _slot = self.downloads.acquire().await;
                provider.download(&source.video_id, limit, None).await
            } => match result {
                Ok(downloaded) => downloaded,
                Err(error) => return Ok(Some(Err(Self::download_failure(provider, error).await))),
            },
        };
        let token: String = sqlx::query_scalar("select gen_random_uuid()::text")
            .fetch_one(pool)
            .await?;
        let taken = Taken {
            source: provider.source().0,
            start_ms: downloaded.start_ms,
            fetch_ms: downloaded.fetch_ms,
            ..Taken::default()
        };
        let identity = Identity::pinned(track_id, source.clone());
        let (roots, tools, limits) = (self.roots.clone(), self.tools.clone(), self.limits.clone());
        let input = media::Input::Downloaded {
            file: downloaded.file,
            bytes: downloaded.bytes,
        };
        let cancel = Arc::new(AtomicBool::new(false));
        Ok(Some(
            tokio::task::spawn_blocking(move || {
                media::prepare(&roots, input, &identity, &token, &tools, &limits, &cancel)
            })
            .await?
            .map(|prepared| (prepared, taken)),
        ))
    }

    /// Versions somebody picked, one after another and as soon as they are picked.
    pub(super) async fn swaps(
        &self,
        pool: &PgPool,
        mut stop: watch::Receiver<bool>,
        mut woken: watch::Receiver<()>,
    ) {
        if self.songs.is_none() {
            return;
        }
        loop {
            woken.borrow_and_update();
            match self.swap_one(pool, &mut stop).await {
                Ok(true) => continue,
                Ok(false) => {}
                Err(error) => eprintln!("A picked version failed: {error}"),
            }
            tokio::select! {
                _ = stopped(&mut stop) => return,
                _ = woken.changed() => {}
                _ = sleep(PAUSE) => {}
            }
        }
    }

    /// Replaces the audio of one song whose version somebody picked. False when there is none.
    pub async fn swap_one(&self, pool: &PgPool, stop: &mut watch::Receiver<bool>) -> Result<bool> {
        if *stop.borrow() || !self.has_room().await {
            return Ok(false);
        }
        let Some(db::Swap { old, source }) = database(db::claim_swap(pool)).await? else {
            return Ok(false);
        };
        let refused = match self.prepare_instead(pool, &old.track_id, &source, stop).await? {
            None => {
                database(db::release_swap(pool, &old.track_id)).await?;
                return Ok(false);
            }
            // Still picked; tried again once the plugin is back.
            Some(Err(failure)) if failure.kind == FailureKind::Wait => {
                database(db::release_swap(pool, &old.track_id)).await?;
                return Ok(false);
            }
            Some(Err(failure)) => failure.message,
            Some(Ok((prepared, taken))) => {
                if database(db::upgrade(pool, &old, &source, &prepared, true)).await? {
                    self.roots.discard(&old.file_path);
                    self.publish(pool, &old.track_id).await;
                    let trail = Trail { taken: Some(taken), picked: true, ..Trail::default() };
                    self.settled(&old.track_id, &trail, Some(&prepared)).await;
                    return Ok(true);
                }
                prepared.remove();
                "The song changed or that version is already in Mint. Try again.".into()
            }
        };
        database(db::fail_swap(pool, &old.track_id, Some(&source.video_id), &refused)).await?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_real_gain_replaces_audio() {
        let opus = richness("opus", 2_400_000, 200);
        assert_eq!(opus, 134_400);
        assert!(!better(opus, opus, false, true), "the same audio again");
        assert!(!better(opus, richness("aac", 3_200_000, 200), false, true));
        assert!(better(opus, richness("opus", 3_200_000, 200), false, false));
        // The album's audio replaces a music video's at about the same bitrate, not a worse one.
        assert!(better(opus, opus, true, true));
        assert!(!better(opus, opus / 2, true, true));
        assert!(!better(opus, opus, true, false), "the same music video");
    }
}
