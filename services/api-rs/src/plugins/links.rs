//! Plugins mixed. A source that has the files (a supplier) often knows little more than names from tags; one that
//! describes music (a describer, such as Mint's catalog) has artists, albums, covers, lyrics and radio. A link says that
//! a supplier's song, album or artist is one of the describer's, so that it shows as that one. `acquisition::links`
//! decides, as strictly as choosing between sources; this asks both sides, slowly and in the background, writes
//! `plugin_links` and has the administrators' pages. `mixed` shows linked music.
use super::*;
use mint_pipeline_index::acquisition::{import_match::fold, links::{self as decide, Album, AlbumFit, Confidence, Fit, Song}};
use std::collections::HashSet;
use tokio::sync::Notify;

/// A describer is asked at most once in this time, and so often a day, by the job and by nobody waiting.
const GAP: Duration = Duration::from_secs(6);
const PER_DAY: u32 = 600;
/// After an error, then twice as long each time.
const PAUSE: Duration = Duration::from_secs(600);
const LONGEST_PAUSE: Duration = Duration::from_secs(6 * 3600);
const ROUND: Duration = Duration::from_secs(1800);
const FIRST_ROUND: Duration = Duration::from_secs(120);
const ASKING: Duration = Duration::from_secs(20);
/// What a supplier's shelves are read to at most in a round, the next round going on from there; how many of those albums
/// a round opens, and of those how many without asking the describer, as when the files' tags aren't read yet: the
/// supplier reads those first, for somebody waiting. The rest come next time.
const MOST_ALBUMS: usize = 5000;
const OPENS: usize = 1000;
const QUIET: usize = 20;
/// Hours after which files whose tags still aren't read are left unlinked, and the others of their album are matched.
const UNREAD_HOURS: f64 = 24.0;
/// Of what a search for an album finds, so many are kept and so many opened.
const KEPT: usize = 5;
const OPENED: usize = 3;
/// Albums of so few songs are as good as loose songs: each is looked for on its own.
const LOOSE: usize = 3;
/// Days until Mint looks again where nothing fits, spread so that not all come back on the same day.
const AGAIN_DAYS: f64 = 30.0;
const SPREAD_DAYS: f64 = 15.0;
const PAGE: i64 = 50;

/// Days after which Mint asks both sides again for art that one of them still lacks.
const ART_AGAIN_DAYS: f64 = 7.0;
/// Albums whose art a round completes, after linking.
const ART_ALBUMS: i64 = 100;

static WAKE: Notify = Notify::const_new();

// ---- Art -------------------------------------------------------------------------------------------------------
//
// Each side of a link keeps its own art. Only where one side has none (missing, empty, or a placeholder) does it show the
// other side's: a describer's album without a cover gets the supplier's (the cover in its folder or its files), and a
// supplier's bare file gets the describer's. Mint never swaps art that is there for a larger or "better" one; it fills
// gaps. What the supplier has is written down with the link (`about.filePoster`, next to the describer's `poster`), and
// when either is unknown Mint asks that side in the background (`complete_art`), so pages never wait for it.

/// Whether a picture's address stands for a real picture: not empty, and not one of the placeholders that sources use
/// for "no cover".
pub(crate) fn real_art(url: &str) -> bool {
    let url = url.trim();
    let lower = url.to_ascii_lowercase();
    !url.is_empty() && !PLACEHOLDERS.iter().any(|mark| lower.contains(mark))
}

const PLACEHOLDERS: [&str; 7] = ["placeholder", "no_cover", "no-cover", "nocover", "default_cover", "default-cover", "missing_cover"];

/// `real_art` in SQL, of the text `expr`: false for NULL.
pub(crate) fn sql_real_art(expr: &str) -> String {
    let marks: Vec<String> = PLACEHOLDERS.iter().map(|mark| format!("strpos(lower({expr}),'{mark}')>0")).collect();
    format!("(coalesce(btrim({expr}),'')<>'' AND NOT ({}))", marks.join(" OR "))
}

/// The art of a song on an album's page: its own, else its album's own (the same side), else its link's, else what
/// the album shows, which may be its link's. So a song never shows another release's cover while its album has one.
pub(crate) fn song_on_album_art<'a>(own: Option<&'a str>, album_own: Option<&'a str>, linked: Option<&'a str>, album_shown: Option<&'a str>) -> Option<&'a str> {
    art(own, art(album_own, art(linked, album_shown)))
}

/// The art to show for one side of a link: its own where it has one, else the linked side's, else none.
pub(crate) fn art<'a>(own: Option<&'a str>, linked: Option<&'a str>) -> Option<&'a str> {
    own.filter(|url| real_art(url)).or_else(|| linked.filter(|url| real_art(url)))
}

pub(super) fn routes() -> Router<State> {
    use axum::routing::put;
    Router::new()
        .route("/api/admin/plugin-links", get(list).post(by_hand))
        .route("/api/admin/plugin-links/candidates", get(candidates))
        .route("/api/admin/plugin-links/pairs", put(choose))
        .route("/api/admin/plugin-links/{id}", get(one).delete(undo))
}

// ---- Who describes whom ----------------------------------------------------------------------------------------

/// A source that describes music.
#[derive(Clone, Debug)]
pub(crate) enum Describer {
    /// Mint's catalog, through the program that looks music up.
    Catalog { key: String, name: String, origin: Url },
    Plugin(Box<Plugin>),
}

/// A song or album as either side says it; `id` is the one the apps know.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Said {
    pub id: String,
    pub name: String,
    pub artist: Option<String>,
    pub artist_ids: Vec<String>,
    pub album: Option<String>,
    pub album_id: Option<String>,
    pub poster: Option<String>,
    pub seconds: Option<i32>,
    pub explicit: Option<bool>,
    /// The music of a film, a series or a game; None where the source doesn't say.
    pub soundtrack: Option<bool>,
    pub isrc: Option<String>,
    pub year: Option<String>,
    /// Its place on the album, from 1.
    pub place: Option<usize>,
}

