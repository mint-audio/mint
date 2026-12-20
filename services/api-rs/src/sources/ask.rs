//! Asks everybody who may have a song, at the same time and for a short while only.
use super::*;
use crate::{plugins::{self, Plugin}, volunteers::questions};
use mint_pipeline_index::acquisition::{import_resolution::{self, Version}, offers::{only_version, same_recording, Answer, Found, Wanted}, volunteer};
use mint_plugin::{catalog::Quality, download::{Downloader, Error}};
use std::{collections::HashMap, sync::{Mutex, OnceLock}};
use tokio::time::Instant;

/// How long an answer counts. A song that fails and is tried again asks nobody twice.
const FRESH: Duration = Duration::from_secs(600);
/// A source that gave no answer this often in a row isn't waited for, for a while.
const TIRED: u32 = 3;
/// How long a late answer is still heard.
const LATEST: Duration = Duration::from_secs(45);

/// How long what the catalog found for a title is used again.
const VERSIONS_KEPT: Duration = Duration::from_secs(3600);

/// A song that a source has. `single`: it doesn't say whether it is explicit, and the song is clean, so it is the song
/// only if there is no explicit version of it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Hit { pub item: String, pub seconds: i32, pub quality: Quality, pub single: bool }

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Heard {
    Yes(Hit),
    No,
    /// Not now, but again after this time.
    Later(Duration),
    /// It didn't work.
    Failed,
}

#[derive(Clone)]
pub(super) enum Who {
    Plugin(Box<Plugin>),
    /// The plugin that downloads songs of the catalog.
    Downloader(Downloader),
    Volunteer { worker: String, plugin: String },
}

/// Somebody who may have a song.
#[derive(Clone)]
pub(super) struct Source {
    pub key: String,
    pub name: String,
    pub who: Who,
    /// Its own id of the song, where that is known.
    pub item: Option<String>,
    /// Which of several copies it should offer.
    pub highest: Highest,
}

impl Source {
    pub fn worker(&self) -> Option<&str> { match &self.who { Who::Volunteer { worker, .. } => Some(worker), _ => None } }

    /// For the figures and for what is remembered.
    fn mark(&self) -> Mark { (self.key.clone(), self.worker().map(str::to_owned)) }

    async fn ask(&self, db: &PgPool, wanted: &Wanted, wait: Duration) -> Heard {
        match &self.who {
            Who::Plugin(plugin) => plugin.offer(db, wanted, self.item.as_deref(), self.highest).await,
            Who::Downloader(downloader) => match &self.item {
                Some(item) => resolve(downloader, item, wanted.song.duration_ms.unwrap_or_default() / 1000).await,
                None => match browser_catalog_search::catalog_origin() {
                    Some(origin) => look_up(downloader, origin.as_str(), wanted).await,
                    None => Heard::No,
                },
            },
            Who::Volunteer { worker, plugin } => questions::ask(worker, plugin, self.item.as_deref(), wanted, self.highest, wait).await,
        }
    }
}

/// The catalog's own upload of a song that was asked from somewhere else. The catalog marks every explicit upload,
/// so an unmarked one counts as clean.
pub(super) async fn look_up(downloader: &Downloader, origin: &str, wanted: &Wanted) -> Heard {
    let artist = wanted.song.artists.join(", ");
    let Some(versions) = versions(origin, &wanted.song.title, &artist).await else { return Heard::Failed };
    let best = versions.iter().filter_map(|version| {
        let source = &version.source;
        let found = Found { title: &source.title, artist: &source.artist, album: source.album.as_deref(), seconds: source.duration, isrc: None, explicit: Some(version.explicit) };
        Some((same_recording(&wanted.song, wanted.explicit, &found)?, source))
    }).max_by(|(one, a), (other, b)| a.is_album_audio().cmp(&b.is_album_audio()).then(one.total_cmp(other)));
    match best {
        Some((_, source)) => resolve(downloader, &source.video_id, source.duration).await,
        None => Heard::No,
    }
}

