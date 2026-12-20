//! Answers the server's question who has a song. The server compares and decides; here only what is
//! clearly something else is left out.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use mint_plugin::catalog::{self, Catalog, Failure, Item, Quality};
use mint_plugin::download::{self, Downloader};
use mint_plugin::music::{Music, MusicItem, MusicKind};
use mint_plugin::{valid_video_id, DOWNLOAD, MUSIC};
use serde::{Deserialize, Serialize};

use crate::host::{Host, Ready};

/// Of each plugin, the best first.
const OFFERS: usize = 5;
/// How long a plugin that is there but can't answer is left alone.
const PASSING: u64 = 60;
const BUSY_SOURCE: u64 = 600;

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Song {
    pub title: String,
    pub artists: Vec<String>,
    pub album: Option<String>,
    pub seconds: Option<u32>,
    pub isrc: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Question {
    pub id: String,
    #[serde(default)]
    pub expires_in_ms: u64,
    pub song: Song,
    /// Exactly these.
    #[serde(default)]
    pub exact: Vec<Exact>,
    /// Those that may search for it.
    #[serde(default)]
    pub plugins: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Exact {
    pub plugin: String,
    pub item: String,
}

/// `title` and what follows is what the plugin says, never what was asked. All of it is missing when
/// the plugin has the item but can't describe it.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Offer {
    pub plugin: String,
    pub item: String,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub seconds: Option<u32>,
    pub isrc: Option<String>,
    pub explicit: bool,
    pub quality: Option<Quality>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Later {
    pub plugin: String,
    pub seconds: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Answer {
    pub id: String,
    pub offers: Vec<Offer>,
    pub missing: Vec<String>,
    pub later: Vec<Later>,
}

impl Question {
    pub fn plugins(&self) -> BTreeSet<&str> {
        self.exact.iter().map(|exact| exact.plugin.as_str()).chain(self.plugins.iter().map(String::as_str)).collect()
    }

    pub fn later(&self, plugin: &str, seconds: u64) -> Answer {
        Answer { id: self.id.clone(), later: vec![Later { plugin: plugin.into(), seconds }], ..Answer::default() }
    }
}

/// Asks one plugin within the time there is.
pub fn answer(host: &Host, question: &Question, plugin: &str) -> Answer {
    let Some(ready) = host.ready(plugin) else {
        return match host.has(plugin) {
            true => question.later(plugin, PASSING),
            false => Answer { id: question.id.clone(), missing: vec![plugin.into()], ..Answer::default() },
        };
    };
    let exact = question.exact.iter().find(|exact| exact.plugin == plugin).map(|exact| exact.item.as_str());
    let limit = Duration::from_millis(question.expires_in_ms.clamp(500, 20_000));
    let asked = host.runtime.block_on(async { tokio::time::timeout(limit, ask(&ready, &question.song, exact)).await });
    match asked.unwrap_or(Err(PASSING)) {
        Err(seconds) => question.later(plugin, seconds),
        Ok(offers) if offers.is_empty() => Answer { id: question.id.clone(), missing: vec![plugin.into()], ..Answer::default() },
        Ok(offers) => Answer { id: question.id.clone(), offers, ..Answer::default() },
    }
}

/// What it has, or in how many seconds it can be asked again.
async fn ask(ready: &Ready, song: &Song, exact: Option<&str>) -> Result<Vec<Offer>, u64> {
    if let Some(catalog) = &ready.catalog {
        return from_catalog(ready, catalog, song, exact).await;
    }
    if !ready.client.does(DOWNLOAD) {
        return Ok(Vec::new());
    }
    from_download(ready, song, exact.filter(|item| valid_video_id(item))).await
}

async fn from_catalog(ready: &Ready, catalog: &Arc<catalog::Manifest>, song: &Song, exact: Option<&str>) -> Result<Vec<Offer>, u64> {
    let (client, home) = (&ready.client, catalog::home());
    let searches: Vec<&Catalog> = catalog.catalogs.iter().filter(|catalog| catalog.kind == "song" && catalog.search).take(3).collect();
    let offer = |item: Item| Offer {
        plugin: client.id.clone(),
        item: item.id,
        title: Some(item.name),
        artist: item.artist,
        album: item.album,
        seconds: item.duration.and_then(|seconds| seconds.try_into().ok()),
        isrc: item.isrc,
        // Mint reads only `true`: older programs said `false` for "not said" too.
        explicit: item.explicit == Some(true),
        quality: item.quality,
    };
    let mut offers: Vec<Offer> = Vec::new();
    let mut troubled = false;
    for query in [format!("{} {}", song.title, song.artists.first().map_or("", String::as_str)), song.title.clone()] {
        for search in &searches {
            let Some(url) = catalog::address(&home, &["catalog", "song", &search.id], &[("search", query.trim())]) else { continue };
            match client.fetch(&url, catalog::MAX_ANSWER).await {
                Ok(body) => offers.extend(catalog::shelf(&home, &body, "song").items.into_iter().filter(|item| item.kind == "song").map(offer)),
                Err(Failure::Missing) => {}
                Err(Failure::Unreachable(_)) => troubled = true,
            }
        }
        offers.retain(|offer| Some(offer.item.as_str()) == exact || fits(song, offer));
        if !offers.is_empty() || song.artists.is_empty() {
            break;
        }
    }
    let mut seen = BTreeSet::new();
    offers.retain(|offer| seen.insert(offer.item.clone()));
    let same_number = |offer: &Offer| song.isrc.is_some() && offer.isrc == song.isrc;
    let apart = |offer: &Offer| song.seconds.zip(offer.seconds).map_or(999, |(a, b)| a.abs_diff(b));
    offers.sort_by_key(|offer| (Some(offer.item.as_str()) != exact, !same_number(offer), apart(offer)));
    offers.truncate(OFFERS);

    let stream = async |id: &str| -> Result<Option<catalog::Stream>, u64> {
        let Some(url) = catalog::address(&home, &["stream", "song", id], &[]) else { return Ok(None) };
        match client.fetch(&url, catalog::MAX_ANSWER).await {
            Ok(body) => Ok(catalog::first_stream(&home, &body)),
            Err(Failure::Missing) => Ok(None),
            Err(Failure::Unreachable(_)) => Err(PASSING),
        }
    };
    // Its search didn't find the one that is meant, but it may still be there.
    if let Some(exact) = exact.filter(|exact| offers.iter().all(|offer| offer.item != *exact)) {
        if let Some(stream) = stream(exact).await? {
            offers.insert(0, Offer { plugin: client.id.clone(), item: exact.into(), quality: stream.quality, ..Offer::default() });
        }
    }
    if offers.is_empty() && troubled {
        return Err(PASSING);
    }
    // A stream says more than a list. Only for the first, as it can cost the source something.
    if let Some(first) = offers.first_mut().filter(|offer| offer.quality.is_none()) {
        first.quality = stream(&first.item).await.ok().flatten().and_then(|stream| stream.quality);
    }
    Ok(offers)
}

/// Such a plugin has ids of its own only, and describes them only if it does `music` too.
async fn from_download(ready: &Ready, song: &Song, exact: Option<&str>) -> Result<Vec<Offer>, u64> {
    let mut offers: Vec<Offer> = Vec::new();
    if ready.client.does(MUSIC) {
        let query = format!("{} {}", song.title, song.artists.join(" "));
        match Music::new(ready.client.clone()).search_page(query.trim(), MusicKind::Song).await {
            Ok(page) => offers.extend(page.items.into_iter().filter_map(|item| described(ready, item)).filter(|offer| Some(offer.item.as_str()) == exact || fits(song, offer))),
            Err(_) if exact.is_none() => return Err(PASSING),
            Err(_) => {}
        }
        offers.sort_by_key(|offer| Some(offer.item.as_str()) != exact);
    }
    if let Some(exact) = exact.filter(|exact| offers.first().is_none_or(|offer| offer.item != *exact)) {
        offers.insert(0, Offer { plugin: ready.client.id.clone(), item: exact.into(), ..Offer::default() });
    }
    offers.truncate(OFFERS);
    if let Some(first) = offers.first_mut() {
        match resolve(ready, &first.item).await? {
            Some(quality) => first.quality = Some(quality),
            None => drop(offers.remove(0)),
        }
    }
    Ok(offers)
}

fn described(ready: &Ready, item: MusicItem) -> Option<Offer> {
    Some(Offer {
        plugin: ready.client.id.clone(),
        item: item.video_id?,
        title: Some(item.title),
        artist: item.artist,
        album: item.album,
        seconds: item.duration_seconds,
        explicit: item.explicit,
        ..Offer::default()
    })
}

/// What a download would give: None when there is nothing to download.
async fn resolve(ready: &Ready, item: &str) -> Result<Option<Quality>, u64> {
    match Downloader::new(ready.client.clone()).resolve_audio(item).await {
        Ok(found) => Ok(Some(found.quality())),
        Err(error) if error.is_permanent() => Ok(None),
        Err(download::Error::BotCheck | download::Error::RateLimited | download::Error::Forbidden) => Err(BUSY_SOURCE),
        Err(_) => Err(PASSING),
    }
}

fn plain(text: &str) -> String {
    text.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// Whether it could be the song at all.
fn fits(song: &Song, offer: &Offer) -> bool {
    if song.isrc.is_some() && song.isrc == offer.isrc {
        return true;
    }
    let (wanted, found) = (plain(&song.title), plain(offer.title.as_deref().unwrap_or_default()));
    let title = !found.is_empty() && !wanted.is_empty() && (wanted.contains(&found) || found.contains(&wanted));
    let length = song.seconds.zip(offer.seconds).is_none_or(|(a, b)| a.abs_diff(b) <= 10);
    title && length
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_clearly_another_song_is_left_out() {
        let song = Song { title: "One Song".into(), seconds: Some(200), isrc: Some("USABC2400001".into()), ..Song::default() };
        let offer = |title: &str, seconds, isrc: Option<&str>| Offer { title: Some(title.into()), seconds, isrc: isrc.map(str::to_owned), ..Offer::default() };
        for (found, right) in [
            (offer("one song", Some(203), None), true),
            (offer("One Song (Live)", Some(200), None), true), // The server knows better.
            (offer("One Song", None, None), true),
            (offer("Another name", Some(400), Some("USABC2400001")), true),
            (offer("One Song", Some(260), None), false),
            (offer("Two", Some(200), None), false),
            (offer("…", Some(200), None), false),
        ] {
            assert_eq!(fits(&song, &found), right, "{:?}", found.title);
        }
    }

    #[test]
    fn questions_and_answers_look_as_agreed() {
        let question: Question = serde_json::from_str(
            r#"{"id":"q1","expiresInMs":2000,"song":{"title":"T","artists":["A"],"album":null,"seconds":200,"isrc":null},
                "exact":[{"plugin":"demo","item":"x"}],"plugins":["demo","other"],"new":1}"#,
        )
        .unwrap();
        assert_eq!(question.plugins().into_iter().collect::<Vec<_>>(), ["demo", "other"]);
        assert_eq!(
            serde_json::to_string(&question.later("demo", 600)).unwrap(),
            r#"{"id":"q1","offers":[],"missing":[],"later":[{"plugin":"demo","seconds":600}]}"#
        );
    }
}