impl Said {
    fn song(&self) -> Song<'_> {
        Song { title: &self.name, artist: self.artist.as_deref(), seconds: self.seconds, isrc: self.isrc.as_deref(), explicit: self.explicit }
    }

    /// For `plugin_links.about`.
    pub(crate) fn about(&self) -> Value {
        json!({"name": self.name, "artist": self.artist, "artistIds": self.artist_ids, "album": self.album, "albumId": self.album_id, "poster": self.poster,
            "duration": self.seconds, "explicit": self.explicit, "soundtrack": self.soundtrack, "year": self.year, "place": self.place})
    }

    fn read(about: &Value, id: &str) -> Self {
        let text = |name: &str| about[name].as_str().map(str::to_owned);
        Self {
            id: id.to_owned(), name: text("name").unwrap_or_default(), artist: text("artist"), album: text("album"), album_id: text("albumId"), poster: text("poster"), year: text("year"),
            artist_ids: about["artistIds"].as_array().into_iter().flatten().filter_map(|id| id.as_str().map(str::to_owned)).collect(),
            seconds: about["duration"].as_i64().and_then(|n| i32::try_from(n).ok()), explicit: about["explicit"].as_bool(), soundtrack: about["soundtrack"].as_bool(), isrc: None,
            place: about["place"].as_u64().and_then(|n| usize::try_from(n).ok()),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct SaidAlbum { pub about: Said, pub songs: Vec<Said> }

impl SaidAlbum {
    fn album(&self) -> Album<'_> {
        Album { name: &self.about.name, artist: self.about.artist.as_deref(), songs: self.songs.iter().map(Said::song).collect(), soundtrack: self.about.soundtrack }
    }
}

impl Describer {
    pub(crate) fn key(&self) -> &str { match self { Self::Catalog { key, .. } => key, Self::Plugin(plugin) => &plugin.key } }

    pub(crate) fn name(&self) -> &str { match self { Self::Catalog { name, .. } => name, Self::Plugin(plugin) => &plugin.manifest.name } }

    /// A new one may describe differently, and newer rules may decide differently.
    fn version(&self) -> String {
        let version = match self { Self::Catalog { .. } => "", Self::Plugin(plugin) => &plugin.manifest.version };
        format!("{}+{}", decide::RULES, version.chars().take(40).collect::<String>())
    }

    async fn albums(&self, state: &State, words: &str) -> Result<Vec<Said>, ()> {
        match self {
            Self::Catalog { origin, .. } => Ok(catalog_search(origin, words, "album").await?.into_iter().map(|row| Said {
                id: row.provider_id, name: row.title, artist: Some(row.artist).filter(|artist| !artist.trim().is_empty()), artist_ids: row.artist_ids, poster: row.thumbnail_url, ..Said::default()
            }).collect()),
            Self::Plugin(plugin) => plugin.found(state, "album", words).await,
        }
    }

    async fn songs(&self, state: &State, words: &str) -> Result<Vec<Said>, ()> {
        match self {
            // The catalog marks every explicit song, so one that isn't marked is clean.
            Self::Catalog { origin, .. } => Ok(catalog_search(origin, words, "song").await?.into_iter().map(|row| Said {
                id: row.provider_id, name: row.title, artist: Some(row.artist).filter(|artist| !artist.trim().is_empty()), artist_ids: row.artist_ids, album: row.album,
                poster: row.thumbnail_url, seconds: row.duration_seconds.and_then(|n| i32::try_from(n).ok()), explicit: Some(row.explicit), ..Said::default()
            }).collect()),
            Self::Plugin(plugin) => plugin.found(state, "song", words).await,
        }
    }

    /// A song's own art as the describer says it now, by finding it again by its name: None where it has none.
    async fn song_art(&self, state: &State, id: &str, name: &str, artist: Option<&str>) -> Result<Option<String>, ()> {
        let words = format!("{} {name}", artist.unwrap_or_default());
        Ok(self.songs(state, words.trim()).await?.into_iter().find(|said| said.id == id).and_then(|said| said.poster).filter(|url| real_art(url)))
    }

    /// None when it doesn't have such an album.
    pub(crate) async fn album(&self, state: &State, id: &str) -> Result<Option<SaidAlbum>, ()> {
        match self {
            Self::Catalog { origin, .. } => {
                if !catalog_pages::valid_album_browse_id(id) || album_id(id) { return Ok(None); }
                let _slot = browser_catalog_search::acquire_slot().await.ok_or(())?;
                let album = timeout(ASKING, catalog_pages::query_album(origin, id)).await.map_err(|_| ())??;
                let about = Said {
                    id: album.browse_id.clone(), name: album.title.clone(), artist: album.artist.clone(), artist_ids: album.artist_ids.clone(), poster: album.thumbnail_url.clone(),
                    year: album.year.clone(), ..Said::default()
                };
                let songs = album.tracks.iter().enumerate().map(|(at, track)| Said {
                    id: track.video_id.clone().filter(|_| !track.unavailable).unwrap_or_default(), name: track.title.clone(), artist: track.artist.clone().or_else(|| album.artist.clone()),
                    artist_ids: if track.artist_ids.is_empty() { album.artist_ids.clone() } else { track.artist_ids.clone() }, album: Some(album.title.clone()), album_id: Some(album.browse_id.clone()),
                    poster: track.thumbnail_url.clone().or_else(|| album.thumbnail_url.clone()), seconds: track.duration_seconds.and_then(|n| i32::try_from(n).ok()),
                    explicit: Some(track.explicit), soundtrack: None, year: album.year.clone(), place: Some(at + 1), isrc: None,
                }).collect();
                Ok(Some(SaidAlbum { about, songs }))
            }
            Self::Plugin(plugin) => plugin.said_album(state, id).await,
        }
    }
}

async fn catalog_search(origin: &Url, words: &str, kind: &str) -> Result<Vec<browser_catalog_search::Row>, ()> {
    let _slot = browser_catalog_search::acquire_slot().await.ok_or(())?;
    Ok(timeout(ASKING, browser_catalog_search::ytmusic_search(origin, words, kind)).await.map_err(|_| ())??.results)
}

impl Plugin {
    /// Whether its albums and songs can describe another plugin's. One that has files, such as CloudBox or Free music,
    /// doesn't: its names are no better than another such plugin's.
    fn describes(&self) -> bool {
        self.manifest.offers("meta") && !self.manifest.offers("stream") && ["album", "song"].iter().all(|kind| self.searches().any(|catalog| catalog.kind == *kind))
    }

    pub(crate) fn said(&self, item: &Item) -> Said {
        Said {
            id: self.id(item.kind, &item.id), name: item.name.clone(), artist: item.artist.clone(), artist_ids: self.artist_ids(item), album: item.album.clone(), album_id: None,
            poster: self.cover(item), seconds: item.duration, explicit: item.explicit, soundtrack: item.soundtrack, isrc: item.isrc.clone(), year: item.year.clone(), place: None,
        }
    }

    async fn found(&self, state: &State, kind: &str, words: &str) -> Result<Vec<Said>, ()> {
        let (mut all, mut answered) = (Vec::new(), false);
        for catalog in self.searches().filter(|catalog| catalog.kind == kind) {
            let Ok(shelf) = self.list(&state.db, catalog, Some(words), 0).await else { continue };
            answered = true;
            remember(&state.db, self, &shelf.items).await.map_err(|_| ())?;
            all.extend(shelf.items.iter().filter(|item| item.kind == kind).map(|item| self.said(item)));
        }
        if answered { Ok(all) } else { Err(()) }
    }

    /// An album's or artist's page, written down.
    pub(super) async fn page(&self, state: &State, known: &Item) -> Result<Page, Trouble> {
        let body = self.ask(&state.db, &LISTS, &["meta", known.kind, &known.id], &[]).await?;
        let page = catalog::page(&self.place.url, &body, known);
        remember(&state.db, self, &page.songs).await.map_err(|_| Trouble::new("Mint’s database didn’t answer."))?;
        Ok(page)
    }

    async fn said_album(&self, state: &State, id: &str) -> Result<Option<SaidAlbum>, ()> {
        let Some((plugin, item)) = stored(state, id).await.map_err(|_| ())? else { return Ok(None) };
        if plugin.id != self.id || item.kind != "album" { return Ok(None); }
        let page = match self.page(state, &item).await {
            Ok(page) => page,
            Err(Trouble::Missing) => return Ok(None),
            Err(Trouble::Broken(_)) => return Err(()),
        };
        Ok(Some(self.as_album(id, &page)))
    }

    fn as_album(&self, id: &str, page: &Page) -> SaidAlbum {
        let about = Said { id: id.to_owned(), ..self.said(&page.about) };
        let songs = page.songs.iter().enumerate().map(|(at, song)| Said {
            album: Some(about.name.clone()), album_id: Some(id.to_owned()), year: about.year.clone(), place: Some(at + 1), poster: self.cover(song).or_else(|| about.poster.clone()),
            ..self.said(song)
        }).collect();
        SaidAlbum { about, songs }
    }
}

/// A supplier and who describes its music.
pub(crate) struct Pair {
    pub supplier: Plugin,
    /// What an administrator chose: None for the usual, "" for nobody, or a source's key.
    pub chosen: Option<String>,
    pub describer: Option<Describer>,
    /// Who describes it while nobody chose: Mint's catalog or nobody, see `usual`.
    pub usual: Option<Describer>,
    /// The supplier is switched on in the sources' settings.
    pub on: bool,
}

/// Mint's catalog, where there is one.
pub(crate) fn catalog(state: &State) -> Option<Describer> {
    let origin = browser_catalog_search::catalog_origin()?;
    let program = state.programs.first(mint_plugin::MUSIC)?;
    Some(Describer::Catalog { key: program.key(), name: program.name.clone(), origin: origin.clone() })
}

/// What can describe music here.
fn describers(state: &State, plugins: &[Plugin]) -> Vec<Describer> {
    catalog(state).into_iter().chain(plugins.iter().filter(|plugin| plugin.describes()).map(|plugin| Describer::Plugin(Box::new(plugin.clone())))).collect()
}

/// Every plugin that has songs of its own, with what describes them.
pub(crate) async fn pairs(state: &State) -> Vec<Pair> {
    let plugins = enabled(state).await;
    let places: Vec<(String, bool, Option<String>)> = sqlx::query_as("SELECT source,enabled,described_by FROM source_places").fetch_all(&state.db).await.unwrap_or_default();
    let describers = describers(state, &plugins);
    let catalog = catalog(state);
    let mut pairs = Vec::new();
    for supplier in plugins.iter().filter(|plugin| plugin.supplies()) {
        let (on, chosen) = places.iter().find(|(source, ..)| *source == supplier.key).map_or((true, None), |(_, on, chosen)| (*on, chosen.clone()));
        let usual = if usual(&state.db, supplier).await { catalog.clone() } else { None };
        let describer = match chosen.as_deref() {
            None => usual.clone(),
            Some("") => None,
            Some(key) => describers.iter().find(|describer| describer.key() == key).cloned(),
        }.filter(|describer| describer.key() != supplier.key);
        pairs.push(Pair { supplier: supplier.clone(), chosen, describer, usual, on });
    }
    pairs
}

/// Of the songs and albums Mint knows of a supplier, at most so many in 100 may lack an artist or a cover for it to describe
/// itself.
const BARE: i64 = 5;

/// Whether Mint's catalog describes a supplier's music while no administrator chose: where the plugin says so, or where
/// its songs and albums often have no artist or no cover, as when they are named after files. One whose entries have
/// them, such as Free music, describes itself. Until Mint knows any of its entries, nobody describes it; the job lists some
/// (`round`).
pub(super) async fn usual(db: &PgPool, supplier: &Plugin) -> bool {
    static KNOWN: OnceLock<Mutex<HashMap<Uuid, (tokio::time::Instant, bool)>>> = OnceLock::new();
    const KEPT: Duration = Duration::from_secs(600);
    if let Some(said) = supplier.manifest.describe { return said; }
    let known = || KNOWN.get_or_init(Mutex::default).lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, catalog)) = known().get(&supplier.id).copied() {
        if at.elapsed() < KEPT { return catalog; }
    }
    let (all, bare): (i64, i64) = sqlx::query_as(
        "SELECT count(*),count(*) FILTER (WHERE coalesce(btrim(data->>'artist'),'')='' OR coalesce(data->>'poster','')='') \
         FROM (SELECT data FROM plugin_items WHERE plugin_id=$1 AND kind IN ('album','song') ORDER BY seen_at DESC LIMIT 1000) i",
    ).bind(supplier.id).fetch_one(db).await.unwrap_or_default();
    let catalog = bare * 100 > all * BARE;
    if all > 0 { known().insert(supplier.id, (tokio::time::Instant::now(), catalog)); }
    catalog
}

// ---- Asking politely -------------------------------------------------------------------------------------------

/// How often the job may ask each describer.
#[derive(Clone)]
pub(crate) struct Pace { gap: Duration, per_day: u32, paced: Arc<Mutex<HashMap<String, Paced>>> }

#[derive(Default)]
struct Paced { next: Option<tokio::time::Instant>, day: i64, today: u32, asked: u64, paused: Option<tokio::time::Instant>, pause: Duration }

impl Pace {
    pub(crate) fn new(gap: Duration, per_day: u32) -> Self { Self { gap, per_day, paced: Arc::default() } }

