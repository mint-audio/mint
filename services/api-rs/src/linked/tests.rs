//! A made-up plugin that hears what members do in Mint and does things for them, over HTTP and a database of its own.
use super::*;
use crate::{
    analysis_read::tests::{isolated_database, serve, state as fixture, uuid},
    browser_accounts::tests::redis_fixture,
    themes::tests::ask,
};
use anyhow::{ensure, Context as _, Result};
use apothecary_link::{fake::Fake, Code, Done, Event, Person};
use axum::body::Bytes;
use std::sync::atomic::{AtomicUsize, Ordering};

const ORIGIN: &str = "https://allowed.example";
const MORNING: u128 = 10;
const RIVER: u128 = 11;
/// A file that `ada` brought herself.
const DEMO: u128 = 12;

struct World {
    db: PgPool,
    state: State,
    port: u16,
    plugin: Fake,
    /// How often Mint wanted to know how the plugin is.
    looks: Arc<AtomicUsize>,
    _held: Box<dyn std::any::Any + Send>,
}

/// The made-up plugin answers below /v1/, as the shared part has it. Mint asks below /v2/ and names its own protocol.
async fn stand(plugin: &Fake, looks: Arc<AtomicUsize>) -> Result<(String, tokio::task::JoinHandle<()>)> {
    let inner = plugin.program(&[], &[]).url;
    let answer = move |Path(what): Path<String>, headers: HeaderMap, body: Bytes| {
        let to = format!("{inner}link/{what}");
        async move {
            if headers.get("x-mint-plugin-protocol").is_none_or(|spoken| spoken != "2") { return StatusCode::BAD_REQUEST.into_response(); }
            let token = headers.get(header::AUTHORIZATION).and_then(|token| token.to_str().ok()).unwrap_or_default().to_owned();
            let said = reqwest::Client::new().post(to).header("authorization", token).header("content-type", "application/json").body(body).send().await;
            let Ok(said) = said else { return StatusCode::BAD_GATEWAY.into_response() };
            let status = StatusCode::from_u16(said.status().as_u16()).unwrap();
            (status, [(header::CONTENT_TYPE, "application/json")], said.bytes().await.unwrap_or_default()).into_response()
        }
    };
    let about = move || async move {
        looks.fetch_add(1, Ordering::Relaxed);
        Json(json!({"id": "fake", "name": "Fake", "version": "1.4", "protocol": 2, "does": ["link"]}))
    };
    let app = Router::new().route("/v2/link/{what}", axum::routing::post(answer)).route("/v2/about", get(about));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{}", listener.local_addr()?);
    Ok((url, tokio::spawn(async move { axum::serve(listener, app).await.unwrap() })))
}

struct Stopped(tokio::task::JoinHandle<()>);

impl Drop for Stopped { fn drop(&mut self) { self.0.abort(); } }

/// `ada` and `bea` are members whom an administrator let in, and `root` is one. `eve` came with an invite and typed any
/// address, and `dan` can't come in any more. All have a session of their own.
async fn world(hears: &[&str], acts: &[&str], with_redis: bool) -> Result<World> {
    let (scratch, postgres, db) = isolated_database().await?;
    for (n, name, role, status) in [(1u128, "ada", "user", "active"), (2, "root", "admin", "active"), (3, "bea", "user", "active"), (4, "eve", "user", "active"), (5, "dan", "user", "disabled")] {
        sqlx::query("INSERT INTO users(id,email,name,password_hash,status,role,share_listening) VALUES($1,$2,$3,'unused',$4::user_status,$5::role,true)")
            .bind(uuid(n)).bind(format!("{name}@example.test")).bind(name).bind(status).bind(role).execute(&db).await?;
        sqlx::query("INSERT INTO sessions(id,user_id,expires_at) VALUES($1,$2,now()+interval '1 hour')").bind(hex::encode(Sha256::digest(name))).bind(uuid(n)).execute(&db).await?;
    }
    sqlx::query("UPDATE users SET approved_by=$1,approved_at=created_at+CASE WHEN name='eve' THEN interval '0' ELSE interval '1 hour' END WHERE id<>$1").bind(uuid(2)).execute(&db).await?;
    for (n, title, artist, album, source) in [(MORNING, "Blue Morning", "The Otters", Some("First Light"), None), (RIVER, "Slow River", "Carl Heron", None, None), (DEMO, "Secret Demo", "Ada", None, Some("upload"))] {
        sqlx::query("INSERT INTO tracks(id,title,artist,album,source,stage,duration_sec,file_path) VALUES($1,$2,$3,$4,$5::source,'ready',200,$6)")
            .bind(uuid(n)).bind(title).bind(artist).bind(album).bind(source).bind(format!("{}/acquired/{n}.flac", scratch.0.display())).execute(&db).await?;
    }
    sqlx::query("INSERT INTO user_tracks(user_id,track_id,origin) VALUES($1,$2,'upload')").bind(uuid(1)).bind(uuid(DEMO)).execute(&db).await?;

    let plugin = Fake::start().await;
    let looks = Arc::default();
    let (url, stand) = stand(&plugin, Arc::clone(&looks)).await?;
    let program = plugin.program(hears, acts);
    let run = scratch.0.join("run");
    std::fs::create_dir_all(&run)?;
    let file = run.join("plugins.json");
    std::fs::write(&file, json!([{"id": "fake", "name": "Fake", "url": url, "token": program.token, "does": ["link"], "link": program.asks}]).to_string())?;
    let mut state = fixture(db.clone(), &scratch.0);
    let redis = if with_redis {
        let (process, client, _) = redis_fixture().await?;
        (state.redis, state.browser_auth) = (client, true);
        Some(process)
    } else { None };
    let state = state.with_programs(mint_plugin::Local::read(&file).map_err(anyhow::Error::msg)?).with_links(file);
    let (server, port) = serve(state.clone()).await?;
    Ok(World { db, state, port, plugin, looks, _held: Box::new((scratch, postgres, redis, server, Stopped(stand))) })
}

