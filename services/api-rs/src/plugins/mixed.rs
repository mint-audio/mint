//! Linked music as members see it: a supplier's song, album or artist shows as the one that describes it, and pages
//! say which other sources have a song, and how good their file is. A link counts only while its supplier is switched on
//! and still described by the same source; for a member who hears only clean songs, never one of an explicit song, nor
//! one whose file may be the explicit version (`single`).
use super::*;
use links::{Describer, Pair};
use std::collections::HashSet;

/// How long a page waits for the source that describes it, before it shows the supplier's own.
const WAIT: Duration = Duration::from_secs(12);

/// The key of Mint's catalog as a source that describes music, where there is one.
pub(crate) fn catalog(state: &State) -> Option<String> { links::catalog(state).map(|catalog| catalog.key().to_owned()) }

/// Which links count right now, for SQL: those of each supplier that is on, by the source that describes it now (also
/// where nobody chose it, see `links::pairs`); and the key of Mint's catalog.
pub(crate) struct Counting { pairs: String, catalog: Option<String> }

pub(crate) async fn counting(state: &State) -> Counting { counting_with(state, catalog(state)).await }

/// The same, with `catalog` as Mint's catalog.
pub(crate) async fn counting_with(state: &State, catalog: Option<String>) -> Counting {
    let quote = |key: &str| key.replace('\'', "''");
    let pairs: Vec<String> = links::pairs(state).await.into_iter().filter(|pair| pair.on)
        .filter_map(|pair| Some(format!("('{}','{}')", quote(&pair.supplier.key), quote(pair.describer?.key())))).collect();
    let pairs = if pairs.is_empty() { "false".to_owned() } else { format!("(l.supplier,l.describer) IN ({})", pairs.join(",")) };
    Counting { pairs, catalog }
}

/// The link of the saved song `t` of a plugin that counts: SQL for `FROM plugin_links l WHERE …`.
fn saved_link(counting: &Counting) -> String {
    format!("t.catalog_song_key LIKE 'plugin:%' AND l.item=substring(t.catalog_song_key from 8) AND l.kind='song' AND l.state IN ('auto','manual') AND {}", counting.pairs)
}

/// The catalog's song that a saved song of a plugin is linked to, for lyrics and credits: SQL for the track `t`. Only
/// the catalog's own links: the ids of another source that describes music aren't its songs.
pub(crate) fn video(counting: &Counting) -> String {
    let Some(key) = &counting.catalog else { return "t.youtube_video_id".to_owned() };
    format!("coalesce(t.youtube_video_id,(SELECT l.described FROM plugin_links l WHERE {} AND l.describer='{}' ORDER BY l.checked_at DESC LIMIT 1))",
        saved_link(counting), key.replace('\'', "''"))
}

/// The artist that saved songs of a plugin by this artist's name are linked to, the one most of them say: the library's
/// artist page, radio and "Go to artist" lead there, as they do for the song itself.
pub(crate) async fn described_artist(state: &State, name: &str) -> Option<String> {
    sqlx::query_scalar(&format!(
        "SELECT l.about->'artistIds'->>0 FROM tracks t, plugin_links l WHERE {} AND lower(btrim(t.artist))=lower(btrim($1)) \
         AND jsonb_typeof(l.about->'artistIds')='array' AND l.about->'artistIds'->>0 IS NOT NULL GROUP BY 1 ORDER BY count(*) DESC,1 LIMIT 1",
        saved_link(&counting(state).await),
    )).bind(name).fetch_optional(&state.db).await.ok().flatten()
}

/// What a saved song of a plugin is linked to, for its details: SQL for the track `t`.
pub(crate) fn layer(counting: &Counting) -> String {
    format!("(SELECT jsonb_build_object('id',l.described,'albumId',l.about->>'albumId','artistIds',l.about->'artistIds','by',l.describer) FROM plugin_links l \
        WHERE {} ORDER BY l.checked_at DESC LIMIT 1)", saved_link(counting))
}

/// The pairs that count for one member right now.
pub(crate) struct Mixing { pairs: Vec<Pair>, clean: bool }