    fn usual() -> &'static Self {
        static USUAL: OnceLock<Pace> = OnceLock::new();
        USUAL.get_or_init(|| Self::new(GAP, PER_DAY))
    }

    fn held(&self) -> std::sync::MutexGuard<'_, HashMap<String, Paced>> { self.paced.lock().unwrap_or_else(|e| e.into_inner()) }

    /// Waits for the describer's turn. False when it had enough for today, or rests after errors.
    async fn turn(&self, key: &str) -> bool {
        let at = {
            let mut held = self.held();
            let paced = held.entry(key.to_owned()).or_default();
            let (now, day) = (tokio::time::Instant::now(), Utc::now().timestamp() / 86_400);
            if paced.day != day { (paced.day, paced.today) = (day, 0); }
            if paced.paused.is_some_and(|until| until > now) || paced.today >= self.per_day { return false; }
            let at = paced.next.map_or(now, |next| next.max(now));
            (paced.next, paced.today, paced.asked) = (Some(at + self.gap), paced.today + 1, paced.asked + 1);
            at
        };
        tokio::time::sleep_until(at).await;
        true
    }

    fn answered(&self, key: &str, worked: bool) {
        let mut held = self.held();
        let paced = held.entry(key.to_owned()).or_default();
        if worked { paced.pause = Duration::ZERO; return; }
        paced.pause = if paced.pause.is_zero() { PAUSE } else { (paced.pause * 2).min(LONGEST_PAUSE) };
        paced.paused = Some(tokio::time::Instant::now() + paced.pause);
        eprintln!("Linked music: {key} didn’t answer, so Mint asks it nothing for {} minutes.", paced.pause.as_secs() / 60);
    }

    /// Whether the describer rests after errors.
    #[cfg(test)]
    pub(crate) fn resting(&self, key: &str) -> bool { self.held().get(key).and_then(|paced| paced.paused).is_some_and(|until| until > tokio::time::Instant::now()) }

    /// How often the describer was asked since Mint started.
    #[cfg(test)]
    pub(crate) fn asked(&self, key: &str) -> u64 { self.held().get(key).map_or(0, |paced| paced.asked) }
}

/// The describer had enough for now.
#[derive(Debug)]
pub(crate) struct Enough;

/// A question to the describer, which nobody waits for. The supplier's pages aren't asked so: a plugin may read its
/// files' tags only for somebody waiting, and the job needs them, as does whoever opens the page next.
async fn asking<T>(pace: &Pace, describer: &Describer, work: impl Future<Output = Result<T, ()>>) -> Result<T, Enough> {
    if !pace.turn(describer.key()).await { return Err(Enough); }
    let answer = mint_plugin::music::in_background(browser_catalog_search::in_background(work)).await;
    pace.answered(describer.key(), answer.is_ok());
    answer.map_err(|_| Enough)
}

/// A question for art, which nobody waits for. Err(Enough) only when the describer had enough for now; one that fails,
/// as for an album it took down, is Ok(Err) and doesn't rest the describer for linking: the next one may well answer.
async fn asking_art<T>(pace: &Pace, describer: &Describer, work: impl Future<Output = Result<T, ()>>) -> Result<Result<T, ()>, Enough> {
    if !pace.turn(describer.key()).await { return Err(Enough); }
    let answer = mint_plugin::music::in_background(browser_catalog_search::in_background(work)).await;
    if answer.is_ok() { pace.answered(describer.key(), true); }
    Ok(answer)
}

// ---- The job ---------------------------------------------------------------------------------------------------

/// Matches in the background, now and then and soon after something changed. Nobody waits for it.
pub(super) fn spawn(state: State) {
    tokio::spawn(async move {
        tokio::time::sleep(FIRST_ROUND).await;
        loop {
            round(&state, Pace::usual()).await;
            let _ = timeout(ROUND, WAKE.notified()).await;
        }
    });
}

/// Looks again soon, as when an administrator chose another describer.
pub(crate) fn wake() { WAKE.notify_one(); }

pub(crate) async fn round(state: &State, pace: &Pace) {
    dress_all(&state.db).await;
    let pairs = pairs(state).await;
    // What a supplier lists tells who usually describes it, so one that nobody describes yet lists something.
    for pair in pairs.iter().filter(|pair| pair.on && pair.chosen.is_none() && pair.describer.is_none() && pair.supplier.manifest.describe.is_none()) {
        if let Some(catalog) = pair.supplier.manifest.catalogs.iter().find(|catalog| catalog.kind == "album" && catalog.shelf).filter(|_| pair.supplier.manifest.offers("catalog")) {
            if let Ok(shelf) = pair.supplier.list(&state.db, catalog, None, 0).await { let _ = remember(&state.db, &pair.supplier, &shelf.items).await; }
        }
    }
    // Side by side: a supplier with thousands of albums takes days, and mustn't hold up the others.
    let pairs = pairs.into_iter().filter_map(|pair| Some((pair.supplier, pair.describer.filter(|_| pair.on)?)));
    futures_util::future::join_all(pairs.map(|(supplier, describer)| async move { link_supplier(state, &supplier, &describer, pace).await })).await;
}

/// Everything of one supplier that is due. Its artists come last, from what its songs are linked to.
pub(crate) async fn link_supplier(state: &State, supplier: &Plugin, describer: &Describer, pace: &Pace) {
    let mut opens = Opens { all: OPENS, quiet: QUIET };
    for item in shelved(state, supplier).await {
        if opens.all == 0 || opens.quiet == 0 || album(state, supplier, describer, pace, &item, &mut opens).await.is_err() { break; }
    }
    let _ = artists(&state.db, supplier, describer).await;
    let _ = complete_art(state, supplier, describer, pace, None).await;
}

/// How many albums a round may still open, and of those without asking the describer.
struct Opens { all: usize, quiet: usize }

/// The albums a supplier lists, newest first where it has such a shelf. A long shelf is read part by part, a part a
/// round, and then from the start again. Its start, where new albums are, is read every round, and not older than
/// `SOON`: the rest is kept for hours.
async fn shelved(state: &State, plugin: &Plugin) -> Vec<Item> {
    static FROM: OnceLock<Mutex<HashMap<(String, String), usize>>> = OnceLock::new();
    let from = || FROM.get_or_init(Mutex::default).lock().unwrap_or_else(|e| e.into_inner());
    let (mut all, mut seen) = (Vec::new(), HashSet::new());
    if !plugin.manifest.offers("catalog") { return all; }
    for catalog in plugin.manifest.catalogs.iter().filter(|catalog| catalog.kind == "album" && catalog.shelf) {
        let at = (plugin.key.clone(), catalog.id.clone());
        let mut skip = from().get(&at).copied().unwrap_or_default();
        let mut ended = true;
        if skip > 0 {
            if let Ok(shelf) = plugin.list_kept(&state.db, catalog, None, 0, &SOON).await {
                if remember(&state.db, plugin, &shelf.items).await.is_ok() {
                    all.extend(shelf.items.into_iter().filter(|item| item.kind == "album" && seen.insert(item.id.clone())));
                }
            }
        }
        loop {
            if all.len() >= MOST_ALBUMS { ended = false; break; }
            let kind = if skip == 0 { &SOON } else { &LISTS };
            let Ok(shelf) = plugin.list_kept(&state.db, catalog, None, skip, kind).await else { break };
            if remember(&state.db, plugin, &shelf.items).await.is_err() { break; }
            let before = all.len();
            all.extend(shelf.items.into_iter().filter(|item| item.kind == "album" && seen.insert(item.id.clone())));
            if !catalog.skip || shelf.read == 0 || all.len() == before { break; }
            skip += shelf.read;
        }
        from().insert(at, if ended { 0 } else { skip });
    }
    all
}

/// What is written down about one item.
#[derive(Default)]
/// `waited`: it was last decided, or put off, more than `UNREAD_HOURS` ago.
struct Known { state: String, described: Option<String>, fingerprint: Option<String>, due: bool, waited: bool, refused: Vec<String>, about: Option<Value> }

type KnownRow = (String, String, Option<String>, Option<String>, bool, bool, Vec<String>, Option<Value>);

async fn known(db: &PgPool, supplier: &str, items: &[String], describer: &str) -> HashMap<String, Known> {
    let rows: Vec<KnownRow> = sqlx::query_as(
        "SELECT item,state,described,fingerprint,coalesce(look_at<=now(),false),checked_at<now()-$4*interval '1 hour',refused,about FROM plugin_links WHERE supplier=$1 AND describer=$2 AND item=ANY($3)",
    ).bind(supplier).bind(describer).bind(items).bind(UNREAD_HOURS).fetch_all(db).await.unwrap_or_default();
    rows.into_iter().map(|(item, state, described, fingerprint, due, waited, refused, about)| (item, Known { state, described, fingerprint, due, waited, refused, about })).collect()
}

impl Known {
    /// Whether the job decides it (again): never one made by hand, nor one that waits for its time.
    fn open(this: Option<&Self>, print: &str) -> bool {
        this.is_none_or(|known| known.state != "manual" && (known.due || known.fingerprint.as_deref().is_some_and(|known| known != print)))
    }
}

/// A short mark of what a supplier lists for an album, so that one that didn't change isn't opened again.
fn mark(item: &Item) -> String { hex::encode(&Sha256::digest(json!(item).to_string())[..6]) }

/// When the job looks again.
#[derive(Clone, Copy)]
enum Again { Never, Later }

/// One decision, for `put`. `single`: see `Fit::single`. `art`: the supplier's own picture of it, see `art`.
struct Decided<'a> { kind: &'static str, item: &'a str, state: &'static str, described: Option<&'a Said>, fit: Option<&'a Fit>, single: bool, print: Option<&'a str>, again: Again, by: Option<Uuid>, art: Option<&'a str> }

