//! A stand-in plugin with one album and one song, from adding it to playing what it offers.
use super::*;
use crate::{analysis_read::tests::{isolated_database, serve, state, uuid}, themes::tests::ask};
use anyhow::{ensure, Context, Result};
use axum::extract::Path as At;
use mint_plugin::fake::{Fake, Told};
use std::sync::atomic::{AtomicUsize, Ordering};

#[test]
fn only_public_addresses_count_as_public() {
    for near in ["127.0.0.1", "10.1.2.3", "172.20.0.1", "192.168.1.5", "169.254.169.254", "100.64.0.1", "0.0.0.0", "198.18.0.1", "224.0.0.1", "255.255.255.255", "::1", "fe80::1", "fd00::1", "::ffff:10.0.0.1", "64:ff9b::a00:1", "2002:a00:1::", "2001:db8::1", "::"] {
        assert!(!web::public(near.parse().unwrap()), "{near}");
    }
    for far in ["1.1.1.1", "207.241.224.2", "172.32.0.1", "2606:4700::1111", "2a00:1450:4001::1"] {
        assert!(web::public(far.parse().unwrap()), "{far}");
    }
}

#[tokio::test]
async fn a_plugin_from_the_internet_cannot_lead_into_the_network() {
    let at = |url: &str| Url::parse(url).unwrap();
    let place = |url: &str, private| Place { url: at(url), private, program: None };
    let far = place("https://music.example/manifest.json", false);
    for url in ["http://music.example/a.mp3", "https://127.0.0.1/a", "https://[::1]/a", "https://192.168.0.1/a", "https://localhost/a", "file:///etc/passwd", "http://plugin.invalid/v2/a"] {
        assert!(web::song(&far, at(url)).await.is_err(), "{url}");
        assert!(web::answer(&far, at(url)).await.is_err(), "{url}");
    }
    // One at home may only be reached itself.
    let near = place("http://127.0.0.1:7000/manifest.json", true);
    assert_eq!(web::song(&near, at("http://127.0.0.1:7001/a")).await.err(), Some(Trouble::new("It pointed at an address that isn’t a public https one.")));
    assert_eq!(web::song(&near, at("http://plugin.invalid/v2/a")).await.err(), Some(Trouble::new("It isn’t running.")));
    // A program has no more rights on the web than anybody else.
    let fake = Fake::catalog("demo", "Demo").await;
    let program = Place { url: catalog::home(), private: false, program: Some(fake.plugin()) };
    for url in ["http://127.0.0.1:7001/a", "https://192.168.0.1/a"] { assert!(web::song(&program, at(url)).await.is_err(), "{url}"); }
    assert!(web::home("http://1.1.1.1/manifest.json").await.is_err());
    let home = web::home("http://127.0.0.1:7000/mine/?x=1").await.unwrap();
    assert_eq!((home.url.as_str(), home.private), ("http://127.0.0.1:7000/mine/manifest.json", true));
    assert!(web::home("https://user:word@1.1.1.1/").await.is_err());
}

fn wav(seconds: u32) -> Vec<u8> {
    let data = vec![0u8; (seconds * 16_000) as usize];
    let mut file = b"RIFF".to_vec();
    file.extend((36 + data.len() as u32).to_le_bytes());
    file.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x80\x3e\0\0\x02\0\x10\0data");
    file.extend((data.len() as u32).to_le_bytes());
    file.extend(data);
    file
}

