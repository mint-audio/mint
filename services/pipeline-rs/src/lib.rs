pub mod acquisition;
pub mod analysis_media;
pub mod analysis_worker;
pub mod catalog_priority;
mod db;
mod files;
mod model;
pub mod playback_cleanup;
pub mod search_request;
mod search_unicode_data;
pub mod spotify_album;
pub mod spotify_import;
pub mod spotify_import_items;
pub mod video_credit;
mod status;
pub mod storage;
#[allow(clippy::result_large_err)]
pub mod proto {
    tonic::include_proto!("mint.media.v1");
}
use anyhow::{Context, Result};
use proto::{media_client::MediaClient, ScanLibraryRequest};
use sqlx::postgres::PgPoolOptions;
use std::{future::Future, path::Path, time::Duration};
use tokio::sync::watch;
use tokio::time::timeout;

/// Another scanner currently holds the shared library lease.
#[derive(Debug)]
pub struct LeaseContended;

impl std::fmt::Display for LeaseContended {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Library indexing is already running")
    }
}

impl std::error::Error for LeaseContended {}

/// A completed scan or a cooperatively stopped, incomplete scan.
#[derive(Debug, PartialEq, Eq)]
pub enum ScanOutcome {
    Complete(usize),
    Cancelled(usize),
}

async fn stopped(stop: &mut watch::Receiver<bool>) {
    if stop.wait_for(|requested| *requested).await.is_err() {
        std::future::pending::<()>().await;
    }
}

async fn media_wait<T>(
    stop: &mut watch::Receiver<bool>,
    operation: impl Future<Output = T>,
) -> Option<T> {
    tokio::select! {
        biased;
        result = operation => Some(result),
        _ = stopped(stop) => None,
    }
}

/// Runs one scan. Redis is required: failure to publish status prevents further writes.
pub async fn index(
    database_url: &str,
    redis_url: &str,
    media_url: &str,
    root: &Path,
) -> Result<usize> {
    let token = match std::env::var("MINT_PIPELINE_INDEX_LEASE_TOKEN") {
        Ok(token) => Some(token),
        Err(std::env::VarError::NotPresent) => None,
        Err(_) => anyhow::bail!("Invalid library lease"),
    };
    index_with_lease(database_url, redis_url, media_url, root, token.as_deref()).await
}

/// Run with a parent-owned lease, or acquire a renewable standalone lease when absent.
pub async fn index_with_lease(
    database_url: &str,
    redis_url: &str,
    media_url: &str,
    root: &Path,
    token: Option<&str>,
) -> Result<usize> {
    let (_sender, stop) = watch::channel(false);
    match index_cancellable(database_url, redis_url, media_url, root, token, stop).await? {
        ScanOutcome::Complete(count) => Ok(count),
        ScanOutcome::Cancelled(_) => unreachable!("uncancellable scan"),
    }
}