/// One link that may count.
#[derive(Clone, Debug)]
pub(crate) struct Link { pub kind: String, pub supplier: String, pub item: String, pub describer: String, pub described: String, pub about: Value, pub single: bool, pub quality: Option<Value> }

impl Link {
    /// The describer's own art, and the supplier's, as written down with the link.
    fn poster(&self) -> Option<&str> { text(&self.about, "poster") }
    fn file_poster(&self) -> Option<&str> { text(&self.about, "filePoster") }

    /// What to ask for its art, when it is due: its album, or the song itself where it is on none.
    fn art_wanted(&self) -> Option<String> {
        if !links::art_due(&self.about) { return None; }
        if self.kind == "song" { return Some(text(&self.about, "albumId").unwrap_or(&self.described).to_owned()); }
        (self.kind == "album").then(|| self.described.clone())
    }
}

impl Mixing {
    pub(crate) async fn new(state: &State, user: Uuid) -> Self {
        let pairs: Vec<Pair> = links::pairs(state).await.into_iter().filter(|pair| pair.on && pair.describer.is_some()).collect();
        let clean = !pairs.is_empty() && clean_songs::only(&state.db, user).await;
        Self { pairs, clean }
    }

    fn pair(&self, link: &Link) -> Option<&Pair> {
        // Neither a file that may be the explicit version, nor one of an explicit song.
        if self.clean && (link.single || link.kind == "song" && link.about["explicit"] == true) { return None; }
        self.pairs.iter().find(|pair| pair.supplier.key == link.supplier && pair.describer.as_ref().is_some_and(|describer| describer.key() == link.describer))
    }

    fn describer(&self, link: &Link) -> Option<&Describer> { self.pair(link)?.describer.as_ref() }

    /// Other sources that have it, best named for the apps.
    fn also(&self, link: &Link) -> Option<Value> {
        let pair = self.pair(link)?;
        Some(json!({"source": pair.supplier.key, "name": pair.supplier.manifest.name, "quality": link.quality}))
    }

    /// The links among these that count. `by` is the column the ids are in: `item` or `described`. For a member who hears
    /// only clean songs, an album counts only through its clean songs.
    async fn read(&self, db: &PgPool, by: &str, ids: &[String]) -> Vec<Link> {
        if self.pairs.is_empty() || ids.is_empty() { return Vec::new(); }
        type Row = (String, String, String, String, String, Value, bool, Option<Value>);
        let rows: Vec<Row> = sqlx::query_as(&format!(
            "SELECT l.kind,l.supplier,l.item,l.describer,l.described,coalesce(l.about,'{{}}'::jsonb),l.single,i.data->'quality' \
             FROM plugin_links l LEFT JOIN plugin_items i ON i.id=l.item WHERE l.{by}=ANY($1) AND l.state IN ('auto','manual') AND l.described IS NOT NULL ORDER BY l.checked_at DESC",
        )).bind(ids).fetch_all(db).await.unwrap_or_default();
        let mut links: Vec<Link> = rows.into_iter().map(|(kind, supplier, item, describer, described, about, single, quality)| Link { kind, supplier, item, describer, described, about, single, quality })
            .filter(|link| self.pair(link).is_some()).collect();
        let albums: Vec<String> = links.iter().filter(|link| link.kind == "album").map(|link| link.described.clone()).collect();
        if albums.is_empty() { return links; }
        // An album's file is as good as its best linked song's; for a member who hears only clean songs, of its clean
        // ones, and an album without any doesn't count. Once for all albums: pages show many.
        let best: Vec<(String, String, String, Option<Value>)> = sqlx::query_as(
            "SELECT k.supplier,k.describer,k.about->>'albumId',(array_agg(s.data->'quality' ORDER BY s.data->'quality'->>'lossless' DESC NULLS LAST))[1] \
             FROM plugin_links k JOIN plugin_items s ON s.id=k.item WHERE k.about->>'albumId'=ANY($1) AND k.kind='song' AND k.state IN ('auto','manual') \
               AND NOT ($2 AND (coalesce((k.about->>'explicit')::bool,false) OR k.single)) GROUP BY 1,2,3",
        ).bind(&albums).bind(self.clean).fetch_all(db).await.unwrap_or_default();
        let best: HashMap<(String, String, String), Option<Value>> = best.into_iter().map(|(supplier, describer, album, quality)| ((supplier, describer, album), quality)).collect();
        links.retain_mut(|link| {
            if link.kind != "album" { return true; }
            match best.get(&(link.supplier.clone(), link.describer.clone(), link.described.clone())) {
                Some(quality) => { if link.quality.is_none() { link.quality = quality.clone(); } true }
                None => !self.clean,
            }
        });
        links
    }

