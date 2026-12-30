//! Plugins: services anybody can write that bring their own music to Mint, in the manner of Stremio's add-ons. They are
//! somewhere on the web, or programs that the launcher runs next to Mint; both answer the same (`mint_plugin::catalog`).
//! Mint asks them (`web`), shows what they find (`search`) and keeps the songs people play (`songs`). None of their code
//! runs in Mint. Songs, albums and artists get ids like the catalog's own, so every page that shows, plays, saves or
//! shares something of the catalog does the same for theirs.
mod feature;
pub(super) mod links;
pub(super) mod mixed;
mod search;
pub(super) mod songs;
pub(super) mod supply;
mod web;
#[cfg(test)]
pub(super) mod tests;
#[cfg(test)]
mod links_tests;

use super::*;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use billing::{admin_body, admin_only, member};
use browser_auth::{fail, reply};
use mint_cache::Kind;
use mint_plugin::catalog::{self, Catalog, Item, Manifest, Page, Shelf, HOME};
use serde_json::{json, Value};
use axum::body::Bytes;
use std::{collections::HashMap, sync::{atomic::{AtomicBool, Ordering}, Arc, Mutex, OnceLock}};
use url::Url;
use web::{Place, Trouble};

pub(super) use feature::{imports, mixes, perks, told as features, voice::routes as voice, hosting::{hosted, routes as hosting}};

const MOST: i64 = 50;
const ALBUM: &str = "MPREplugin_";
const ARTIST: &str = "UCplugin_";
/// Of a program next to Mint; no plugin on the web can have such a key.
const PROGRAM: &str = "program:";
/// What a search can find, in the order in which plugins are told about.
const KINDS: [&str; 4] = ["song", "artist", "album", "playlist"];
const IN_THE_LAUNCHER: &str = "Remove this one in the launcher on the server.";
/// How long a page waits for plugins that haven't answered before. They go on answering for the next visit.
const PATIENCE: Duration = Duration::from_millis(2500);

static LISTS: Kind = Kind::hours("Plugins", 3, 14, 2);
static FOUND: Kind = Kind::hours("Plugins", 6, 7, 1);
/// The start of a shelf as the job that links music reads it: at most this old, so that a new album gets linked within the
/// hour. Members are shown the same list, which is newer then.
static SOON: Kind = Kind { name: "Plugins", fresh: Duration::from_secs(if cfg!(test) { 1 } else { 20 * 60 }), keep: Duration::from_secs(14 * 86_400), stretch: 0 };

/// The launcher can leave plugins out altogether.
pub(super) fn on() -> bool {
    std::env::var("MINT_PLUGINS").map_or(true, |value| value != "false")
}

pub(super) fn routes() -> Router<State> {
    use axum::routing::{post, put};
    if !on() { return Router::new(); }
    Router::new()
        .route("/api/plugins/search", get(search::show))
        .route("/api/plugins/{id}/picture", get(picture).layer(middleware::from_fn(looks::covers)))
        .route("/api/admin/plugins", get(list).post(add))
        .route("/api/admin/plugins/look", post(look))
        .route("/api/admin/plugins/{id}", put(change).delete(remove))
        .merge(links::routes())
        .merge(feature::routes())
}

#[derive(Clone, Debug)]
pub(super) struct Plugin { id: Uuid, key: String, place: Place, secret: String, manifest: Manifest }

impl Plugin {
    fn read(state: &State, row: &sqlx::postgres::PgRow) -> Option<Self> {
        let (key, url): (String, String) = (row.try_get("key").ok()?, row.try_get("url").ok()?);
        let program = state.programs.catalogs().chain(state.programs.features()).chain(state.programs.links()).find(|program| program.key() == key).cloned();
        let place = Place { url: Url::parse(&url).ok()?, private: row.try_get("private").ok()?, program };
        let manifest: Value = row.try_get("manifest").ok()?;
        let manifest = catalog::manifest(&place.url, &serde_json::to_vec(&manifest).ok()?).ok()?;
        Some(Self { id: row.try_get("id").ok()?, secret: row.try_get("secret").ok()?, key, place, manifest })
    }

    fn is_program(&self) -> bool { self.key.starts_with(PROGRAM) }

    /// Always true on the web. A program that the launcher doesn't run any more has nothing to show.
    fn is_here(&self) -> bool { !self.is_program() || self.place.program.is_some() }

    /// A program can be a feature of Mint without any music of its own.
    fn brings_music(&self) -> bool { self.place.program.as_ref().is_none_or(|program| program.does(mint_plugin::CATALOG)) }

    /// Whether imported lists can get songs from it.
    fn supplies(&self) -> bool {
        self.manifest.offers("stream") && self.searches().any(|catalog| catalog.kind == "song")
    }

    fn searches(&self) -> impl Iterator<Item = &Catalog> {
        self.manifest.catalogs.iter().filter(|catalog| catalog.search && self.manifest.offers("catalog"))
    }

    /// An answer, from what Mint keeps or from the plugin.
    async fn ask(&self, db: &PgPool, kind: &'static Kind, parts: &[&str], extra: &[(&str, &str)]) -> Result<Bytes, Trouble> {
        let url = catalog::address(&self.place.url, parts, extra).ok_or_else(|| Trouble::new("It has an address that Mint can’t use."))?;
        // A program leaves music out that may not be sold with a membership.
        let sold = if self.is_program() && billing::on() { ":sold" } else { "" };
        // A new version may know more.
        let key = format!("plugin:{}:{}:{url}{sold}", self.id, self.manifest.version);
        let mut again = false;
        loop {
            let (plugin, db, url, asked) = (self.clone(), db.clone(), url.clone(), Arc::new(AtomicBool::new(false)));
            let fetched = asked.clone();
            let fetch = || async move {
                fetched.store(true, Ordering::Relaxed);
                let answer = web::answer(&plugin.place, url).await;
                note(&db, plugin.id, answer.as_ref().err()).await;
                answer.map(Bytes::from)
            };
            // Older than it may be is read again at once, not behind the answer.
            let body = if std::ptr::eq(kind, &SOON) && kept::kept().fresh(kind, &key).is_none() {
                match fetch().await {
                    Ok(body) => {
                        kept::kept().store(key.clone(), body.clone());
                        body
                    }
                    // What was read before still does for as long as lists are kept, so a failed question doesn't stop
                    // the round.
                    Err(trouble) => kept::kept().fresh(&LISTS, &key).ok_or(trouble)?,
                }
            } else {
                kept::kept().get(kind, &key, fetch).await?
            };
            // One that says it is good for a shorter time is kept no longer, also one that was kept on the disk before.
            let good = catalog::good_for(&body).is_none_or(|seconds| kept::kept().good_for(&key, Duration::from_secs(seconds)));
            if good || again || asked.load(Ordering::Relaxed) { return Ok(body); }
            again = true;
        }
    }

