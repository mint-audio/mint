//! Fetches one song from a plugin of this computer into a file.

use std::fs::File;
use std::future::Future;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use mint_plugin::catalog::{self, Failure};
use mint_plugin::download::{self, Downloader, Progress};
use mint_plugin::{valid_video_id, Plugin, CATALOG, DOWNLOAD};

use crate::host::{Host, Ready};
use crate::job::{Ctx, JobErr};
use crate::limits::Gate;

pub struct Place<'a> {
    pub host: &'a Host,
    pub gate: &'a Gate,
    pub file: &'a Path,
    pub max_bytes: u64,
    pub ctx: &'a Arc<Ctx>,
}

/// Returns the size of the file. Errors go to the server, so they only name the plugin.
pub fn fetch(ready: &Ready, item: &str, place: &Place) -> Result<u64, JobErr> {
    let file = File::create(place.file).map_err(|error| JobErr::retry(format!("cannot write a file on that computer: {error}")))?;
    let client = &ready.client;
    let bytes = if client.does(CATALOG) {
        from_catalog(client, item, &file, place)?
    } else if client.does(DOWNLOAD) && valid_video_id(item) {
        download(client, item, &file, place)?
    } else {
        return Err(missing(client));
    };
    match bytes {
        0 => Err(failed(client)),
        bytes if bytes > place.max_bytes => Err(too_large(client)),
        bytes => Ok(bytes),
    }
}

fn missing(client: &Plugin) -> JobErr {
    JobErr::permanent(format!("{} doesn't have this song", client.name)).coded("missing")
}

fn too_large(client: &Plugin) -> JobErr {
    JobErr::permanent(format!("the file of {} is too large", client.name))
}

fn failed(client: &Plugin) -> JobErr {
    JobErr::retry(format!("{} could not deliver this song", client.name))
}

fn from_failure(client: &Plugin, failure: Failure) -> JobErr {
    if failure == Failure::Missing { missing(client) } else { failed(client).coded("later") }
}

/// Waits for `work`, but not when nobody wants the song any more. Dropping the work tells the plugin.
fn wait<T>(place: &Place, work: impl Future<Output = Result<T, JobErr>>) -> Result<T, JobErr> {
    let cancelled = async {
        while !place.ctx.cancelled() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    place.host.runtime.block_on(async {
        let mut work = std::pin::pin!(work);
        let mut cancelled = std::pin::pin!(cancelled);
        std::future::poll_fn(|context| match work.as_mut().poll(context) {
            std::task::Poll::Ready(done) => std::task::Poll::Ready(done),
            std::task::Poll::Pending => cancelled.as_mut().poll(context).map(|()| Err(JobErr::Cancelled)),
        })
        .await
    })
}

fn from_catalog(client: &Plugin, item: &str, file: &File, place: &Place) -> Result<u64, JobErr> {
    let home = catalog::home();
    let url = wait(place, async {
        let at = catalog::address(&home, &["stream", "song", item], &[]).ok_or_else(|| missing(client))?;
        let body = client.fetch(&at, catalog::MAX_ANSWER).await.map_err(|failure| from_failure(client, failure))?;
        catalog::stream(&home, &body).ok_or_else(|| missing(client))
    })?;
    let mut to = file;
    let mut total = 0u64;
    let mut write = |piece: &[u8]| -> Result<Duration, JobErr> {
        total += piece.len() as u64;
        if total > place.max_bytes {
            return Err(too_large(client));
        }
        if place.gate.spent() {
            return Err(failed(client).coded("later"));
        }
        place.ctx.bytes.store(total, Ordering::Relaxed);
        to.write_all(piece).map_err(|error| JobErr::retry(format!("cannot write a file on that computer: {error}")))?;
        Ok(place.gate.count(piece.len() as u64))
    };
    if Plugin::owns(&url) {
        wait(place, async {
            let mut audio = client.audio(&url).await.map_err(|failure| from_failure(client, failure))?;
            place.ctx.total.store(audio.size().unwrap_or(0), Ordering::Relaxed);
            while let Some(piece) = audio.chunk().await.map_err(|_| failed(client))? {
                tokio::time::sleep(write(&piece)?).await;
            }
            Ok(())
        })?;
        return Ok(total);
    }
    // The plugin only says where it is.
    let web = reqwest::blocking::Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::limited(5))
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(1200))
        .build()
        .map_err(|_| failed(client))?;
    let mut answer = web.get(url).send().and_then(|answer| answer.error_for_status()).map_err(|_| failed(client))?;
    let expected = answer.content_length();
    place.ctx.total.store(expected.unwrap_or(0), Ordering::Relaxed);
    let mut piece = vec![0u8; 64 << 10];
    loop {
        if place.ctx.cancelled() {
            return Err(JobErr::Cancelled);
        }
        match answer.read(&mut piece).map_err(|_| failed(client))? {
            0 => break,
            count => std::thread::sleep(write(&piece[..count])?),
        }
    }
    if expected.is_some_and(|expected| expected != total) {
        return Err(failed(client));
    }
    Ok(total)
}

fn download(client: &Plugin, item: &str, file: &File, place: &Place) -> Result<u64, JobErr> {
    let ctx = place.ctx.clone();
    let progress = Arc::new(move |now: Progress| {
        ctx.bytes.store(now.downloaded, Ordering::Relaxed);
        ctx.total.store(now.total.unwrap_or(0), Ordering::Relaxed);
    });
    let done = wait(place, async {
        Downloader::new(client.clone()).download(item, file, Some(progress)).await.map_err(|error| match error {
            download::Error::TooLarge => too_large(client),
            error if error.is_permanent() => missing(client),
            download::Error::BotCheck | download::Error::RateLimited | download::Error::Forbidden => failed(client).coded("later"),
            _ => failed(client),
        })
    })?;
    // It has the file before we do, so there is nothing left to slow down: the speed limit is for what is sent.
    place.gate.count(done.bytes);
    Ok(done.bytes)
}