/// Run a scan with cooperative cancellation. Send `true` to request cancellation;
/// dropping the sender alone does not cancel. Never drop this future while it is running.
pub async fn index_cancellable(
    database_url: &str,
    redis_url: &str,
    media_url: &str,
    root: &Path,
    token: Option<&str>,
    mut stop: watch::Receiver<bool>,
) -> Result<ScanOutcome> {
    if root.as_os_str().is_empty()
        || database_url.is_empty()
        || redis_url.is_empty()
        || media_url.is_empty()
    {
        anyhow::bail!("Missing required indexing configuration");
    }
    if *stop.borrow() {
        return Ok(ScanOutcome::Cancelled(0));
    }
    let mut status = status::Status::connect(redis_url)
        .await
        .map_err(|_| anyhow::anyhow!("Library status unavailable"))?;
    if *stop.borrow() {
        return Ok(ScanOutcome::Cancelled(0));
    }
    status.bind_lease(token).await.map_err(|error| {
        if error.is::<LeaseContended>() {
            error
        } else {
            anyhow::anyhow!("Library lease unavailable or already held")
        }
    })?;
    let mut indexed = 0;
    let result: Result<ScanOutcome> = async {
        if *stop.borrow() {
            return Ok(ScanOutcome::Cancelled(indexed));
        }
        status
            .report("indexing", 0, None)
            .await
            .context("Library status unavailable")?;
        if *stop.borrow() {
            return Ok(ScanOutcome::Cancelled(indexed));
        }
        let root_path = model::absolute_root(root)?;
        let root = files::Root::new(&root_path)?;
        if *stop.borrow() {
            return Ok(ScanOutcome::Cancelled(indexed));
        }
        let pool = PgPoolOptions::new()
            .max_connections(1)
            .acquire_timeout(Duration::from_secs(10))
            .connect(database_url);
        let pool = timeout(Duration::from_secs(10), pool)
            .await
            .context("Database connection timed out")?
            .context("Database unavailable")?;
        if *stop.borrow() {
            return Ok(ScanOutcome::Cancelled(indexed));
        }
        let Some(client) = media_wait(
            &mut stop,
            timeout(
                Duration::from_secs(15),
                MediaClient::connect(media_url.to_owned()),
            ),
        )
        .await
        else {
            return Ok(ScanOutcome::Cancelled(indexed));
        };
        let mut client = client
            .context("Media connection timed out")?
            .context("Media service unavailable")?;
        if *stop.borrow() {
            return Ok(ScanOutcome::Cancelled(indexed));
        }
        let Some(response) = media_wait(
            &mut stop,
            timeout(
                Duration::from_secs(120),
                client.scan_library(ScanLibraryRequest {}),
            ),
        )
        .await
        else {
            return Ok(ScanOutcome::Cancelled(indexed));
        };
        let response = response
            .context("Media scan timed out")?
            .context("Media scan failed")?;
        let mut stream = response.into_inner();
        let mut entries = Vec::with_capacity(200);
        let mut received = 0usize;
        loop {
            received += 1;
            if received.is_multiple_of(64) {
                tokio::task::yield_now().await;
            }
            if *stop.borrow() {
                return Ok(ScanOutcome::Cancelled(indexed));
            }
            let Some(next) = media_wait(
                &mut stop,
                timeout(Duration::from_secs(120), stream.message()),
            )
            .await
            else {
                return Ok(ScanOutcome::Cancelled(indexed));
            };
            let next = next
                .context("Media scan timed out")?
                .context("Media scan failed")?;
            match next {
                Some(entry) => {
                    model::validate_id(&entry.id)?;
                    if entry.is_directory {
                        continue;
                    }
                    entries.push(entry);
                    if entries.len() < 200 {
                        continue;
                    }
                }
                None if entries.is_empty() => break,
                None => {}
            }
            let mut rows = Vec::with_capacity(entries.len());
            for (position, entry) in entries.iter().enumerate() {
                if position.is_multiple_of(16) {
                    tokio::task::yield_now().await;
                }
                if *stop.borrow() {
                    return Ok(ScanOutcome::Cancelled(indexed));
                }
                rows.push(model::Row::from_entry(entry, &root_path)?);
                root.validate(entry)?;
            }
            if *stop.borrow() {
                return Ok(ScanOutcome::Cancelled(indexed));
            }
            timeout(
                Duration::from_secs(90),
                db::upsert(&pool, &rows, &mut status),
            )
            .await
            .context("Database batch timed out")??;
            indexed += rows.len();
            if *stop.borrow() {
                return Ok(ScanOutcome::Cancelled(indexed));
            }
            status
                .report("indexing", indexed, None)
                .await
                .context("Library status unavailable")?;
            entries.clear();
        }
        if *stop.borrow() {
            return Ok(ScanOutcome::Cancelled(indexed));
        }
        status
            .complete(indexed)
            .await
            .context("Library status unavailable")?;
        Ok(ScanOutcome::Complete(indexed))
    }
    .await;
    let result = match result {
        Ok(ScanOutcome::Cancelled(count)) => status
            .report(
                "error",
                indexed,
                Some("Library indexing cancelled; scan is incomplete."),
            )
            .await
            .map(|()| ScanOutcome::Cancelled(count)),
        other => other,
    };
    if result.is_err() {
        // Never forward service messages, paths, database URLs, or credentials into Redis.
        let _ = status
            .report(
                "error",
                indexed,
                Some("Library indexing failed; scan may be incomplete."),
            )
            .await;
    }
    status.release().await;
    result.map_err(|_| anyhow::anyhow!("Library indexing failed; scan may be incomplete"))
}