    /// For each id among these that has no art of its own, the linked side's: the describer's for a supplier's item, the
    /// supplier's for a described one. Asks in the background for what neither side wrote down yet.
    async fn arts(&self, state: &State, ids: &[String]) -> HashMap<String, String> {
        let mut all: HashMap<String, String> = HashMap::new();
        if self.pairs.is_empty() || ids.is_empty() { return all; }
        let (as_item, as_described) = (self.read(&state.db, "item", ids).await, self.read(&state.db, "described", ids).await);
        let sides = as_item.iter().map(|link| (link, &link.item, link.poster())).chain(as_described.iter().map(|link| (link, &link.described, link.file_poster())));
        let mut wanted: Vec<(&Link, String)> = Vec::new();
        for (link, id, other) in sides {
            if let Some(art) = links::art(None, other) { all.entry(id.clone()).or_insert_with(|| art.to_owned()); }
            if let Some(asked) = link.art_wanted() { wanted.push((link, asked)); }
        }
        for (link, asked) in wanted {
            let Some(pair) = self.pair(link) else { continue };
            if let Some(describer) = &pair.describer { links::want_art(state, &pair.supplier, describer, vec![asked]); }
        }
        all
    }

    /// Fills the art of rows that have none of their own with the linked side's, by the id in `field`.
    async fn fill(&self, state: &State, rows: &mut [Value], field: &str, art_field: &str) {
        let bare = |row: &Value| row[art_field].as_str().is_none_or(|url| !links::real_art(url));
        let ids: Vec<String> = rows.iter().filter(|row| bare(row)).filter_map(|row| row[field].as_str().map(str::to_owned)).collect();
        if ids.is_empty() { return; }
        let arts = self.arts(state, &ids).await;
        for row in rows.iter_mut().filter(|row| bare(row)) {
            if let Some(art) = row[field].as_str().and_then(|id| arts.get(id)) { row[art_field] = json!(art); }
        }
    }

    /// For each described id among these, the other sources that have it.
    async fn also_of(&self, db: &PgPool, ids: &[String]) -> HashMap<String, Vec<Value>> {
        let mut all: HashMap<String, Vec<Value>> = HashMap::new();
        for link in self.read(db, "described", ids).await {
            let Some(also) = self.also(&link) else { continue };
            let list = all.entry(link.described.clone()).or_default();
            if !list.iter().any(|other| other["source"] == also["source"]) { list.push(also); }
        }
        all
    }
}

/// The linked side's art for those of these ids that have none of their own: see `links::art`.
pub(crate) async fn arts(state: &State, user: Uuid, ids: &[String]) -> HashMap<String, String> {
    Mixing::new(state, user).await.arts(state, ids).await
}

/// Fills the art (`art_field`) of rows that have none of their own with the linked side's, by the id in `field`.
pub(crate) async fn fill_art(state: &State, user: Uuid, rows: &mut [Value], field: &str, art_field: &str) {
    if !rows.iter().any(|row| row[art_field].as_str().is_none_or(|url| !links::real_art(url))) { return; }
    Mixing::new(state, user).await.fill(state, rows, field, art_field).await;
}

/// Other sources that have these songs or albums of a source that describes music, by id.
pub(crate) async fn also(state: &State, user: Uuid, ids: &[String]) -> HashMap<String, Vec<Value>> {
    Mixing::new(state, user).await.also_of(&state.db, ids).await
}