/// The versions that the catalog has of a title, from what it said within the last hour where it can.
async fn versions(origin: &str, title: &str, artist: &str) -> Option<Vec<Version>> {
    static FOUND: OnceLock<Mutex<HashMap<(String, String, String), (Instant, Vec<Version>)>>> = OnceLock::new();
    let found = || FOUND.get_or_init(Mutex::default).lock().unwrap_or_else(|e| e.into_inner());
    let key = (origin.trim_end_matches('/').to_owned(), title.to_owned(), artist.to_owned());
    if let Some((_, versions)) = found().get(&key).filter(|(at, _)| at.elapsed() < VERSIONS_KEPT) { return Some(versions.clone()); }
    let versions = import_resolution::versions(&key.0, title, artist).await?;
    let mut found = found();
    if found.len() > 2000 { found.retain(|_, (at, _)| at.elapsed() < VERSIONS_KEPT); }
    found.insert(key, (Instant::now(), versions.clone()));
    Some(versions)
}

/// Whether a clean song of the catalog is its only version, so that a source that doesn't say whether its copy is
/// explicit may still send it. Only asked where somebody else may have the song, and answered from what the catalog
/// said before where it can. In doubt it is not.
async fn single(state: &State, wanted: &Wanted) -> bool {
    let catalog = downloads(state).is_some_and(|(program, _)| program.key() == wanted.source);
    let Some(origin) = browser_catalog_search::catalog_origin().filter(|_| catalog && wanted.explicit == Some(false)) else { return false };
    single_at(origin.as_str(), wanted).await
}

/// A copy that is the song only if it has a single version doesn't count for a song that has two, or may have.
pub(super) fn doubt(heard: &mut Option<Heard>, single: bool) {
    if matches!(heard, Some(Heard::Yes(hit)) if hit.single && !single) { *heard = Some(Heard::No); }
}

pub(super) async fn single_at(origin: &str, wanted: &Wanted) -> bool {
    let artist = wanted.song.artists.join(", ");
    versions(origin, &wanted.song.title, &artist).await.is_some_and(|versions| only_version(&wanted.item, &wanted.song.title, &versions))
}

async fn resolve(downloader: &Downloader, item: &str, seconds: i32) -> Heard {
    match downloader.resolve_audio(item).await {
        Ok(audio) => Heard::Yes(Hit { item: item.to_owned(), seconds, quality: audio.quality(), single: false }),
        Err(Error::Unavailable | Error::Unplayable | Error::NoAudioFormat | Error::AgeRestricted | Error::Live) => Heard::No,
        Err(_) => Heard::Failed,
    }
}

/// Everybody here who could have the song and is switched on. The source that it was asked from comes only with `own`:
/// what it has is known, and asking would take time.
pub(super) async fn who(state: &State, wanted: &Wanted, setup: &Setup, own: bool) -> Vec<Source> {
    let mut sources = everybody(state, setup).await;
    sources.retain(|source| own || source.worker().is_some() || source.key != wanted.source);
    for_song(state, wanted, sources).await
}

/// Everybody who can send songs and is switched on: here, and volunteers who are there now.
pub(super) async fn everybody(state: &State, setup: &Setup) -> Vec<Source> {
    let mut sources: Vec<Source> = plugins::supply::all(state).await.into_iter()
        .map(|plugin| Source { key: plugin.key().to_owned(), name: plugin.name().to_owned(), who: Who::Plugin(Box::new(plugin)), item: None, highest: setup.highest }).collect();
    if let Some((program, downloader)) = downloads(state) {
        sources.push(Source { key: program.key(), name: program.name.clone(), who: Who::Downloader(downloader), item: None, highest: setup.highest });
    }
    sources.extend(helpers(&state.db).await.into_iter().map(|source| Source { highest: setup.highest, ..source }));
    sources.retain(|source| setup.on(&source.key));
    sources
}

