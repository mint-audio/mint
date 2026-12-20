//! Plugins mixed, with stand-in plugins on both sides: one that has files with tags, and one that describes music.
use super::{links::*, *};
use crate::{analysis_read::tests::{isolated_database, serve, state}, plugins::tests::members, themes::tests::ask};
use anyhow::{ensure, Context, Result};
use axum::extract::Path as At;
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Clone, Debug)]
struct Track { id: String, name: String, artist: Option<String>, seconds: Option<i32>, isrc: Option<String>, explicit: Option<bool> }

#[derive(Clone, Debug)]
struct Disc { id: String, name: String, artist: String, year: Option<String>, songs: Vec<Track>, art: bool, song_art: bool }

/// A plugin that lists albums and finds albums and songs. `lossless`: its files are FLAC; `files`: it has them at all, or
/// only describes music.
#[derive(Clone)]
struct Stand { key: &'static str, name: &'static str, discs: Arc<std::sync::RwLock<Vec<Disc>>>, lossless: bool, files: bool, asked: Arc<AtomicUsize>, background: Arc<AtomicUsize>, slow: Arc<std::sync::atomic::AtomicU64>, failing: Arc<std::sync::RwLock<Vec<String>>> }

fn words(text: &str) -> Vec<String> {
    text.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty()).map(str::to_owned).collect()
}

fn finds(query: &str, text: &str) -> bool {
    let have = words(text);
    let wanted = words(query);
    !wanted.is_empty() && wanted.iter().all(|word| have.contains(word))
}

impl Stand {
    fn new(key: &'static str, name: &'static str, discs: Vec<Disc>, lossless: bool) -> Self {
        Self { key, name, discs: Arc::new(std::sync::RwLock::new(discs)), lossless, files: true, asked: Arc::default(), background: Arc::default(), slow: Arc::default(), failing: Arc::default() }
    }

    /// One that only describes music.
    fn describing(self) -> Self { Self { files: false, ..self } }

    fn add_disc(&self, disc: Disc) { self.discs.write().unwrap().insert(0, disc); }

    fn manifest(&self) -> Value {
        let resources = if self.files { json!(["catalog", "meta", "stream"]) } else { json!(["catalog", "meta"]) };
        json!({"id": self.key, "name": self.name, "version": "1.0.0", "resources": resources, "catalogs": [
            {"type": "album", "id": "albums", "name": "Albums", "extra": [{"name": "search"}, {"name": "skip"}]},
            {"type": "song", "id": "songs", "name": "Songs", "extra": [{"name": "search", "isRequired": true}]}]})
    }

    fn song(&self, disc: &Disc, track: &Track) -> Value {
        json!({"id": track.id, "type": "song", "name": track.name, "artist": track.artist, "artistId": track.artist, "album": disc.name, "duration": track.seconds,
            "isrc": track.isrc, "explicit": track.explicit, "poster": (disc.art && disc.song_art).then(|| format!("{}.png", disc.id)), "quality": if self.lossless { json!({"codec": "flac"}) } else { json!({"codec": "mp3", "bitrate": 128}) }})
    }

    fn album(&self, disc: &Disc) -> Value {
        json!({"id": disc.id, "type": "album", "name": disc.name, "artist": disc.artist, "artistId": disc.artist, "year": disc.year, "poster": disc.art.then(|| format!("{}.png", disc.id))})
    }

    fn answer(&self, path: &str) -> Option<Value> {
        let (path, extra) = path.strip_suffix(".json")?.split_once('/').unwrap_or((path, ""));
        let given: HashMap<&str, &str> = extra.rsplit('/').next().unwrap_or_default().split('&').filter_map(|pair| pair.split_once('=')).collect();
        let skip: usize = given.get("skip").and_then(|skip| skip.parse().ok()).unwrap_or_default();
        let discs = self.discs.read().unwrap();
        Some(match path {
            "manifest" => self.manifest(),
            "catalog" if extra.starts_with("album/albums") => {
                let found = discs.iter().filter(|disc| given.get("search").is_none_or(|query| finds(query, &format!("{} {}", disc.artist, disc.name))));
                json!({"metas": found.skip(skip).take(30).map(|disc| self.album(disc)).collect::<Vec<_>>()})
            }
            "catalog" if extra.starts_with("song/songs") => {
                let query = given.get("search")?;
                let found = discs.iter().flat_map(|disc| disc.songs.iter().map(move |track| (disc, track)))
                    .filter(|(disc, track)| finds(query, &format!("{} {}", track.artist.as_deref().unwrap_or(&disc.artist), track.name)));
                json!({"metas": found.take(30).map(|(disc, track)| self.song(disc, track)).collect::<Vec<_>>()})
            }
            "meta" if extra.starts_with("artist/") => {
                let name = extra.strip_prefix("artist/")?;
                let theirs: Vec<&Disc> = discs.iter().filter(|disc| disc.artist == name).collect();
                json!({"meta": {"name": name, "songs": theirs.iter().flat_map(|disc| disc.songs.iter().map(|track| self.song(disc, track))).collect::<Vec<_>>(),
                    "albums": theirs.iter().map(|disc| self.album(disc)).collect::<Vec<_>>()}})
            }
            "meta" => {
                let id = extra.strip_prefix("album/")?;
                let disc = discs.iter().find(|disc| disc.id == id)?;
                json!({"meta": {"name": disc.name, "artist": disc.artist, "artistId": disc.artist, "year": disc.year, "poster": disc.art.then(|| format!("{}.png", disc.id)),
                    "songs": disc.songs.iter().map(|track| self.song(disc, track)).collect::<Vec<_>>()}})
            }
            "stream" => json!({"streams": [{"url": format!("audio/{}.wav", extra.strip_prefix("song/")?)}]}),
            _ => return None,
        })
    }