/// What is written down of the describer's side, with the supplier's art, and when both were last read.
fn about_with_art(said: &Said, art: Option<&str>) -> Value {
    let mut about = said.about();
    about["filePoster"] = json!(art.filter(|url| real_art(url)));
    about["artAsked"] = json!(Utc::now().timestamp());
    about
}

/// Writes a decision down. One made by hand stays, unless this is one too; what an administrator links by hand is no
/// longer refused, and what one undid is never made again by itself, also when it was undone while Mint was deciding.
async fn put(db: &PgPool, supplier: &str, describer: &str, decided: Decided<'_>) -> Result<(), sqlx::Error> {
    let (days, spread) = match decided.again { Again::Never => (None, 0.0), Again::Later => (Some(AGAIN_DAYS), SPREAD_DAYS) };
    let fit = decided.fit;
    let before: Option<(Option<String>, Option<String>)> = sqlx::query_as(
        "WITH old AS (SELECT described,about->>'poster' AS poster FROM plugin_links WHERE supplier=$2 AND item=$3 AND describer=$4) \
         INSERT INTO plugin_links AS l(kind,supplier,item,describer,described,state,confidence,score,evidence,about,single,fingerprint,look_at,made_by) \
         VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,CASE WHEN $13::float8 IS NULL THEN NULL ELSE now()+($13+random()*$14)*interval '1 day' END,$15) \
         ON CONFLICT (supplier,item,describer) DO UPDATE SET kind=excluded.kind,described=excluded.described,state=excluded.state,confidence=excluded.confidence,score=excluded.score, \
           evidence=excluded.evidence,about=excluded.about,single=excluded.single,fingerprint=excluded.fingerprint,look_at=excluded.look_at,made_by=excluded.made_by,checked_at=now(), \
           refused=CASE WHEN excluded.state='manual' THEN array_remove(l.refused,excluded.described) ELSE l.refused END \
         WHERE (l.state<>'manual' OR excluded.state='manual') AND (excluded.state='manual' OR excluded.described IS NULL OR NOT excluded.described=ANY(l.refused)) \
         RETURNING (SELECT described FROM old),(SELECT poster FROM old)",
    )
    .bind(decided.kind).bind(supplier).bind(decided.item).bind(describer).bind(decided.described.map(|said| &said.id)).bind(decided.state)
    .bind(fit.map(|fit| fit.confidence.name())).bind(fit.map(|fit| fit.score as f32)).bind(fit.map_or_else(|| json!([]), Fit::evidence))
    .bind(decided.described.map(|said| about_with_art(said, decided.art))).bind(decided.single).bind(decided.print).bind(days).bind(spread).bind(decided.by)
    .fetch_optional(db).await?;
    if let Some((Some(old), poster)) = before {
        if decided.kind == "song" && decided.described.is_none_or(|said| said.id != old) { forget(db, &[(decided.item.to_owned(), poster)]).await; }
    }
    if decided.kind == "song" && matches!(decided.state, "auto" | "manual") { dress(db, &[decided.item.to_owned()]).await; }
    Ok(())
}

/// Saved songs of these supplier's songs that have no art get that of their link: the supplier's album cover first, as
/// their own side, else the describer's. Phones and the Windows app show what the track says.
pub(crate) async fn dress(db: &PgPool, items: &[String]) {
    if items.is_empty() { return; }
    dress_some(db, Some(items)).await;
}

/// `dress` for every saved song of any link, also of a supplier that is off: the library and the player only ask for a
/// song's picture when it has one, so a song saved before its link wrote down any art would otherwise never get it.
pub(crate) async fn dress_all(db: &PgPool) { dress_some(db, None).await; }

async fn dress_some(db: &PgPool, items: Option<&[String]>) {
    // Of an item's links, the newest that has art. A placeholder is no art, on either side.
    let (file, poster) = (sql_real_art("l.about->>'filePoster'"), sql_real_art("l.about->>'poster'"));
    let art = format!("CASE WHEN {file} THEN btrim(l.about->>'filePoster') WHEN {poster} THEN btrim(l.about->>'poster') END");
    let _ = sqlx::query(&format!(
        "UPDATE tracks t SET artwork_url=a.art FROM (SELECT DISTINCT ON (l.item) l.item,{art} AS art \
           FROM plugin_links l WHERE ($1::text[] IS NULL OR l.item=ANY($1)) AND l.kind='song' AND l.state IN ('auto','manual') \
             AND ({file} OR {poster}) \
             AND EXISTS(SELECT 1 FROM tracks b WHERE b.catalog_song_key='plugin:'||l.item AND NOT {}) \
           ORDER BY l.item,l.checked_at DESC) a \
         WHERE t.catalog_song_key='plugin:'||a.item AND NOT {} AND length(a.art)<=2048 \
           AND (a.art LIKE 'https://%' OR a.art LIKE '/api/plugins/%')", sql_real_art("b.artwork_url"), sql_real_art("t.artwork_url"),
    )).bind(items).execute(db).await;
}

/// What saved songs took from their links that are gone: the cover goes, and their lyrics are looked for again.
/// `gone` is (item, the cover of what it was linked to).
async fn forget(db: &PgPool, gone: &[(String, Option<String>)]) {
    if gone.is_empty() { return; }
    let (items, posters): (Vec<String>, Vec<Option<String>>) = gone.iter().cloned().unzip();
    let _ = sqlx::query(
        "WITH gone AS (SELECT * FROM unnest($1::text[],$2::text[]) AS g(item,poster)), \
         covers AS (UPDATE tracks t SET artwork_url=NULL FROM gone g WHERE t.catalog_song_key='plugin:'||g.item AND t.artwork_url=g.poster) \
         DELETE FROM track_lyrics l USING tracks t, gone g WHERE l.track_id=t.id AND t.catalog_song_key='plugin:'||g.item",
    ).bind(&items).bind(&posters).execute(db).await;
}

/// Leaves a row as it is but looks again in a while, as for files whose tags aren't read yet.
async fn later(db: &PgPool, supplier: &str, item: &str, describer: &str, kind: &'static str, hours: f64) {
    let _ = sqlx::query(
        "INSERT INTO plugin_links(kind,supplier,item,describer,look_at) VALUES($1,$2,$3,$4,now()+$5*interval '1 hour') \
         ON CONFLICT (supplier,item,describer) DO UPDATE SET look_at=excluded.look_at WHERE plugin_links.state<>'manual'",
    ).bind(kind).bind(supplier).bind(item).bind(describer).bind(hours).execute(db).await;
}

fn could_be(file: &SaidAlbum, found: &Said) -> bool {
    use mint_pipeline_index::acquisition::{import_match::artist_similarity, import_resolution::credited};
    fn artist(artist: &Option<String>) -> Option<&str> { artist.as_deref().filter(|artist| !artist.trim().is_empty()) }
    decide::same_album(&file.about.name, &found.name)
        || artist(&file.about.artist).zip(artist(&found.artist)).is_some_and(|(ours, theirs)| decide::various(Some(ours)) && decide::various(Some(theirs)) || artist_similarity(&credited(theirs), ours) > 0.0)
}

/// One of the supplier's albums: its songs, and on its own any song of a very small one that matches no album.
async fn album(state: &State, supplier: &Plugin, describer: &Describer, pace: &Pace, item: &Item, opens: &mut Opens) -> Result<(), Enough> {
    let (id, db) = (supplier.id("album", &item.id), &state.db);
    let this = known(db, &supplier.key, std::slice::from_ref(&id), describer.key()).await.remove(&id);
    let (entry, version) = (mark(item), describer.version());
    let same = |print: &str| print.starts_with(&format!("{entry}:")) && print.ends_with(&format!(":{version}"));
    if this.as_ref().is_some_and(|known| known.state == "manual" || !known.due && known.fingerprint.as_deref().is_none_or(same)) { return Ok(()); }
    opens.all = opens.all.saturating_sub(1);
    let Ok(page) = supplier.page(state, item).await else { return Ok(()) };
    let mut file = supplier.as_album(&id, &page);
    if file.songs.is_empty() { return Ok(()); }
    let print = format!("{entry}:{}:{version}", decide::fingerprint(&file.album()));
    if !Known::open(this.as_ref(), &print) { return Ok(()); }
    // Without lengths nothing can be told; the plugin reads the tags in a while. Files it can't read for long stay as
    // they are, and the others are matched.
    if file.songs.iter().any(|song| song.seconds.is_none()) {
        if !this.as_ref().is_some_and(|known| known.waited) {
            opens.quiet = opens.quiet.saturating_sub(1);
            later(db, &supplier.key, &id, describer.key(), "album", 1.0).await;
            return Ok(());
        }
        file.songs.retain(|song| song.seconds.is_some());
    }
    // Nor without any artist: nothing could fit, so the describer isn't asked.
    if file.songs.iter().all(|song| song.artist.as_deref().is_none_or(|artist| artist.trim().is_empty())) {
        opens.quiet = opens.quiet.saturating_sub(1);
        let _ = write_album(db, &supplier.key, describer.key(), &file, None, &print, None).await;
        return Ok(());
    }
    let refused = this.map(|known| known.refused).unwrap_or_default();
    let words = [file.about.artist.as_deref().filter(|artist| !decide::various(Some(artist))).unwrap_or_default(), &file.about.name].join(" ");
    let found = asking(pace, describer, describer.albums(state, words.trim())).await?;
    let mut near: Vec<Said> = found.into_iter().filter(|found| !refused.contains(&found.id) && could_be(&file, found)).take(KEPT).collect();
    near.sort_by_key(|found| !decide::same_album(&file.about.name, &found.name));
    let mut opened = Vec::new();
    for candidate in near.iter().take(OPENED) {
        let Some(album) = asking(pace, describer, describer.album(state, &candidate.id)).await? else { continue };
        // One with the very name that surely fits needs no other.
        let surely = fold(&album.about.name) == fold(&file.about.name) && decide::album_fit(&file.album(), &album.album()).is_some_and(|fit| fit.fit.confidence == Confidence::Sure);
        opened.push(album);
        if surely { break; }
    }
    let albums: Vec<Album> = opened.iter().map(SaidAlbum::album).collect();
    let best = decide::best_album(&file.album(), &albums).map(|(at, fit)| (&opened[at], fit));
    let linked = best.as_ref().is_some_and(|(_, fit)| fit.fit.confidence.links());
    let _ = write_album(db, &supplier.key, describer.key(), &file, best, &print, None).await;
    if !linked && file.songs.len() <= LOOSE {
        for song in &file.songs { loose(state, supplier, describer, pace, &file, song).await?; }
    }
    Ok(())
}