    /// What a catalog lists, or finds for some words. One that says it has nothing there is empty, not broken.
    async fn list(&self, db: &PgPool, catalog: &Catalog, words: Option<&str>, skip: usize) -> Result<Shelf, Trouble> {
        self.list_kept(db, catalog, words, skip, if words.is_some() { &FOUND } else { &LISTS }).await
    }

    /// The same, kept as long as `kind` says.
    async fn list_kept(&self, db: &PgPool, catalog: &Catalog, words: Option<&str>, skip: usize, kind: &'static Kind) -> Result<Shelf, Trouble> {
        let skip = skip.to_string();
        let extra: Vec<(&str, &str)> = words.map(|words| ("search", words)).into_iter().chain((skip != "0").then_some(("skip", skip.as_str()))).collect();
        match self.ask(db, kind, &["catalog", catalog.kind, &catalog.id], &extra).await {
            Ok(body) => {
                let shelf = catalog::shelf(&self.place.url, &body, catalog.kind);
                if shelf.read > 0 && shelf.items.is_empty() {
                    note(db, self.id, Some(&Trouble::new(format!("Mint left out everything it listed in “{}”: each entry needs an id of at most 500 bytes and a name.", catalog.name)))).await;
                }
                Ok(shelf)
            }
            Err(Trouble::Missing) => Ok(Shelf::default()),
            Err(trouble) => Err(trouble),
        }
    }

    /// The id that the apps know. It comes from the plugin's key and never from where the plugin is.
    fn id(&self, kind: &str, id: &str) -> String {
        let prefix = match kind { "song" | "artist" => kind, _ => "album" };
        let hash = URL_SAFE_NO_PAD.encode(Sha256::digest(format!("{prefix}\0{}\0{id}", self.key)));
        match prefix {
            "song" => hash[..11].to_owned(),
            "artist" => format!("{ARTIST}{}", &hash[..20]),
            _ => format!("{ALBUM}{}", &hash[..20]),
        }
    }

    fn artist_ids(&self, item: &Item) -> Vec<String> { item.artist_id.iter().map(|id| self.id("artist", id)).collect() }

    /// Where something comes from, for the listener.
    fn origin(&self, item: &Item) -> Value {
        let license = item.license.as_ref().map(|license| json!({"name": license.name, "url": license.url}));
        json!({"from": self.manifest.name, "link": item.link, "license": license, "credit": item.credit})
    }

    fn sign(&self, url: &str) -> String {
        hex::encode(Sha256::digest(format!("{}\0{url}\0{}", self.secret, self.secret)))[..32].to_owned()
    }

    /// Where the apps load a picture: from Mint, which fetches and keeps it. One next to the manifest goes by its place
    /// there, so that members don't see the plugin's own address, which can have a key in it.
    fn picture(&self, url: &str) -> String {
        let folder = self.place.url.as_str().strip_suffix("manifest.json");
        let near = folder.and_then(|folder| url.strip_prefix(folder)).map(|rest| format!("./{rest}"));
        let url = near.as_deref().unwrap_or(url);
        let query = url::form_urlencoded::Serializer::new(String::new()).append_pair("url", url).append_pair("key", &self.sign(url)).finish();
        format!("/api/plugins/{}/picture?{query}", self.id)
    }

    fn cover(&self, item: &Item) -> Option<String> { item.poster.as_deref().map(|url| self.picture(url)) }
}

/// Remembers for the admin page that a plugin has a problem, or no longer has one.
async fn note(db: &PgPool, plugin: Uuid, trouble: Option<&Trouble>) {
    let trouble = trouble.filter(|trouble| **trouble != Trouble::Missing).map(Trouble::text);
    let _ = sqlx::query("UPDATE plugins SET trouble=$2,trouble_at=CASE WHEN $2::text IS NULL THEN NULL ELSE now() END WHERE id=$1 AND (trouble IS DISTINCT FROM $2 OR $2 IS NOT NULL)")
        .bind(plugin).bind(trouble).execute(db).await;
}

/// The plugins that bring music right now, always in the same order.
async fn enabled(state: &State) -> Vec<Plugin> {
    if !on() { return Vec::new(); }
    let rows = sqlx::query("SELECT * FROM plugins WHERE enabled ORDER BY created_at,key").fetch_all(&state.db).await.unwrap_or_default();
    rows.iter().filter_map(|row| Plugin::read(state, row)).filter(|plugin| plugin.is_here() && plugin.brings_music()).collect()
}

/// Whether imported lists can become songs without the catalog.
pub(super) async fn can_supply(state: &State) -> bool { enabled(state).await.iter().any(Plugin::supplies) }

/// What the plugin behind the catalog calls itself, for texts that name where music came from.
pub(super) fn catalog_name(state: &State) -> Option<String> {
    state.programs.first(mint_plugin::MUSIC).map(|program| program.name.clone())
}

/// Whether the catalog has a plugin behind it, so that its pages and stations work.
pub(super) fn catalog_here(state: &State) -> bool {
    state.programs.first(mint_plugin::MUSIC).is_some() && browser_catalog_search::catalog_origin().is_some()
}

/// Whether the Free music plugin is on, for the front page. Its key is fixed by the launcher.
pub(super) async fn free(state: &State) -> bool {
    enabled(state).await.iter().any(|plugin| plugin.key == "program:free-music")
}

/// Where this server gets music from, so that the apps show only what works here.
pub(super) async fn sources(state: &State) -> Value {
    let plugins = enabled(state).await;
    let named = |what| state.programs.first(what).map(|program| program.name.as_str());
    let downloads = if song_requests::enabled() { named(mint_plugin::DOWNLOAD) } else { acquisition_requests::enabled().then_some("Lidarr") };
    let imports = spotify_import::enabled(state).await && (downloads.is_some() || plugins.iter().any(Plugin::supplies));
    let plugins: Vec<Value> = plugins.iter().map(|plugin| {
        let kinds: Vec<&str> = KINDS.into_iter().filter(|kind| plugin.searches().any(|catalog| catalog.kind == *kind)).collect();
        json!({"id": plugin.id, "name": plugin.manifest.name, "search": kinds, "shelves": plugin.manifest.offers("catalog") && plugin.manifest.catalogs.iter().any(|catalog| catalog.shelf)})
    }).collect();
    json!({"catalog": named(mint_plugin::MUSIC).filter(|_| browser_catalog_search::catalog_origin().is_some()), "downloads": downloads,
        "videos": mint_pipeline_index::acquisition::videos::enabled() && state.programs.video().is_some(), "imports": imports, "plugins": plugins})
}