/// The same with their own ids of one song, where those are known.
pub(super) async fn for_song(state: &State, wanted: &Wanted, mut sources: Vec<Source>) -> Vec<Source> {
    // A supplier whose song is linked to this one needn't search; whether it is the very recording is still checked.
    let linked = if sources.iter().any(|source| matches!(source.who, Who::Plugin(_))) { plugins::mixed::suppliers_of(state, &wanted.source, &wanted.item).await } else { HashMap::new() };
    for source in &mut sources {
        if source.key == wanted.source { source.item = Some(wanted.item.clone()); }
        else if matches!(source.who, Who::Plugin(_)) { source.item = linked.get(&source.key).cloned(); }
    }
    sources
}

/// The plugin that downloads the catalog's songs, where this server does that.
pub(super) fn downloads(state: &State) -> Option<(&mint_plugin::Plugin, Downloader)> {
    if !song_requests::enabled() { return None; }
    state.programs.first(mint_plugin::DOWNLOAD).zip(state.programs.downloader())
}

/// Volunteers with plugins that are ready, and who listen for questions right now. A plugin that doesn't yet know whether
/// this server sells memberships could offer what may not be sold.
pub(super) async fn helpers(db: &PgPool) -> Vec<Source> {
    if !questions::anybody() || !volunteer::settings(db).await.is_ok_and(|settings| settings.acquisition) { return Vec::new(); }
    let rows: Vec<(Uuid, Value)> = sqlx::query_as(
        "SELECT id,plugins FROM workers WHERE status='active' AND protocol>=3 AND last_seen_at>now()-$1::bigint*interval '1 second' AND coalesce((kinds->>'acquisition')::boolean,true) ORDER BY created_at LIMIT 200",
    ).bind(volunteer::ONLINE_SECONDS).fetch_all(db).await.unwrap_or_default();
    rows.into_iter().filter(|(id, _)| questions::listens(&id.to_string())).flat_map(|(id, plugins)| {
        let plugins = plugins.as_array().cloned().unwrap_or_default();
        plugins.into_iter().filter(|plugin| plugin["ready"] == true && (plugin["commercial"] == true || !billing::on())).filter_map(move |plugin| {
            let (plugin, name) = (plugin["id"].as_str()?.to_owned(), plugin["name"].as_str()?.to_owned());
            Some(Source { key: format!("program:{plugin}"), name, who: Who::Volunteer { worker: id.to_string(), plugin }, item: None, highest: Highest::default() })
        })
    }).collect()
}

type Mark = (String, Option<String>);

#[derive(Default)]
struct Memory {
    heard: HashMap<(String, Mark), (Instant, Heard)>,
    /// How often in a row a source was silent, and since when.
    silent: HashMap<Mark, (u32, Instant)>,
    /// Until when a source asked to be left alone.
    later: HashMap<Mark, Instant>,
}

fn memory() -> std::sync::MutexGuard<'static, Memory> {
    static MEMORY: OnceLock<Mutex<Memory>> = OnceLock::new();
    MEMORY.get_or_init(Mutex::default).lock().unwrap_or_else(|e| e.into_inner())
}

impl Memory {
    fn known(&mut self, track: &str, mark: &Mark) -> Option<Heard> {
        let now = Instant::now();
        if let Some(until) = self.later.get(mark).filter(|until| **until > now) { return Some(Heard::Later(*until - now)); }
        self.heard.get(&(track.to_owned(), mark.clone())).filter(|(at, _)| at.elapsed() < FRESH).map(|(_, heard)| heard.clone())
    }

    fn keep(&mut self, track: &str, mark: Mark, heard: &Heard) {
        self.silent.remove(&mark);
        match heard {
            // It may work in a moment.
            Heard::Failed => return,
            Heard::Later(wait) => { self.later.insert(mark, Instant::now() + *wait); return }
            _ => {}
        }
        if self.heard.len() > 5000 { self.heard.retain(|_, (at, _)| at.elapsed() < FRESH); }
        self.heard.insert((track.to_owned(), mark), (Instant::now(), heard.clone()));
    }