/// A song as a page names it: id, title, artist, album and whether it is explicit.
pub(crate) type Named<'a> = (&'a str, &'a str, Option<&'a str>, Option<&'a str>, bool);

/// The same for songs, also where the source that describes them has the very song under another id, such as its
/// video: then title, artist, album and the explicit mark must be the same, as when Mint looks for it in the library.
pub(crate) async fn also_of_songs(state: &State, user: Uuid, songs: &[Named<'_>]) -> HashMap<String, Vec<Value>> {
    let mixing = Mixing::new(state, user).await;
    let ids: Vec<String> = songs.iter().map(|(id, ..)| (*id).to_owned()).collect();
    let mut all = mixing.also_of(&state.db, &ids).await;
    let rest: Vec<&Named> = songs.iter().filter(|(id, _, artist, album, _)| !all.contains_key(*id) && artist.is_some() && album.is_some()).collect();
    if mixing.pairs.is_empty() || rest.is_empty() { return all; }
    let titles: Vec<String> = rest.iter().map(|song| song.1.to_lowercase()).collect();
    let artists: Vec<String> = rest.iter().map(|song| song.2.unwrap_or_default().to_lowercase()).collect();
    let albums: Vec<String> = rest.iter().map(|song| song.3.unwrap_or_default().to_lowercase()).collect();
    let explicit: Vec<bool> = rest.iter().map(|song| song.4).collect();
    type Row = (i64, String, String, String, String, String, Value, bool, Option<Value>);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT p.i,l.kind,l.supplier,l.item,l.describer,l.described,l.about,l.single,i.data->'quality' \
         FROM unnest($1::text[],$2::text[],$3::text[],$4::bool[]) WITH ORDINALITY AS p(title,artist,album,explicit,i) \
         JOIN plugin_links l ON l.kind='song' AND l.state IN ('auto','manual') AND lower(l.about->>'name')=p.title AND lower(l.about->>'artist')=p.artist \
           AND lower(l.about->>'album')=p.album AND p.explicit=coalesce((l.about->>'explicit')::bool,p.explicit) \
         LEFT JOIN plugin_items i ON i.id=l.item",
    ).bind(&titles).bind(&artists).bind(&albums).bind(&explicit).fetch_all(&state.db).await.unwrap_or_default();
    for (at, kind, supplier, item, describer, described, about, single, quality) in rows {
        let link = Link { kind, supplier, item, describer, described, about, single, quality };
        let (Some(also), Some(song)) = (mixing.also(&link), usize::try_from(at - 1).ok().and_then(|at| rest.get(at))) else { continue };
        let list = all.entry(song.0.to_owned()).or_default();
        if !list.iter().any(|other| other["source"] == also["source"]) { list.push(also); }
    }
    all
}

/// A saved song's details: what describes it, with that source's name, and which sources have it. `video` is its
/// id at the catalog, or that of the song it is linked to.
pub(crate) async fn details(state: &State, user: Uuid, described: Option<Value>, video: Option<String>) -> (Value, Value) {
    let mixing = Mixing::new(state, user).await;
    let also = match video { Some(id) => mixing.also_of(&state.db, std::slice::from_ref(&id)).await.remove(&id).unwrap_or_default(), None => Vec::new() };
    let described = described.filter(Value::is_object).map(|mut described| {
        let key = described["by"].as_str().unwrap_or_default().to_owned();
        let name = mixing.pairs.iter().filter_map(|pair| pair.describer.as_ref()).find(|describer| describer.key() == key).map(|describer| describer.name().to_owned());
        described["name"] = json!(name.unwrap_or_else(|| key.trim_start_matches(PROGRAM).to_owned()));
        if let Some(fields) = described.as_object_mut() { fields.remove("by"); }
        described
    });
    (described.unwrap_or_default(), json!(also))
}