/// Whether an id from an app is a plugin's album.
pub(super) fn album_id(id: &str) -> bool { id.starts_with(ALBUM) }

pub(super) fn artist_id(id: &str) -> bool { id.starts_with(ARTIST) }

// ---- What members see ------------------------------------------------------------------------------------------

/// Writes down which plugin an id stands for, once for every time Mint runs. An artist is also known from their songs.
async fn remember(db: &PgPool, plugin: &Plugin, items: &[Item]) -> Result<(), sqlx::Error> {
    let artists: Vec<Item> = items.iter().filter_map(|item| Some(Item { kind: "artist", id: item.artist_id.clone()?, name: item.artist.clone()?, ..Item::default() })).collect();
    // An album tells the license of its songs; a list that has them without one doesn't take it away.
    write_down(db, plugin, items, "DO UPDATE SET plugin_id=excluded.plugin_id,kind=excluded.kind,seen_at=now(), \
        data=CASE WHEN excluded.data ? 'license' OR NOT plugin_items.data ? 'license' THEN excluded.data ELSE plugin_items.data||excluded.data END").await?;
    write_down(db, plugin, &artists, "DO NOTHING").await
}

async fn write_down(db: &PgPool, plugin: &Plugin, items: &[Item], again: &str) -> Result<(), sqlx::Error> {
    static KNOWN: Mutex<Option<HashMap<String, u64>>> = Mutex::new(None);
    let mut fresh: Vec<(String, &Item, Value, u64)> = Vec::new();
    for item in items {
        let (id, data) = (plugin.id(item.kind, &item.id), json!(item));
        let mark = u64::from_be_bytes(Sha256::digest(format!("{}{}{data}", plugin.id, item.kind))[..8].try_into().unwrap_or_default());
        let known = KNOWN.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|known| known.get(&format!("{again}{id}")).copied());
        if known != Some(mark) && !fresh.iter().any(|(other, ..)| *other == id) { fresh.push((id, item, data, mark)); }
    }
    if fresh.is_empty() { return Ok(()); }
    // Shelves are written down side by side; in one order for all, none waits for another in a circle.
    fresh.sort_by(|(one, ..), (other, ..)| one.cmp(other));
    sqlx::query(&format!(
        "INSERT INTO plugin_items(id,plugin_id,kind,item_id,data) \
         SELECT i.id,$1,i.kind,i.item_id,i.data FROM unnest($2::text[],$3::text[],$4::text[],$5::jsonb[]) AS i(id,kind,item_id,data) \
         ON CONFLICT (id) {again}",
    ))
    .bind(plugin.id)
    .bind(fresh.iter().map(|(id, ..)| id.clone()).collect::<Vec<_>>())
    .bind(fresh.iter().map(|(_, item, ..)| item.kind).collect::<Vec<_>>())
    .bind(fresh.iter().map(|(_, item, ..)| item.id.clone()).collect::<Vec<_>>())
    .bind(fresh.iter().map(|(_, _, data, _)| data.clone()).collect::<Vec<_>>())
    .execute(db).await?;
    let mut known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    let known = known.get_or_insert_default();
    if known.len() > 50_000 { known.clear(); }
    known.extend(fresh.into_iter().map(|(id, _, _, mark)| (format!("{again}{id}"), mark)));
    Ok(())
}

/// One shelf in the form that Home's other shelves have.
async fn shelf(state: &State, user: Uuid, plugin: &Plugin, id: String, title: &str, items: Vec<Item>) -> Result<Vec<Value>, sqlx::Error> {
    let db = &state.db;
    let clean = clean_songs::only(db, user).await;
    let items: Vec<Item> = items.into_iter().filter(|item| !(clean && item.is_explicit())).collect();
    remember(db, plugin, &items).await?;
    let here = songs::here(db, plugin, &items).await?;
    let tile = |item: &Item, kind: &str, subtitle: &[Option<&str>]| {
        let subtitle: Vec<&str> = subtitle.iter().flatten().copied().collect();
        json!({"kind": kind, "id": plugin.id(item.kind, &item.id), "title": item.name, "imageUrl": plugin.cover(item),
            "subtitle": if subtitle.is_empty() { None } else { Some(subtitle.join(" · ")) }})
    };
    let (mut songs, mut albums, mut artists) = (Vec::new(), Vec::new(), Vec::new());
    for item in &items {
        match item.kind {
            "song" => {
                let id = plugin.id("song", &item.id);
                songs.push(json!({"kind": "song", "videoId": id, "title": item.name, "artist": item.artist.clone().unwrap_or_default(), "album": item.album,
                    "artistId": plugin.artist_ids(item).first(), "imageUrl": plugin.cover(item), "explicit": item.is_explicit(), "importable": plugin.manifest.offers("stream"),
                    "library": here.get(&id), "durationMs": item.duration.map(|seconds| seconds * 1000), "origin": plugin.origin(item),
                    "context": {"query": item.name.chars().take(60).collect::<String>()}}));
            }
            "artist" => artists.push(tile(item, "ytArtist", &[])),
            _ => albums.push(tile(item, "ytAlbum", &[item.artist.as_deref(), item.year.as_deref()])),
        }
    }
    mixed::shelf(state, user, &mut songs, &mut albums, &mut artists).await;
    let make = |part: &str, kind: &str, items: Vec<Value>| (!items.is_empty()).then(|| json!({"id": format!("{id}{part}"), "title": title, "subtitle": format!("From {}", plugin.manifest.name), "kind": kind, "items": items}));
    Ok([make("", "cards", albums), make("-artists", "artists", artists), make("-songs", "songs", songs)].into_iter().flatten().collect())
}