impl World {
    async fn ask(&self, who: &str, method: &str, path: &str, body: Value) -> Result<Value> {
        let (status, answer) = ask(self.port, Some(who), method, path, Some(body).filter(|body| !body.is_null())).await?;
        ensure!(status < 300, "{who} {method} {path}: {status} {answer}");
        Ok(answer)
    }

    async fn like(&self, who: &str, song: u128) -> Result<()> { self.ask(who, "PUT", &format!("/api/music/likes/{}", uuid(song)), Value::Null).await.map(|_| ()) }

    async fn play(&self, who: &str, song: u128, ms: u64) -> Result<()> {
        self.ask(who, "POST", "/api/music/history", json!({"eventId": Uuid::new_v4(), "trackId": uuid(song), "listenedMs": ms, "completed": ms > 190_000})).await.map(|_| ())
    }

    async fn done(&self, act: &str, input: Value, who: &str) -> Result<Value> {
        let done = self.plugin.call(act, input, Some(&format!("{who}@example.test"))).await;
        ensure!(done.ok, "{act}: {done:?}");
        Ok(done.output)
    }

    /// Why it isn't done: the kind of reason, and what people read.
    async fn refused(&self, act: &str, input: Value, who: &str) -> Result<(Code, String)> {
        let done = self.plugin.call(act, input, Some(&format!("{who}@example.test"))).await;
        Ok((done.code.with_context(|| format!("{act} was done: {}", done.output))?, done.error))
    }

    /// What happens is told one after the other, so all before this is over.
    async fn all_told(&self) {
        self.state.links.tell(Happened::Joined { user: uuid(2) });
        self.plugin.hear("member.joined").await;
    }

    async fn call_ends(&self, act: &str, input: Value, person: Option<Person>) -> Done {
        let id = Uuid::new_v4().to_string();
        self.plugin.ask(&id, act, input, person);
        self.plugin.done(&id).await
    }
}

fn data(event: &Event) -> Value { json!(event.data) }

fn emails(people: &[Person]) -> Vec<&str> { people.iter().map(|person| person.email.as_deref().unwrap_or_default()).collect() }

fn at(path: impl std::fmt::Display) -> Option<String> { Some(format!("{ORIGIN}{path}")) }