/// Puts `also` on rows whose id is in `field`. A song that a linked supplier has can be played.
pub(crate) async fn add_also(state: &State, user: Uuid, rows: &mut [Value], field: &str) {
    let ids: Vec<String> = rows.iter().filter_map(|row| row[field].as_str().map(str::to_owned)).collect();
    let mut also = also(state, user, &ids).await;
    for row in rows {
        let Some(found) = row[field].as_str().and_then(|id| also.remove(id)) else { continue };
        if row.get("importable").is_some() { row["importable"] = json!(true); }
        row["also"] = json!(found);
    }
}

fn text<'a>(about: &'a Value, name: &str) -> Option<&'a str> { about[name].as_str().filter(|text| !text.trim().is_empty()) }

/// A plugin's search result as the one that describes it. The supplier's own file is among `also`.
fn as_described(row: &mut Value, link: &Link, describer: &str) {
    let about = &link.about;
    row["provider_id"] = json!(link.described);
    if let Some(name) = text(about, "name") { row["title"] = json!(name); }
    if let Some(artist) = text(about, "artist") { row["artist"] = json!(artist); }
    if link.kind == "song" { row["album"] = json!(text(about, "album")); }
    if let Some(year) = text(about, "year") { row["year"] = json!(year); }
    if let Some(seconds) = about["duration"].as_i64() { row["duration_seconds"] = json!(seconds); }
    let art = links::art(link.poster(), links::art(row["thumbnail_url"].as_str(), link.file_poster())).map(str::to_owned);
    row["thumbnail_url"] = json!(art);
    row["artist_ids"] = if about["artistIds"].is_array() { about["artistIds"].clone() } else { json!([]) };
    row["explicit"] = json!(row["explicit"] == true || about["explicit"] == true);
    row["described_by"] = json!(describer);
}

/// Keeps the first of rows that are the same, with the `also` of all of them.
fn once(rows: &mut Vec<Value>, key: impl Fn(&Value) -> Option<String>) {
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut kept: Vec<Value> = Vec::with_capacity(rows.len());
    for row in rows.drain(..) {
        let Some(id) = key(&row) else { kept.push(row); continue };
        match seen.get(&id) {
            Some(at) => {
                let more: Vec<Value> = row["also"].as_array().cloned().unwrap_or_default();
                let first = &mut kept[*at];
                let mut also = first["also"].as_array().cloned().unwrap_or_default();
                for one in more { if !also.iter().any(|other| other["source"] == one["source"]) { also.push(one); } }
                if !also.is_empty() { first["also"] = json!(also); }
            }
            None => { seen.insert(id, kept.len()); kept.push(row); }
        }
    }
    *rows = kept;
}

/// Plugins' search results: what another source describes shows as that one, and nothing twice.
pub(super) async fn rows(state: &State, user: Uuid, rows: &mut Vec<Value>) {
    let mixing = Mixing::new(state, user).await;
    if mixing.pairs.is_empty() { return; }
    let ids: Vec<String> = rows.iter().filter_map(|row| row["provider_id"].as_str().map(str::to_owned)).collect();
    let linked: HashMap<String, Link> = mixing.read(&state.db, "item", &ids).await.into_iter().map(|link| (link.item.clone(), link)).rev().collect();
    for row in rows.iter_mut() {
        let Some(link) = row["provider_id"].as_str().and_then(|id| linked.get(id)) else { continue };
        if link.kind != row["kind"].as_str().unwrap_or_default() { continue; }
        if let Some(describer) = mixing.describer(link) { as_described(row, link, describer.name()); }
    }
    let ids: Vec<String> = rows.iter().filter_map(|row| row["provider_id"].as_str().map(str::to_owned)).collect();
    let mut also = mixing.also_of(&state.db, &ids).await;
    for row in rows.iter_mut() {
        if let Some(found) = row["provider_id"].as_str().and_then(|id| also.get(id)) { row["also"] = json!(found); }
    }
    also.clear();
    once(rows, |row| Some(format!("{}:{}", row["kind"].as_str()?, row["provider_id"].as_str()?)));
    mixing.fill(state, rows, "provider_id", "thumbnail_url").await;
}