/// Every shelf that answers in time, in the order of the plugins.
async fn shelves(state: &State, user: Uuid, query: Option<&str>) -> Vec<Value> {
    let asked = enabled(state).await.into_iter().filter(|plugin| plugin.manifest.offers("catalog")).flat_map(|plugin| {
        let catalogs: Vec<_> = plugin.manifest.catalogs.iter().enumerate().filter(|(_, catalog)| if query.is_some() { catalog.search } else { catalog.shelf }).map(|(at, catalog)| (at, catalog.clone())).collect();
        catalogs.into_iter().map(move |(at, catalog)| (plugin.clone(), at, catalog))
    }).map(|(plugin, at, catalog)| {
        let (state, query) = (state.clone(), query.map(str::to_owned));
        // On its own, so that a slow plugin's answer is kept for next time.
        let work = tokio::spawn(async move {
            let found = plugin.list(&state.db, &catalog, query.as_deref(), 0).await.ok()?;
            shelf(&state, user, &plugin, format!("plugin-{}-{at}", plugin.id), &catalog.name, found.items).await.ok()
        });
        async move { timeout(PATIENCE, work).await.ok().and_then(Result::ok).flatten().unwrap_or_default() }
    });
    futures_util::future::join_all(asked).await.into_iter().flatten().collect()
}

/// For the end of Home.
pub(super) async fn home(state: &State, user: Uuid) -> Vec<Value> { shelves(state, user, None).await }

async fn stored(state: &State, id: &str) -> Result<Option<(Plugin, Item)>, sqlx::Error> {
    if !on() { return Ok(None); }
    let row = sqlx::query("SELECT p.*,i.kind,i.item_id,i.data FROM plugin_items i JOIN plugins p ON p.id=i.plugin_id WHERE i.id=$1 AND p.enabled").bind(id).fetch_optional(&state.db).await?;
    let Some(row) = row else { return Ok(None) };
    let kind = match row.try_get::<&str, _>("kind")? { "song" => "song", "album" => "album", "artist" => "artist", _ => "playlist" };
    let item = serde_json::from_value::<Item>(row.try_get("data")?).ok().map(|item| Item { kind, id: row.try_get("item_id").unwrap_or_default(), ..item });
    Ok(Plugin::read(state, &row).filter(Plugin::is_here).zip(item))
}

/// A plugin's page for an artist (`by` is `None`) or album in the library, when all their songs there came from it.
pub(super) async fn page_of(state: &State, name: &str, by: Option<&str>) -> Option<String> {
    let theirs = "lower(t.artist)=lower(coalesce($2,$1)) AND ($2 IS NULL OR lower(t.album)=lower($1))";
    let id: String = sqlx::query_scalar(&format!(
        "SELECT i.id FROM plugin_items i WHERE i.kind=CASE WHEN $2::text IS NULL THEN 'artist' ELSE 'album' END \
         AND lower(i.data->>'name')=lower($1) AND ($2 IS NULL OR lower(i.data->>'artist')=lower($2)) \
         AND EXISTS (SELECT 1 FROM tracks t JOIN plugin_items s ON t.catalog_song_key='plugin:'||s.id WHERE s.plugin_id=i.plugin_id AND {theirs}) \
         AND NOT EXISTS (SELECT 1 FROM tracks t WHERE coalesce(t.catalog_song_key,'') NOT LIKE 'plugin:%' AND {theirs}) ORDER BY i.seen_at DESC LIMIT 1",
    )).bind(name).bind(by).fetch_optional(&state.db).await.ok()??;
    stored(state, &id).await.ok()??;
    Some(mixed::described(state, &id).await.unwrap_or(id))
}

/// The songs of a plugin's album that are in Mint, as this member may see them. None for an album that isn't known.
pub(crate) async fn album_tracks(state: &State, user: Uuid, id: &str) -> Option<Vec<Uuid>> {
    let (plugin, page) = opened(state, user, id).await.ok()??;
    let here = songs::here(&state.db, &plugin, &page.songs).await.ok()?;
    Some(here.values().filter_map(|song| song["trackId"].as_str()?.parse().ok()).collect())
}

/// An album, playlist or artist with what is on its page.
async fn opened(state: &State, user: Uuid, id: &str) -> Result<Option<(Plugin, Page)>, Trouble> {
    let broken = |_| Trouble::new("Mint’s database didn’t answer.");
    let Some((plugin, known)) = stored(state, id).await.map_err(broken)? else { return Ok(None) };
    let body = plugin.ask(&state.db, &LISTS, &["meta", known.kind, &known.id], &[]).await?;
    let mut page = catalog::page(&plugin.place.url, &body, &known);
    clean_songs::keep(&state.db, user, &mut page.songs, |song| song.is_explicit()).await;
    clean_songs::keep(&state.db, user, &mut page.albums, |album| album.is_explicit()).await;
    for items in [std::slice::from_ref(&page.about), &page.albums, &page.songs] {
        remember(&state.db, &plugin, items).await.map_err(broken)?;
    }
    Ok(Some((plugin, page)))
}

fn closed(found: Result<Option<(Plugin, Page)>, Trouble>) -> Result<(Plugin, Page), Response> {
    Err(match found {
        Ok(Some(found)) => return Ok(found),
        Ok(None) => fail(StatusCode::NOT_FOUND, "The plugin this is from isn’t here anymore."),
        Err(Trouble::Missing) => fail(StatusCode::NOT_FOUND, "The plugin this is from doesn’t have it anymore."),
        Err(Trouble::Broken(_)) => fail(StatusCode::SERVICE_UNAVAILABLE, "The plugin this is from isn’t answering. Try again later."),
    })
}

/// The page of a catalog album, for one of a plugin's. One that another source describes shows as that one.
pub(super) async fn album(state: &State, session: &PlaybackSession, id: &str) -> Response {
    if let Some(page) = mixed::album(state, session, id).await { return page; }
    match album_page(state, session.user_id, id).await { Ok(page) => reply(StatusCode::OK, page), Err(response) => response }
}

/// One song on an album's page.
fn album_track(plugin: &Plugin, at: usize, song: &Item, here: &HashMap<String, Value>) -> Value {
    let id = plugin.id("song", &song.id);
    json!({"position": at, "title": song.name, "video_id": id, "duration_seconds": song.duration, "artist": song.artist, "artist_ids": plugin.artist_ids(song),
        "thumbnail_url": plugin.cover(song), "importable": plugin.manifest.offers("stream"), "library": here.get(&id), "explicit": song.is_explicit(), "origin": plugin.origin(song)})
}