#[tokio::test]
async fn plugins_hear_what_happens() -> Result<()> {
    let world = world(&["*"], &[], false).await?;
    let hello = world.plugin.hello().await;
    ensure!((hello.app.id.as_str(), hello.app.name.as_str(), hello.app.address.as_str()) == ("mint", "Mint", ORIGIN) && hello.app.version == version(), "{:?}", hello.app);
    ensure!(hello.offers.events.len() == mint_sources::link::offers().events.len());

    world.like("ada", MORNING).await?;
    let liked = world.plugin.hear("song.liked").await;
    ensure!((liked.title.as_str(), liked.text.as_str()) == ("ada likes “Blue Morning”", "The Otters · First Light"), "{liked:?}");
    ensure!(liked.link == at(format_args!("/app/song/{}", uuid(MORNING))) && liked.item.as_ref().is_some_and(|item| item.kind == "song" && item.id == uuid(MORNING).to_string()));
    ensure!(data(&liked) == json!({"song": uuid(MORNING), "title": "Blue Morning", "artist": "The Otters", "album": "First Light"}), "{liked:?}");
    ensure!(liked.by.as_ref().is_some_and(|by| by.email.as_deref() == Some("ada@example.test") && by.name.as_deref() == Some("ada")) && liked.cause.is_none());

    // Less than half of it isn't listening.
    world.play("ada", RIVER, 20_000).await?;
    world.play("ada", RIVER, 195_000).await?;
    let played = world.plugin.hear("song.played").await;
    ensure!(played.title == "ada listened to “Slow River”" && data(&played)["seconds"] == 195 && data(&played)["completed"] == true && data(&played)["album"] == "", "{played:?}");

    // Songs that a playlist begins with are part of making it.
    let made = world.ask("ada", "POST", "/api/music/collections", json!({"title": "Rain", "description": "For wet days", "trackIds": [uuid(MORNING)]})).await?;
    let id = made["id"].as_str().context("an id")?.to_owned();
    let created = world.plugin.hear("playlist.created").await;
    ensure!((created.title.as_str(), created.text.as_str()) == ("ada made the playlist “Rain”", "For wet days") && created.link == at(format_args!("/app/collection/{id}")), "{created:?}");
    ensure!(data(&created) == json!({"playlist": id, "title": "Rain", "songs": 1, "description": "For wet days", "public": true}), "{created:?}");

    let path = format!("/api/music/collections/{id}");
    world.ask("ada", "PATCH", &path, json!({"action": "invite", "revision": made["revision"], "email": "bea@example.test"})).await?;
    let shared = world.plugin.hear("playlist.shared").await;
    ensure!(shared.title == "ada shared the playlist “Rain” with bea" && emails(&shared.people) == ["bea@example.test"], "{shared:?}");
    world.ask("bea", "POST", &format!("{path}/invitation"), json!({"accept": true})).await?;

    let now = world.ask("ada", "GET", &path, Value::Null).await?;
    world.ask("ada", "PATCH", &path, json!({"action": "append", "revision": now["revision"], "trackIds": [uuid(RIVER), uuid(DEMO)]})).await?;
    let extended = world.plugin.hear("playlist.extended").await;
    ensure!((extended.title.as_str(), extended.text.as_str()) == ("ada added 2 songs to “Rain”", "- Carl Heron – Slow River") && emails(&extended.people) == ["bea@example.test"], "{extended:?}");
    ensure!(data(&extended)["added"] == 2 && data(&extended)["songs"] == 3 && data(&extended)["names"] == "Carl Heron – Slow River", "a file of their own isn't named: {extended:?}");

    // Whoever nobody asked about their address is named without it.
    world.ask("eve", "POST", "/api/music/collections", json!({"title": "Quiet"})).await?;
    let created = world.plugin.hear("playlist.created").await;
    ensure!(created.by.as_ref().is_some_and(|by| by.name.as_deref() == Some("eve") && by.email.is_none() && by.sub.is_none()), "{created:?}");

    // These two come from jobs, whose own tests say when.
    sqlx::query("INSERT INTO music_followed_artists(user_id,artist_id,name) SELECT id,'UCotters','The Otters' FROM users WHERE name IN ('ada','bea','dan')").execute(&world.db).await?;
    sqlx::query("INSERT INTO followed_artist_checks(artist_id) VALUES('UCotters')").execute(&world.db).await?;
    sqlx::query("INSERT INTO artist_releases(artist_id,album_id,title,release_type,year,position,fresh) VALUES('UCotters','MPREsecond','Second Light','ep','2026',0,true)").execute(&world.db).await?;
    world.state.links.tell(Happened::Released { artist: "UCotters".into(), album: "MPREsecond".into() });
    let released = world.plugin.hear("release.appeared").await;
    ensure!((released.title.as_str(), released.text.as_str()) == ("The Otters released “Second Light”", "EP · 2026") && released.link == at("/app/album/MPREsecond"), "{released:?}");
    let mut followers = emails(&released.people);
    followers.sort_unstable();
    ensure!(followers == ["ada@example.test", "bea@example.test"] && data(&released) == json!({"album": "MPREsecond", "title": "Second Light", "artist": "The Otters", "kind": "EP", "year": "2026"}), "{released:?}");
    sqlx::query("INSERT INTO music_weekly_mixes(user_id,week,songs) VALUES($1,'2026-12-28',$2)").bind(uuid(1)).bind(json!([{"title": "New One", "artist": "The Otters"}, {"title": "Another", "artist": ""}])).execute(&world.db).await?;
    world.state.links.tell(Happened::Mixed { user: uuid(1) });
    let mix = world.plugin.hear("mix.ready").await;
    ensure!(mix.text == "- The Otters – New One\n- Another" && emails(&mix.people) == ["ada@example.test"] && data(&mix) == json!({"week": "2026-12-28", "songs": 2, "names": "The Otters – New One\nAnother"}), "{mix:?}");

    ensure!(world.plugin.heard().is_empty(), "{:?}", world.plugin.heard());
    for event in [liked, played, created, shared, extended, released, mix] {
        let text = json!(event).to_string();
        ensure!(!text.contains("acquired") && !text.contains("unused") && !text.contains(&hex::encode(Sha256::digest("ada"))), "{text}");
    }
    Ok(())
}

#[tokio::test]
async fn what_members_keep_to_themselves_is_not_told() -> Result<()> {
    let world = world(&["*"], &["playlist.create"], false).await?;
    world.plugin.hello().await;
    world.ask("ada", "PATCH", "/api/music/preferences", json!({"privateSession": true})).await?;
    world.like("ada", MORNING).await?;
    world.play("ada", MORNING, 195_000).await?;
    world.all_told().await;
    world.ask("ada", "PATCH", "/api/music/preferences", json!({"privateSession": false})).await?;
    sqlx::query("UPDATE users SET share_listening=false WHERE id=$1").bind(uuid(1)).execute(&world.db).await?;
    world.like("ada", RIVER).await?;
    world.all_told().await;
    sqlx::query("UPDATE users SET share_listening=true WHERE id=$1").bind(uuid(1)).execute(&world.db).await?;
    world.like("ada", DEMO).await?;
    world.all_told().await;
    ensure!(world.plugin.heard().is_empty(), "{:?}", world.plugin.heard());
    // A playlist that only its owner can open says so.
    let made = world.done("playlist.create", json!({"title": "Diary", "private": true}), "ada").await?;
    let created = world.plugin.hear("playlist.created").await;
    ensure!(data(&created)["public"] == false && data(&created)["playlist"] == made["playlist"], "{created:?}");
    ensure!(created.cause.is_some(), "it says which call made it, so that nothing goes round in circles");
    ensure!(world.plugin.heard().is_empty(), "{:?}", world.plugin.heard());
    Ok(())
}