/// A plugin's shelf on Home, the same way: songs, albums and artists.
pub(super) async fn shelf(state: &State, user: Uuid, songs: &mut Vec<Value>, albums: &mut Vec<Value>, artists: &mut Vec<Value>) {
    let mixing = Mixing::new(state, user).await;
    if mixing.pairs.is_empty() { return; }
    let id = |row: &Value, field: &str| row[field].as_str().map(str::to_owned);
    let ids: Vec<String> = songs.iter().filter_map(|row| id(row, "videoId")).chain(albums.iter().chain(artists.iter()).filter_map(|row| id(row, "id"))).collect();
    let linked: HashMap<String, Link> = mixing.read(&state.db, "item", &ids).await.into_iter().map(|link| (link.item.clone(), link)).rev().collect();
    for song in songs.iter_mut() {
        let Some(link) = id(song, "videoId").and_then(|id| linked.get(&id)) else { continue };
        let Some(describer) = mixing.describer(link) else { continue };
        let about = &link.about;
        song["videoId"] = json!(link.described);
        if let Some(name) = text(about, "name") { song["title"] = json!(name); }
        if let Some(artist) = text(about, "artist") { song["artist"] = json!(artist); }
        song["album"] = json!(text(about, "album"));
        song["artistId"] = about["artistIds"][0].clone();
        song["imageUrl"] = json!(links::art(link.poster(), links::art(song["imageUrl"].as_str(), link.file_poster())).map(str::to_owned));
        song["explicit"] = json!(song["explicit"] == true || about["explicit"] == true);
        if let Some(seconds) = about["duration"].as_i64() { song["durationMs"] = json!(seconds * 1000); }
        song["describedBy"] = json!(describer.name());
    }
    for tile in albums.iter_mut().chain(artists.iter_mut()) {
        let Some(link) = id(tile, "id").and_then(|id| linked.get(&id)) else { continue };
        let Some(describer) = mixing.describer(link) else { continue };
        let about = &link.about;
        tile["id"] = json!(link.described);
        if let Some(name) = text(about, "name") { tile["title"] = json!(name); }
        tile["imageUrl"] = json!(links::art(link.poster(), links::art(tile["imageUrl"].as_str(), link.file_poster())).map(str::to_owned));
        if link.kind == "album" {
            let subtitle: Vec<&str> = [text(about, "artist"), text(about, "year")].into_iter().flatten().collect();
            tile["subtitle"] = json!((!subtitle.is_empty()).then(|| subtitle.join(" · ")));
        }
        tile["describedBy"] = json!(describer.name());
    }
    let ids: Vec<String> = songs.iter().filter_map(|row| id(row, "videoId")).chain(albums.iter().chain(artists.iter()).filter_map(|row| id(row, "id"))).collect();
    let also = mixing.also_of(&state.db, &ids).await;
    for (list, field) in [(&mut *songs, "videoId"), (&mut *albums, "id"), (&mut *artists, "id")] {
        for row in list.iter_mut() {
            if let Some(found) = id(row, field).and_then(|id| also.get(&id)) { row["also"] = json!(found); }
        }
        once(list, |row| id(row, field));
    }
    mixing.fill(state, songs, "videoId", "imageUrl").await;
    mixing.fill(state, albums, "id", "imageUrl").await;
}

/// The link of a supplier's album or artist that counts for this member.
async fn linked(state: &State, user: Uuid, id: &str, kind: &str) -> Option<(Mixing, Link)> {
    let mixing = Mixing::new(state, user).await;
    let link = mixing.read(&state.db, "item", &[id.to_owned()]).await.into_iter().find(|link| link.kind == kind)?;
    Some((mixing, link))
}