async fn album_page(state: &State, user: Uuid, id: &str) -> Result<Value, Response> {
    let (plugin, page) = closed(opened(state, user, id).await)?;
    let here = songs::here(&state.db, &plugin, &page.songs).await.map_err(|_| unread())?;
    let mut tracks: Vec<Value> = page.songs.iter().enumerate().map(|(at, song)| album_track(&plugin, at + 1, song, &here)).collect();
    let about = &page.about;
    let mut also = mixed::also(state, user, &[id.to_owned()]).await;
    mixed::add_also(state, user, &mut tracks, "video_id").await;
    // Where this side has no art, a linked one's: the describer's for a supplier, the supplier's for a describer. A song
    // without its own takes the album's own cover first, which is its side's too.
    let mut cover = plugin.cover(about).filter(|url| links::real_art(url));
    if cover.is_none() {
        mixed::fill_art(state, user, &mut tracks, "video_id", "thumbnail_url").await;
        cover = mixed::arts(state, user, &[id.to_owned()]).await.remove(id);
    }
    for track in &mut tracks {
        let art = links::song_on_album_art(track["thumbnail_url"].as_str(), None, None, cover.as_deref()).map(str::to_owned);
        track["thumbnail_url"] = json!(art);
    }
    Ok(json!({"source": "ytmusic", "browse_id": id, "title": about.name, "artist": about.artist, "artist_ids": plugin.artist_ids(about), "year": about.year,
        "album_type": if about.kind == "album" { "Album" } else { "Playlist" }, "thumbnail_url": cover, "complete": !page.cut, "tracks": tracks,
        "description": page.description, "origin": plugin.origin(about), "also": also.remove(id).unwrap_or_default()}))
}

fn unread() -> Response { fail(StatusCode::SERVICE_UNAVAILABLE, "This page couldn’t load. Try again later.") }

/// Which of an artist's pages an app wants.
#[derive(Clone, Copy)]
pub(super) enum Shown { All, Songs, Releases }

/// The pages of a catalog artist, for one of a plugin's. One that another source describes shows as that one.
pub(super) async fn artist(state: &State, session: &PlaybackSession, id: &str, shown: Shown) -> Response {
    if let Some(page) = mixed::artist(state, session, id, shown).await { return page; }
    match artist_page(state, session.user_id, id, shown).await { Ok(page) => reply(StatusCode::OK, page), Err(response) => response }
}

async fn artist_page(state: &State, user: Uuid, id: &str, shown: Shown) -> Result<Value, Response> {
    let (plugin, page) = closed(opened(state, user, id).await)?;
    let here = songs::here(&state.db, &plugin, &page.songs).await.map_err(|_| unread())?;
    let item = |item: &Item| {
        let (id, song) = (plugin.id(item.kind, &item.id), item.kind == "song");
        json!({"source": "ytmusic", "kind": if song { "song" } else { "album" }, "provider_id": id, "title": item.name, "artist": item.artist, "album": item.album,
            "thumbnail_url": plugin.cover(item), "video_id": song.then_some(&id), "duration_seconds": item.duration, "artist_ids": plugin.artist_ids(item), "year": item.year,
            "album_type": (item.kind == "album").then_some("album"), "explicit": item.is_explicit(), "importable": song && plugin.manifest.offers("stream"),
            "library": here.get(&id), "origin": plugin.origin(item)})
    };
    let mut songs: Vec<Value> = page.songs.iter().map(item).collect();
    let mut albums: Vec<Value> = page.albums.iter().map(item).collect();
    mixed::add_also(state, user, &mut songs, "provider_id").await;
    mixed::add_also(state, user, &mut albums, "provider_id").await;
    mixed::fill_art(state, user, &mut songs, "provider_id", "thumbnail_url").await;
    mixed::fill_art(state, user, &mut albums, "provider_id", "thumbnail_url").await;
    let about = json!({"source": "ytmusic", "browse_id": id, "name": page.about.name, "thumbnail_url": plugin.cover(&page.about)});
    let more = match shown {
        Shown::All => json!({"complete": false, "items": songs.into_iter().chain(albums).collect::<Vec<_>>(), "description": page.description, "origin": plugin.origin(&page.about)}),
        Shown::Songs => json!({"complete": true, "songs_browse_id": null, "songs": songs}),
        Shown::Releases => json!({"complete": !page.cut, "items": albums}),
    };
    let fields = [about, more].into_iter().filter_map(|part| match part { Value::Object(fields) => Some(fields), _ => None }).flatten();
    Ok(Value::Object(fields.collect()))
}

/// A plugin's picture, from Mint's own copy. The key shows that Mint wrote the address.
async fn picture(AxumState(state): AxumState<State>, Path(id): Path<Uuid>, RawQuery(query): RawQuery, method: Method, headers: HeaderMap) -> Response {
    match signed(&state, id, query.as_deref().unwrap_or_default()).await {
        Ok((plugin, url)) => show(&plugin, &url, "public, max-age=2592000, stale-while-revalidate=31536000", &method, &headers).await,
        Err(status) => artwork_error(status),
    }
}

/// The plugin and picture of an address that Mint wrote (`Plugin::picture`).
async fn signed(state: &State, id: Uuid, query: &str) -> Result<(Plugin, String), StatusCode> {
    let given: HashMap<String, String> = url::form_urlencoded::parse(query.as_bytes()).into_owned().collect();
    let (url, key) = (given.get("url").map_or("", |v| v), given.get("key").map_or("", |v| v));
    let row = sqlx::query("SELECT * FROM plugins WHERE id=$1").bind(id).fetch_optional(&state.db).await.ok().flatten();
    let Some(plugin) = row.as_ref().and_then(|row| Plugin::read(state, row)) else { return Err(StatusCode::NOT_FOUND) };
    if plugin.sign(url) != key { return Err(StatusCode::FORBIDDEN); }
    Ok((plugin, url.to_owned()))
}

/// The cover of a song that came from a plugin: its own, or where it has none, that of what it is linked to, which is
/// then kept with the song.
pub(super) async fn song_picture(state: &State, track: Uuid, method: &Method, headers: &HeaderMap) -> Option<Response> {
    let row = sqlx::query("SELECT p.*,t.artwork_url,i.id AS item FROM tracks t JOIN plugin_items i ON t.catalog_song_key='plugin:'||i.id JOIN plugins p ON p.id=i.plugin_id WHERE t.id=$1")
        .bind(track).fetch_optional(&state.db).await.ok()??;
    let mut url = row.try_get::<Option<String>, _>("artwork_url").ok().flatten().filter(|url| links::real_art(url));
    if url.is_none() {
        let item: String = row.try_get("item").ok()?;
        links::dress(&state.db, std::slice::from_ref(&item)).await;
        url = sqlx::query_scalar("SELECT artwork_url FROM tracks WHERE id=$1").bind(track).fetch_optional(&state.db).await.ok().flatten().flatten();
    }
    let url = url?;
    // One of another plugin's pictures, as a link gives it.
    if let Some((id, query)) = url.strip_prefix("/api/plugins/").and_then(|rest| rest.split_once("/picture?")) {
        let (plugin, url) = signed(state, Uuid::parse_str(id).ok()?, query).await.ok()?;
        return Some(show(&plugin, &url, public_artwork::CACHE_CONTROL, method, headers).await);
    }
    Some(show(&Plugin::read(state, &row)?, &url, public_artwork::CACHE_CONTROL, method, headers).await)
}