#[tokio::test]
async fn a_playlist_that_fills_itself_has_no_number_of_songs() -> Result<()> {
    let world = world(&["playlist.*"], &[], false).await?;
    world.plugin.hello().await;
    let rules = json!({"match": "all", "rules": [{"field": "artist", "operator": "contains", "value": "Otters"}], "sort": "recent", "limit": 50});
    let id: Uuid = sqlx::query_scalar("INSERT INTO music_collections(owner_id,title,rules) VALUES($1,'By otters',$2) RETURNING id").bind(uuid(1)).bind(rules).fetch_one(&world.db).await?;
    world.state.links.tell(Happened::Made { user: uuid(1), playlist: id });
    let created = world.plugin.hear("playlist.created").await;
    // Its owner alone can open it.
    ensure!(created.text == "A playlist that fills itself" && data(&created).get("songs").is_none() && data(&created)["public"] == false, "{created:?}");
    Ok(())
}

#[tokio::test]
async fn people_are_found_by_what_mint_knows_of_them() -> Result<()> {
    let mut world = world(&[], &[], false).await?;
    let who = |sub: Option<&str>, email: Option<&str>| Person { sub: sub.map(str::to_owned), email: email.map(str::to_owned), name: Some("bea".into()) };
    async fn found(world: &World, person: Person) -> Result<Option<String>> { Ok(people::member(&world.state, &person).await?.map(|member| member.name)) }
    ensure!(found(&world, who(None, Some(" ADA@example.test "))).await?.as_deref() == Some("ada"));
    ensure!(found(&world, who(None, Some("root@example.test"))).await?.as_deref() == Some("root"), "administrators are known");
    for (what, email) in [("nobody has it", "zoe@example.test"), ("nobody looked at it", "eve@example.test"), ("they can't come in", "dan@example.test"), ("nothing", " ")] {
        ensure!(found(&world, who(None, Some(email))).await?.is_none(), "{what}");
    }
    ensure!(found(&world, who(None, None)).await?.is_none(), "a name alone is nobody");
    ensure!(found(&world, who(Some("s-ada"), None)).await?.is_none(), "without a Stem its word counts for nothing");

    // With a Stem. Bea's account belongs to somebody else there than her address says.
    let settings = stem::Settings { issuer: "https://stem.example".into(), client_id: "mint".into(), secret: "quiet".into() };
    world.state.stem = Some(Arc::new(stem::Stem::new(settings, [7; 32])?));
    for (n, issuer, sub) in [(3u128, "https://stem.example", "s-bea"), (5, "https://stem.example", "s-dan"), (2, "https://other.example", "s-root")] {
        sqlx::query("UPDATE users SET stem_issuer=$2,stem_sub=$3 WHERE id=$1").bind(uuid(n)).bind(issuer).bind(sub).execute(&world.db).await?;
    }
    ensure!(found(&world, who(Some("s-bea"), None)).await?.as_deref() == Some("bea"));
    ensure!(found(&world, who(Some("s-bea"), Some("ada@example.test"))).await?.as_deref() == Some("bea"), "who they are at Stem wins");
    ensure!(found(&world, who(Some("s-dan"), Some("ada@example.test"))).await?.is_none(), "it is dan, who can't come in");
    ensure!(found(&world, who(Some("s-new"), Some("bea@example.test"))).await?.is_none(), "the address is somebody else's here");
    ensure!(found(&world, who(Some("s-new"), Some("ada@example.test"))).await?.as_deref() == Some("ada"), "she isn't connected yet");
    ensure!(found(&world, who(Some("s-root"), None)).await?.is_none(), "another Stem's people are others");
    let told = people::persons(&world.state, &[uuid(3), uuid(4), uuid(2)]).await?;
    ensure!(told.iter().map(|person| person.sub.as_deref()).collect::<Vec<_>>() == [Some("s-bea"), None, None] && emails(&told) == ["bea@example.test", "", "root@example.test"], "{told:?}");
    Ok(())
}