/// An album's decision, and its songs'. `by` is the administrator who linked it by hand.
async fn write_album(db: &PgPool, supplier: &str, describer: &str, file: &SaidAlbum, best: Option<(&SaidAlbum, AlbumFit)>, print: &str, by: Option<Uuid>) -> Result<(), sqlx::Error> {
    let songs: Vec<String> = file.songs.iter().map(|song| song.id.clone()).collect();
    let known = known(db, supplier, &songs, describer).await;
    let state = |fit: &Fit| if by.is_some() { "manual" } else if fit.confidence.links() { "auto" } else { "unsure" };
    let mut paired = Vec::new();
    match &best {
        Some((album, fit)) => {
            put(db, supplier, describer, Decided { kind: "album", item: &file.about.id, state: state(&fit.fit), described: Some(&album.about), fit: Some(&fit.fit), single: fit.fit.single, print: Some(print),
                again: if fit.fit.confidence.links() || by.is_some() { Again::Never } else { Again::Later }, by, art: file.about.poster.as_deref() }).await?;
            // The songs only where the album is linked, and never one that was undone.
            for (ours, theirs, song) in fit.songs.iter().filter(|_| fit.fit.confidence.links() || by.is_some()) {
                let (file_song, described) = (&file.songs[*ours], &album.songs[*theirs]);
                let refused = by.is_none() && known.get(&file_song.id).is_some_and(|known| known.refused.contains(&described.id) || known.state == "manual");
                if described.id.is_empty() || refused { continue; }
                paired.push(file_song.id.clone());
                put(db, supplier, describer, Decided { kind: "song", item: &file_song.id, state: state(song), described: Some(described), fit: Some(song), single: song.single, print: Some(print), again: Again::Never, by, art: file_song.poster.as_deref() }).await?;
            }
        }
        None => put(db, supplier, describer, Decided { kind: "album", item: &file.about.id, state: "none", described: None, fit: None, single: false, print: Some(print), again: Again::Later, by: None, art: None }).await?,
    }
    // What came from an earlier decision about this album goes; by hand, also what was linked by hand before.
    let gone: Vec<(String, Option<String>)> = sqlx::query_as(
        "DELETE FROM plugin_links WHERE supplier=$1 AND describer=$2 AND kind='song' AND (state IN ('auto','unsure') OR $5 AND state='manual') AND item=ANY($3) AND NOT item=ANY($4) \
           AND about->>'albumId' IS NOT NULL RETURNING item,about->>'poster'",
    ).bind(supplier).bind(describer).bind(&songs).bind(&paired).bind(by.is_some()).fetch_all(db).await?;
    forget(db, &gone).await;
    Ok(())
}

/// A song on its own: one search, and only a likely match links by itself.
async fn loose(state: &State, supplier: &Plugin, describer: &Describer, pace: &Pace, file: &SaidAlbum, song: &Said) -> Result<(), Enough> {
    let print = format!("{}:{}", decide::fingerprint(&Album { name: &file.about.name, artist: file.about.artist.as_deref(), songs: vec![song.song()], soundtrack: None }), describer.version());
    let this = known(&state.db, &supplier.key, std::slice::from_ref(&song.id), describer.key()).await.remove(&song.id);
    if !Known::open(this.as_ref(), &print) { return Ok(()); }
    let refused = this.map(|known| known.refused).unwrap_or_default();
    let words = format!("{} {}", song.artist.as_deref().unwrap_or_default(), song.name);
    let found: Vec<Said> = asking(pace, describer, describer.songs(state, words.trim())).await?.into_iter().filter(|found| !refused.contains(&found.id)).collect();
    let options: Vec<(Song, Option<&str>)> = found.iter().map(|found| (found.song(), found.album.as_deref())).collect();
    let best = decide::best_song(&song.song(), Some(&file.about.name), &options);
    let decided = match &best {
        Some((at, fit)) => Decided { kind: "song", item: &song.id, state: if fit.confidence.links() { "auto" } else { "unsure" }, described: Some(&found[*at]), fit: Some(fit), single: fit.single, print: Some(&print),
            again: if fit.confidence.links() { Again::Never } else { Again::Later }, by: None, art: song.poster.as_deref() },
        None => Decided { kind: "song", item: &song.id, state: "none", described: None, fit: None, single: false, print: Some(&print), again: Again::Later, by: None, art: None },
    };
    let _ = put(&state.db, &supplier.key, describer.key(), decided).await;
    Ok(())
}

/// A supplier's artists, from where their linked songs lead. Asks nobody.
async fn artists(db: &PgPool, supplier: &Plugin, describer: &Describer) -> Result<(), sqlx::Error> {
    let votes: Vec<(String, Option<String>, Option<String>, i64)> = sqlx::query_as(
        "SELECT s.data->>'artist_id',l.about->'artistIds'->>0,min(l.about->>'artist') FILTER (WHERE jsonb_array_length(l.about->'artistIds')=1),count(*) \
         FROM plugin_links l JOIN plugin_items s ON s.id=l.item WHERE l.supplier=$1 AND l.describer=$2 AND l.kind='song' AND l.state IN ('auto','manual') AND s.data ? 'artist_id' GROUP BY 1,2",
    ).bind(&supplier.key).bind(describer.key()).fetch_all(db).await?;
    // For each of the supplier's artists: how many linked songs, and the described artist most of them lead to.
    type Votes = (i64, Option<(String, String, i64)>);
    let mut each: HashMap<String, Votes> = HashMap::new();
    for (artist, described, name, count) in votes {
        let (of, best) = each.entry(supplier.id("artist", &artist)).or_default();
        *of += count;
        if let (Some(described), Some(name)) = (described, name) {
            if best.as_ref().is_none_or(|(.., most)| count > *most) { *best = Some((described, name, count)); }
        }
    }
    let ids: Vec<String> = each.keys().cloned().collect();
    let names: HashMap<String, String> = sqlx::query_as("SELECT id,data->>'name' FROM plugin_items WHERE id=ANY($1) AND kind='artist'").bind(&ids).fetch_all(db).await?.into_iter().collect();
    let known = known(db, &supplier.key, &ids, describer.key()).await;
    for (id, (of, best)) in each {
        let (Some(name), Some((described, theirs, votes))) = (names.get(&id), best) else { continue };
        let this = known.get(&id);
        if this.is_some_and(|known| known.state == "manual" || known.refused.contains(&described)) { continue; }
        let fit = decide::artist_fit(name, &theirs, usize::try_from(votes).unwrap_or_default(), usize::try_from(of).unwrap_or_default());
        let said = Said { id: described, name: theirs, artist_ids: Vec::new(), ..Said::default() };
        let said = Said { artist_ids: vec![said.id.clone()], ..said };
        match fit {
            Some(fit) if this.is_none_or(|known| known.described.as_deref() != Some(&said.id) || known.state != "auto") =>
                put(db, &supplier.key, describer.key(), Decided { kind: "artist", item: &id, state: "auto", described: Some(&said), fit: Some(&fit), single: false, print: None, again: Again::Never, by: None, art: None }).await?,
            None if this.is_some_and(|known| known.state == "auto") =>
                put(db, &supplier.key, describer.key(), Decided { kind: "artist", item: &id, state: "none", described: None, fit: None, single: false, print: None, again: Again::Never, by: None, art: None }).await?,
            _ => {}
        }
    }
    Ok(())
}

/// How often pages may have Mint ask a describer for art, apart from the job.
fn art_pace() -> &'static Pace {
    static ART: OnceLock<Pace> = OnceLock::new();
    ART.get_or_init(|| Pace::new(Duration::from_secs(2), 300))
}

/// Whether Mint should ask for a link's art: it never did since the link was made, or one side still lacks it after
/// `ART_AGAIN_DAYS`. `about` is the link's.
pub(crate) fn art_due(about: &Value) -> bool {
    let lacking = |name: &str| about[name].as_str().is_none_or(|url| !real_art(url));
    match about["artAsked"].as_f64() {
        None => true,
        Some(at) => (lacking("poster") || lacking("filePoster")) && (Utc::now().timestamp() as f64 - at) > ART_AGAIN_DAYS * 86_400.0,
    }
}