async fn show(plugin: &Plugin, url: &str, keep: &'static str, method: &Method, headers: &HeaderMap) -> Response {
    static SLOTS: Semaphore = Semaphore::const_new(32);
    let Ok(wanted) = plugin.place.url.join(url) else { return artwork_error(StatusCode::NOT_FOUND) };
    let place = plugin.place.clone();
    // What was fetched once stays on the disk, so only new pictures stand in line.
    let found = kept::kept().get(&kept::PICTURES, &format!("picture:{}:{wanted}", plugin.id), || async move {
        let Ok(Ok(_slot)) = timeout(Duration::from_secs(20), SLOTS.acquire()).await else { return Err(Trouble::new("Too many pictures at once.")) };
        let mut body = web::picture(&place, wanted.clone()).await;
        // A plugin that just woke up, or was busy with a whole shelf of covers, often has it the second time.
        if matches!(body, Err(Trouble::Broken(_))) {
            tokio::time::sleep(Duration::from_millis(500)).await;
            body = web::picture(&place, wanted).await;
        }
        body.map(Bytes::from).and_then(|body| if public_artwork::raster_type(&body).is_some() { Ok(body) } else { Err(Trouble::Missing) })
    }).await;
    let bytes = match found {
        Ok(bytes) => bytes,
        Err(Trouble::Missing) => return artwork_error(StatusCode::NOT_FOUND),
        // It may be there in a moment, so the apps ask again and nobody remembers this answer.
        Err(Trouble::Broken(_)) => return artwork_error(StatusCode::SERVICE_UNAVAILABLE),
    };
    let etag = format!("\"{}\"", hex::encode(Sha256::digest(&bytes)));
    let kind = public_artwork::raster_type(&bytes).unwrap_or("image/jpeg").to_owned();
    artwork_response(Body::from(bytes.clone()), bytes.len(), kind, etag, keep, method, headers)
}

/// Lyrics from the first plugin that has them, as the last place Mint looks.
pub(super) struct Lyrics;

static STATE: OnceLock<State> = OnceLock::new();

impl lyrics_provider::LyricsProvider for Lyrics {
    fn name(&self) -> &'static str { "plugins" }
    fn lookup<'a>(&'a self, query: &'a lyrics_provider::LyricsQuery) -> lyrics_provider::BoxFuture<'a, Result<Option<lyrics_provider::ProviderLyrics>, lyrics_provider::ProviderFailed>> {
        Box::pin(async move {
            let Some(state) = STATE.get() else { return Ok(None) };
            let duration = query.duration_sec.map(|seconds| seconds.to_string()).unwrap_or_default();
            let extra = [("title", query.title.as_str()), ("artist", &query.artist), ("album", query.album.as_deref().unwrap_or_default()), ("duration", &duration)];
            let extra: Vec<_> = extra.into_iter().filter(|(_, value)| !value.is_empty()).collect();
            let mut failed = false;
            for plugin in enabled(state).await.into_iter().filter(|plugin| plugin.manifest.offers("lyrics")) {
                match plugin.ask(&state.db, &FOUND, &["lyrics", "song", "find"], &extra).await {
                    Ok(body) => if let Some(found) = catalog::lyrics(&body) {
                        let source = found.source.unwrap_or_else(|| plugin.manifest.name.clone());
                        return Ok(Some(lyrics_provider::ProviderLyrics { plain: found.plain, synced_lrc: found.synced, source, ..Default::default() }));
                    },
                    Err(Trouble::Missing) => {}
                    Err(_) => failed = true,
                }
            }
            if failed { Err(lyrics_provider::ProviderFailed) } else { Ok(None) }
        })
    }
}

// ---- What administrators do ------------------------------------------------------------------------------------

fn oops(_: impl std::fmt::Debug) -> Response { fail(StatusCode::SERVICE_UNAVAILABLE, "Plugins are unavailable. Try again later.") }

fn about(place: &Place, manifest: &Manifest, raw_logo: Option<String>) -> Value {
    let url = Some(&place.url).filter(|url| !mint_plugin::Plugin::owns(url));
    json!({"key": manifest.key, "name": manifest.name, "version": manifest.version, "description": manifest.description, "logo": raw_logo,
        "program": url.is_none(), "host": url.and_then(|url| url.host_str()), "url": url.map(Url::as_str), "private": place.private, "resources": manifest.resources,
        "shelves": manifest.catalogs.iter().filter(|catalog| catalog.shelf).map(|catalog| &catalog.name).collect::<Vec<_>>(),
        "search": manifest.catalogs.iter().any(|catalog| catalog.search)})
}

async fn read_manifest(place: &Place) -> Result<(Manifest, Value), Trouble> {
    let body = web::answer(place, place.url.clone()).await.map_err(|trouble| match trouble { Trouble::Missing => Trouble::new("It answered with 404."), other => other })?;
    let manifest = catalog::manifest(&place.url, &body).map_err(Trouble::Broken)?;
    Ok((manifest, serde_json::from_slice(&body).unwrap_or_default()))
}

async fn list(AxumState(state): AxumState<State>, headers: HeaderMap) -> Response {
    if let Err(response) = admin_only(&state, &headers, false).await { return response; }
    let rows = sqlx::query(
        "SELECT p.*,(SELECT count(*) FROM plugin_items i JOIN tracks t ON t.catalog_song_key='plugin:'||i.id WHERE i.plugin_id=p.id AND t.file_path IS NOT NULL) AS songs FROM plugins p ORDER BY created_at,key",
    ).fetch_all(&state.db).await;
    let Ok(rows) = rows else { return oops(()) };
    let cards = futures_util::future::join_all(rows.iter().map(|row| card(&state, row))).await;
    let plugins: Vec<Value> = cards.into_iter().flatten().chain(helpers(&state).await).collect();
    reply(StatusCode::OK, json!({"plugins": plugins}))
}