async fn stand(asked: Arc<AtomicUsize>) -> Result<(u16, tokio::task::JoinHandle<()>)> {
    let answer = move |At(path): At<String>| {
        let asked = asked.clone();
        async move {
            asked.fetch_add(1, Ordering::Relaxed);
            let song = |id: &str, name: &str| json!({"id": id, "type": "song", "name": name, "artist": "Ada", "duration": 2, "poster": "cover.png"});
            let body = match path.as_str() {
                "manifest.json" => json!({"id": "org.example.songs", "name": "Example songs", "version": "1.0.0", "resources": ["catalog", "meta", "stream", "lyrics"],
                    "catalogs": [{"type": "album", "id": "new", "name": "New this week", "extra": [{"name": "search"}]}]}),
                "catalog/album/new.json" => json!({"metas": [{"id": "a/1", "name": "First album", "artist": "Ada", "poster": "cover.png", "year": 2024}, song("s1", "Loose song")]}),
                "catalog/album/new/search=first album.json" => json!({"metas": [{"id": "a/1", "name": "First album", "artist": "Ada"}]}),
                "meta/album/a/1.json" => json!({"meta": {"name": "First album", "artist": "Ada", "songs": [{"id": "s1", "name": "Loose song", "duration": 2}, {"id": "gone", "name": "Broken song"}]}}),
                "stream/song/s1.json" => json!({"streams": [{"url": "audio/s1.wav"}]}),
                "stream/song/gone.json" => json!({"streams": []}),
                "audio/s1.wav" => return wav(2).into_response(),
                "cover.png" => return ([(header::CONTENT_TYPE, "image/png")], b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0\x1f\x15\xc4\x89\0\0\0\0IEND\xaeB`\x82".to_vec()).into_response(),
                _ => return StatusCode::NOT_FOUND.into_response(),
            };
            Json(body).into_response()
        }
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let app = Router::new().route("/{*path}", get(answer));
    Ok((port, tokio::spawn(async move { axum::serve(listener, app).await.unwrap() })))
}

pub(crate) async fn members(db: &PgPool) -> Result<()> {
    for (n, name, role) in [(1u128, "ada", "user"), (2, "root", "admin")] {
        sqlx::query("INSERT INTO users(id,email,name,password_hash,status,role) VALUES($1,$2,$3,'unused','active',$4::text::role)").bind(uuid(n)).bind(format!("{name}@example.test")).bind(name).bind(role).execute(db).await?;
        sqlx::query("INSERT INTO sessions(id,user_id,expires_at) VALUES($1,$2,now()+interval '1 hour')").bind(hex::encode(Sha256::digest(name))).bind(uuid(n)).execute(db).await?;
    }
    Ok(())
}

#[tokio::test]
async fn a_plugins_music_becomes_songs_like_any_other() -> Result<()> {
    let (scratch, _postgres, db) = isolated_database().await?;
    members(&db).await?;
    let folder = std::path::PathBuf::from(format!("{}/songs", scratch.0.display()));
    std::fs::create_dir_all(&folder)?;
    let mut state = state(db.clone(), &scratch.0);
    state.acquired_dir = Some(folder.clone());
    let (_server, port) = serve(state.clone()).await?;
    let asked = Arc::new(AtomicUsize::new(0));
    let (plugin_port, _plugin) = stand(asked.clone()).await?;
    let at = json!({"url": format!("http://127.0.0.1:{plugin_port}")});

    ensure!(ask(port, Some("ada"), "POST", "/api/admin/plugins", Some(at.clone())).await?.0 == 403);
    let (_, seen) = ask(port, Some("root"), "POST", "/api/admin/plugins/look", Some(at.clone())).await?;
    ensure!(seen["plugin"]["name"] == "Example songs" && seen["plugin"]["private"] == true && seen["plugin"]["shelves"] == json!(["New this week"]), "{seen}");
    let (status, added) = ask(port, Some("root"), "POST", "/api/admin/plugins", Some(at.clone())).await?;
    ensure!(status == 200, "{added}");
    for more in [json!({"link": {"version": 1, "hears": ["*"]}}), json!({"does": ["link"]}), json!({"resources": ["stream", {"name": "link"}]})] { ensure!(wants_link(&more), "{more}"); }
    ensure!(!wants_link(&json!({"link": "https://music.example", "resources": ["stream"]})));
    // Again only changes its address.
    ensure!(ask(port, Some("root"), "POST", "/api/admin/plugins", Some(at)).await?.1["id"] == added["id"]);

    let (_, home) = ask(port, Some("ada"), "GET", "/api/music/home", None).await?;
    let found: Vec<&Value> = home["shelves"].as_array().context("shelves")?.iter().filter(|shelf| shelf["subtitle"] == "From Example songs").collect();
    ensure!(found.len() == 2 && found[0]["title"] == "New this week", "{home}");
    let album = found[0]["items"][0].clone();
    ensure!(album["kind"] == "ytAlbum" && album["subtitle"] == "Ada · 2024", "{album}");
    let song = found[1]["items"][0]["videoId"].as_str().context("a song")?.to_owned();
    ensure!(mint_pipeline_index::acquisition::valid_video_id(&song));
    let before = asked.load(Ordering::Relaxed);
    ask(port, Some("ada"), "GET", "/api/music/home", None).await?;
    ensure!(asked.load(Ordering::Relaxed) == before, "the shelf is kept");

    let cover = album["imageUrl"].as_str().context("a cover")?;
    ensure!(cover.contains("url=.%2Fcover.png&") && !home.to_string().contains(&plugin_port.to_string()), "members don't see where the plugin is: {cover}");
    ensure!(raw_status(port, cover).await? == 200);
    ensure!(raw_status(port, &cover.replace("cover.png", "other.png")).await? == 403, "only addresses that Mint wrote");

    let (_, results) = ask(port, Some("ada"), "GET", "/api/plugins/search?q=first%20album", None).await?;
    ensure!(results["shelves"][0]["items"][0]["id"] == album["id"], "{results}");

    let id = album["id"].as_str().context("an id")?.to_owned();
    let (status, page) = ask(port, Some("ada"), "GET", &format!("/api/music/catalog/ytmusic/album/{id}"), None).await?;
    ensure!(status == 200 && page["tracks"][0]["video_id"] == song.as_str() && page["tracks"][0]["artist"] == "Ada" && page["tracks"][0]["library"].is_null(), "{page}");

    // The routes that add songs count requests in Redis, which tests do without; this is what they do next.
    let take = |picked: songs::Picked| { let db = db.clone(); async move {
        let mut tx = db.begin().await?;
        let accepted = songs::admit(&mut tx, uuid(1), &picked).await.map_err(|_| anyhow::anyhow!("refused"))?;
        tx.commit().await?;
        anyhow::Ok(accepted)
    } };
    let mut taken = Vec::new();
    for picked in songs::of_album(&state, uuid(1), &id).await.map_err(|status| anyhow::anyhow!("{status}"))? {
        let accepted = take(picked).await?;
        ensure!(accepted.needs_queue && accepted.stage == "queued");
        taken.push(accepted.track_id.to_string());
    }
    let track = |at: usize| taken[at].clone();
    // The queue is one for the whole program, so this test fetches the songs itself.
    let fetch = |track: String| { let state = state.clone(); async move { songs::run_now(&state, Uuid::parse_str(&track).unwrap()).await } };
    fetch(track(0)).await;
    let (_, ready) = ask(port, Some("ada"), "GET", &format!("/api/music/acquisition/cobalt/{}", track(0)), None).await?;
    ensure!(ready["stage"] == "ready" && ready["progress"] == 1.0, "{ready}");
    let (path, seconds): (String, i32) = sqlx::query_as("SELECT file_path,duration_sec FROM tracks WHERE id=$1").bind(Uuid::parse_str(&track(0))?).fetch_one(&db).await?;
    ensure!(seconds == 2 && path.ends_with(".wav") && std::path::Path::new(&path).starts_with(&folder) && std::fs::read_dir(&folder)?.count() == 1);
    let (_, items) = ask(port, Some("ada"), "POST", "/api/player/items", Some(json!({"ids": [track(0)]}))).await?;
    ensure!(items["items"][0]["title"] == "Loose song", "{items}");

    fetch(track(1)).await;
    let (_, failed) = ask(port, Some("ada"), "GET", &format!("/api/music/acquisition/cobalt/{}", track(1)), None).await?;
    ensure!(failed["stage"] == "failed", "{failed}");
    let (_, list) = ask(port, Some("root"), "GET", "/api/admin/plugins", None).await?;
    ensure!(list["plugins"][0]["trouble"] == "It has no audio for this song." && list["plugins"][0]["songs"] == 1, "{list}");

    // The same song from elsewhere is the same one, and stays when the plugin goes.
    let once = take(songs::find(&state, &song).await?.context("the song")?).await?;
    ensure!(once.track_id.to_string() == track(0) && !once.needs_queue);
    let plugin = format!("/api/admin/plugins/{}", added["id"].as_str().unwrap_or_default());
    ensure!(ask(port, Some("root"), "PUT", &plugin, Some(json!({"enabled": false}))).await?.0 == 200);
    ensure!(ask(port, Some("ada"), "GET", &format!("/api/music/catalog/ytmusic/album/{id}"), None).await?.0 == 404);
    ensure!(ask(port, Some("root"), "DELETE", &plugin, None).await?.0 == 200);
    ensure!(ask(port, Some("ada"), "POST", "/api/player/items", Some(json!({"ids": [track(0)]}))).await?.1["items"][0]["title"] == "Loose song");
    Ok(())
}

/// A song list with everything that a program next to Mint can have. `stem` goes into every name.
fn program(stem: &'static str) -> impl Fn(&str) -> Told + Send + Sync + 'static {
    move |path| {
        let by = json!({"name": "CC BY 4.0", "url": "https://creativecommons.org/licenses/by/4.0/"});
        let song = |n: usize| json!({"id": format!("s/{n}"), "type": "song", "name": format!("{stem} song {n}"), "artist": "Ada", "artistId": "ada", "album": "First", "duration": 2, "poster": "cover.png", "license": by, "link": "https://music.example/s", "credit": "Ada, 2020"});
        let find = |kind: &str| json!({"type": kind, "id": "find", "name": format!("{stem} {kind}s"), "extra": [{"name": "search", "isRequired": true}, {"name": "skip"}]});
        Told::Json(match path {
            "manifest.json" => json!({"id": "demo", "name": stem, "version": "3", "resources": ["catalog", "meta", "stream"],
                "catalogs": [find("song"), find("album"), find("artist"), find("playlist"), {"type": "artist", "id": "loved", "name": "Loved artists"}]}),
            "catalog/song/find/search=blue.json" => json!({"metas": [song(1), song(2)]}),
            "catalog/song/find/search=blue&skip=2.json" => json!({"metas": [song(3), song(3)]}),
            "catalog/album/find/search=blue.json" => json!({"metas": [{"id": "a1", "name": "First", "artist": "Ada"}]}),
            "catalog/artist/find/search=blue.json" | "catalog/artist/loved.json" => json!({"metas": [{"id": "ada", "name": "Ada"}]}),
            "meta/artist/ada.json" => json!({"meta": {"name": "Ada", "description": "Sings.", "songs": [song(1)], "albums": [{"id": "a1", "name": "First", "year": 2020}, {"id": "p1", "type": "playlist", "name": "Mixed"}]}}),
            "meta/album/a1.json" => json!({"meta": {"name": "First", "artist": "Ada", "artistId": "ada", "license": by, "songs": [song(1), song(2)]}}),
            "stream/song/s%2F1.json" => json!({"streams": [{"url": "audio/1"}]}),
            "stream/song/s%2F2.json" => json!({"streams": [{"url": "audio/cut"}]}),
            "audio/1" => return Told::File("audio/wav", wav(2)),
            _ => return Told::Missing,
        })
    }
}

/// Waits until every program has told what it has.
pub(crate) async fn greeted(db: &PgPool, programs: i64) -> Result<()> {
    for _ in 0..200 {
        let known: i64 = sqlx::query_scalar("SELECT count(*) FROM plugins WHERE key LIKE 'program:%' AND manifest ? 'catalogs'").fetch_one(db).await?;
        if known == programs { return Ok(()); }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let told: Vec<(String, Option<String>)> = sqlx::query_as("SELECT key,trouble FROM plugins").fetch_all(db).await?;
    anyhow::bail!("no manifest came: {told:?}")
}

#[tokio::test]
async fn programs_next_to_mint_bring_music_like_plugins_on_the_web() -> Result<()> {
    let (scratch, _postgres, db) = isolated_database().await?;
    members(&db).await?;
    let folder = std::path::PathBuf::from(format!("{}/songs", scratch.0.display()));
    std::fs::create_dir_all(&folder)?;
    let (mut one, mut two, dead) = (Fake::catalog("one", "One").await, Fake::catalog("two", "Two").await, Fake::catalog("dead", "Dead").await);
    one.on_catalog(program("One"));
    two.on_catalog(program("Two"));
    let mut state = state(db.clone(), &scratch.0).with_programs(vec![one.plugin(), two.plugin(), dead.plugin()].into());
    state.acquired_dir = Some(folder.clone());
    let (_server, port) = serve(state.clone()).await?;
    greeted(&db, 2).await?;
    // In the order in which they came, which starting side by side leaves open.
    for (n, id) in ["one", "two", "dead"].into_iter().enumerate() {
        sqlx::query("UPDATE plugins SET created_at=now()+$2*interval '1 second' WHERE key='program:'||$1").bind(id).bind(n as i32).execute(&db).await?;
    }
    let get = |path: String| async move { ask(port, Some("ada"), "GET", &path, None).await };

    // Administrators see them, even the one that never answered, and can only switch them off.
    let (_, list) = ask(port, Some("root"), "GET", "/api/admin/plugins", None).await?;
    let seen: Vec<_> = list["plugins"].as_array().context("plugins")?.iter().map(|plugin| (plugin["name"].as_str(), &plugin["program"], &plugin["url"], plugin["trouble"].is_string())).collect();
    ensure!(seen == [(Some("One"), &json!(true), &Value::Null, false), (Some("Two"), &json!(true), &Value::Null, false), (Some("Dead"), &json!(true), &Value::Null, true)], "{list}");
    let dead_one = format!("/api/admin/plugins/{}", list["plugins"][2]["id"].as_str().context("an id")?);
    ensure!(ask(port, Some("root"), "DELETE", &dead_one, None).await? == (409, json!({"error": IN_THE_LAUNCHER})));
    ensure!(ask(port, Some("root"), "POST", "/api/admin/plugins", Some(json!({"url": HOME}))).await? == (409, json!({"error": IN_THE_LAUNCHER})));

    let (status, all) = get("/api/plugins/search?q=blue&kind=all".into()).await?;
    let names = |found: &Value| found["results"].as_array().into_iter().flatten().map(|row| format!("{} {} {}", row["kind"].as_str().unwrap_or_default(), row["title"].as_str().unwrap_or_default(), row["origin"]["from"].as_str().unwrap_or_default())).collect::<Vec<_>>();
    ensure!(status == 200 && names(&all) == ["song One song 1 One", "song Two song 1 Two", "song One song 2 One", "song Two song 2 Two", "artist Ada One", "artist Ada Two", "album First One", "album First Two"], "{all}");
    ensure!(all["failed"] == json!([]) && all["next"].is_null(), "{all}");
    let (_, first) = get("/api/plugins/search?q=blue&kind=song".into()).await?;
    let next = first["next"].as_str().context("more")?.to_owned();
    let (_, more) = get(format!("/api/plugins/search?q=blue&kind=song&page={next}")).await?;
    ensure!(names(&more) == ["song One song 3 One", "song Two song 3 Two"], "the same song twice is one: {more}");
    ensure!(get("/api/plugins/search?q=blue&kind=song&page=odd".into()).await?.0 == 400 && get("/api/plugins/search?q=blue&kind=film".into()).await?.0 == 400);

    let song = first["results"][0].clone();
    ensure!(song["importable"] == true && song["library"].is_null() && song["origin"]["license"]["name"] == "CC BY 4.0" && song["origin"]["credit"] == "Ada, 2020", "{song}");
    let artist = song["artist_ids"][0].as_str().context("an artist")?.to_owned();
    ensure!(artist.starts_with("UCplugin_") && all["results"][4]["provider_id"] == artist.as_str(), "{artist}");
    let (status, page) = get(format!("/api/music/catalog/ytmusic/artist/{artist}")).await?;
    ensure!(status == 200 && page["name"] == "Ada" && page["description"] == "Sings." && page["items"][0]["video_id"] == song["provider_id"], "{page}");
    ensure!(page["items"][1]["album_type"] == "album" && page["items"][2]["album_type"].is_null() && page["items"][2]["kind"] == "album", "{page}");
    ensure!(get(format!("/api/music/catalog/ytmusic/artist/{artist}/songs")).await?.1["songs"].as_array().is_some_and(|songs| songs.len() == 1));
    ensure!(get(format!("/api/music/catalog/ytmusic/artist/{artist}/releases")).await?.1["items"].as_array().is_some_and(|albums| albums.len() == 2));
    let album = page["items"][1]["provider_id"].as_str().context("an album")?.to_owned();
    let (_, opened) = get(format!("/api/music/catalog/ytmusic/album/{album}")).await?;
    ensure!(opened["artist_ids"][0] == artist.as_str() && opened["tracks"][0]["origin"]["license"]["name"] == "CC BY 4.0" && opened["origin"]["from"] == "One", "{opened}");
    let (_, home) = get("/api/music/home".into()).await?;
    let loved = home["shelves"].as_array().into_iter().flatten().find(|shelf| shelf["title"] == "Loved artists").context("a shelf of artists")?;
    ensure!(loved["kind"] == "artists" && loved["items"][0]["kind"] == "ytArtist" && loved["items"][0]["id"] == artist.as_str(), "{loved}");

    // Bytes come from the program itself.
    let id = song["provider_id"].as_str().context("a song")?.to_owned();
    let add = |id: String| { let (state, db) = (state.clone(), db.clone()); async move {
        let picked = songs::find(&state, &id).await?.context("the song")?;
        let mut tx = db.begin().await?;
        let accepted = songs::admit(&mut tx, uuid(1), &picked).await.map_err(|_| anyhow::anyhow!("refused"))?;
        tx.commit().await?;
        songs::run_now(&state, accepted.track_id).await;
        anyhow::Ok(accepted.track_id)
    } };
    let track = add(id.clone()).await?;
    let (_, info) = get(format!("/api/player/info/{track}")).await?;
    ensure!(info["track"]["duration"] == 2 && info["track"]["origin"] == song["origin"], "{info}");
    // A song from before plugins named licenses learns its own when somebody adds it again.
    sqlx::query("UPDATE tracks SET origin='{\"from\":\"One\",\"link\":null,\"license\":null,\"credit\":null}' WHERE id=$1").bind(track).execute(&db).await?;
    add(id.clone()).await?;
    ensure!(get(format!("/api/player/info/{track}")).await?.1["track"]["origin"] == song["origin"]);
    // From the library the plugin's own page opens, as long as nobody else brought songs by them.
    let linked = || get("/api/music/library/artist-link?name=ada".into());
    ensure!(linked().await?.1["browseId"] == artist.as_str());
    sqlx::query("INSERT INTO tracks(title,artist,catalog_song_key) VALUES('Other','Ada','other')").execute(&db).await?;
    ensure!(linked().await?.1["browseId"].is_null());
    sqlx::query("DELETE FROM tracks WHERE catalog_song_key='other'").execute(&db).await?;
    // "There is no such thing" is final and no trouble.
    let lost = add(first["results"][2]["provider_id"].as_str().context("a song")?.to_owned()).await?;
    let failed: (String, Option<String>) = sqlx::query_as("SELECT t.stage::text,p.trouble FROM tracks t,plugins p WHERE t.id=$1 AND p.key='program:one'").bind(lost).fetch_one(&db).await?;
    ensure!(failed == ("failed".into(), None) && one.count("file") == 2, "{failed:?}");

    let sources = sources(&state).await;
    ensure!(sources["catalog"].is_null() && sources["downloads"].is_null() && sources["videos"] == false, "{sources}");
    ensure!(sources["plugins"][0]["search"] == json!(["song", "artist", "album", "playlist"]) && sources["plugins"][0]["shelves"] == true, "{sources}");

    // One that stops leaves only its own part empty, and what was found before stays for a while.
    two.stop().await;
    let (_, half) = get("/api/plugins/search?q=other&kind=song".into()).await?;
    ensure!(half == json!({"results": [], "failed": ["Two"]}), "{half}");
    ensure!(names(&get("/api/plugins/search?q=blue&kind=song".into()).await?.1).len() == 4);

    // After a restart it has another port and the same ids, songs and pages; whoever was switched off stays off.
    let switch = format!("/api/admin/plugins/{}", list["plugins"][1]["id"].as_str().context("an id")?);
    ensure!(ask(port, Some("root"), "PUT", &switch, Some(json!({"enabled": false}))).await?.0 == 200);
    one.stop().await;
    let (again, other) = (Fake::catalog("one", "One").await, Fake::catalog("two", "Two").await);
    again.on_catalog(program("One"));
    other.on_catalog(program("Two"));
    let mut later = state.clone().with_programs(vec![again.plugin(), other.plugin()].into());
    later.acquired_dir = Some(folder.clone());
    let (_later, port) = serve(later.clone()).await?;
    for _ in 0..100 { if again.count("manifest") > 0 && other.count("manifest") > 0 { break; } tokio::time::sleep(Duration::from_millis(50)).await; }
    let (_, found) = ask(port, Some("ada"), "GET", "/api/plugins/search?q=blue&kind=song", None).await?;
    ensure!(names(&found) == ["song One song 1 One", "song One song 2 One"] && found["results"][0]["provider_id"] == id.as_str(), "{found}");
    ensure!(found["results"][0]["library"]["trackId"] == track.to_string() && found["results"][0]["library"]["stage"] == "ready", "{found}");
    ensure!(again.count("catalog") == 0, "what it said before is still known");
    let (_, list) = ask(port, Some("root"), "GET", "/api/admin/plugins", None).await?;
    ensure!(list["plugins"].as_array().map(Vec::len) == Some(2) && list["plugins"][1]["enabled"] == false, "the one that is gone isn't shown: {list}");

    // Without any plugin everything that was kept still plays.
    let none = state.clone().with_programs(Vec::new().into());
    let (_none, port) = serve(none.clone()).await?;
    let (_, found) = ask(port, Some("ada"), "GET", "/api/plugins/search?q=blue&kind=all", None).await?;
    ensure!(found == json!({"results": [], "failed": []}), "{found}");
    ensure!(super::sources(&none).await == json!({"catalog": null, "downloads": null, "videos": false, "imports": false, "plugins": []}));
    ensure!(ask(port, Some("ada"), "GET", &format!("/api/music/catalog/ytmusic/album/{album}"), None).await?.0 == 404);
    ensure!(ask(port, Some("ada"), "GET", &format!("/api/player/info/{track}"), None).await?.1["track"]["origin"] == song["origin"]);
    Ok(())
}

#[tokio::test]
async fn imported_lists_get_songs_from_plugins() -> Result<()> {
    use mint_pipeline_index::{acquisition::{import_resolution::Sources, suppliers::Suppliers}, spotify_import_items::tick};
    let (scratch, _postgres, db) = isolated_database().await?;
    members(&db).await?;
    let folder = std::path::PathBuf::from(format!("{}/songs", scratch.0.display()));
    std::fs::create_dir_all(&folder)?;
    let shop = Fake::catalog("shop", "Shop").await;
    shop.on_catalog(|path| {
        let song = |id: &str, name: &str, artist: &str, seconds: usize| json!({"id": id, "name": name, "artist": artist, "duration": seconds, "poster": "cover.png"});
        Told::Json(match path {
            "manifest.json" => json!({"id": "shop", "name": "Shop", "resources": ["catalog", "stream"], "catalogs": [{"type": "song", "id": "find", "name": "Songs", "extra": [{"name": "search"}]}]}),
            "stream/song/right.json" => json!({"streams": [{"url": "audio"}]}),
            "stream/song/short.json" => json!({"streams": [{"url": "unsized"}]}),
            "stream/song/vague.json" => json!({"streams": [{"url": "audio"}]}),
            "audio" => return Told::File("audio/wav", wav(30)),
            "unsized" => return Told::Stream("audio/wav", wav(30)),
            path if path.starts_with("catalog/song/find/search=") => json!({"metas": [song("live", "Blue Sky (Live)", "Ada", 30), song("cover", "Blue Sky", "Bo", 30), {"id": "unsure", "name": "Blue Sky"}, song("right", "Blue Sky", "Ada", 30), song("short", "Long Song", "Ada", 200), song("vague", "Vague Song", "Ada", 200)]}),
            _ => return Told::Missing,
        })
    });
    let mut state = state(db.clone(), &scratch.0).with_programs(shop.local());
    state.acquired_dir = Some(folder.clone());
    let (_server, _) = serve(state.clone()).await?;
    greeted(&db, 1).await?;
    let plugins: Arc<dyn Suppliers> = state.suppliers();
    ensure!(plugins.any().await);
    let import: Uuid = sqlx::query_scalar("INSERT INTO spotify_imports(user_id,status,provider,confirmed_at) VALUES($1,'running','list',now()) RETURNING id").bind(uuid(1)).fetch_one(&db).await?;
    let source: Uuid = sqlx::query_scalar("INSERT INTO spotify_import_sources(import_id,kind,provider_id,title,selected,state) VALUES($1,'liked','liked','Liked songs',true,'fetched') RETURNING id").bind(import).fetch_one(&db).await?;
    for (position, title, seconds) in [(0, "Blue Sky", 30), (1, "Green Sky", 30), (2, "Long Song", 200), (3, "Vague Song", 200)] {
        sqlx::query("INSERT INTO spotify_import_items(import_id,source_id,position,kind,title,artists,duration_ms) VALUES($1,$2,$3,'song',$4,'[\"Ada\"]',$5)").bind(import).bind(source).bind(position).bind(title).bind(seconds * 1000).execute(&db).await?;
    }
    let (_stop, stopped) = tokio::sync::watch::channel(false);
    tick(&db, Sources { catalog: None, authorized: false, plugins: Some(&plugins) }, &stopped).await?;
    let items: Vec<(String, Option<Uuid>, Option<String>)> = sqlx::query_as("SELECT status,track_id,reason FROM spotify_import_items WHERE import_id=$1 ORDER BY position").bind(import).fetch_all(&db).await?;
    ensure!(items[0].0 == "imported" && items[1].1.is_none() && items[2].0 == "imported" && items[3].0 == "imported", "{items:?}");
    let right = items[0].1.context("a track")?;
    let (title, artist, from): (String, String, String) = sqlx::query_as("SELECT title,artist,origin->>'from' FROM tracks WHERE id=$1").bind(right).fetch_one(&db).await?;
    ensure!((title.as_str(), artist.as_str(), from.as_str()) == ("Blue Sky", "Ada", "Shop"));
    let (short, vague) = (items[2].1.context("a track")?, items[3].1.context("a track")?);
    for track in [right, short, vague] { songs::run_now(&state, track).await; }
    let mut stages = (String::new(), String::new(), String::new());
    for _ in 0..400 {
        stages = sqlx::query_as("SELECT (SELECT stage::text FROM tracks WHERE id=$1),(SELECT stage::text FROM tracks WHERE id=$2),(SELECT stage::text FROM tracks WHERE id=$3)").bind(right).bind(short).bind(vague).fetch_one(&db).await?;
        if stages == ("ready".into(), "failed".into(), "ready".into()) { break; }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    ensure!(stages == ("ready".into(), "failed".into(), "ready".into()), "without a size, a song that is much too short broke off: {stages:?}");
    let trouble: Option<String> = sqlx::query_scalar("SELECT error FROM tracks WHERE id=$1").bind(short).fetch_one(&db).await?;
    ensure!(trouble.as_deref() == Some("The download broke off."), "{trouble:?}");
    // What an imported album gets as its cover.
    let offers = plugins.search("blue sky").await;
    ensure!(offers.songs[0].thumbnail_url.as_deref().is_some_and(|url| url.starts_with("/api/plugins/")), "{offers:?}");
    Ok(())
}

#[tokio::test]
async fn shelves_at_the_same_time_and_hanging_plugins_do_no_harm() -> Result<()> {
    let (scratch, _postgres, db) = isolated_database().await?;
    members(&db).await?;
    let (many, mut slow) = (Fake::catalog("many", "Many").await, Fake::catalog("slow", "Slow").await);
    many.on_catalog(|path| {
        // Seven shelves with songs of their own, all by the same artists in another order.
        let shelf = |at: usize| (0..30).map(|n| (n * [1, 7, 11, 13, 17, 19, 23][at] + at) % 30).map(|who| json!({"id": format!("{at}/{who}"), "name": "x", "artist": format!("Artist {who}"), "artistId": who})).collect::<Vec<_>>();
        Told::Json(match path {
            "manifest.json" => json!({"id": "many", "name": "Many", "resources": ["catalog", "meta", "stream"], "catalogs": (0..7).map(|at| json!({"type": "song", "id": at, "name": format!("Shelf {at}")}))
                .chain([json!({"type": "song", "id": "find", "name": "Songs", "extra": [{"name": "search", "isRequired": true}]})]).collect::<Vec<_>>()}),
            "catalog/song/find/search=long%20ids.json" => json!({"metas": [{"id": "ü".repeat(300), "name": "x"}]}),
            path if path.starts_with("catalog/song/find/") => json!({"metas": shelf(0)}),
            "meta/artist/1.json" => json!({"meta": {"name": "Artist 1", "songs": (0..600).map(|n| json!({"id": n, "name": "x"})).collect::<Vec<_>>(), "albums": (0..600).map(|n| json!({"id": n, "name": "x"})).collect::<Vec<_>>()}}),
            path => match path.strip_prefix("catalog/song/").and_then(|path| path.strip_suffix(".json")).and_then(|at| at.parse().ok()) { Some(at) => json!({"metas": shelf(at)}), None => return Told::Missing },
        })
    });
    slow.on_catalog(|path| match path {
        "manifest.json" => Told::Json(json!({"id": "slow", "name": "Slow", "resources": ["catalog"], "catalogs": [{"type": "song", "id": "find", "name": "Songs", "extra": [{"name": "search", "isRequired": true}]}]})),
        _ => Told::Missing,
    });
    slow.before(|call| async move { if call.what == "catalog" { tokio::time::sleep(Duration::from_secs(60)).await; } });
    let state = state(db.clone(), &scratch.0).with_programs(vec![many.plugin(), slow.plugin()].into());
    let (_server, port) = serve(state.clone()).await?;
    greeted(&db, 2).await?;
    let get = |path: &'static str| ask(port, Some("ada"), "GET", path, None);

    let (_, home) = get("/api/music/home").await?;
    let shelves = home["shelves"].as_array().into_iter().flatten().filter(|shelf| shelf["subtitle"] == "From Many").count();
    ensure!(shelves == 7, "{home}");
    // The same with more artists, so that they really get in each other's way.
    let plugin = enabled(&state).await.remove(0);
    let writes = (0..8).map(|shelf| {
        let (db, plugin) = (db.clone(), plugin.clone());
        tokio::spawn(async move {
            let mut songs: Vec<Item> = (0..500).map(|who| Item { kind: "song", id: format!("wide/{shelf}/{who}"), name: "x".into(), artist: Some("Ada".into()), artist_id: Some(format!("wide/{who}")), ..Item::default() }).collect();
            if shelf % 2 == 1 { songs.reverse(); }
            remember(&db, &plugin, &songs).await
        })
    });
    for written in futures_util::future::join_all(writes).await { written??; }

    let begun = std::time::Instant::now();
    let (_, found) = get("/api/plugins/search?q=x&kind=all").await?;
    ensure!(found["results"].as_array().map(Vec::len) == Some(30) && found["failed"] == json!(["Slow"]), "{found}");
    ensure!(begun.elapsed() < Duration::from_secs(5), "the others don't wait for it: {:?}", begun.elapsed());

    // All of a large artist fits, and Mint says where it stopped.
    let artist = found["results"].as_array().into_iter().flatten().find(|song| song["artist"] == "Artist 1").context("an artist")?["artist_ids"][0].as_str().context("an id")?.to_owned();
    let (_, page) = ask(port, Some("ada"), "GET", &format!("/api/music/catalog/ytmusic/artist/{artist}"), None).await?;
    ensure!(page["items"].as_array().map(Vec::len) == Some(1000));
    let (_, releases) = ask(port, Some("ada"), "GET", &format!("/api/music/catalog/ytmusic/artist/{artist}/releases"), None).await?;
    ensure!(releases["items"].as_array().map(Vec::len) == Some(500) && releases["complete"] == false);

    slow.stop().await;
    // Whoever writes a plugin learns why nothing of it shows.
    get("/api/plugins/search?q=long%20ids&kind=song").await?;
    let trouble: Option<String> = sqlx::query_scalar("SELECT trouble FROM plugins WHERE key='program:many'").fetch_one(&db).await?;
    ensure!(trouble.as_deref().is_some_and(|trouble| trouble.contains("“Songs”") && trouble.contains("500 bytes")), "{trouble:?}");
    Ok(())
}

/// The status of an answer that isn't text.
pub(crate) async fn raw_status(port: u16, path: &str) -> Result<u16> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port)).await?;
    stream.write_all(format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n").as_bytes()).await?;
    let mut head = [0; 12];
    stream.read_exact(&mut head).await?;
    Ok(std::str::from_utf8(&head)?[9..].parse()?)
}

#[tokio::test]
async fn an_answer_is_kept_no_longer_than_it_says() -> Result<()> {
    let (scratch, _postgres, db) = isolated_database().await?;
    let fake = Fake::catalog("ages", "Ages").await;
    fake.on_catalog(|path| Told::Json(match path {
        "manifest.json" => json!({"id": "ages", "name": "Ages", "version": "1", "resources": ["catalog"], "catalogs": [{"type": "song", "id": "find", "name": "Songs", "extra": [{"name": "search", "isRequired": true}]}]}),
        "catalog/song/find/search=never.json" => json!({"metas": [], "cacheMaxAge": 0}),
        "catalog/song/find/search=short.json" => json!({"metas": [], "cacheMaxAge": 1}),
        "catalog/song/find/search=long.json" => json!({"metas": [], "cacheMaxAge": 99_999_999}),
        path if path.starts_with("catalog/") => json!({"metas": []}),
        _ => return Told::Missing,
    }));
    let state = state(db.clone(), &scratch.0).with_programs(vec![fake.plugin()].into());
    let (_server, _port) = serve(state.clone()).await?;
    greeted(&db, 1).await?;
    let plugin = enabled(&state).await.into_iter().find(|plugin| plugin.key == "program:ages").context("the plugin")?;
    let asked = |words: &str| fake.calls().iter().filter(|call| call.question["path"] == format!("catalog/song/find/search={words}.json")).count();
    for words in ["never", "short", "long", "plain"] {
        for _ in 0..2 { plugin.ask(&db, &FOUND, &["catalog", "song", "find"], &[("search", words)]).await.map_err(|trouble| anyhow::anyhow!("{}", trouble.text()))?; }
    }
    ensure!((asked("never"), asked("short"), asked("long"), asked("plain")) == (2, 1, 1, 1));
    tokio::time::sleep(Duration::from_millis(1100)).await;
    for words in ["short", "long"] { plugin.ask(&db, &FOUND, &["catalog", "song", "find"], &[("search", words)]).await.map_err(|trouble| anyhow::anyhow!("{}", trouble.text()))?; }
    ensure!((asked("short"), asked("long")) == (2, 1), "only as long as it said");
    Ok(())
}