    fn tired(&self, mark: &Mark) -> bool { self.silent.get(mark).is_some_and(|(times, at)| *times >= TIRED && at.elapsed() < FRESH) }

    /// One that was left alone for a while gets one more chance.
    fn missed(&mut self, mark: Mark) {
        let silent = self.silent.entry(mark).or_insert((0, Instant::now()));
        *silent = (silent.0 + 1, Instant::now());
    }
}

/// As if nobody had asked for this song yet, nor this volunteer anything.
#[cfg(test)]
pub(super) fn forget(track: Uuid, worker: Uuid) {
    let (mut memory, track, worker) = (memory(), track.to_string(), Some(worker.to_string()));
    memory.heard.retain(|(song, _), _| *song != track);
    memory.silent.retain(|(_, one), _| *one != worker);
    memory.later.retain(|(_, one), _| *one != worker);
}

/// Whether a source that was silent has answered since, and has the song.
pub(super) fn came_late(track: &str, answers: &[Answer]) -> bool {
    let mut memory = memory();
    answers.iter().filter(|answer| answer.answer == "silent").any(|answer| matches!(memory.known(track, &(answer.source.clone(), answer.worker.clone())), Some(Heard::Yes(_))))
}

/// What each source said within `look`; None is silence. Whoever is late is still heard: the answer is kept for the next
/// time, and the song is looked at again.
pub(super) async fn gather(state: &State, wanted: &Wanted, sources: Vec<Source>, look: Duration) -> Vec<(Source, Option<Heard>)> {
    let until = Instant::now() + look;
    // At the same time as the sources, and only as long as they have.
    let single = { let (state, wanted) = (state.clone(), wanted.clone()); tokio::spawn(async move { single(&state, &wanted).await }) };
    let asked: Vec<_> = sources.into_iter().map(|source| {
        let mark = source.mark();
        let (known, tired) = { let mut memory = memory(); (memory.known(&wanted.track, &mark), memory.tired(&mark)) };
        let work = (known.is_none() && !tired).then(|| {
            let (db, wanted, source, mark) = (state.db.clone(), wanted.clone(), source.clone(), mark.clone());
            tokio::spawn(async move {
                let heard = timeout(LATEST, source.ask(&db, &wanted, look)).await.ok()?;
                memory().keep(&wanted.track, mark, &heard);
                if until < Instant::now() && matches!(heard, Heard::Yes(_)) {
                    let _ = sqlx::query("UPDATE song_choices SET look_again_at=now() WHERE track_id=$1::uuid AND replaced<$2 AND look_again_at IS NOT NULL").bind(&wanted.track).bind(MOST_REPLACED).execute(&db).await;
                }
                Some(heard)
            })
        });
        (source, mark, known, work)
    }).collect();
    let mut heard = Vec::new();
    for (source, mark, known, work) in asked {
        let fresh = work.is_some();
        match work {
            Some(work) => heard.push((source, mark, fresh, tokio::time::timeout_at(until, work).await.ok().and_then(Result::ok).flatten())),
            None => heard.push((source, mark, fresh, known)),
        }
    }
    let single = heard.iter().any(|(.., heard)| matches!(heard, Some(Heard::Yes(Hit { single: true, .. }))))
        && tokio::time::timeout_at(until, single).await.ok().and_then(Result::ok).unwrap_or(false);
    let mut all = Vec::new();
    for (source, mark, fresh, mut heard) in heard {
        doubt(&mut heard, single);
        if fresh {
            if heard.is_none() { memory().missed(mark.clone()); }
            let figures = Figures { asked: 1, had: i32::from(matches!(heard, Some(Heard::Yes(_)))), silent: i32::from(matches!(heard, None | Some(Heard::Failed))), ..Figures::default() };
            // Nobody waits for the figures.
            let db = state.db.clone();
            tokio::spawn(async move { count(&db, &mark.0, mark.1.as_deref(), &figures).await });
        }
        all.push((source, heard));
    }
    all
}