async fn card(state: &State, row: &sqlx::postgres::PgRow) -> Option<Value> {
    let plugin = Plugin::read(state, row).filter(Plugin::is_here)?;
    let logo = plugin.manifest.logo.as_deref().map(|url| plugin.picture(url));
    let mut view = about(&plugin.place, &plugin.manifest, logo);
    view["id"] = json!(plugin.id);
    view["managed"] = json!(if plugin.is_program() { "launcher" } else { "plugins" });
    view["import"] = json!(plugin.place.program.as_ref().is_some_and(|program| program.does(mint_plugin::IMPORT)));
    view["enabled"] = json!(row.try_get::<bool, _>("enabled").ok()?);
    view["songs"] = json!(row.try_get::<i64, _>("songs").ok()?);
    view["trouble"] = json!(row.try_get::<Option<String>, _>("trouble").ok()?);
    view["troubleAt"] = json!(row.try_get::<Option<DateTime<Utc>>, _>("trouble_at").ok()?);
    let Some(program) = &plugin.place.program else { return Some(view) };
    if program.does(mint_plugin::FEATURE) { feature::on_card(&plugin, program, &mut view); }
    if program.only_links() {
        // One that is off isn't even asked how it is.
        let (said, trouble) = if view["enabled"] == true { asked(program).await } else { (None, None) };
        let file = feature::read_about(program).ok();
        let version = said.map(|said| said.version).or_else(|| Some(file.as_ref()?.version.clone())).unwrap_or_default();
        view["resources"] = json!([]);
        (view["name"], view["version"], view["description"]) = (json!(program.name), json!(version), json!(file.map(|file| file.description.clone()).unwrap_or_default()));
        (view["trouble"], view["troubleAt"]) = (json!(trouble.as_ref().map(|(message, _)| message)), json!(trouble.as_ref().and_then(|(_, at)| *at)));
    }
    link_on_card(state, program, &mut view);
    Some(view)
}

/// What a plugin hears of what happens in Mint, and does in it (`linked`).
fn link_on_card(state: &State, program: &mint_plugin::Plugin, view: &mut Value) {
    if !program.does(mint_plugin::LINK) { return; }
    view["link"] = json!({"says": state.links.says(&program.id)});
    if view["trouble"].is_null() { view["trouble"] = json!(state.links.trouble(&program.id)); }
}

/// What a program says about itself now, and what is wrong: that it says nothing, or else what went wrong in the last day.
async fn asked(program: &mint_plugin::Plugin) -> (Option<mint_plugin::About>, Option<(String, Option<DateTime<Utc>>)>) {
    let about = timeout(PATIENCE, program.about()).await.ok().and_then(Result::ok);
    let silent = about.is_none().then(|| ("It isn’t answering.".to_owned(), None));
    let said = about.as_ref().and_then(|about| about.troubles.last()).and_then(|trouble| Some((trouble.message.clone(), DateTime::from_timestamp_millis(trouble.at as i64)?)));
    let trouble = silent.or(said.filter(|(_, at)| *at > Utc::now() - chrono::Duration::days(1)).map(|(message, at)| (message, Some(at))));
    (about, trouble)
}

/// Programs of the launcher that bring no music of their own but look things up or download songs. They are only shown.
async fn helpers(state: &State) -> Vec<Value> {
    let others = state.programs.plugins().iter().filter(|program| !program.does(mint_plugin::CATALOG) && !program.does(mint_plugin::FEATURE) && !program.only_links());
    futures_util::future::join_all(others.map(|program| async move {
        let (about, trouble) = asked(program).await;
        let songs = match program.does(mint_plugin::DOWNLOAD) {
            true => sqlx::query_scalar::<_, i64>("SELECT count(*) FROM tracks WHERE source='cobalt' AND file_path IS NOT NULL").fetch_one(&state.db).await.unwrap_or_default(),
            false => 0,
        };
        let does: Vec<&str> = [mint_plugin::MUSIC, mint_plugin::DOWNLOAD, mint_plugin::VIDEO].into_iter().filter(|what| program.does(what)).collect();
        let mut view = json!({"id": program.key(), "key": program.key(), "name": about.as_ref().map_or(&program.name, |about| &about.name), "version": about.as_ref().map_or("", |about| &about.version), "program": true, "managed": "launcher",
            "description": "", "logo": null, "host": null, "url": null, "private": false, "resources": does, "import": program.does(mint_plugin::IMPORT), "shelves": [], "search": false, "enabled": true, "songs": songs,
            "trouble": trouble.as_ref().map(|(message, _)| message), "troubleAt": trouble.as_ref().and_then(|(_, at)| *at)});
        link_on_card(state, program, &mut view);
        view
    })).await
}

/// Whether a plugin on the web would take part in what happens here. Members were told that such a plugin never finds
/// out who they are.
fn wants_link(manifest: &Value) -> bool {
    let word = |list: &Value| list.as_array().into_iter().flatten().any(|what| what == mint_plugin::LINK || what["name"] == mint_plugin::LINK);
    manifest["link"].is_object() || word(&manifest["does"]) || word(&manifest["resources"])
}

async fn typed(state: &State, request: Request) -> Result<(Place, Manifest, Value), Response> {
    let (_, body) = admin_body(state, request, 4096).await?;
    let no = |trouble: Trouble| reply(StatusCode::UNPROCESSABLE_ENTITY, json!({"error": trouble.text()}));
    let url = body["url"].as_str().unwrap_or_default();
    if Url::parse(url.trim()).is_ok_and(|url| mint_plugin::Plugin::owns(&url)) { return Err(fail(StatusCode::CONFLICT, IN_THE_LAUNCHER)); }
    let place = web::home(url).await.map_err(no)?;
    let (manifest, raw) = read_manifest(&place).await.map_err(no)?;
    if wants_link(&raw) { return Err(fail(StatusCode::UNPROCESSABLE_ENTITY, "This plugin wants to hear what happens in Mint and to do things in it. Only plugins that run on this server can, so it has to be installed with the launcher.")); }
    Ok((place, manifest, raw))
}

/// What a plugin says about itself, before it is added.
async fn look(AxumState(state): AxumState<State>, request: Request) -> Response {
    match typed(&state, request).await {
        Ok((place, manifest, _)) => reply(StatusCode::OK, json!({"plugin": about(&place, &manifest, None)})),
        Err(response) => response,
    }
}