/// The page of the album that describes a supplier's. The supplier's files that aren't on it are apart, in `folder`, so
/// that an album linked by hand with few fitting files still is that album. None when it isn't linked, or the describer
/// doesn't answer: then the supplier's own page shows.
pub(super) async fn album(state: &State, session: &PlaybackSession, id: &str) -> Option<Response> {
    let user = session.user_id;
    let (mixing, link) = linked(state, user, id, "album").await?;
    let describer = mixing.describer(&link)?;
    let mut page = match describer {
        Describer::Catalog { origin, .. } => {
            let _slot = browser_catalog_search::acquire_slot().await?;
            let album = timeout(WAIT, catalog_pages::query_album(origin, &link.described)).await.ok()?.ok()?;
            let mut view = catalog_pages::album_view(&state.db, user, album).await.ok()?;
            view.add_also(state, user).await;
            serde_json::to_value(view).ok()?
        }
        Describer::Plugin(_) => timeout(WAIT, album_page(state, user, &link.described)).await.ok()?.ok()?,
    };
    let (plugin, own) = opened(state, user, id).await.ok()??;
    let songs: Vec<String> = own.songs.iter().map(|song| plugin.id("song", &song.id)).collect();
    let on: HashSet<String> = mixing.read(&state.db, "item", &songs).await.into_iter()
        .filter(|song| song.kind == "song" && song.about["albumId"] == link.described.as_str()).map(|song| song.item).collect();
    let here = songs::here(&state.db, &plugin, &own.songs).await.ok()?;
    page["tracks"].as_array()?;
    // Art the describer lacks is the supplier's: the album's cover from its folder or files, and each song's own. Where
    // the describer's album has a cover, its songs without their own show that one, not their files'.
    let own_cover = plugin.cover(&own.about).filter(|url| links::real_art(url));
    let file_cover = links::art(link.file_poster(), own_cover.as_deref()).map(str::to_owned);
    let described_cover = page["thumbnail_url"].as_str().filter(|url| links::real_art(url)).map(str::to_owned);
    let cover = links::art(described_cover.as_deref(), file_cover.as_deref()).map(str::to_owned);
    page["thumbnail_url"] = json!(cover);
    if described_cover.is_none() {
        if cover.is_none() {
            if let (Some(asked), Some(pair)) = (link.art_wanted(), mixing.pair(&link)) { links::want_art(state, &pair.supplier, describer, vec![asked]); }
        }
        if let Some(tracks) = page["tracks"].as_array_mut() { mixing.fill(state, tracks, "video_id", "thumbnail_url").await; }
    }
    if let Some(tracks) = page["tracks"].as_array_mut() {
        for track in tracks {
            let art = links::song_on_album_art(track["thumbnail_url"].as_str(), described_cover.as_deref(), None, cover.as_deref()).map(str::to_owned);
            track["thumbnail_url"] = json!(art);
        }
    }
    // The files apart aren't linked to the album: they show only what the supplier has, never the describer's cover.
    let folder: Vec<Value> = own.songs.iter().filter(|song| !on.contains(&plugin.id("song", &song.id))).enumerate()
        .map(|(at, song)| album_track(&plugin, at + 1, song, &here)).map(|mut song| {
            let art = links::art(song["thumbnail_url"].as_str(), file_cover.as_deref()).map(str::to_owned);
            song["thumbnail_url"] = json!(art);
            song
        }).collect();
    page["folder"] = json!(folder);
    page["browse_id"] = json!(id);
    page["described"] = json!({"id": link.described, "by": describer.name()});
    Some(reply(StatusCode::OK, page))
}

/// The pages of the artist that describes a supplier's.
pub(super) async fn artist(state: &State, session: &PlaybackSession, id: &str, shown: Shown) -> Option<Response> {
    let user = session.user_id;
    let (mixing, link) = linked(state, user, id, "artist").await?;
    let describer = mixing.describer(&link)?;
    let described = link.described.as_str();
    let mut page = match describer {
        Describer::Catalog { origin, .. } => {
            let _slot = browser_catalog_search::acquire_slot().await?;
            let db = &state.db;
            let work = async {
                match shown {
                    Shown::Songs => {
                        let mut view = catalog_pages::artist_songs_view(db, user, catalog_pages::query_artist_songs(origin, described).await.ok()?).await.ok()?;
                        view.add_also(state, user).await;
                        serde_json::to_value(view)
                    }
                    Shown::All | Shown::Releases => {
                        let (artist, complete) = match shown {
                            Shown::All => (browser_catalog_search::query_artist(origin, described).await.ok()?, None),
                            _ => catalog_pages::query_artist_releases(origin, described).await.ok().map(|(artist, complete)| (artist, Some(complete)))?,
                        };
                        let mut view = catalog_pages::artist_view(db, user, artist).await.ok()?;
                        if let Some(complete) = complete { view.complete = complete; }
                        view.add_also(state, user).await;
                        serde_json::to_value(view)
                    }
                }.ok()
            };
            timeout(WAIT * 2, work).await.ok()??
        }
        Describer::Plugin(_) => timeout(WAIT, artist_page(state, user, described, shown)).await.ok()?.ok()?,
    };
    page["browse_id"] = json!(id);
    page["described"] = json!({"id": described, "by": describer.name()});
    Some(reply(StatusCode::OK, page))
}