#[tokio::test]
async fn a_plugin_makes_and_fills_playlists() -> Result<()> {
    let world = world(&[], &["*"], false).await?;
    let list = "The Otters – Blue Morning\n\nslow river\nblue morning\nNobody – Nothing At All";
    let made = world.done("playlist.create", json!({"title": " Standup ", "songs": list, "description": "Before nine"}), "ada").await?;
    let id = made["playlist"].as_str().context("an id")?.to_owned();
    ensure!(made == json!({"playlist": id, "title": "Standup", "link": at(format_args!("/app/collection/{id}")), "added": 2, "missing": ["Nobody – Nothing At All"]}), "{made}");
    let seen = world.ask("bea", "GET", &format!("/api/music/collections/{id}"), Value::Null).await?;
    ensure!(seen["description"] == "Before nine", "every member can open it, as any other: {seen}");
    let hidden = world.done("playlist.create", json!({"title": "Diary", "private": true}), "ada").await?["playlist"].as_str().context("an id")?.to_owned();
    ensure!(ask(world.port, Some("bea"), "GET", &format!("/api/music/collections/{hidden}"), None).await?.0 == 404);

    let more = world.done("playlist.add", json!({"playlist": hidden, "songs": "Blue Morning\nMissing One"}), "ada").await?;
    ensure!(more["added"] == 1 && more["title"] == "Diary" && more["missing"] == json!(["Missing One"]), "{more}");
    ensure!(world.done("playlist.add", json!({"playlist": hidden, "songs": "Blue Morning"}), "ada").await?["added"] == 0, "not twice");

    let lists = world.done("playlist.list", json!({}), "ada").await?;
    let names = |lists: &Value| lists["items"].as_array().map(|items| items.iter().map(|item| item["title"].as_str().unwrap_or_default().to_owned()).collect::<Vec<_>>());
    ensure!(names(&lists) == Some(vec!["Diary".into(), "Standup".into()]) && lists["items"][1]["text"] == "Before nine" && lists["items"][0].get("text").is_none(), "{lists}");
    ensure!(names(&world.done("playlist.list", json!({}), "bea").await?) == Some(vec![]), "only their own and those they share");

    // Somebody else's song, a playlist they can't open, and one they may only listen to.
    ensure!(world.done("playlist.create", json!({"title": "Hers", "songs": "Ada – Secret Demo"}), "bea").await?["missing"] == json!(["Ada – Secret Demo"]));
    ensure!(world.done("playlist.create", json!({"title": "Mine", "songs": "Ada – Secret Demo"}), "ada").await?["added"] == 1);
    ensure!(world.refused("playlist.add", json!({"playlist": hidden, "songs": "Slow River"}), "bea").await?.0 == Code::Missing);
    let (code, why) = world.refused("playlist.add", json!({"playlist": id, "songs": "Slow River"}), "bea").await?;
    ensure!(code == Code::Refused && why == "bea can listen to “Standup”, but not change it", "{why}");
    ensure!(world.refused("playlist.add", json!({"playlist": "standup", "songs": "Slow River"}), "ada").await?.0 == Code::Missing);
    ensure!(world.refused("playlist.play", json!({"playlist": hidden}), "bea").await?.0 == Code::Missing);
    let (code, why) = world.refused("playlist.create", json!({"title": "Long", "songs": "One\n".repeat(501)}), "ada").await?;
    ensure!(code == Code::Wrong && why.contains("501"), "{why}");

    // No session of theirs is left.
    let sessions: i64 = sqlx::query_scalar("SELECT count(*) FROM sessions").fetch_one(&world.db).await?;
    ensure!(sessions == 5, "{sessions}");
    Ok(())
}

#[tokio::test]
async fn nothing_is_done_for_somebody_mint_does_not_know() -> Result<()> {
    let world = world(&[], &["*"], false).await?;
    let inputs = json!({"song.play": {"song": "Blue Morning"}, "playlist.play": {"playlist": Uuid::nil()}, "playlist.create": {"title": "X"}, "playlist.add": {"playlist": Uuid::nil(), "songs": "Blue Morning"}});
    for act in mint_sources::link::offers().acts {
        let input = inputs.get(&act.id).cloned().unwrap_or_else(|| json!({}));
        for who in ["zoe", "eve", "dan"] {
            ensure!(world.refused(&act.id, input.clone(), who).await?.0 == Code::Nobody, "{} for {who}", act.id);
        }
        let done = world.call_ends(&act.id, input, None).await;
        ensure!(!done.ok && done.code.is_some(), "{} for nobody: {done:?}", act.id);
    }
    let made: i64 = sqlx::query_scalar("SELECT count(*) FROM music_collections").fetch_one(&world.db).await?;
    ensure!(made == 0);
    Ok(())
}

#[tokio::test]
async fn a_plugin_only_does_what_it_said() -> Result<()> {
    let world = world(&["member.*"], &["playlist.list"], false).await?;
    ensure!(world.done("playlist.list", json!({}), "ada").await? == json!({"items": []}));
    ensure!(world.refused("playlist.create", json!({"title": "X"}), "ada").await?.0 != Code::Broken);
    ensure!(sqlx::query_scalar::<_, i64>("SELECT count(*) FROM music_collections").fetch_one(&world.db).await? == 0);
    world.like("ada", MORNING).await?;
    world.state.links.tell(Happened::Joined { user: uuid(3) });
    let joined = world.plugin.hear("member.joined").await;
    ensure!(joined.title == "bea joined Mint" && joined.link == at("/app/people") && data(&joined) == json!({"member": uuid(3), "name": "bea"}), "{joined:?}");
    ensure!(world.plugin.heard().is_empty());
    Ok(())
}

#[tokio::test]
async fn other_apps_find_mint_without_signing_in() -> Result<()> {
    let world = world(&[], &[], false).await?;
    let (status, said) = ask(world.port, None, "GET", "/.well-known/apothecary.json", None).await?;
    ensure!(status == 200 && said == apothecary_link::well_known("mint", "Mint"), "{said}");
    Ok(())
}