/// Has Mint ask both sides for the art one of them lacks, in the background; at most once at a time for each. `wanted` are
/// described ids: an album, or a song that is on no album. Pages call this and never wait for it.
pub(crate) fn want_art(state: &State, supplier: &Plugin, describer: &Describer, wanted: Vec<String>) {
    static ASKING: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    let asking = || ASKING.get_or_init(Mutex::default).lock().unwrap_or_else(|e| e.into_inner());
    let key = |id: &str| format!("{}\0{}\0{id}", supplier.key, describer.key());
    let wanted: Vec<String> = {
        let mut asking = asking();
        if asking.len() > 10_000 { return; }
        wanted.into_iter().filter(|id| asking.insert(key(id))).collect()
    };
    if wanted.is_empty() { return; }
    let (state, supplier, describer) = (state.clone(), supplier.clone(), describer.clone());
    tokio::spawn(async move {
        let _ = complete_art(&state, &supplier, &describer, art_pace(), Some(&wanted)).await;
        let mut asking = asking();
        for id in &wanted { asking.remove(&format!("{}\0{}\0{id}", supplier.key, describer.key())); }
    });
}

/// Asks the sides of a pair for the art that one of them lacks, and writes it down with the links: for each album that is
/// due, the supplier's album page (the covers of its folder or files) and, only where the describer's is missing, the
/// describer's album. A song on no album takes its file's own cover, which Mint already knows, and where the describer's
/// is missing, the describer is asked for that song. `wanted`: only these described albums or songs; otherwise any that
/// are due. What a describer fails to answer, as an album it took down, is written down as asked too, so that it doesn't
/// hold up the others nor is asked on every page; after a few failures in a row the rest waits for the next time. Nobody
/// waits for it.
pub(crate) async fn complete_art(state: &State, supplier: &Plugin, describer: &Describer, pace: &Pace, wanted: Option<&[String]>) -> Result<(), Enough> {
    /// Failures in a row after which the describer is left alone until the next time.
    const FAILURES: usize = 3;
    let db = &state.db;
    // Due: never asked, or a side still lacks art (a placeholder is none) after a while.
    let due = |table: &str| format!(
        "(NOT {table}.about ? 'artAsked' OR ({table}.about->>'artAsked')::float8<extract(epoch from now())-$4*86400 AND (NOT {} OR NOT {}))",
        sql_real_art(&format!("{table}.about->>'poster'")), sql_real_art(&format!("{table}.about->>'filePoster'")),
    );
    let albums: Vec<(String, String, Option<String>)> = sqlx::query_as(&format!(
        "SELECT a.item,a.described,a.about->>'poster' FROM plugin_links a WHERE a.supplier=$1 AND a.describer=$2 AND a.kind='album' AND a.state IN ('auto','manual') \
           AND ($3::text[] IS NULL OR a.described=ANY($3)) AND a.about IS NOT NULL \
           AND ({} OR EXISTS(SELECT 1 FROM plugin_links s WHERE s.supplier=a.supplier AND s.describer=a.describer AND s.kind='song' AND s.state IN ('auto','manual') \
             AND s.about->>'albumId'=a.described AND {})) \
         ORDER BY a.checked_at DESC LIMIT $5", due("a"), due("s"),
    )).bind(&supplier.key).bind(describer.key()).bind(wanted).bind(ART_AGAIN_DAYS).bind(ART_ALBUMS).fetch_all(db).await.unwrap_or_default();
    let lacking = |poster: &Option<String>| poster.as_deref().is_none_or(|url| !real_art(url));
    let real = |poster: Option<&String>| poster.filter(|url| real_art(url)).cloned();
    let mut failures = 0;
    for (item, described, poster) in albums {
        let songs: Vec<(String, String, Option<String>)> = sqlx::query_as(
            "SELECT item,described,about->>'poster' FROM plugin_links WHERE supplier=$1 AND describer=$2 AND kind='song' AND state IN ('auto','manual') AND about->>'albumId'=$3",
        ).bind(&supplier.key).bind(describer.key()).bind(&described).fetch_all(db).await.unwrap_or_default();
        // The supplier's own, from its album page, which Mint usually keeps.
        let file = match stored(state, &item).await {
            Ok(Some((plugin, known))) if plugin.id == supplier.id => supplier.page(state, &known).await.ok().map(|page| supplier.as_album(&item, &page)),
            _ => None,
        };
        // The describer's, only where some is missing.
        let theirs = if lacking(&poster) || songs.iter().any(|(.., poster)| lacking(poster)) {
            match asking_art(pace, describer, describer.album(state, &described)).await? {
                Ok(theirs) => { failures = 0; theirs }
                Err(()) => { failures += 1; None }
            }
        } else { None };
        let mut rows: Vec<(String, Option<String>, Option<String>)> = vec![(item.clone(), real(file.as_ref().and_then(|file| file.about.poster.as_ref())),
            real(theirs.as_ref().filter(|_| lacking(&poster)).and_then(|album| album.about.poster.as_ref())))];
        for (song, said, poster) in &songs {
            let own = file.as_ref().and_then(|file| file.songs.iter().find(|one| one.id == *song)).and_then(|one| real(one.poster.as_ref()));
            let other = theirs.as_ref().filter(|_| lacking(poster)).and_then(|album| album.songs.iter().find(|one| one.id == *said)).and_then(|one| real(one.poster.as_ref()));
            rows.push((song.clone(), own, other));
        }
        write_art(db, &supplier.key, describer.key(), &rows).await;
        dress(db, &songs.into_iter().map(|(song, ..)| song).collect::<Vec<_>>()).await;
        if failures >= FAILURES { return Ok(()); }
    }
    // A song on no album: (item, described, the describer's poster, name, artist).
    type Loose = (String, String, Option<String>, Option<String>, Option<String>);
    let loose: Vec<Loose> = sqlx::query_as(&format!(
        "SELECT l.item,l.described,l.about->>'poster',l.about->>'name',l.about->>'artist' FROM plugin_links l WHERE l.supplier=$1 AND l.describer=$2 AND l.kind='song' \
           AND l.state IN ('auto','manual') AND l.about IS NOT NULL AND l.about->>'albumId' IS NULL AND ($3::text[] IS NULL OR l.described=ANY($3)) AND {} \
         ORDER BY l.checked_at DESC LIMIT $5", due("l"),
    )).bind(&supplier.key).bind(describer.key()).bind(wanted).bind(ART_AGAIN_DAYS).bind(ART_ALBUMS * 5).fetch_all(db).await.unwrap_or_default();
    let mut rows = Vec::new();
    for (song, described, poster, name, artist) in loose {
        let own = match stored(state, &song).await { Ok(Some((plugin, known))) if plugin.id == supplier.id => supplier.cover(&known).filter(|url| real_art(url)), _ => None };
        let mut other = None;
        if lacking(&poster) {
            if let Some(name) = name.filter(|name| !name.trim().is_empty()) {
                match asking_art(pace, describer, describer.song_art(state, &described, &name, artist.as_deref())).await {
                    Ok(Ok(art)) => { failures = 0; other = art; }
                    Ok(Err(())) => failures += 1,
                    // What is asked so far is written down.
                    Err(Enough) => break,
                }
            }
        }
        rows.push((song, own, other));
        if failures >= FAILURES { break; }
    }
    let items: Vec<String> = rows.iter().map(|(song, ..)| song.clone()).collect();
    write_art(db, &supplier.key, describer.key(), &rows).await;
    dress(db, &items).await;
    Ok(())
}

/// Writes down what both sides have: (item, the supplier's art, the describer's where it had none). Either side that
/// said nothing keeps what was there.
async fn write_art(db: &PgPool, supplier: &str, describer: &str, rows: &[(String, Option<String>, Option<String>)]) {
    if rows.is_empty() { return; }
    let items: Vec<&str> = rows.iter().map(|(item, ..)| item.as_str()).collect();
    let files: Vec<Option<&str>> = rows.iter().map(|(_, file, _)| file.as_deref()).collect();
    let posters: Vec<Option<&str>> = rows.iter().map(|(.., poster)| poster.as_deref()).collect();
    let _ = sqlx::query(
        "UPDATE plugin_links l SET about=l.about||jsonb_strip_nulls(jsonb_build_object('filePoster',u.file,'poster',u.poster)) \
           ||jsonb_build_object('artAsked',extract(epoch from now())::bigint) \
         FROM unnest($1::text[],$2::text[],$3::text[]) AS u(item,file,poster) WHERE l.supplier=$4 AND l.describer=$5 AND l.item=u.item AND l.about IS NOT NULL",
    ).bind(&items).bind(&files).bind(&posters).bind(supplier).bind(describer).execute(db).await;
}

// ---- What administrators see and do ----------------------------------------------------------------------------

fn oops(_: impl std::fmt::Debug) -> Response { fail(StatusCode::SERVICE_UNAVAILABLE, "Linked music is unavailable. Try again later.") }

fn say(status: StatusCode, message: String) -> Response { reply(status, json!({"error": message})) }

/// Names of the sources, for the pages.
struct Names { pairs: Vec<Pair>, describers: Vec<Describer>, plugins: Vec<Plugin> }

impl Names {
    async fn read(state: &State) -> Self {
        let plugins = enabled(state).await;
        Self { describers: describers(state, &plugins), pairs: pairs(state).await, plugins }
    }

    fn of(&self, key: &str) -> String {
        self.plugins.iter().find(|plugin| plugin.key == key).map(|plugin| plugin.manifest.name.clone())
            .or_else(|| self.describers.iter().find(|describer| describer.key() == key).map(|describer| describer.name().to_owned()))
            .unwrap_or_else(|| key.trim_start_matches(PROGRAM).to_owned())
    }

    fn source(&self, key: &str) -> Value { json!({"source": key, "name": self.of(key)}) }
}

fn side_of_item(plugin: Option<&Plugin>, kind: &str, id: &str, data: Option<&Value>) -> Value {
    let item = data.and_then(|data| serde_json::from_value::<Item>(data.clone()).ok());
    let Some(item) = item else { return json!({"id": id, "title": id}) };
    json!({"id": id, "title": item.name, "artist": item.artist, "album": item.album, "year": if kind == "album" { item.year.clone() } else { None },
        "seconds": item.duration.filter(|_| kind == "song"), "picture": plugin.and_then(|plugin| plugin.cover(&item)), "explicit": item.explicit, "quality": item.quality})
}