/// Adds a plugin. One that is already here gets its new address.
async fn add(AxumState(state): AxumState<State>, request: Request) -> Response {
    let (place, manifest, raw) = match typed(&state, request).await { Ok(found) => found, Err(response) => return response };
    let done = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO plugins(key,url,manifest,private) SELECT $1,$2,$3,$4 WHERE (SELECT count(*) FROM plugins WHERE key NOT LIKE 'program:%')<$5 OR EXISTS(SELECT 1 FROM plugins WHERE key=$1) \
         ON CONFLICT (key) DO UPDATE SET url=excluded.url,manifest=excluded.manifest,private=excluded.private,enabled=true,trouble=NULL,trouble_at=NULL,updated_at=now() RETURNING id",
    ).bind(&manifest.key).bind(place.url.as_str()).bind(raw).bind(place.private).bind(MOST).fetch_optional(&state.db).await;
    match done {
        Ok(Some(id)) => {
            links::wake();
            crate::sources::sources_changed();
            tokio::spawn(async move { warm(&state, &manifest.key).await });
            reply(StatusCode::OK, json!({"id": id}))
        }
        Ok(None) => fail(StatusCode::CONFLICT, "There are 50 plugins. Remove one to make room."),
        Err(reason) => oops(reason),
    }
}

async fn change(AxumState(state): AxumState<State>, Path(id): Path<Uuid>, request: Request) -> Response {
    let (_, body) = match admin_body(&state, request, 1024).await { Ok(given) => given, Err(response) => return response };
    let Some(enabled) = body["enabled"].as_bool() else { return fail(StatusCode::BAD_REQUEST, "Say whether the plugin is on.") };
    match sqlx::query("UPDATE plugins SET enabled=$2,updated_at=now() WHERE id=$1").bind(id).bind(enabled).execute(&state.db).await {
        Ok(done) if done.rows_affected() == 1 => {
            links::wake();
            crate::sources::sources_changed();
            feature::switched(&state, id).await;
            reply(StatusCode::OK, json!({"ok": true}))
        }
        Ok(_) => fail(StatusCode::NOT_FOUND, "That plugin is gone."),
        Err(reason) => oops(reason),
    }
}

/// Songs people already added stay in Mint.
async fn remove(AxumState(state): AxumState<State>, Path(id): Path<Uuid>, headers: HeaderMap) -> Response {
    if let Err(response) = admin_only(&state, &headers, true).await { return response; }
    match sqlx::query_scalar::<_, bool>("WITH gone AS (DELETE FROM plugins WHERE id=$1 AND key NOT LIKE 'program:%') SELECT EXISTS(SELECT 1 FROM plugins WHERE id=$1 AND key LIKE 'program:%')").bind(id).fetch_one(&state.db).await {
        Ok(true) => fail(StatusCode::CONFLICT, IN_THE_LAUNCHER),
        Ok(false) => {
            crate::sources::sources_changed();
            reply(StatusCode::OK, json!({"ok": true}))
        }
        Err(reason) => oops(reason),
    }
}

/// The row of a program, there from the start, so that administrators see one that never answers. What it says about its
/// music comes later, and never for a plugin without any.
async fn seat(state: &State, program: &mint_plugin::Plugin) -> Result<Uuid, sqlx::Error> {
    sqlx::query_scalar("INSERT INTO plugins(key,url,manifest) VALUES($1,$2,$3) ON CONFLICT (key) DO UPDATE SET url=excluded.url RETURNING id")
        .bind(program.key()).bind(HOME).bind(json!({"id": program.id, "name": program.name, "resources": ["catalog"]})).fetch_one(&state.db).await
}

/// Keeps asking a program for its manifest until it answers; mintd can be up before it. Whether it is on stays as it was.
async fn greet(state: &State, program: &mint_plugin::Plugin) {
    let mut pause = Duration::from_secs(1);
    let place = Place { url: catalog::home(), private: false, program: Some(program.clone()) };
    loop {
        if let Ok(id) = seat(state, program).await {
            let answer = read_manifest(&place).await;
            note(&state.db, id, answer.as_ref().err()).await;
            if let Ok((_, raw)) = answer {
                if renew(&state.db, id, raw).await.is_ok() { return; }
            }
        }
        tokio::time::sleep(pause).await;
        pause = (pause * 2).min(Duration::from_secs(60));
    }
}

/// Asks for a plugin's shelves ahead, so that the first Home with them is complete.
async fn warm(state: &State, key: &str) {
    let Some(plugin) = enabled(state).await.into_iter().find(|plugin| plugin.key == key) else { return };
    if !plugin.manifest.offers("catalog") { return; }
    let shelves = plugin.manifest.catalogs.iter().filter(|catalog| catalog.shelf);
    futures_util::future::join_all(shelves.map(|catalog| plugin.list(&state.db, catalog, None, 0))).await;
}

async fn renew(db: &PgPool, plugin: Uuid, manifest: Value) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE plugins SET manifest=$2,updated_at=now() WHERE id=$1 AND manifest<>$2").bind(plugin).bind(manifest).execute(db).await.map(|_| ())
}

/// Downloads what people play, and looks every day whether a plugin offers something else by now.
pub(super) fn spawn(state: State) {
    if !on() { return; }
    let _ = STATE.set(state.clone());
    songs::spawn(state.clone());
    links::spawn(state.clone());
    feature::spawn(&state);
    for program in state.programs.catalogs() {
        let (state, program) = (state.clone(), program.clone());
        tokio::spawn(async move {
            greet(&state, &program).await;
            warm(&state, &program.key()).await;
        });
    }
    for program in state.programs.links() {
        let (state, program) = (state.clone(), program.clone());
        // It takes part without this too; the row is what an administrator can switch off.
        tokio::spawn(async move { while seat(&state, &program).await.is_err() { tokio::time::sleep(Duration::from_secs(5)).await; } });
    }
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(24 * 3600)).await;
            for plugin in enabled(&state).await {
                match read_manifest(&plugin.place).await {
                    Ok((manifest, raw)) if plugin.is_program() || manifest.key == plugin.key => {
                        let _ = renew(&state.db, plugin.id, raw).await;
                        note(&state.db, plugin.id, None).await;
                    }
                    Ok(_) => note(&state.db, plugin.id, Some(&Trouble::new("Another plugin now answers at its address."))).await,
                    Err(trouble) => note(&state.db, plugin.id, Some(&trouble)).await,
                }
            }
        }
    });
}