#[tokio::test]
async fn an_administrator_sees_what_it_does_and_can_switch_it_off() -> Result<()> {
    let world = world(&["mix.ready"], &["playlist.list"], false).await?;
    plugins::spawn(world.state.clone());
    let card = |world: &World| { let port = world.port; async move {
        let (_, all) = ask(port, Some("root"), "GET", "/api/admin/plugins", None).await?;
        anyhow::Ok(all["plugins"].as_array().and_then(|all| all.iter().find(|card| card["name"] == "Fake")).cloned().unwrap_or_default())
    } };
    world.plugin.hello().await;
    let mut seen = Value::Null;
    for _ in 0..50 {
        seen = card(&world).await?;
        if seen["id"].is_string() { break; }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    ensure!(ask(world.port, Some("ada"), "GET", "/api/admin/plugins", None).await?.0 == 403);
    ensure!(seen["version"] == "1.4" && seen["program"] == true && seen["enabled"] == true && seen["resources"] == json!([]) && seen["trouble"].is_null(), "{seen}");
    let says: Vec<&str> = seen["link"]["says"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    ensure!(says.len() == 2 && says[0].starts_with("Hears when: new songs for the week are ready.") && says[1].starts_with("Can: list playlists, also in the name of members"), "{says:?}");

    world.plugin.broken(true);
    world.state.links.tell(Happened::Mixed { user: uuid(1) });
    sqlx::query("INSERT INTO music_weekly_mixes(user_id,week,songs) VALUES($1,'2026-12-28','[]')").bind(uuid(1)).execute(&world.db).await?;
    world.state.links.tell(Happened::Mixed { user: uuid(1) });
    let mut trouble = Value::Null;
    for _ in 0..100 {
        trouble = card(&world).await?["trouble"].clone();
        if !trouble.is_null() { break; }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    ensure!(trouble.as_str().is_some_and(|text| text.contains("500") && text.ends_with('.')), "{trouble}");
    world.plugin.broken(false);
    world.plugin.hear("mix.ready").await;

    let switch = format!("/api/admin/plugins/{}", seen["id"].as_str().context("an id")?);
    world.ask("root", "PUT", &switch, json!({"enabled": false})).await?;
    ensure!(programs(&world.state, &Mutex::default()).await.is_empty());
    let looks = world.looks.load(Ordering::Relaxed);
    let off = card(&world).await?;
    ensure!(off["enabled"] == false && off["trouble"].is_null() && off["link"]["says"] == seen["link"]["says"], "{off}");
    ensure!(world.looks.load(Ordering::Relaxed) == looks, "it was asked how it is");
    world.ask("root", "PUT", &switch, json!({"enabled": true})).await?;
    let again = programs(&world.state, &Mutex::default()).await;
    ensure!(again.len() == 1 && again[0].url.ends_with("/v2/"), "{}", again.len());
    Ok(())
}

#[tokio::test]
async fn nothing_is_told_where_it_cannot_be_written_down() -> Result<()> {
    let world = world(&["member.joined"], &["player.now"], false).await?;
    let file = world.state.links.0.file.with_file_name("elsewhere").join("plugins.json");
    // Nobody can write to this file, whoever they are.
    std::fs::create_dir_all(file.with_file_name("link/.probe"))?;
    std::fs::copy(&world.state.links.0.file, &file)?;
    let state = world.state.clone().with_links(file);
    start(&state, &Router::new());
    let trouble = state.links.trouble("fake").context("nobody is told why")?;
    ensure!(trouble.starts_with("Mint can’t write down what it hears and does, so it does neither (") && trouble.ends_with("run/link of this installation."), "{trouble}");
    ensure!(state.links.0.link.get().is_none() && state.links.0.told.get().is_none());
    Ok(())
}

#[tokio::test]
async fn the_session_of_an_act_ends_with_it_also_when_it_is_cut_off() -> Result<()> {
    let world = world(&[], &["player.now"], false).await?;
    let open = async || sqlx::query_scalar::<_, i64>("SELECT count(*) FROM sessions WHERE user_agent='mint-mcp'").fetch_one(&world.db).await;
    let (began, begins) = tokio::sync::oneshot::channel();
    let act = tokio::spawn({
        let db = world.db.clone();
        async move {
            mint_mcp::as_member(Router::new(), &db, ORIGIN, uuid(1), |_| async {
                let _ = began.send(());
                std::future::pending::<()>().await
            }).await.is_ok()
        }
    });
    begins.await?;
    ensure!(open().await? == 1);
    act.abort();
    for _ in 0..50 {
        if open().await? == 0 { return Ok(()); }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    anyhow::bail!("the session is still there")
}

// ---- Devices ----------------------------------------------------------------------------------------------------

/// A device with Mint open. It does what it is told.
struct Phone { state: Arc<Mutex<Value>>, _work: Stopped }

impl Phone {
    /// `asleep`: it plays nothing before somebody touches it, as a page in a browser.
    async fn start(world: &World, who: &'static str, name: &str, playing: Option<u128>, asleep: bool) -> Result<Self> {
        let now = json!({"playing": playing.is_some(), "time": 30, "duration": 200, "volume": 65, "trackId": playing.map(uuid), "queue": playing.map(uuid).into_iter().collect::<Vec<_>>(), "currentIndex": 0, "shuffle": false, "repeat": 0});
        let device = world.ask(who, "POST", "/api/devices", json!({"name": name, "kind": "web", "state": now})).await?;
        let (id, token, port) = (device["id"].as_str().context("an id")?.to_owned(), device["token"].clone(), world.port);
        let state = Arc::new(Mutex::new(now));
        let kept = state.clone();
        let work = tokio::spawn(async move {
            loop {
                let now = kept.lock().unwrap().clone();
                let Ok((200, told)) = ask(port, Some(who), "POST", &format!("/api/devices/{id}/poll"), Some(json!({"token": token, "state": now}))).await else { return };
                let command = &told["command"];
                if command.is_null() {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    continue;
                }
                let now = {
                    let mut state = kept.lock().unwrap();
                    let order = &command["command"];
                    match order["action"].as_str().unwrap_or_default() {
                        "pause" => state["playing"] = json!(false),
                        "play" => state["playing"] = json!(!asleep),
                        "seek" => state["time"] = order["value"].clone(),
                        "queue" => {
                            if state["trackId"] != order["trackIds"][0] { state["time"] = json!(0); }
                            (state["queue"], state["trackId"]) = (order["trackIds"].clone(), order["trackIds"][0].clone());
                        }
                        "queue-edit" => state["queue"].as_array_mut().unwrap().insert(1, order["edit"]["trackId"].clone()),
                        other => panic!("nobody taught it {other}"),
                    }
                    state.clone()
                };
                let answer = json!({"token": token, "id": command["id"], "sequence": command["sequence"], "success": true, "state": now});
                ask(port, Some(who), "POST", &format!("/api/devices/{id}/ack"), Some(answer)).await.unwrap();
            }
        });
        Ok(Self { state, _work: Stopped(work) })
    }

    fn get(&self, what: &str) -> Value { self.state.lock().unwrap()[what].clone() }

    fn set(&self, what: &str, value: Value) { self.state.lock().unwrap()[what] = value; }

    /// Until Mint has heard of it.
    async fn told(&self) { tokio::time::sleep(Duration::from_millis(400)).await; }
}

#[tokio::test]
#[ignore = "requires a task-owned Redis binary"]
async fn the_music_stops_for_a_meeting_and_goes_on_after_it() -> Result<()> {
    let world = world(&[], &["*"], true).await?;
    // Mint isn't open anywhere.
    ensure!(world.done("player.now", json!({}), "ada").await? == json!({"playing": false}));
    ensure!(world.done("player.pause", json!({}), "ada").await? == json!({"paused": false}));
    ensure!(world.done("player.resume", json!({}), "ada").await? == json!({"playing": false}));
    let (code, why) = world.refused("song.play", json!({"song": "Blue Morning"}), "ada").await?;
    ensure!(code == Code::Later && why == "Mint isn’t open on any device of ada", "{why}");

    let phone = Phone::start(&world, "ada", "Kitchen", Some(MORNING), false).await?;
    let now = world.done("player.now", json!({}), "ada").await?;
    ensure!(now["playing"] == true && now["title"] == "Blue Morning" && now["artist"] == "The Otters" && now["album"] == "First Light" && now["device"] == "Kitchen" && now["seconds"] == 200, "{now}");
    ensure!(world.done("player.now", json!({}), "bea").await? == json!({"playing": false}), "hers alone");
    ensure!(world.done("player.pause", json!({}), "bea").await? == json!({"paused": false}) && phone.get("playing") == true);

    ensure!(world.done("player.pause", json!({}), "ada").await? == json!({"paused": true, "title": "Blue Morning", "artist": "The Otters", "device": "Kitchen"}));
    ensure!(phone.get("playing") == false);
    ensure!(world.done("player.pause", json!({}), "ada").await? == json!({"paused": false}), "once is enough");
    ensure!(world.done("player.resume", json!({}), "ada").await?["playing"] == true && phone.get("playing") == true);

    // Paused by herself, so a meeting that ends changes nothing.
    phone.set("playing", json!(false));
    phone.told().await;
    ensure!(world.done("player.resume", json!({}), "ada").await? == json!({"playing": false}) && phone.get("playing") == false);
    ensure!(world.done("player.resume", json!({"always": true}), "ada").await?["title"] == "Blue Morning" && phone.get("playing") == true);
    // Paused for a meeting, and then she chose another song.
    world.done("player.pause", json!({}), "ada").await?;
    phone.set("trackId", json!(uuid(RIVER)));
    phone.set("queue", json!([uuid(RIVER)]));
    phone.told().await;
    ensure!(world.done("player.resume", json!({}), "ada").await? == json!({"playing": false}) && phone.get("playing") == false);

    // In a private session nobody learns what it is.
    phone.set("playing", json!(true));
    phone.told().await;
    world.ask("ada", "PATCH", "/api/music/preferences", json!({"privateSession": true})).await?;
    ensure!(world.done("player.now", json!({}), "ada").await? == json!({"playing": true, "device": "Kitchen"}));
    ensure!(world.done("player.pause", json!({}), "ada").await? == json!({"paused": true, "device": "Kitchen"}));
    Ok(())
}

#[tokio::test]
#[ignore = "requires a task-owned Redis binary"]
async fn a_plugin_plays_songs_and_playlists() -> Result<()> {
    let world = world(&[], &["*"], true).await?;
    let phone = Phone::start(&world, "ada", "Kitchen", Some(MORNING), false).await?;
    let next = world.done("song.play", json!({"song": "Carl Heron – Slow River", "queue": true}), "ada").await?;
    ensure!(next["title"] == "Slow River" && next["device"] == "Kitchen" && phone.get("trackId") == json!(uuid(MORNING)) && phone.get("queue") == json!([uuid(MORNING), uuid(RIVER)]), "{next}");
    let song = world.done("song.play", json!({"song": "slow river"}), "ada").await?;
    ensure!(song["song"] == json!(uuid(RIVER)) && song["link"] == json!(at(format_args!("/app/song/{}", uuid(RIVER)))) && phone.get("trackId") == json!(uuid(RIVER)), "{song}");
    // Once more, from its beginning.
    phone.set("time", json!(200));
    phone.told().await;
    world.done("song.play", json!({"song": "slow river"}), "ada").await?;
    ensure!(phone.get("time") == json!(0) && phone.get("playing") == true, "{}", phone.get("time"));
    let (code, why) = world.refused("song.play", json!({"song": "Nothing At All"}), "ada").await?;
    ensure!(code == Code::Missing && why == "“Nothing At All” isn’t in Mint", "{why}");

    let list = world.done("playlist.create", json!({"title": "Standup", "songs": "Blue Morning\nSlow River"}), "ada").await?["playlist"].clone();
    let played = world.done("playlist.play", json!({"playlist": list}), "ada").await?;
    ensure!(played["title"] == "Standup" && played["songs"] == 2 && phone.get("queue") == json!([uuid(MORNING), uuid(RIVER)]) && phone.get("playing") == true, "{played}");
    let empty = world.done("playlist.create", json!({"title": "Empty"}), "ada").await?["playlist"].clone();
    let (code, why) = world.refused("playlist.play", json!({"playlist": empty}), "ada").await?;
    ensure!(code == Code::Refused && why == "“Empty” has no song that can be played", "{why}");

    // She closed Mint in the car while it played, and nobody has noticed yet.
    phone.set("playing", json!(false));
    drop(Phone::start(&world, "ada", "Car", Some(MORNING), false).await?);
    phone.told().await;
    sqlx::query("UPDATE connected_devices SET last_seen_at=now()-interval '17 seconds' WHERE name='Car'").execute(&world.db).await?;
    ensure!(world.done("player.now", json!({}), "ada").await?["device"] == "Kitchen");
    ensure!(world.done("song.play", json!({"song": "Blue Morning"}), "ada").await?["device"] == "Kitchen" && phone.get("playing") == true);
    // Or she closes it in this very moment.
    let closes = || async {
        sqlx::query("UPDATE connected_devices SET last_seen_at=now() WHERE name='Car'").execute(&world.db).await?;
        let forgotten = async {
            tokio::time::sleep(Duration::from_millis(600)).await;
            sqlx::query("DELETE FROM connected_devices WHERE name='Car'").execute(&world.db).await
        };
        Ok::<_, anyhow::Error>(forgotten)
    };
    phone.set("playing", json!(false));
    phone.told().await;
    let (song, forgotten) = tokio::join!(world.done("song.play", json!({"song": "Slow River"}), "ada"), closes().await?);
    ensure!(forgotten?.rows_affected() == 1 && song?["device"] == "Kitchen" && phone.get("queue") == json!([uuid(RIVER)]) && phone.get("playing") == true);
    drop(Phone::start(&world, "ada", "Car", Some(MORNING), false).await?);
    phone.told().await;
    let (paused, forgotten) = tokio::join!(world.done("player.pause", json!({}), "ada"), closes().await?);
    ensure!(forgotten?.rows_affected() == 1 && paused?["device"] == "Kitchen" && phone.get("playing") == false);

    let _page = Phone::start(&world, "bea", "Browser", None, true).await?;
    let (code, why) = world.refused("playlist.play", json!({"playlist": list}), "bea").await?;
    ensure!(code == Code::Later && why.contains("Press Play in Mint there once"), "{why}");
    Ok(())
}

#[tokio::test]
#[ignore = "requires a task-owned Redis binary"]
async fn administrators_hear_who_would_like_to_join() -> Result<()> {
    let world = world(&["member.*"], &[], true).await?;
    world.plugin.hello().await;
    let request = json!({"name": "Zoe", "email": "zoe@example.test", "password": "correct horse battery", "confirm": "correct horse battery", "note": "I sing in the choir", "agree": true});
    let (status, answer) = ask(world.port, None, "POST", "/api/browser-auth/request-access", Some(request)).await?;
    ensure!(status < 300, "{status} {answer}");
    let asked = world.plugin.hear("member.asked").await;
    ensure!((asked.title.as_str(), asked.text.as_str()) == ("Zoe asks for an account", "I sing in the choir") && asked.by.is_none() && emails(&asked.people) == ["root@example.test"], "{asked:?}");
    ensure!(data(&asked) == json!({"name": "Zoe", "address": "zoe@example.test", "note": "I sing in the choir"}) && !json!(asked).to_string().contains("horse"), "{asked:?}");
    let zoe: Uuid = sqlx::query_scalar("SELECT id FROM users WHERE name='Zoe'").fetch_one(&world.db).await?;
    world.ask("root", "POST", &format!("/api/admin/accounts/{zoe}/decision"), json!({"approve": true})).await?;
    let joined = world.plugin.hear("member.joined").await;
    ensure!(joined.title == "Zoe joined Mint" && data(&joined)["member"] == json!(zoe), "{joined:?}");
    Ok(())
}