fn side_of_about(kind: &str, id: &str, about: &Value) -> Value {
    let said = Said::read(about, id);
    json!({"id": id, "title": if said.name.is_empty() { id.to_owned() } else { said.name }, "artist": said.artist, "album": said.album,
        "year": if kind == "album" { said.year } else { None }, "seconds": said.seconds.filter(|_| kind == "song"), "picture": said.poster, "explicit": said.explicit})
}

const COLUMNS: &str = "l.id,l.kind,l.state,l.confidence,l.supplier,l.item,l.describer,l.described,l.evidence,l.about,l.single,cardinality(l.refused) AS refused, \
    u.name AS made_by,l.checked_at,i.data,i.plugin_id";

fn view(names: &Names, row: &sqlx::postgres::PgRow) -> Result<Value, sqlx::Error> {
    let (kind, item, supplier): (String, String, String) = (row.try_get("kind")?, row.try_get("item")?, row.try_get("supplier")?);
    let plugin_id: Option<Uuid> = row.try_get("plugin_id")?;
    let plugin = names.plugins.iter().find(|plugin| Some(plugin.id) == plugin_id);
    let described = row.try_get::<Option<String>, _>("described")?.map(|id| side_of_about(&kind, &id, &row.try_get::<Option<Value>, _>("about").ok().flatten().unwrap_or_default()));
    Ok(json!({"id": row.try_get::<Uuid, _>("id")?, "kind": kind, "state": row.try_get::<String, _>("state")?, "confidence": row.try_get::<Option<String>, _>("confidence")?,
        "supplier": names.source(&supplier), "describer": names.source(&row.try_get::<String, _>("describer")?),
        "item": side_of_item(plugin, &kind, &item, row.try_get::<Option<Value>, _>("data")?.as_ref()), "described": described,
        "evidence": row.try_get::<Value, _>("evidence")?, "single": row.try_get::<bool, _>("single")?, "refused": row.try_get::<i32, _>("refused")?,
        "madeBy": row.try_get::<Option<String>, _>("made_by")?, "checkedAt": row.try_get::<DateTime<Utc>, _>("checked_at")?}))
}

/// How many links there are of each state: of one pair, or of all that are shown. `hidden` counts those of sources that
/// are gone or off, which aren't shown but stay in case they come back.
fn counts(rows: &[(String, String, String, i64, i64)], pair: Option<(&str, &str)>, here: &HashSet<&str>) -> Value {
    let mut counts = json!({"auto": 0, "manual": 0, "unsure": 0, "none": 0, "waiting": 0, "hidden": 0});
    let add = |counts: &mut Value, name: &str, more: i64| counts[name] = json!(counts[name].as_i64().unwrap_or_default() + more);
    for (supplier, describer, state, count, due) in rows.iter().filter(|(supplier, describer, ..)| pair.is_none_or(|pair| pair == (supplier.as_str(), describer.as_str()))) {
        if !here.contains(supplier.as_str()) || !here.contains(describer.as_str()) { add(&mut counts, "hidden", *count); continue; }
        add(&mut counts, state, *count);
        add(&mut counts, "waiting", *due);
    }
    counts
}

async fn list(AxumState(state): AxumState<State>, RawQuery(query): RawQuery, headers: HeaderMap) -> Response {
    if let Err(response) = admin_only(&state, &headers, false).await { return response; }
    let given: HashMap<String, String> = url::form_urlencoded::parse(query.as_deref().unwrap_or_default().as_bytes()).into_owned().collect();
    let pick = |name: &str, allowed: &[&str]| given.get(name).filter(|value| allowed.contains(&value.as_str())).cloned();
    let (kind, wanted) = (pick("kind", &["song", "album", "artist"]), pick("state", &["auto", "manual", "unsure", "none"]));
    let supplier = given.get("supplier").filter(|key| !key.is_empty() && key.len() <= 120);
    let words = given.get("q").map(|q| q.trim().replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")).filter(|q| !q.is_empty() && q.len() <= 200);
    let skip: i64 = given.get("next").and_then(|next| next.parse().ok()).filter(|skip| *skip >= 0).unwrap_or_default();
    let names = Names::read(&state).await;
    // Links of a plugin that is gone or off aren't shown; they count again when it is back.
    let here: HashSet<&str> = names.plugins.iter().map(|plugin| plugin.key.as_str()).chain(names.describers.iter().map(Describer::key)).collect();
    let keys: Vec<&str> = here.iter().copied().collect();
    let rows = sqlx::query(&format!(
        "SELECT {COLUMNS} FROM plugin_links l LEFT JOIN plugin_items i ON i.id=l.item LEFT JOIN users u ON u.id=l.made_by \
         WHERE ($1::text IS NULL OR l.state=$1) AND ($2::text IS NULL OR l.kind=$2) AND ($3::text IS NULL OR l.supplier=$3) \
           AND ($4::text IS NULL OR concat_ws(' ',i.data->>'name',i.data->>'artist',i.data->>'album',l.about->>'name',l.about->>'artist') ILIKE '%'||$4||'%') \
           AND l.supplier=ANY($7) AND l.describer=ANY($7) \
         ORDER BY (l.state='unsure') DESC,array_position(ARRAY['album','artist','song'],l.kind),l.checked_at DESC,l.id LIMIT $5 OFFSET $6",
    )).bind(&wanted).bind(&kind).bind(supplier).bind(&words).bind(PAGE + 1).bind(skip).bind(&keys).fetch_all(&state.db).await;
    let Ok(rows) = rows else { return oops(()) };
    let totals: Vec<(String, String, String, i64, i64)> = match sqlx::query_as(
        "SELECT supplier,describer,state,count(*),count(*) FILTER (WHERE look_at<=now()) FROM plugin_links GROUP BY 1,2,3",
    ).fetch_all(&state.db).await { Ok(totals) => totals, Err(reason) => return oops(reason) };
    let links: Result<Vec<Value>, _> = rows.iter().take(PAGE as usize).map(|row| view(&names, row)).collect();
    let Ok(links) = links else { return oops(()) };
    let source = |describer: &Describer| json!({"source": describer.key(), "name": describer.name()});
    let pairs: Vec<Value> = names.pairs.iter().map(|pair| {
        let describer = pair.describer.as_ref();
        json!({"supplier": {"source": pair.supplier.key, "name": pair.supplier.manifest.name}, "describedBy": pair.chosen,
            "describer": describer.map(source), "usual": pair.usual.as_ref().map(source),
            "counts": counts(&totals, describer.map(|describer| (pair.supplier.key.as_str(), describer.key())).or(Some(("", ""))), &here)})
    }).collect();
    let all: Vec<Value> = names.describers.iter().map(source).collect();
    let next = (rows.len() as i64 > PAGE).then(|| (skip + PAGE).to_string());
    reply(StatusCode::OK, json!({"links": links, "next": next, "counts": counts(&totals, None, &here), "pairs": pairs, "describers": all}))
}

async fn read_one(state: &State, names: &Names, id: Uuid) -> Result<Option<Value>, sqlx::Error> {
    let row = sqlx::query(&format!("SELECT {COLUMNS} FROM plugin_links l LEFT JOIN plugin_items i ON i.id=l.item LEFT JOIN users u ON u.id=l.made_by WHERE l.id=$1"))
        .bind(id).fetch_optional(&state.db).await?;
    row.map(|row| view(names, &row)).transpose()
}

async fn one(AxumState(state): AxumState<State>, Path(id): Path<Uuid>, headers: HeaderMap) -> Response {
    if let Err(response) = admin_only(&state, &headers, false).await { return response; }
    match read_one(&state, &Names::read(&state).await, id).await {
        Ok(Some(link)) => reply(StatusCode::OK, json!({"link": link})),
        Ok(None) => fail(StatusCode::NOT_FOUND, "That link is gone."),
        Err(reason) => oops(reason),
    }
}

/// Undoes a link for good: Mint never makes it again by itself. An album's songs that came with it go too.
async fn undo(AxumState(state): AxumState<State>, Path(id): Path<Uuid>, headers: HeaderMap) -> Response {
    let session = match admin_only(&state, &headers, true).await { Ok(session) => session, Err(response) => return response };
    // An album's songs that came with it are undone too, also those linked by hand with it.
    let undone: Result<Vec<(String, String, Option<String>)>, _> = sqlx::query_as(
        "WITH one AS (SELECT * FROM plugin_links WHERE id=$1 AND described IS NOT NULL), \
         old AS (SELECT l.* FROM plugin_links l WHERE l.id=$1 AND l.described IS NOT NULL \
           OR EXISTS(SELECT 1 FROM one WHERE one.kind='album' AND l.kind='song' AND l.supplier=one.supplier AND l.describer=one.describer AND l.about->>'albumId'=one.described) FOR UPDATE OF l) \
         UPDATE plugin_links l SET state='none',described=NULL,confidence=NULL,score=NULL,about=NULL,single=false,look_at=NULL,checked_at=now(),made_by=$2, \
           refused=(array_append(l.refused,old.described))[greatest(1,cardinality(l.refused)-98):] \
         FROM old WHERE l.id=old.id RETURNING old.kind,old.item,old.about->>'poster'",
    ).bind(id).bind(session.user_id).fetch_all(&state.db).await;
    match undone {
        Ok(undone) if !undone.is_empty() => {
            let songs: Vec<(String, Option<String>)> = undone.into_iter().filter(|(kind, ..)| kind == "song").map(|(_, item, poster)| (item, poster)).collect();
            forget(&state.db, &songs).await;
            match read_one(&state, &Names::read(&state).await, id).await {
                Ok(link) => reply(StatusCode::OK, json!({"link": link})),
                Err(reason) => oops(reason),
            }
        }
        Ok(_) => fail(StatusCode::NOT_FOUND, "That link is gone."),
        Err(reason) => oops(reason),
    }
}

/// Which source describes a supplier's music.
async fn choose(AxumState(state): AxumState<State>, request: Request) -> Response {
    let (_, body) = match admin_body(&state, request, 1024).await { Ok(given) => given, Err(response) => return response };
    let supplier = body["supplier"].as_str().unwrap_or_default();
    let chosen = match &body["describedBy"] { Value::Null => None, Value::String(key) => Some(key.as_str()), _ => return fail(StatusCode::BAD_REQUEST, "Say which source describes it.") };
    let names = Names::read(&state).await;
    if !names.pairs.iter().any(|pair| pair.supplier.key == supplier) { return fail(StatusCode::NOT_FOUND, "That source isn’t here."); }
    if chosen.is_some_and(|key| !key.is_empty() && (key == supplier || !names.describers.iter().any(|describer| describer.key() == key))) {
        return fail(StatusCode::UNPROCESSABLE_ENTITY, "That source can’t describe music.");
    }
    let done = sqlx::query(
        "INSERT INTO source_places(source,place,described_by) VALUES($1,1000,$2) ON CONFLICT (source) DO UPDATE SET described_by=excluded.described_by",
    ).bind(supplier).bind(chosen).execute(&state.db).await;
    match done {
        Ok(_) => { wake(); reply(StatusCode::OK, json!({"ok": true})) }
        Err(reason) => oops(reason),
    }
}

/// What a supplier has, and who describes it, for the administrators' own searches.
async fn subject(state: &State, item: &str) -> Result<(Plugin, Item, Describer), Response> {
    let Some((plugin, item)) = stored(state, item).await.map_err(oops)? else { return Err(fail(StatusCode::NOT_FOUND, "That isn’t here anymore.")) };
    let describer = pairs(state).await.into_iter().find(|pair| pair.supplier.key == plugin.key).and_then(|pair| pair.describer);
    let Some(describer) = describer else { return Err(fail(StatusCode::CONFLICT, "Nothing describes the music of this source.")) };
    Ok((plugin, item, describer))
}

/// What an administrator saw among the candidates, so that a song can be linked to it without searching again.
fn seen() -> std::sync::MutexGuard<'static, HashMap<(String, String), Said>> {
    static SEEN: OnceLock<Mutex<HashMap<(String, String), Said>>> = OnceLock::new();
    SEEN.get_or_init(Mutex::default).lock().unwrap_or_else(|e| e.into_inner())
}