    async fn serve(self) -> Result<(u16, tokio::task::JoinHandle<()>)> {
        let stand = self.clone();
        let answer = move |At(path): At<String>, headers: HeaderMap| {
            let stand = stand.clone();
            async move {
                stand.asked.fetch_add(1, Ordering::Relaxed);
                if headers.contains_key("x-mint-priority") { stand.background.fetch_add(1, Ordering::Relaxed); }
                let slow = stand.slow.load(Ordering::Relaxed);
                if slow > 0 && path.starts_with("meta/") { tokio::time::sleep(Duration::from_millis(slow)).await; }
                if stand.failing.read().unwrap().iter().any(|id| path == format!("meta/album/{id}.json")) { return StatusCode::INTERNAL_SERVER_ERROR.into_response(); }
                if path.ends_with(".png") { return ([(header::CONTENT_TYPE, "image/png")], PNG.to_vec()).into_response(); }
                match stand.answer(&path) { Some(body) => Json(body).into_response(), None => StatusCode::NOT_FOUND.into_response() }
            }
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let port = listener.local_addr()?.port();
        let app = Router::new().route("/{*path}", get(answer));
        Ok((port, tokio::spawn(async move { axum::serve(listener, app).await.unwrap() })))
    }

    async fn add(&self, db: &PgPool, port: u16) -> Result<()> {
        sqlx::query("INSERT INTO plugins(key,url,manifest,private) VALUES($1,$2,$3,true)")
            .bind(self.key).bind(format!("http://127.0.0.1:{port}/manifest.json")).bind(self.manifest()).execute(db).await?;
        Ok(())
    }
}

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0\x1f\x15\xc4\x89\0\0\0\0IEND\xaeB`\x82";

fn track(id: &str, name: &str, artist: &str, seconds: i32) -> Track {
    Track { id: id.into(), name: name.into(), artist: Some(artist.into()), seconds: Some(seconds), isrc: None, explicit: None }
}

const TEN: [(&str, i32); 10] = [
    ("Night Bus", 201), ("Small Hours", 187), ("Harbour Lights", 240), ("Paper Moon", 199), ("Lanterns", 305),
    ("Tidewater", 222), ("Slow Train", 260), ("Glass House", 214), ("Northern", 233), ("Last Call", 276),
];

fn disc(id: &str, name: &str, artist: &str, songs: &[(&str, i32)]) -> Disc {
    let songs = songs.iter().enumerate().map(|(at, (title, seconds))| track(&format!("{id}-{at}"), title, artist, *seconds)).collect();
    Disc { id: id.into(), name: name.into(), artist: artist.into(), year: Some("2019".into()), songs, art: true, song_art: true }
}

async fn plugin(state: &State, key: &str) -> Result<Plugin> {
    enabled(state).await.into_iter().find(|plugin| plugin.key == key).context("the plugin")
}

async fn rows(db: &PgPool) -> Result<Vec<(String, String, String, Option<String>, Option<String>, bool)>> {
    Ok(sqlx::query_as("SELECT kind,item,state,described,confidence,look_at IS NOT NULL FROM plugin_links ORDER BY kind,item").fetch_all(db).await?)
}

async fn row(db: &PgPool, item: &str) -> Result<(String, Option<String>, Option<String>)> {
    Ok(sqlx::query_as("SELECT state,described,confidence FROM plugin_links WHERE item=$1").bind(item).fetch_one(db).await?)
}

/// A supplier with an album that is surely the describer's, one by another band of the same name, one whose tags
/// aren't read yet, a loose song, and the explicit version of a clean album.
fn supplier() -> Stand {
    let mut untagged = disc("f-untagged", "Glass House", "Paper Lanterns", &TEN[..4]);
    untagged.songs[2].seconds = None;
    let mut explicit = disc("f-explicit", "Tidewater", "Paper Lanterns", &[("Tidewater", 222), ("Slow Train", 260), ("Northern", 233)]);
    for song in &mut explicit.songs { song.explicit = Some(true); }
    Stand::new("org.example.files", "Files", vec![
        disc("f-night", "Night Bus", "Paper Lanterns", &TEN),
        disc("f-other", "Night Bus", "Other Band", &[("Night Bus", 199), ("Small Hours", 170), ("Lanterns", 280)]),
        untagged,
        disc("f-loose", "Downloads", "Paper Lanterns", &[("Small Hours", 187)]),
        explicit,
    ], true)
}

fn describer() -> Stand {
    let mut clean = disc("d-tide", "Tidewater", "Paper Lanterns", &[("Tidewater", 222), ("Slow Train", 260), ("Northern", 233)]);
    for song in &mut clean.songs { song.explicit = Some(false); }
    Stand::new("org.example.catalog", "Catalog", vec![disc("d-night", "Night Bus", "Paper Lanterns", &TEN), disc("d-live", "Night Bus (Live)", "Paper Lanterns", &TEN), clean], false).describing()
}

struct World { state: State, db: PgPool, files: Stand, catalog: Stand, port: u16, _scratch: crate::analysis_read::tests::Scratch, _postgres: crate::analysis_read::tests::Postgres, _plugins: Vec<tokio::task::JoinHandle<()>>, _server: crate::analysis_read::tests::Server }

impl World {
    async fn new(files: Stand, catalog: Stand) -> Result<Self> {
        let (scratch, postgres, db) = isolated_database().await?;
        members(&db).await?;
        let state = state(db.clone(), &scratch.0);
        let (files_port, one) = files.clone().serve().await?;
        let (catalog_port, two) = catalog.clone().serve().await?;
        files.add(&db, files_port).await?;
        catalog.add(&db, catalog_port).await?;
        sqlx::query("INSERT INTO source_places(source,place,described_by) VALUES($1,1,$2)").bind(files.key).bind(catalog.key).execute(&db).await?;
        let (server, port) = serve(state.clone()).await?;
        Ok(Self { state, db, files, catalog, port, _scratch: scratch, _postgres: postgres, _plugins: vec![one, two], _server: server })
    }

    async fn link(&self, pace: &Pace) -> Result<()> {
        let (files, catalog) = (plugin(&self.state, self.files.key).await?, plugin(&self.state, self.catalog.key).await?);
        link_supplier(&self.state, &files, &Describer::Plugin(Box::new(catalog)), pace).await;
        Ok(())
    }

    async fn id(&self, kind: &str, key: &str, raw: &str) -> Result<String> { Ok(plugin(&self.state, key).await?.id(kind, raw)) }
}

fn quick() -> Pace { Pace::new(Duration::ZERO, 10_000) }

#[tokio::test]
async fn a_supplier_is_described_album_by_album_and_only_where_it_surely_fits() -> Result<()> {
    let world = World::new(supplier(), describer()).await?;
    let pace = quick();
    world.link(&pace).await?;
    let (files, catalog) = (world.files.key, world.catalog.key);
    let night = world.id("album", files, "f-night").await?;
    let (state, described, confidence) = row(&world.db, &night).await?;
    ensure!(state == "auto" && described == Some(world.id("album", catalog, "d-night").await?) && confidence.as_deref() == Some("sure"), "the studio album, not the live one: {:?}", rows(&world.db).await?);
    for at in 0..10 {
        let (state, described, _) = row(&world.db, &world.id("song", files, &format!("f-night-{at}")).await?).await?;
        ensure!(state == "auto" && described == Some(world.id("song", catalog, &format!("d-night-{at}")).await?), "song {at}");
    }
    // The same name by another band, files without lengths, and an explicit file for a clean song stay as they are.
    ensure!(row(&world.db, &world.id("album", files, "f-other").await?).await?.0 == "none");
    let untagged = world.id("album", files, "f-untagged").await?;
    let soon: bool = sqlx::query_scalar("SELECT look_at<now()+interval '2 hours' AND fingerprint IS NULL FROM plugin_links WHERE item=$1").bind(&untagged).fetch_one(&world.db).await?;
    ensure!(soon, "files whose tags aren't read yet are looked at again within the hour");
    ensure!(row(&world.db, &world.id("album", files, "f-explicit").await?).await?.0 == "none", "an explicit file never stands for a clean song");
    // A loose song without its album is only a suggestion: a single or a compilation has another cover.
    let loose = world.id("song", files, "f-loose-0").await?;
    let (state, described, _) = row(&world.db, &loose).await?;
    ensure!(state == "unsure" && described == Some(world.id("song", catalog, "d-night-1").await?), "{state}");
    // The artist follows from the songs.
    let artist = world.id("artist", files, "Paper Lanterns").await?;
    let (state, described, _) = row(&world.db, &artist).await?;
    ensure!(state == "auto" && described.as_deref() == Some(world.id("artist", catalog, "Paper Lanterns").await?.as_str()), "{state} {described:?}");

    // Nothing is due, so the describer isn't asked again.
    let before = pace.asked(catalog);
    world.link(&pace).await?;
    ensure!(pace.asked(catalog) == before, "{} more", pace.asked(catalog) - before);
    // Files whose tags can't be read for a day are left as they are, and the rest of their album is matched.
    sqlx::query("UPDATE plugin_links SET checked_at=now()-interval '2 days',look_at=now() WHERE item=$1").bind(&untagged).execute(&world.db).await?;
    world.link(&pace).await?;
    let decided: Option<String> = sqlx::query_scalar("SELECT fingerprint FROM plugin_links WHERE item=$1 AND state='none'").bind(&untagged).fetch_one(&world.db).await?;
    ensure!(decided.is_some(), "decided, without the file that has no length");

    // What an administrator undoes is never linked again by itself, also when the files change.
    let id: Uuid = sqlx::query_scalar("SELECT id FROM plugin_links WHERE item=$1").bind(&night).fetch_one(&world.db).await?;
    let (status, undone) = ask(world.port, Some("root"), "DELETE", &format!("/api/admin/plugin-links/{id}"), None).await?;
    ensure!(status == 200 && undone["link"]["state"] == "none" && undone["link"]["refused"] == 1, "{undone}");
    let songs: i64 = sqlx::query_scalar("SELECT count(*) FROM plugin_links WHERE kind='song' AND state='auto'").fetch_one(&world.db).await?;
    ensure!(songs == 0, "its songs go with it");
    sqlx::query("UPDATE plugin_links SET fingerprint='changed',look_at=now()").execute(&world.db).await?;
    world.link(&pace).await?;
    let (state, described, _) = row(&world.db, &night).await?;
    ensure!(state != "auto" || described != Some(world.id("album", catalog, "d-night").await?), "{state} {described:?}");

    // By hand, then, and the job leaves that alone.
    let (status, linked) = ask(world.port, Some("root"), "POST", "/api/admin/plugin-links", Some(json!({"item": night, "described": world.id("album", catalog, "d-night").await?}))).await?;
    ensure!(status == 200 && linked["link"]["state"] == "manual" && linked["link"]["madeBy"] == "root" && linked["link"]["refused"] == 0, "{linked}");
    ensure!(linked["link"]["evidence"].as_array().is_some_and(|clues| clues.iter().any(|clue| clue["clue"] == "tracks" && clue["matched"] == 10)), "{linked}");
    sqlx::query("UPDATE plugin_links SET fingerprint='changed',look_at=now()").execute(&world.db).await?;
    world.link(&pace).await?;
    ensure!(row(&world.db, &night).await?.0 == "manual");
    let songs: i64 = sqlx::query_scalar("SELECT count(*) FROM plugin_links WHERE kind='song' AND state='manual'").fetch_one(&world.db).await?;
    ensure!(songs == 10, "{songs}");
    // Undone again, the songs linked by hand with it go too.
    let (status, _) = ask(world.port, Some("root"), "DELETE", &format!("/api/admin/plugin-links/{id}"), None).await?;
    let songs: i64 = sqlx::query_scalar("SELECT count(*) FROM plugin_links WHERE kind='song' AND about->>'albumId'=$1").bind(world.id("album", catalog, "d-night").await?).fetch_one(&world.db).await?;
    ensure!(status == 200 && songs == 0, "{songs} songs still linked");
    ensure!(ask(world.port, Some("ada"), "GET", "/api/admin/plugin-links", None).await?.0 == 403, "only administrators");
    Ok(())
}

#[tokio::test]
async fn members_see_one_song_whichever_plugin_has_the_file() -> Result<()> {
    let world = World::new(supplier(), describer()).await?;
    world.link(&quick()).await?;
    let (files, catalog) = (world.files.key, world.catalog.key);
    let (song, described) = (world.id("song", files, "f-night-2").await?, world.id("song", catalog, "d-night-2").await?);

    // In search the file shows as the described song, once, with the supplier's file named.
    let (_, found) = ask(world.port, Some("ada"), "GET", "/api/plugins/search?q=harbour%20lights&kind=song", None).await?;
    let rows: Vec<&Value> = found["results"].as_array().context("results")?.iter().filter(|row| row["provider_id"] == described.as_str()).collect();
    ensure!(rows.len() == 1 && rows[0]["described_by"] == "Catalog", "{found}");
    ensure!(rows[0]["also"] == json!([{"source": files, "name": "Files", "quality": {"codec": "flac", "lossless": true}}]), "{found}");
    ensure!(!found.to_string().contains(&song), "{found}");

    // The supplier's album opens as the described one, with its own file that isn't on it at the end.
    let album = world.id("album", files, "f-night").await?;
    let (status, page) = ask(world.port, Some("ada"), "GET", &format!("/api/music/catalog/ytmusic/album/{album}"), None).await?;
    ensure!(status == 200 && page["browse_id"] == album.as_str() && page["described"]["id"] == world.id("album", catalog, "d-night").await?.as_str(), "{page}");
    let tracks = page["tracks"].as_array().context("tracks")?;
    ensure!(tracks.len() == 10 && tracks[2]["video_id"] == described.as_str() && tracks[2]["also"][0]["name"] == "Files", "{page}");
    ensure!(page["folder"] == json!([]), "every file is on the album: {page}");
    // The describer's own album page says the same, and so does its artist.
    let (_, own) = ask(world.port, Some("ada"), "GET", &format!("/api/music/catalog/ytmusic/album/{}", world.id("album", catalog, "d-night").await?), None).await?;
    ensure!(own["also"][0]["name"] == "Files" && own["tracks"][0]["also"][0]["quality"]["lossless"] == true, "{own}");
    let artist = world.id("artist", files, "Paper Lanterns").await?;
    let (status, page) = ask(world.port, Some("ada"), "GET", &format!("/api/music/catalog/ytmusic/artist/{artist}"), None).await?;
    ensure!(status == 200 && page["browse_id"] == artist.as_str() && page["described"]["by"] == "Catalog", "{page}");

    // Administrators see why.
    let (_, list) = ask(world.port, Some("root"), "GET", "/api/admin/plugin-links?kind=album&state=auto", None).await?;
    let first = &list["links"][0];
    ensure!(list["links"].as_array().is_some_and(|links| links.len() == 1) && first["item"]["title"] == "Night Bus" && first["described"]["title"] == "Night Bus", "{list}");
    ensure!(list["pairs"][0]["describer"]["name"] == "Catalog" && list["pairs"][0]["counts"]["auto"].as_i64() > Some(10) && list["describers"].as_array().is_some_and(|all| all.iter().any(|one| one["name"] == "Catalog")), "{list}");
    let (_, candidates) = ask(world.port, Some("root"), "GET", &format!("/api/admin/plugin-links/candidates?item={album}"), None).await?;
    ensure!(candidates["candidates"][0]["confidence"] == "sure" && candidates["candidates"][1]["confidence"].is_null(), "the live album doesn't fit: {candidates}");
    // A folder linked by hand to an album that few of its files fit is that album; its other files are apart.
    let other = world.id("album", files, "f-other").await?;
    let (status, _) = ask(world.port, Some("root"), "POST", "/api/admin/plugin-links", Some(json!({"item": other, "described": world.id("album", catalog, "d-night").await?}))).await?;
    ensure!(status == 200);
    let (status, page) = ask(world.port, Some("ada"), "GET", &format!("/api/music/catalog/ytmusic/album/{other}"), None).await?;
    let (tracks, folder) = (page["tracks"].as_array().context("tracks")?, page["folder"].as_array().context("folder")?);
    let mut own = Vec::new();
    for at in 0..3 { own.push(world.id("song", files, &format!("f-other-{at}")).await?); }
    ensure!(status == 200 && tracks.len() == 10 && tracks.iter().all(|track| !own.iter().any(|id| track["video_id"] == id.as_str())), "only the album's songs: {page}");
    ensure!(!folder.is_empty() && folder.len() <= 3 && folder[0]["position"] == 1 && folder.iter().all(|song| own.iter().any(|id| song["video_id"] == id.as_str())), "{page}");

    // A member who hears only clean songs never gets a file that may be explicit through a link.
    sqlx::query("UPDATE plugin_links SET single=true WHERE item=$1").bind(&song).execute(&world.db).await?;
    sqlx::query("UPDATE users SET clean_only=true WHERE name='ada'").execute(&world.db).await?;
    let (_, found) = ask(world.port, Some("ada"), "GET", "/api/plugins/search?q=harbour%20lights&kind=song", None).await?;
    ensure!(found["results"].as_array().is_some_and(|rows| rows.iter().any(|row| row["provider_id"] == song.as_str() && row["also"].is_null())), "{found}");
    // Nor does the album say so where none of its linked songs is surely clean.
    let night = world.id("album", catalog, "d-night").await?;
    let page = || async { Ok::<_, anyhow::Error>(ask(world.port, Some("ada"), "GET", &format!("/api/music/catalog/ytmusic/album/{night}"), None).await?.1) };
    let singles: Vec<String> = sqlx::query_scalar("UPDATE plugin_links SET single=false WHERE kind='song' AND single AND about->>'albumId'=$1 RETURNING id::text").bind(&night).fetch_all(&world.db).await?;
    ensure!(page().await?["also"][0]["name"] == "Files", "a clean file");
    sqlx::query("UPDATE plugin_links SET about=about||'{\"explicit\":true}' WHERE kind='song' AND about->>'albumId'=$1").bind(&night).execute(&world.db).await?;
    let own = page().await?;
    ensure!(own["also"] == json!([]), "{own}");
    // Nor does search show the file as the explicit song, nor play it for the explicit song.
    let (_, found) = ask(world.port, Some("ada"), "GET", "/api/plugins/search?q=harbour%20lights&kind=song", None).await?;
    ensure!(found["results"].as_array().is_some_and(|rows| rows.iter().any(|row| row["provider_id"] == song.as_str()) && rows.iter().all(|row| row["described_by"].is_null())), "{found}");
    let ada: Uuid = sqlx::query_scalar("SELECT id FROM users WHERE name='ada'").fetch_one(&world.db).await?;
    ensure!(mixed::stand_in(&world.state, ada, &described).await.is_none());
    sqlx::query("UPDATE plugin_links SET about=about-'explicit', single=(id::text=ANY($2)) WHERE kind='song' AND about->>'albumId'=$1").bind(&night).bind(&singles).execute(&world.db).await?;
    sqlx::query("UPDATE users SET clean_only=false WHERE name='ada'").execute(&world.db).await?;

    // Nobody describes it any more: everything is as before.
    let (status, _) = ask(world.port, Some("root"), "PUT", "/api/admin/plugin-links/pairs", Some(json!({"supplier": files, "describedBy": ""}))).await?;
    ensure!(status == 200);
    let (_, found) = ask(world.port, Some("ada"), "GET", "/api/plugins/search?q=small%20hours&kind=song", None).await?;
    ensure!(found["results"].as_array().is_some_and(|rows| rows.iter().all(|row| row["described_by"].is_null() && row["also"].is_null())), "{found}");
    let (status, _) = ask(world.port, Some("root"), "PUT", "/api/admin/plugin-links/pairs", Some(json!({"supplier": files, "describedBy": files}))).await?;
    ensure!(status == 422, "a source never describes itself");
    Ok(())
}

#[tokio::test]
async fn a_linked_supplier_offers_its_file_without_searching_but_still_only_the_very_recording() -> Result<()> {
    let world = World::new(supplier(), describer()).await?;
    world.link(&quick()).await?;
    let (files, catalog) = (plugin(&world.state, world.files.key).await?, plugin(&world.state, world.catalog.key).await?);
    let wanted = |title: &str, seconds: i32, explicit: Option<bool>| mint_pipeline_index::acquisition::offers::Wanted {
        track: Uuid::new_v4().to_string(), source: catalog.key.clone(), item: "d-night-2".into(), quality: Default::default(), explicit,
        song: mint_pipeline_index::acquisition::import_resolution::ImportMetadata { title: title.into(), artists: vec!["Paper Lanterns".into()], album: Some("Night Bus".into()), duration_ms: Some(seconds * 1000), isrc: None },
    };
    let linked = mixed::suppliers_of(&world.state, &catalog.key, "d-night-2").await;
    ensure!(linked.get(&files.key).map(String::as_str) == Some("f-night-2"), "{linked:?}");
    let before = world.files.asked.load(Ordering::Relaxed);
    let heard = files.offer(&world.db, &wanted("Harbour Lights", 240, None), Some("f-night-2"), Default::default()).await;
    ensure!(matches!(&heard, crate::sources::Heard::Yes(hit) if hit.item == "f-night-2"), "{heard:?}");
    ensure!(world.files.asked.load(Ordering::Relaxed) == before + 1, "only the stream was asked for, nothing was searched");
    // A link that turns out wrong for what is wanted counts for nothing.
    let heard = files.offer(&world.db, &wanted("Harbour Lights (Live)", 240, None), Some("f-night-2"), Default::default()).await;
    ensure!(heard == crate::sources::Heard::No, "{heard:?}");
    Ok(())
}

/// The catalog as a describer: its search and album pages, with ids of its own.
async fn catalog_stand(albums: Vec<Disc>, asked: Arc<AtomicUsize>, background: Arc<AtomicUsize>) -> Result<(Url, tokio::task::JoinHandle<()>)> {
    let albums = Arc::new(albums);
    let (search, album) = (albums.clone(), albums);
    let count = move |headers: &HeaderMap, asked: &AtomicUsize, background: &AtomicUsize| {
        asked.fetch_add(1, Ordering::Relaxed);
        if headers.get("x-mint-background").is_some_and(|value| value == "1") { background.fetch_add(1, Ordering::Relaxed); }
    };
    let (one, two) = ((asked.clone(), background.clone()), (asked, background));
    let app = Router::new()
        .route("/v1/search", get(move |RawQuery(query): RawQuery, headers: HeaderMap| {
            let (search, (asked, background)) = (search.clone(), one.clone());
            async move {
                count(&headers, &asked, &background);
                let given: HashMap<String, String> = url::form_urlencoded::parse(query.unwrap_or_default().as_bytes()).into_owned().collect();
                let rows: Vec<Value> = search.iter().filter(|disc| finds(&given["q"], &format!("{} {}", disc.artist, disc.name))).map(|disc| json!({
                    "key": format!("ytmusic:global:album:{}", disc.id), "source": "ytmusic", "kind": "album", "provider_id": disc.id, "title": disc.name, "artist": disc.artist, "album": null,
                    "artist_ids": ["UCpaperlanterns"], "thumbnail_url": "https://lh3.googleusercontent.com/cover"})).collect();
                Json(json!({"source_scope": "ytmusic", "has_more": false, "results": rows}))
            }
        }))
        .route("/v1/ytmusic/albums/{id}", get(move |At(id): At<String>, headers: HeaderMap| {
            let (album, (asked, background)) = (album.clone(), two.clone());
            async move {
                count(&headers, &asked, &background);
                let Some(disc) = album.iter().find(|disc| disc.id == id) else { return StatusCode::NOT_FOUND.into_response() };
                Json(json!({"source": "ytmusic", "browse_id": disc.id, "title": disc.name, "artist": disc.artist, "artist_ids": ["UCpaperlanterns"], "year": disc.year, "complete": true,
                    "thumbnail_url": "https://lh3.googleusercontent.com/cover", "tracks": disc.songs.iter().enumerate().map(|(at, track)| json!({"position": at + 1, "title": track.name,
                    "video_id": format!("{:0>11}", track.id.replace('-', "")), "duration_seconds": track.seconds, "artist": track.artist, "explicit": track.explicit == Some(true)})).collect::<Vec<_>>()})).into_response()
            }
        }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let url = Url::parse(&format!("http://{}", listener.local_addr()?))?;
    Ok((url, tokio::spawn(async move { axum::serve(listener, app).await.unwrap() })))
}

#[tokio::test]
async fn mints_catalog_describes_in_the_background_and_politely() -> Result<()> {
    let (scratch, _postgres, db) = isolated_database().await?;
    let state = state(db.clone(), &scratch.0);
    let files = supplier();
    let (port, _files) = files.clone().serve().await?;
    files.add(&db, port).await?;
    let (asked, background) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let catalog = vec![disc("MPREb_night", "Night Bus", "Paper Lanterns", &TEN), disc("MPREb_live", "Night Bus (Live)", "Paper Lanterns", &TEN)];
    let (origin, _catalog) = catalog_stand(catalog, asked.clone(), background.clone()).await?;
    let describer = Describer::Catalog { key: "program:music".into(), name: "Music".into(), origin };
    let supplier = plugin(&state, files.key).await?;
    // Two questions a second at most: the round takes at least as long as its questions apart.
    let pace = Pace::new(Duration::from_millis(300), 1000);
    let begun = tokio::time::Instant::now();
    link_supplier(&state, &supplier, &describer, &pace).await;
    let questions = asked.load(Ordering::Relaxed);
    ensure!(questions as u64 == pace.asked("program:music") && background.load(Ordering::Relaxed) == questions, "every question is marked as one nobody waits for");
    ensure!(begun.elapsed() >= Duration::from_millis(300) * (questions as u32 - 1), "{:?} for {questions}", begun.elapsed());
    ensure!(files.background.load(Ordering::Relaxed) == 0, "a plugin on the web gets no such mark, only programs next to Mint");
    let night = supplier.id("album", "f-night");
    let (state_, described, confidence): (String, Option<String>, Option<String>) = sqlx::query_as("SELECT state,described,confidence FROM plugin_links WHERE item=$1").bind(&night).fetch_one(&db).await?;
    ensure!(state_ == "auto" && described.as_deref() == Some("MPREb_night") && confidence.as_deref() == Some("sure"), "{state_} {described:?}");
    let about: Value = sqlx::query_scalar("SELECT about FROM plugin_links WHERE item=$1").bind(supplier.id("song", "f-night-0")).fetch_one(&db).await?;
    ensure!(about["albumId"] == "MPREb_night" && about["poster"] == "https://lh3.googleusercontent.com/cover" && about["artistIds"] == json!(["UCpaperlanterns"]) && about["explicit"] == false, "{about}");

    // A describer that fails is left alone for a while; one that had enough for today too.
    let tired = Pace::new(Duration::ZERO, 1);
    sqlx::query("UPDATE plugin_links SET look_at=now(),fingerprint=NULL").execute(&db).await?;
    let before = asked.load(Ordering::Relaxed);
    link_supplier(&state, &supplier, &describer, &tired).await;
    ensure!(asked.load(Ordering::Relaxed) == before + 1, "one question a day");
    let gone = Describer::Catalog { key: "program:gone".into(), name: "Gone".into(), origin: Url::parse("http://127.0.0.1:9")? };
    let resting = quick();
    link_supplier(&state, &supplier, &gone, &resting).await;
    link_supplier(&state, &supplier, &gone, &resting).await;
    ensure!(resting.asked("program:gone") == 1, "after an error it rests");
    Ok(())
}

/// A big library: how long it takes and how often the describer is asked.
#[tokio::test]
async fn a_library_of_five_thousand_files_is_linked_in_few_questions() -> Result<()> {
    let (scratch, _postgres, db) = isolated_database().await?;
    let state = state(db.clone(), &scratch.0);
    let discs = |prefix: &str| (0..500).map(|n| {
        let songs: Vec<(String, i32)> = (0..10).map(|at| (format!("Song {n} {at}"), 150 + (n * 7 + at * 13) % 200)).collect();
        let songs: Vec<(&str, i32)> = songs.iter().map(|(title, seconds)| (title.as_str(), *seconds)).collect();
        disc(&format!("{prefix}{n}"), &format!("Album {n}"), &format!("Band {}", n / 5), &songs)
    }).collect::<Vec<_>>();
    let files = Stand::new("org.example.files", "Files", discs("f"), true);
    let catalog = Stand::new("org.example.catalog", "Catalog", discs("d"), false).describing();
    let (files_port, _one) = files.clone().serve().await?;
    let (catalog_port, _two) = catalog.clone().serve().await?;
    files.add(&db, files_port).await?;
    catalog.add(&db, catalog_port).await?;
    let (supplier, describer) = (plugin(&state, files.key).await?, Describer::Plugin(Box::new(plugin(&state, catalog.key).await?)));

    // A day's questions are used up first.
    let day = Pace::new(Duration::ZERO, 600);
    let begun = tokio::time::Instant::now();
    link_supplier(&state, &supplier, &describer, &day).await;
    let (first, asked) = (begun.elapsed(), catalog.asked.load(Ordering::Relaxed));
    ensure!(day.asked(catalog.key) == 600 && asked <= 600, "{asked}");
    let linked: i64 = sqlx::query_scalar("SELECT count(*) FROM plugin_links WHERE kind='album' AND state='auto'").fetch_one(&db).await?;
    ensure!(linked >= 299, "{linked}");
    // The next day the rest.
    let next = quick();
    let begun = tokio::time::Instant::now();
    link_supplier(&state, &supplier, &describer, &next).await;
    let second = begun.elapsed();
    let (albums, songs, artists): (i64, i64, i64) = sqlx::query_as(
        "SELECT count(*) FILTER (WHERE kind='album'),count(*) FILTER (WHERE kind='song'),count(*) FILTER (WHERE kind='artist') FROM plugin_links WHERE state='auto' AND confidence='sure'",
    ).fetch_one(&db).await?;
    let total = catalog.asked.load(Ordering::Relaxed);
    println!("5,000 files: {first:?} for the first 600 questions, {second:?} for the rest; {total} questions to the describer, {} to the supplier", files.asked.load(Ordering::Relaxed));
    ensure!(albums == 500 && songs == 5000 && artists == 100, "{albums} {songs} {artists}");
    ensure!(total <= 1000 + 1, "one search and one album a folder: {total}");
    // Once linked, a round asks the describer nothing, and the supplier only for its shelves.
    let (quiet, before) = (quick(), files.asked.load(Ordering::Relaxed));
    link_supplier(&state, &supplier, &describer, &quiet).await;
    let shelves = files.asked.load(Ordering::Relaxed) - before;
    ensure!(quiet.asked(catalog.key) == 0 && shelves <= 500 / 30 + 2, "{shelves} questions to the supplier");
    Ok(())
}

#[tokio::test]
async fn a_saved_song_keeps_its_own_data_and_the_link_is_a_layer_over_it() -> Result<()> {
    let world = World::new(supplier(), describer()).await?;
    world.link(&quick()).await?;
    let (files, catalog) = (world.files.key, world.catalog.key);
    let (song, described) = (world.id("song", files, "f-night-2").await?, world.id("song", catalog, "d-night-2").await?);
    // Playing the described song where its own source can't send it takes the supplier's file.
    let picked = mixed::stand_in(&world.state, crate::analysis_read::tests::uuid(1), &described).await.context("a stand-in")?;
    ensure!(picked.id() == song);
    let mut tx = world.db.begin().await?;
    let accepted = songs::admit(&mut tx, crate::analysis_read::tests::uuid(1), &picked).await.map_err(|_| anyhow::anyhow!("refused"))?;
    tx.commit().await?;
    let track = accepted.track_id;
    let (title, artwork): (String, Option<String>) = sqlx::query_as("SELECT title,artwork_url FROM tracks WHERE id=$1").bind(track).fetch_one(&world.db).await?;
    ensure!(title == "Harbour Lights" && artwork.as_deref().is_some_and(|url| url.ends_with("/f-night.png")), "its own title and cover: {title} {artwork:?}");
    // Here the stand-in describer plays Mint's catalog, whose song ids lyrics and credits can use.
    let video_of = |catalog: &'static str| { let (db, state) = (world.db.clone(), world.state.clone()); async move {
        let counting = mixed::counting_with(&state, Some(catalog.to_owned())).await;
        Ok::<Option<String>, anyhow::Error>(sqlx::query_scalar(&format!("SELECT {} FROM tracks t WHERE t.id=$1", mixed::video(&counting))).bind(track).fetch_one(&db).await?)
    } };
    let counting = mixed::counting_with(&world.state, Some(catalog.to_owned())).await;
    let (video, layer): (Option<String>, Option<Value>) = sqlx::query_as(&format!("SELECT {},{} FROM tracks t WHERE t.id=$1", mixed::video(&counting), mixed::layer(&counting))).bind(track).fetch_one(&world.db).await?;
    ensure!(video.as_deref() == Some(described.as_str()), "lyrics and credits ask for the described song: {video:?}");
    ensure!(video_of("program:music").await?.is_none(), "another source's song ids aren't the catalog's");
    // A link counts only while its supplier is described by the same source.
    ensure!(ask(world.port, Some("root"), "PUT", "/api/admin/plugin-links/pairs", Some(json!({"supplier": files, "describedBy": ""}))).await?.0 == 200);
    ensure!(video_of(catalog).await?.is_none() && mixed::suppliers_of(&world.state, catalog, "d-night-2").await.is_empty());
    ensure!(ask(world.port, Some("root"), "PUT", "/api/admin/plugin-links/pairs", Some(json!({"supplier": files, "describedBy": catalog}))).await?.0 == 200);
    let layer = layer.context("the layer")?;
    let (details, also) = mixed::details(&world.state, crate::analysis_read::tests::uuid(1), Some(layer.clone()), video.clone()).await;
    ensure!(details["name"] == "Catalog" && details.get("by").is_none() && also[0]["name"] == "Files", "{details} {also}");
    ensure!(layer["id"] == described.as_str() && layer["albumId"] == world.id("album", catalog, "d-night").await?.as_str() && layer["artistIds"][0] == world.id("artist", catalog, "Paper Lanterns").await?.as_str(), "{layer}");
    // On the described album the song is in the library once, whichever source has its file.
    let rows = [catalog_pages::PageRow { video_id: Some(&described), title: "Harbour Lights", artist: Some("Paper Lanterns"), album: Some("Night Bus"), explicit: false }];
    let found = catalog_pages::library_refs(&world.db, crate::analysis_read::tests::uuid(1), &rows).await?;
    ensure!(found[0].as_ref().is_some_and(|found| found.track_id == track), "{found:?}");
    // Links from the library lead to the described album and artist.
    ensure!(page_of(&world.state, "Night Bus", Some("Paper Lanterns")).await == Some(world.id("album", catalog, "d-night").await?));
    ensure!(page_of(&world.state, "Paper Lanterns", None).await == Some(world.id("artist", catalog, "Paper Lanterns").await?));
    // The artist of a saved song is the one that describes it, also before the supplier's artist is linked: its page,
    // radio and "Go to artist" lead there.
    sqlx::query("UPDATE plugin_links SET about=jsonb_set(about,'{artistIds}','[\"UCpaperlanterns000000000\"]') WHERE item=$1").bind(&song).execute(&world.db).await?;
    sqlx::query("DELETE FROM plugin_links WHERE kind='artist'").execute(&world.db).await?;
    let (status, artist) = ask(world.port, Some("ada"), "GET", "/api/music/library/artist-link?name=paper%20lanterns", None).await?;
    ensure!(status == 200 && artist["browseId"] == "UCpaperlanterns000000000", "{status} {artist}");
    // Undone, the song is just the supplier's again; it is still in the library, and what it took from the link goes.
    let (link, poster): (Uuid, String) = sqlx::query_as("SELECT id,about->>'poster' FROM plugin_links WHERE item=$1").bind(&song).fetch_one(&world.db).await?;
    sqlx::query("UPDATE tracks SET artwork_url=$2 WHERE id=$1").bind(track).bind(&poster).execute(&world.db).await?;
    sqlx::query("INSERT INTO track_lyrics(track_id,lyrics,words,retry_at) VALUES($1,'Somebody else''s words',to_tsvector('simple','words'),now())").bind(track).execute(&world.db).await?;
    ensure!(ask(world.port, Some("root"), "DELETE", &format!("/api/admin/plugin-links/{link}"), None).await?.0 == 200);
    ensure!(video_of(catalog).await?.is_none());
    let (artwork, lyrics): (Option<String>, i64) = sqlx::query_as("SELECT artwork_url,(SELECT count(*) FROM track_lyrics WHERE track_id=$1) FROM tracks WHERE id=$1").bind(track).fetch_one(&world.db).await?;
    ensure!(artwork.is_none() && lyrics == 0, "the cover and lyrics of the link: {artwork:?} {lyrics}");
    // A supplier that is gone breaks nothing: its links count for nobody, and the saved song stays.
    sqlx::query("DELETE FROM plugins WHERE key=$1").bind(files).execute(&world.db).await?;
    ensure!(mixed::stand_in(&world.state, crate::analysis_read::tests::uuid(1), &world.id("song", catalog, "d-night-3").await?).await.is_none());
    let (_, found) = ask(world.port, Some("ada"), "GET", "/api/plugins/search?q=small%20hours&kind=song", None).await?;
    ensure!(found["results"].as_array().is_some_and(|rows| rows.iter().all(|row| row["also"].is_null())), "{found}");
    ensure!(sqlx::query_scalar::<_, i64>("SELECT count(*) FROM tracks WHERE id=$1").bind(track).fetch_one(&world.db).await? == 1);
    // Administrators don't see its links any more, only how many are kept in case it comes back.
    let kept: i64 = sqlx::query_scalar("SELECT count(*) FROM plugin_links WHERE supplier=$1").bind(files).fetch_one(&world.db).await?;
    let (status, list) = ask(world.port, Some("root"), "GET", "/api/admin/plugin-links", None).await?;
    ensure!(status == 200 && list["links"] == json!([]) && list["counts"]["hidden"] == kept && kept > 0 && list["counts"]["auto"] == 0, "{list}");
    Ok(())
}

#[tokio::test]
async fn nobody_describes_a_supplier_with_proper_names_unless_it_asks() -> Result<()> {
    let world = World::new(supplier(), describer()).await?;
    let (files, catalog) = (world.files.key, world.catalog.key);
    // Only a plugin without files of its own is offered as one that describes music.
    let (_, list) = ask(world.port, Some("root"), "GET", "/api/admin/plugin-links", None).await?;
    let offered: Vec<&str> = list["describers"].as_array().context("describers")?.iter().filter_map(|one| one["source"].as_str()).collect();
    ensure!(offered == [catalog], "{list}");
    // Where nobody chose, what a supplier lists decides. Before Mint knows any of it, nobody describes it, and the job
    // reads its shelf.
    sqlx::query("UPDATE source_places SET described_by=NULL").execute(&world.db).await?;
    let supplier = plugin(&world.state, files).await?;
    ensure!(!usual(&world.db, &supplier).await && pairs(&world.state).await[0].describer.is_none());
    round(&world.state, &quick()).await;
    let known: i64 = sqlx::query_scalar("SELECT count(*) FROM plugin_items WHERE kind='album' AND plugin_id=$1").bind(supplier.id).fetch_one(&world.db).await?;
    ensure!(known == 5, "{known}");
    ensure!(!usual(&world.db, &supplier).await, "artists and covers everywhere: it describes itself");
    // One whose entries often have no cover or no artist is described by Mint's catalog, and so is one that asks for it.
    let bare = Stand::new("org.example.bare", "Bare", vec![], true);
    bare.add(&world.db, 9).await?;
    let id: Uuid = sqlx::query_scalar("SELECT id FROM plugins WHERE key=$1").bind(bare.key).fetch_one(&world.db).await?;
    for n in 0..20 {
        let poster = if n % 4 == 0 { json!(null) } else { json!("cover.png") };
        sqlx::query("INSERT INTO plugin_items(id,plugin_id,kind,item_id,data) VALUES($1,$2,'album',$3,$4)").bind(format!("bare-{n}")).bind(id).bind(n.to_string())
            .bind(json!({"name": format!("Folder {n}"), "artist": "Somebody", "poster": poster})).execute(&world.db).await?;
    }
    ensure!(usual(&world.db, &plugin(&world.state, bare.key).await?).await, "a quarter without covers");
    sqlx::query("UPDATE plugins SET manifest=manifest||'{\"describe\":true}' WHERE key=$1").bind(files).execute(&world.db).await?;
    ensure!(usual(&world.db, &plugin(&world.state, files).await?).await, "it asks for it");
    let (_, list) = ask(world.port, Some("root"), "GET", "/api/admin/plugin-links", None).await?;
    ensure!(list["pairs"].as_array().is_some_and(|pairs| pairs.iter().all(|pair| pair["describedBy"].is_null() && pair.get("usual").is_some())), "{list}");
    Ok(())
}

#[tokio::test]
async fn a_new_album_is_linked_soon_although_members_see_a_kept_list() -> Result<()> {
    let world = World::new(supplier(), describer()).await?;
    let pace = quick();
    world.link(&pace).await?;
    let songs = [("Rain Song", 211), ("Blue Hour", 198), ("Open Road", 245), ("Quiet Room", 230)];
    world.catalog.add_disc(disc("d-new", "Harbour Lights", "Paper Lanterns", &songs));
    world.files.add_disc(disc("f-new", "Harbour Lights", "Paper Lanterns", &songs));
    // Members are shown the list Mint keeps for hours.
    let files = plugin(&world.state, world.files.key).await?;
    let shelf = files.list(&world.db, &files.manifest.catalogs[0], None, 0).await.map_err(|trouble| anyhow::anyhow!(trouble.text().to_owned()))?;
    ensure!(!shelf.items.iter().any(|item| item.id == "f-new"), "the kept list");
    // The job reads the start of the shelf again when what it has is older than it may be (a second in tests).
    tokio::time::sleep(Duration::from_millis(1100)).await;
    world.link(&pace).await?;
    let (state, described, _) = row(&world.db, &world.id("album", world.files.key, "f-new").await?).await?;
    ensure!(state == "auto" && described == Some(world.id("album", world.catalog.key, "d-new").await?), "{state} {described:?}");
    Ok(())
}

#[test]
fn each_side_keeps_its_own_art_and_only_a_gap_is_filled() {
    let (file, theirs) = (Some("/api/plugins/x/picture?url=.%2Fcover.png&key=k"), Some("https://lh3.googleusercontent.com/cover"));
    // A describer without art shows the supplier's, and a bare file the describer's.
    assert_eq!(art(None, file), file);
    assert_eq!(art(None, theirs), theirs);
    // Where both have art, each keeps its own, also where the other's might be larger.
    assert_eq!(art(theirs, file), theirs);
    assert_eq!(art(file, theirs), file);
    // Neither has any: none.
    assert_eq!(art(None, None), None);
    // Empty and placeholder pictures are no art.
    assert_eq!(art(Some(""), file), file);
    assert_eq!(art(Some("  "), None), None);
    assert_eq!(art(Some("https://example.test/img/placeholder.png"), theirs), theirs);
    assert_eq!(art(Some("https://example.test/no-cover.jpg"), Some("https://example.test/default_cover.png")), None);
    assert!(real_art("https://example.test/covers/1.jpg") && !real_art("") && !real_art("https://example.test/nocover.png"));
    // A song on an album without its own picture shows its album's cover, the same side's, before its linked file's,
    // which may be another release's (a single); only where the album has none does it take its link's.
    let (song, album, single, shown) = (Some("https://example.test/song.jpg"), Some("https://example.test/album.jpg"), Some("/api/plugins/x/picture?url=single.png&key=k"), Some("https://example.test/filled.jpg"));
    assert_eq!(song_on_album_art(song, album, single, shown), song);
    assert_eq!(song_on_album_art(None, album, single, shown), album);
    assert_eq!(song_on_album_art(Some("https://example.test/placeholder.png"), album, single, shown), album);
    assert_eq!(song_on_album_art(None, None, single, shown), single);
    assert_eq!(song_on_album_art(None, None, None, shown), shown);
}

/// Albums for art: one the describer has no cover of, one the files have none of (with a file that isn't on it), one
/// both have (where the describer's songs have only the album's cover), one neither has, and one that nothing describes.
fn art_world() -> (Stand, Stand) {
    let bare = |mut disc: Disc| { disc.art = false; disc };
    let album_art_only = |mut disc: Disc| { disc.song_art = false; disc };
    let songs = |names: [&'static str; 4]| names.iter().zip([201, 187, 240, 199]).map(|(name, seconds)| (*name, seconds)).collect::<Vec<_>>();
    let (glass, both, none) = (songs(["Alpha", "Bravo", "Charlie", "Delta"]), songs(["Echo", "Foxtrot", "Golf", "Hotel"]), songs(["India", "Juliet", "Kilo", "Lima"]));
    let files = Stand::new("org.example.files", "Files", vec![
        disc("f-night", "Night Bus", "Paper Lanterns", &TEN),
        bare(disc("f-glass", "Glass House", "Paper Lanterns", &[glass.clone(), vec![("Stray Signal", 150)]].concat())),
        disc("f-both", "Both Sides", "Paper Lanterns", &both),
        bare(disc("f-none", "Nowhere", "Paper Lanterns", &none)),
        bare(disc("f-other", "Night Bus", "Other Band", &[("Night Bus", 199), ("Small Hours", 170), ("Lanterns", 280)])),
    ], true);
    let catalog = Stand::new("org.example.catalog", "Catalog", vec![
        bare(disc("d-night", "Night Bus", "Paper Lanterns", &TEN)),
        disc("d-glass", "Glass House", "Paper Lanterns", &glass),
        album_art_only(disc("d-both", "Both Sides", "Paper Lanterns", &both)),
        bare(disc("d-none", "Nowhere", "Paper Lanterns", &none)),
    ], false).describing();
    (files, catalog)
}

#[tokio::test]
async fn linked_sides_fill_each_others_missing_art_and_keep_their_own() -> Result<()> {
    let (files, catalog) = art_world();
    let world = World::new(files, catalog).await?;
    world.link(&quick()).await?;
    let (files, catalog) = (world.files.key, world.catalog.key);
    let ada = crate::analysis_read::tests::uuid(1);
    let album = |key: &'static str, id: &'static str| { let world = &world; async move {
        let id = world.id("album", key, id).await?;
        let (status, page) = ask(world.port, Some("ada"), "GET", &format!("/api/music/catalog/ytmusic/album/{id}"), None).await?;
        ensure!(status == 200, "{page}");
        Ok::<Value, anyhow::Error>(page)
    } };
    let shows = |art: &Value, name: &str| art.as_str().is_some_and(|url| url.contains(&format!("{name}.png")));
    for (item, linked) in [("f-night", "d-night"), ("f-glass", "d-glass"), ("f-both", "d-both"), ("f-none", "d-none")] {
        ensure!(row(&world.db, &world.id("album", files, item).await?).await?.1 == Some(world.id("album", catalog, linked).await?), "{item}: {:?}", rows(&world.db).await?);
    }

    // The describer has no cover: its album, songs and search results show the supplier's, from the files' folder.
    let page = album(files, "f-night").await?;
    ensure!(shows(&page["thumbnail_url"], "f-night") && page["tracks"].as_array().is_some_and(|tracks| tracks.iter().all(|track| shows(&track["thumbnail_url"], "f-night"))), "{page}");
    let own = album(catalog, "d-night").await?;
    ensure!(shows(&own["thumbnail_url"], "f-night") && shows(&own["tracks"][2]["thumbnail_url"], "f-night"), "the describer's own page too: {own}");
    let (_, found) = ask(world.port, Some("ada"), "GET", "/api/plugins/search?q=harbour%20lights&kind=song", None).await?;
    let described = world.id("song", catalog, "d-night-2").await?;
    let hit = found["results"].as_array().context("results")?.iter().find(|row| row["provider_id"] == described.as_str()).context("the described song")?.clone();
    ensure!(shows(&hit["thumbnail_url"], "f-night"), "{found}");

    // The files have no cover: they show the describer's, and so does the song once it is saved.
    let page = album(files, "f-glass").await?;
    ensure!(shows(&page["thumbnail_url"], "d-glass") && shows(&page["tracks"][0]["thumbnail_url"], "d-glass"), "{page}");
    // A file in the folder that isn't on the album isn't linked to it: it keeps having no cover, not the album's.
    let stray = page["folder"].as_array().context("folder")?.iter().find(|song| song["title"] == "Stray Signal").context("the stray file")?;
    ensure!(stray["thumbnail_url"].is_null(), "{page}");
    let file = world.id("song", files, "f-glass-1").await?;
    let arts = mixed::arts(&world.state, ada, std::slice::from_ref(&file)).await;
    ensure!(arts.get(&file).is_some_and(|url| url.contains("d-glass.png")), "{arts:?}");
    let picked = mixed::stand_in(&world.state, ada, &world.id("song", catalog, "d-glass-1").await?).await.context("a stand-in")?;
    let mut tx = world.db.begin().await?;
    let track = songs::admit(&mut tx, ada, &picked).await.map_err(|_| anyhow::anyhow!("refused"))?.track_id;
    tx.commit().await?;
    let artwork: Option<String> = sqlx::query_scalar("SELECT artwork_url FROM tracks WHERE id=$1").bind(track).fetch_one(&world.db).await?;
    ensure!(artwork.as_deref().is_some_and(|url| url.starts_with("/api/plugins/") && url.contains("d-glass.png")), "{artwork:?}");
    ensure!(crate::plugins::tests::raw_status(world.port, &format!("/api/artwork/{track}")).await? == 200, "phones and the player get the picture");
    // A song saved before it was linked gets the link's cover when the link is made.
    sqlx::query("UPDATE tracks SET artwork_url=NULL WHERE id=$1").bind(track).execute(&world.db).await?;
    sqlx::query("DELETE FROM plugin_links WHERE item=$1").bind(&file).execute(&world.db).await?;
    sqlx::query("UPDATE plugin_links SET look_at=now() WHERE item=$1").bind(world.id("album", files, "f-glass").await?).execute(&world.db).await?;
    world.link(&quick()).await?;
    let artwork: Option<String> = sqlx::query_scalar("SELECT artwork_url FROM tracks WHERE id=$1").bind(track).fetch_one(&world.db).await?;
    ensure!(artwork.as_deref().is_some_and(|url| url.contains("d-glass.png")), "{artwork:?}");
    // One that has none while its link stays, as a supplier that is off, gets it on the job's next round, so that the
    // library and the player, which only ask for a picture a song has, show it.
    sqlx::query("UPDATE tracks SET artwork_url=NULL WHERE id=$1").bind(track).execute(&world.db).await?;
    sqlx::query("UPDATE plugins SET enabled=false WHERE key=$1").bind(files).execute(&world.db).await?;
    round(&world.state, &quick()).await;
    sqlx::query("UPDATE plugins SET enabled=true WHERE key=$1").bind(files).execute(&world.db).await?;
    let artwork: Option<String> = sqlx::query_scalar("SELECT artwork_url FROM tracks WHERE id=$1").bind(track).fetch_one(&world.db).await?;
    ensure!(artwork.as_deref().is_some_and(|url| url.contains("d-glass.png")), "{artwork:?}");

    // Both have covers: each keeps its own. The describer's songs have only their album's cover, which they show, not
    // their files' (which could be another release's).
    let page = album(catalog, "d-both").await?;
    ensure!(shows(&page["thumbnail_url"], "d-both") && page["tracks"].as_array().is_some_and(|tracks| tracks.iter().all(|track| shows(&track["thumbnail_url"], "d-both"))), "{page}");
    let page = album(files, "f-both").await?;
    ensure!(shows(&page["thumbnail_url"], "d-both") && page["tracks"].as_array().is_some_and(|tracks| tracks.iter().all(|track| shows(&track["thumbnail_url"], "d-both"))), "{page}");
    let picked = mixed::stand_in(&world.state, ada, &world.id("song", catalog, "d-both-0").await?).await.context("a stand-in")?;
    let mut tx = world.db.begin().await?;
    let track = songs::admit(&mut tx, ada, &picked).await.map_err(|_| anyhow::anyhow!("refused"))?.track_id;
    tx.commit().await?;
    let artwork: Option<String> = sqlx::query_scalar("SELECT artwork_url FROM tracks WHERE id=$1").bind(track).fetch_one(&world.db).await?;
    ensure!(artwork.as_deref().is_some_and(|url| url.ends_with("f-both.png")), "the file's own cover: {artwork:?}");
    // Neither has one: none.
    let page = album(catalog, "d-none").await?;
    ensure!(page["thumbnail_url"].is_null() && page["tracks"][0]["thumbnail_url"].is_null(), "{page}");
    // What nothing describes stays as it is.
    let other = world.id("album", files, "f-other").await?;
    ensure!(row(&world.db, &other).await?.0 == "none");
    let page = album(files, "f-other").await?;
    ensure!(page["thumbnail_url"].is_null() && page["tracks"][0]["thumbnail_url"].is_null(), "{page}");
    ensure!(mixed::arts(&world.state, ada, &[other, world.id("song", files, "f-other-0").await?]).await.is_empty());
    Ok(())
}

#[tokio::test]
async fn art_neither_side_wrote_down_is_asked_for_once_in_the_background() -> Result<()> {
    let (files, catalog) = art_world();
    let world = World::new(files, catalog).await?;
    world.link(&quick()).await?;
    let (files, catalog) = (world.files.key, world.catalog.key);
    let ada = crate::analysis_read::tests::uuid(1);
    // Links made before Mint wrote down art, and a describer that now answers slowly with a cover it didn't have.
    sqlx::query("UPDATE plugin_links SET about=about-'filePoster'-'artAsked' WHERE about IS NOT NULL").execute(&world.db).await?;
    sqlx::query("UPDATE plugin_links SET about=about-'poster' WHERE about->>'albumId'=$1 OR described=$1").bind(world.id("album", catalog, "d-glass").await?).execute(&world.db).await?;
    sqlx::query("UPDATE plugins SET manifest=jsonb_set(manifest,'{version}','\"1.0.1\"') WHERE key=$1").bind(catalog).execute(&world.db).await?;
    world.catalog.slow.store(3000, Ordering::Relaxed);

    // A page with a gap doesn't wait for anybody: it shows what is known and asks in the background.
    let (file, described) = (world.id("song", files, "f-glass-1").await?, world.id("song", catalog, "d-night-1").await?);
    let begun = std::time::Instant::now();
    let arts = mixed::arts(&world.state, ada, &[file.clone(), described.clone()]).await;
    ensure!(begun.elapsed() < Duration::from_millis(1500) && !arts.contains_key(&file), "{:?} {arts:?}", begun.elapsed());
    let mut filled = false;
    for _ in 0..100 {
        let arts = mixed::arts(&world.state, ada, &[file.clone(), described.clone()]).await;
        if arts.get(&file).is_some_and(|url| url.contains("d-glass.png")) && arts.get(&described).is_some_and(|url| url.contains("f-night.png")) { filled = true; break; }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    ensure!(filled, "both sides were asked: {:?}", sqlx::query_scalar::<_, Value>("SELECT about FROM plugin_links WHERE item=$1").bind(&file).fetch_one(&world.db).await?);
    // It is written down: pages don't ask again.
    let albums = [world.id("album", catalog, "d-glass").await?, world.id("album", catalog, "d-night").await?];
    let asked: Vec<bool> = sqlx::query_scalar("SELECT about ? 'artAsked' FROM plugin_links WHERE described=ANY($1) OR about->>'albumId'=ANY($1)").bind(&albums).fetch_all(&world.db).await?;
    ensure!(!asked.is_empty() && asked.iter().all(|asked| *asked), "{asked:?}");
    let before = world.catalog.asked.load(Ordering::Relaxed);
    mixed::arts(&world.state, ada, &[file.clone(), described.clone()]).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    ensure!(world.catalog.asked.load(Ordering::Relaxed) == before, "nothing is asked again");
    Ok(())
}

#[tokio::test]
async fn an_album_the_describer_fails_to_answer_doesnt_hold_up_the_others_art() -> Result<()> {
    let (files, catalog) = art_world();
    let world = World::new(files, catalog).await?;
    world.link(&quick()).await?;
    let (files, catalog) = (world.files.key, world.catalog.key);
    let (glass, night) = (world.id("album", catalog, "d-glass").await?, world.id("album", catalog, "d-night").await?);
    // Both albums are due; the describer took the newer one down and now fails on it.
    sqlx::query("UPDATE plugin_links SET about=about-'artAsked'-'filePoster' WHERE about IS NOT NULL").execute(&world.db).await?;
    sqlx::query("UPDATE plugin_links SET about=about-'poster' WHERE described=$1 OR about->>'albumId'=$1").bind(&glass).execute(&world.db).await?;
    sqlx::query("UPDATE plugin_links SET checked_at=now()+interval '1 hour' WHERE described=$1").bind(&glass).execute(&world.db).await?;
    world.catalog.failing.write().unwrap().push("d-glass".into());
    // A new version, so that Mint doesn't use what it kept of the describer's pages.
    sqlx::query("UPDATE plugins SET manifest=jsonb_set(manifest,'{version}','\"1.0.1\"') WHERE key=$1").bind(catalog).execute(&world.db).await?;
    let (supplier, describer) = (plugin(&world.state, files).await?, Describer::Plugin(Box::new(plugin(&world.state, catalog).await?)));
    let pace = quick();
    complete_art(&world.state, &supplier, &describer, &pace, None).await.map_err(|_| anyhow::anyhow!("enough"))?;
    let about = |described: String| { let db = world.db.clone(); async move {
        Ok::<Value, anyhow::Error>(sqlx::query_scalar("SELECT about FROM plugin_links WHERE kind='album' AND described=$1").bind(described).fetch_one(&db).await?)
    } };
    let (failed, after) = (about(glass.clone()).await?, about(night.clone()).await?);
    ensure!(failed["artAsked"].is_number(), "the failing one is written down as asked: {failed}");
    ensure!(after["filePoster"].as_str().is_some_and(|url| url.contains("f-night.png")), "the next one is filled: {after}");
    ensure!(!pace.resting(catalog), "one failure doesn't rest the describer for linking");
    // Neither the job nor a page asks it again for now.
    let before = world.catalog.asked.load(Ordering::Relaxed);
    complete_art(&world.state, &supplier, &describer, &pace, None).await.map_err(|_| anyhow::anyhow!("enough"))?;
    mixed::arts(&world.state, crate::analysis_read::tests::uuid(1), &[world.id("album", files, "f-glass").await?]).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    ensure!(world.catalog.asked.load(Ordering::Relaxed) == before, "nothing is asked again");
    Ok(())
}

#[tokio::test]
async fn a_loose_songs_missing_art_is_asked_of_the_describer_and_placeholders_are_no_art() -> Result<()> {
    let (files, catalog) = art_world();
    let world = World::new(files, catalog).await?;
    world.link(&quick()).await?;
    let (files, catalog) = (world.files.key, world.catalog.key);
    // What Mint calls art, the database calls art too.
    for url in ["https://example.test/covers/1.jpg", "", "  ", "https://example.test/img/No_Cover.png", "https://example.test/placeholder.jpg", "/api/plugins/x/picture?url=a.png"] {
        let real: bool = sqlx::query_scalar(&format!("SELECT {}", sql_real_art("$1::text"))).bind(url).fetch_one(&world.db).await?;
        ensure!(real == real_art(url), "{url:?}");
    }
    let real: bool = sqlx::query_scalar(&format!("SELECT {}", sql_real_art("NULL::text"))).fetch_one(&world.db).await?;
    ensure!(!real);
    // A song on no album, linked when the describer said no cover, of a file without one of its own.
    let song = world.id("song", files, "f-glass-0").await?;
    sqlx::query("UPDATE plugin_links SET about=about-'albumId'-'artAsked'-'filePoster'||'{\"poster\":\"https://example.test/no-cover.png\"}' WHERE item=$1").bind(&song).execute(&world.db).await?;
    let (supplier, describer) = (plugin(&world.state, files).await?, Describer::Plugin(Box::new(plugin(&world.state, catalog).await?)));
    complete_art(&world.state, &supplier, &describer, &quick(), None).await.map_err(|_| anyhow::anyhow!("enough"))?;
    let about: Value = sqlx::query_scalar("SELECT about FROM plugin_links WHERE item=$1").bind(&song).fetch_one(&world.db).await?;
    ensure!(about["poster"].as_str().is_some_and(|url| url.contains("d-glass.png")) && about["artAsked"].is_number(), "the describer was asked: {about}");
    // Its saved song had a placeholder: it gets the real one.
    let ada = crate::analysis_read::tests::uuid(1);
    let picked = mixed::stand_in(&world.state, ada, &world.id("song", catalog, "d-glass-0").await?).await.context("a stand-in")?;
    let mut tx = world.db.begin().await?;
    let track = songs::admit(&mut tx, ada, &picked).await.map_err(|_| anyhow::anyhow!("refused"))?.track_id;
    tx.commit().await?;
    sqlx::query("UPDATE tracks SET artwork_url='https://example.test/placeholder.png' WHERE id=$1").bind(track).execute(&world.db).await?;
    dress_all(&world.db).await;
    let artwork: Option<String> = sqlx::query_scalar("SELECT artwork_url FROM tracks WHERE id=$1").bind(track).fetch_one(&world.db).await?;
    ensure!(artwork.as_deref().is_some_and(|url| url.contains("d-glass.png")), "{artwork:?}");
    Ok(())
}