/// The id of what describes a supplier's album or artist, for links from the library.
pub(super) async fn described(state: &State, id: &str) -> Option<String> {
    let mixing = Mixing { clean: false, ..Mixing::new(state, Uuid::nil()).await };
    mixing.read(&state.db, "item", &[id.to_owned()]).await.into_iter().find(|link| link.kind != "song").map(|link| link.described)
}

/// The best file of a linked supplier for a described song, for when the describer can't send one itself.
pub(crate) async fn stand_in(state: &State, user: Uuid, id: &str) -> Option<songs::Picked> {
    let mixing = Mixing::new(state, user).await;
    let mut found: Vec<Link> = mixing.read(&state.db, "described", &[id.to_owned()]).await.into_iter().filter(|link| link.kind == "song").collect();
    found.sort_by_key(|link| std::cmp::Reverse(link.quality.as_ref().is_some_and(|quality| quality["lossless"] == true)));
    for link in found {
        if let Ok(Some(picked)) = songs::find(state, &link.item).await { return Some(picked.linked(links::art(link.file_poster(), link.poster()))); }
    }
    None
}

/// The same for each song of a described album that a linked supplier has, in the album's order, by the described id.
pub(crate) async fn stand_ins(state: &State, user: Uuid, album: &str) -> Vec<(String, songs::Picked)> {
    let mixing = Mixing::new(state, user).await;
    if mixing.pairs.is_empty() { return Vec::new(); }
    let songs: Vec<String> = sqlx::query_scalar(
        "SELECT described FROM plugin_links WHERE kind='song' AND about->>'albumId'=$1 AND state IN ('auto','manual') GROUP BY described ORDER BY min((about->>'place')::int) NULLS LAST",
    ).bind(album).fetch_all(&state.db).await.unwrap_or_default();
    let mut all: Vec<(String, songs::Picked)> = Vec::new();
    for song in songs {
        if let Some(picked) = stand_in(state, user, &song).await { all.push((song, picked)); }
    }
    all
}

/// Which supplier has a song that was asked from the source that describes it, and its own id there, so that nobody
/// needs to search. `item` is the song's id at `source`.
pub(crate) async fn suppliers_of(state: &State, source: &str, item: &str) -> HashMap<String, String> {
    let mut ids = vec![item.to_owned()];
    if let Some(plugin) = enabled(state).await.into_iter().find(|plugin| plugin.key == source) { ids.push(plugin.id("song", item)); }
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT l.supplier,i.item_id FROM plugin_links l JOIN plugin_items i ON i.id=l.item WHERE l.described=ANY($1) AND l.describer=$2 AND l.kind='song' AND l.state IN ('auto','manual') ORDER BY l.checked_at",
    ).bind(&ids).bind(source).fetch_all(&state.db).await.unwrap_or_default();
    if rows.is_empty() { return HashMap::new(); }
    // Only suppliers that are on and still described by that source.
    let pairs = links::pairs(state).await;
    let counts = |supplier: &str| pairs.iter().any(|pair| pair.on && pair.supplier.key == supplier && pair.describer.as_ref().is_some_and(|describer| describer.key() == source));
    rows.into_iter().filter(|(supplier, _)| counts(supplier)).collect()
}