fn keep_seen(describer: &Describer, found: &[Said]) {
    let mut seen = seen();
    if seen.len() > 2000 { seen.clear(); }
    seen.extend(found.iter().map(|said| ((describer.key().to_owned(), said.id.clone()), said.clone())));
}

/// The artists among songs.
fn artists_of(found: &[Said]) -> Vec<Said> {
    let mut all: Vec<Said> = Vec::new();
    for song in found {
        let (Some(id), Some(name)) = (song.artist_ids.first(), song.artist.as_ref()) else { continue };
        if song.artist_ids.len() == 1 && !all.iter().any(|artist| artist.id == *id) {
            all.push(Said { id: id.clone(), name: name.clone(), artist_ids: vec![id.clone()], poster: None, ..Said::default() });
        }
    }
    all
}

async fn candidates(AxumState(state): AxumState<State>, RawQuery(query): RawQuery, headers: HeaderMap) -> Response {
    if let Err(response) = admin_only(&state, &headers, false).await { return response; }
    let given: HashMap<String, String> = url::form_urlencoded::parse(query.as_deref().unwrap_or_default().as_bytes()).into_owned().collect();
    let (plugin, item, describer) = match subject(&state, given.get("item").map_or("", String::as_str)).await { Ok(found) => found, Err(response) => return response };
    let own = format!("{} {}", item.artist.as_deref().filter(|_| item.kind != "artist").unwrap_or_default(), item.name);
    let words = given.get("q").map(|q| q.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|q| !q.is_empty() && q.len() <= 200).unwrap_or_else(|| own.trim().to_owned());
    let side = |kind: &str, said: &Said| side_of_about(kind, &said.id, &said.about());
    let found: Result<Vec<Value>, ()> = async {
        match item.kind {
            "album" => {
                let file = plugin.page(&state, &item).await.map(|page| plugin.as_album(&plugin.id("album", &item.id), &page)).map_err(|_| ())?;
                let mut all = Vec::new();
                for (at, found) in describer.albums(&state, &words).await?.into_iter().take(KEPT).enumerate() {
                    let opened = if at < OPENED { describer.album(&state, &found.id).await.ok().flatten() } else { None };
                    let fit = opened.as_ref().and_then(|album| decide::album_fit(&file.album(), &album.album()));
                    let about = opened.map_or(found, |album| album.about);
                    all.push(json!({"described": side("album", &about), "confidence": fit.as_ref().map(|fit| fit.fit.confidence.name()), "evidence": fit.map_or_else(|| json!([]), |fit| fit.fit.evidence())}));
                }
                Ok(all)
            }
            "song" => {
                let found = describer.songs(&state, &words).await?;
                keep_seen(&describer, &found);
                let ours = plugin.said(&item);
                Ok(found.iter().map(|found| {
                    let fit = decide::song_alone(&ours.song(), item.album.as_deref(), &found.song(), found.album.as_deref());
                    json!({"described": side("song", found), "confidence": fit.as_ref().map(|fit| fit.confidence.name()), "evidence": fit.map_or_else(|| json!([]), |fit| fit.evidence())})
                }).collect())
            }
            _ => {
                let artists = artists_of(&describer.songs(&state, &words).await?);
                keep_seen(&describer, &artists);
                Ok(artists.iter().map(|artist| json!({"described": side("artist", artist), "confidence": null, "evidence": []})).collect())
            }
        }
    }.await;
    match found {
        Ok(candidates) => reply(StatusCode::OK, json!({"candidates": candidates})),
        Err(()) => say(StatusCode::SERVICE_UNAVAILABLE, format!("{} didn’t answer. Try again later.", describer.name())),
    }
}

/// Links by hand, or takes what Mint only suggested.
async fn by_hand(AxumState(state): AxumState<State>, request: Request) -> Response {
    let (session, body) = match admin_body(&state, request, 2048).await { Ok(given) => given, Err(response) => return response };
    let (Some(item), Some(described)) = (body["item"].as_str(), body["described"].as_str().filter(|id| !id.is_empty() && id.len() <= 200)) else {
        return fail(StatusCode::BAD_REQUEST, "Say what to link to what.");
    };
    let (plugin, found, describer) = match subject(&state, item).await { Ok(found) => found, Err(response) => return response };
    let db = &state.db;
    let before = known(db, &plugin.key, &[item.to_owned()], describer.key()).await.remove(item);
    let suggested = before.as_ref().filter(|known| known.described.as_deref() == Some(described)).and_then(|known| known.about.as_ref()).map(|about| Said::read(about, described));
    let by = Some(session.user_id);
    let done = match found.kind {
        "album" => {
            let Ok(Some(album)) = describer.album(&state, described).await else { return say(StatusCode::NOT_FOUND, format!("{} doesn’t have that album.", describer.name())) };
            let Ok(page) = plugin.page(&state, &found).await else { return say(StatusCode::SERVICE_UNAVAILABLE, format!("{} isn’t answering.", plugin.manifest.name)) };
            let file = plugin.as_album(item, &page);
            let print = format!("{}:{}", decide::fingerprint(&file.album()), describer.version());
            let fit = decide::album_fit(&file.album(), &album.album()).unwrap_or(AlbumFit { fit: Fit { confidence: Confidence::Unsure, score: 0.0, clues: Vec::new(), single: false }, songs: Vec::new() });
            write_album(db, &plugin.key, describer.key(), &file, Some((&album, fit)), &print, by).await
        }
        "playlist" => return fail(StatusCode::BAD_REQUEST, "Only songs, albums and artists can be linked."),
        kind => {
            let kind = if kind == "song" { "song" } else { "artist" };
            let Some(said) = suggested.or_else(|| seen().get(&(describer.key().to_owned(), described.to_owned())).cloned()) else {
                return fail(StatusCode::NOT_FOUND, "Search for it first.");
            };
            let ours = plugin.said(&found);
            let fit = (kind == "song").then(|| decide::song_alone(&ours.song(), found.album.as_deref(), &said.song(), said.album.as_deref())).flatten();
            // Whatever fits: a file that doesn't say it is clean, for a clean song, may be its explicit version.
            let single = kind == "song" && ours.explicit != Some(false) && said.explicit == Some(false);
            put(db, &plugin.key, describer.key(), Decided { kind, item, state: "manual", described: Some(&said), fit: fit.as_ref(), single, print: None, again: Again::Never, by, art: ours.poster.as_deref() }).await
        }
    };
    if let Err(reason) = done { return oops(reason); }
    let id: Option<Uuid> = sqlx::query_scalar("SELECT id FROM plugin_links WHERE supplier=$1 AND item=$2 AND describer=$3").bind(&plugin.key).bind(item).bind(describer.key()).fetch_optional(db).await.ok().flatten();
    match id.map(|id| async move { read_one(&state, &Names::read(&state).await, id).await }) {
        Some(read) => match read.await { Ok(link) => reply(StatusCode::OK, json!({"link": link})), Err(reason) => oops(reason) },
        None => oops(()),
    }
}
