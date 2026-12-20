//! A stand-in feature: what it is asked, what it learns, and what members get of its answers.
use super::super::tests::{members, raw_status};
use super::*;
use crate::{analysis_read::tests::{isolated_database, serve, state, uuid}, themes::tests::ask as call};
use anyhow::{ensure, Context, Result};
use mint_plugin::{fake::{Fake, Told}, CATALOG};
use std::path::{Path as Folder, PathBuf};

pub(super) const SONG: Uuid = Uuid::from_u128(0x11111111_1111_4111_8111_111111111111);
const SAMPLE: &str = include_str!("../../../../plugin-rs/tests/feature-screen.json");

/// Writes a `plugin.json` like the one in `docs/feature-plugins.md`, with changes.
pub(super) fn write_about(scratch: &Folder, id: &str, change: impl Fn(&mut Value)) -> Result<PathBuf> {
    let mut about: Value = serde_json::from_str(include_str!("../../../../source-rs/tests/feature-manifest.json"))?;
    (about["id"], about["name"]) = (json!(id), json!(format!("The {id}")));
    change(&mut about);
    let folder = scratch.join(id);
    std::fs::create_dir_all(&folder)?;
    std::fs::write(folder.join("plugin.json"), about.to_string())?;
    Ok(folder.join("plugin.json"))
}

/// A server for `fakes` with the members ada, ben (both users) and root, and one song.
pub(super) async fn world(db: &PgPool, scratch: &Folder, fakes: &[&Fake]) -> Result<(State, impl Drop, u16)> {
    members(db).await?;
    sqlx::query("INSERT INTO users(id,email,name,password_hash,status) VALUES($1,'ben@example.test','ben','unused','active')").bind(uuid(3)).execute(db).await?;
    sqlx::query("INSERT INTO sessions(id,user_id,expires_at) VALUES($1,$2,now()+interval '1 hour')").bind(hex::encode(Sha256::digest("ben"))).bind(uuid(3)).execute(db).await?;
    sqlx::query("INSERT INTO tracks(id,title,artist,album,stage,file_path,duration_sec,artwork_url) VALUES($1,'Clair de Lune','Claude Debussy','Suite bergamasque','ready','/synthetic/clair.mp3',300,'https://pictures.example/clair.jpg')")
        .bind(SONG).execute(db).await?;
    let mut state = state(db.clone(), scratch);
    state.acquired_dir = Some("/synthetic".into());
    state.programs = Arc::new(fakes.iter().map(|fake| fake.plugin()).collect::<Vec<_>>().into());
    for fake in fakes { ensure!(settle_in(&state, &fake.plugin()).await); }
    let (server, port) = serve(state.clone()).await?;
    Ok((state, server, port))
}

pub(super) async fn until<F: std::future::Future<Output = Result<bool>>>(what: &str, done: impl Fn() -> F) -> Result<()> {
    for _ in 0..300 {
        if done().await? { return Ok(()); }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    anyhow::bail!("{what} never came")
}

pub(super) async fn alias(db: &PgPool, id: &str, user: u128) -> Result<String> {
    Ok(sqlx::query_scalar("SELECT alias FROM plugin_members m JOIN plugins p ON p.id=m.plugin_id WHERE p.key=$1 AND m.user_id=$2").bind(format!("program:{id}")).bind(uuid(user)).fetch_one(db).await?)
}

pub(super) fn asked(fake: &Fake, what: &str) -> Vec<Value> { fake.calls().into_iter().filter(|call| call.what == what).map(|call| call.question).collect() }

fn sent(id: &str) -> Vec<(String, Value)> { locked(&SENT).iter().filter(|(_, event)| event["data"]["id"] == id).cloned().collect() }

const PRESS: &str = "22222222-2222-4222-8222-222222222222";

fn tap(act: &str, more: Value) -> Option<Value> {
    let mut body = json!({"act": act, "from": {"place": "page", "page": "garden"}, "press": PRESS});
    for (name, value) in more.as_object().into_iter().flatten() { body[name] = value.clone(); }
    Some(body)
}

#[tokio::test]
async fn a_page_is_drawn_for_the_member_who_asks() -> Result<()> {
    let (scratch, _postgres, db) = isolated_database().await?;
    let path = write_about(&scratch.0, "garden", |_| {})?;
    let fake = Fake::feature("garden", "Garden", &[CATALOG], &path).await;
    fake.on_catalog(|path| match path {
        "manifest.json" => Told::Json(json!({"id": "garden", "name": "The garden", "version": "1", "resources": ["catalog", "stream"], "catalogs": []})),
        _ => Told::Missing,
    });
    fake.on_feature(|what, _| match what { "screen" => Told::Json(serde_json::from_str(SAMPLE).unwrap()), _ => Told::Missing });
    let other = Fake::feature("shed", "Shed", &[], &write_about(&scratch.0, "shed", |about| { about["feature"]["knows"] = json!([]); })?).await;
    other.on_feature(|_, _| Told::Json(json!({"title": "Shed", "blocks": []})));
    let (mut state, _server, _) = world(&db, &scratch.0, &[&fake, &other]).await?;
    state.browser_auth = true;
    let (_server, port) = serve(state.clone()).await?;
    greet(&state, &fake.plugin()).await;

    ensure!(call(port, None, "GET", "/api/features/garden/screen/garden", None).await?.0 == 401);
    let (status, page) = call(port, Some("ada"), "GET", "/api/features/garden/screen/garden?ui=1&look=press&light=1&wide=0", None).await?;
    ensure!(status == 200, "{page}");
    let kinds: Vec<&str> = page["blocks"].as_array().context("blocks")?.iter().filter_map(|block| block["kind"].as_str()).collect();
    ensure!(kinds == ["hero", "tabs", "scene", "stats", "songs", "progress", "progress", "bars", "heading", "cards", "rows", "notice", "form", "buttons", "text", "empty", "text"], "{kinds:?}");
    let picture = page["tint"].as_str().context("a tint")?;
    ensure!(picture.starts_with("/api/plugins/") && picture.contains("url=.%2Fart%2Fbed%2F3f9c.png&key="), "{picture}");
    let song = &page["blocks"][4]["songs"];
    ensure!(song[0]["track"]["title"] == "Clair de Lune" && song[0]["note"] == "Bud" && song[0]["track"]["thumb"] == format!("/api/artwork/{SONG}"), "{song}");
    ensure!(song[1]["found"]["title"] == "Rain on Leaves" && song[1]["found"]["importable"] == true && song[1]["found"]["origin"]["from"] == "The garden", "{song}");
    ensure!(page["blocks"][0]["buttons"][0]["tap"]["play"][0]["track"]["id"] == json!(SONG));
    ensure!(page["blocks"][10]["rows"].as_array().map(Vec::len) == Some(1), "only administrators make it rain: {}", page["blocks"][10]);
    ensure!(page["blocks"][16]["text"] == "A block from the future.");
    // The apps' tests read exactly this.
    let fixed = checked(&page);
    let kept = Folder::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/client/tests/fixtures/feature-screen.checked.json");
    if std::env::var_os("MINT_WRITE_FIXTURES").is_some() { std::fs::write(&kept, format!("{fixed:#}\n"))?; }
    ensure!(serde_json::from_str::<Value>(&std::fs::read_to_string(&kept)?)? == fixed, "run this test with MINT_WRITE_FIXTURES=1 to write it anew");
    let found = song[1]["found"]["provider_id"].as_str().context("an id")?;
    ensure!(songs::find(&state, found).await?.is_some(), "it can be played like one that was listed");

    let (_, page) = call(port, Some("root"), "GET", "/api/features/garden/screen/garden", None).await?;
    ensure!(page["blocks"][10]["rows"][1]["tap"] == json!({"act": "admin.rain"}));

    // Pages that aren't there, aren't for this member, or have an odd item.
    for (who, path, wanted) in [("ada", "manage", 403), ("root", "manage", 200), ("ada", "nowhere", 404), ("ada", "plant/p42", 200), ("ada", "plant/p%2042", 404)] {
        ensure!(call(port, Some(who), "GET", &format!("/api/features/garden/screen/{path}"), None).await?.0 == wanted, "{who} at {path}");
    }
    ensure!(call(port, Some("ada"), "GET", "/api/features/nobody/screen/garden", None).await?.0 == 404);
    for (method, path) in [("GET", "server"), ("PUT", "server"), ("POST", "run/night")] {
        ensure!(call(port, Some("ada"), method, &format!("/api/features/garden/{path}"), Some(json!({}))).await?.0 == 403, "{method} {path}");
    }

    // What the plugins learn.
    let first = &asked(&fake, "screen")[0];
    ensure!(first["page"] == "garden" && first["app"] == json!({"ui": 1, "look": "press", "light": true, "wide": false}));
    ensure!(first["who"]["name"] == "ada" && first["who"]["admin"] == false && first["who"]["settings"] == json!({"garden_name": "", "sky": "real", "auto": true, "shared": false}), "{first}");
    ensure!(first["server"] == json!({"speed": "usual", "waterings": 3, "visitors": true, "magic_word": null}), "{first}");
    ensure!(call(port, Some("ada"), "GET", "/api/features/shed/screen/garden", None).await?.0 == 200);
    let shed = &asked(&other, "screen")[0];
    let ids: Vec<&str> = [first, &asked(&fake, "screen")[1], shed].iter().filter_map(|question| question["who"]["id"].as_str().map(|id| &*id.to_owned().leak())).collect();
    ensure!(ids.len() == 3 && ids[0] != ids[1] && ids[0] != ids[2] && ids.iter().all(|id| id.starts_with("m_") && id.len() == 24), "{ids:?}");
    ensure!(shed["who"].get("name").is_none());
    for question in asked(&fake, "screen").iter().chain([shed]) {
        let text = question.to_string();
        ensure!(!text.contains("example.test") && !text.contains("mint_session") && !text.contains(&uuid(1).to_string()) && !text.contains(&hex::encode(Sha256::digest("ada"))), "{text}");
    }

    // An app's own token does as well as a browser's cookie.
    let app = reqwest::Client::new().get(format!("http://127.0.0.1:{port}/api/features/garden/screen/garden"));
    ensure!(app.header("authorization", "Bearer ma_ada").send().await?.status() == 200);
    Ok(())
}

/// The same for every run: ids and keys that are made by chance get a place in their order.
fn checked(page: &Value) -> Value {
    let text = page.to_string();
    let plugin = regex::Regex::new("/api/plugins/[0-9a-f-]{36}/").unwrap().replace_all(&text, "/api/plugins/44444444-4444-4444-8444-444444444444/").into_owned();
    let signed = regex::Regex::new("key=[0-9a-f]{32}").unwrap().replace_all(&plugin, "key=0123456789abcdef0123456789abcdef").into_owned();
    serde_json::from_str(&signed).unwrap()
}

#[tokio::test]
async fn nothing_gets_out_that_mint_cannot_check() -> Result<()> {
    let (scratch, _postgres, db) = isolated_database().await?;
    let fake = Fake::feature("odd", "Odd", &[], &write_about(&scratch.0, "odd", |about| { about["feature"]["may"] = json!([]); })?).await;
    let (state, _server, _) = world(&db, &scratch.0, &[&fake]).await?;
    let (hidden, late): (Uuid, Uuid) = (Uuid::from_u128(7), Uuid::from_u128(8));
    sqlx::query("INSERT INTO tracks(id,title,artist,source,stage,file_path) VALUES($1,'Somebody’s own','Ben','upload','ready','/synthetic/own.mp3'),($2,'Not here yet','Ben',NULL,'queued',NULL)").bind(hidden).bind(late).execute(&db).await?;
    let kit = find(&state, "odd").await?.context("the feature")?;
    let asker = Asker::new(&db, kit, uuid(1)).await?;
    let draw = |blocks: Value| { let (state, asker) = (&state, &asker); async move {
        let answer = json!({"title": "Odd", "blocks": blocks});
        anyhow::Ok(screen::Drawer::new(state, asker, &answer).await?.screen(&answer).context("a page")?)
    } };
    let bad = [json!({"web": "http://music.example/"}), json!({"web": "javascript:alert(1)"}), json!({"web": "https://ada:word@music.example/"}), json!({"open": "admin"}), json!({"page": "manage"}), json!({"page": "nowhere"}),
        json!({"act": "admin.rain"}), json!({"act": "a b"}), json!({"act": "water", "with": {"much": "x".repeat(3000)}}), json!({"playlist": {"name": "Mine", "songs": [SONG]}}), json!({"play": [{"song": hidden}]}),
        json!({"own": {"type": "album", "id": "a", "name": "A"}}), json!({"sheet": {"title": "Empty", "blocks": []}}), json!({"nothing": 1}), json!(null)];
    for tap in bad {
        let page = draw(json!([{"kind": "buttons", "buttons": [{"label": "Bad", "tap": tap}]}, {"kind": "rows", "rows": [{"title": "Bad", "tap": tap}]}, {"kind": "cards", "cards": [{"title": "Good", "tap": tap}]}])).await?;
        let left = page["blocks"].as_array().context("blocks")?;
        ensure!(left.last().is_some_and(|card| card["cards"] == json!([{"title": "Good"}])) && left.len() == if tap.is_null() { 2 } else { 1 }, "{tap} became {page}");
    }
    let pictures = ["https://pictures.example/a.png", "http://127.0.0.1/a.png", "art/../secret.png", "art/a.svg", "art//a.png", "/api/plugins/x/picture", "art/.a.png", "data:image/png;base64,AA=="];
    for picture in pictures { ensure!(draw(json!([{"kind": "hero", "title": "T", "picture": picture}])).await?["blocks"][0].get("picture").is_none(), "{picture}"); }
    // Songs this member can't play.
    let page = draw(json!([{"kind": "songs", "songs": [{"song": hidden}, {"song": late}, {"song": SONG}, {"song": "x"}]}, {"kind": "songs", "songs": [{"song": hidden}]}])).await?;
    ensure!(page["blocks"].as_array().map(Vec::len) == Some(1) && page["blocks"][0]["songs"].as_array().map(Vec::len) == Some(1), "{page}");
    // What was never heard of is gone, what is too much is cut.
    let page = draw(json!([{"kind": "text", "text": "x".repeat(5000), "html": "<script>"}, {"kind": "notice", "text": "Hm", "icon": "skull", "tone": "#ff0000", "color": "#fff"}])).await?;
    ensure!(page["blocks"][0]["text"].as_str().map(str::len) == Some(4000) && page["blocks"][1] == json!({"kind": "notice", "text": "Hm", "tone": "plain"}) && !page.to_string().contains("script"), "{page}");
    let cards = |n: usize| json!({"kind": "cards", "cards": vec![json!({"title": "Card"}); n]});
    let page = draw(Value::from(vec![cards(80); 8])).await?;
    let counts: Vec<usize> = page["blocks"].as_array().context("blocks")?.iter().map(|block| block["cards"].as_array().map_or(0, Vec::len)).collect();
    ensure!(counts == [60, 60, 60, 60, 60], "{counts:?}");
    ensure!(draw(Value::from(vec![json!({"kind": "text", "text": "Hi"}); 90])).await?["blocks"].as_array().map(Vec::len) == Some(60));
    let sheet = json!({"sheet": {"title": "More", "blocks": [{"kind": "tabs", "tabs": [{"name": "A", "page": "garden"}, {"name": "B", "page": "book"}]}, {"kind": "text", "text": "In"}, {"kind": "buttons", "buttons": [{"label": "Again", "tap": {"sheet": {"title": "B", "blocks": [{"kind": "text", "text": "C"}]}}}]}]}});
    let page = draw(json!([{"kind": "buttons", "buttons": [{"label": "Open", "tap": sheet}]}])).await?;
    ensure!(page["blocks"][0]["buttons"][0]["tap"]["sheet"]["blocks"] == json!([{"kind": "text", "text": "In"}]), "{page}");
    // A reply opens nothing outside and presses nothing.
    let answer = json!({"say": "y".repeat(300), "do": [{"web": "https://music.example/"}, {"act": "more"}, {"page": "book"}, {"copy": "never reached"}]});
    let reply = screen::Drawer::new(&state, &asker, &answer).await?.reply(&answer);
    let tap = json!({"do": [{"page": "garden", "instead": true}, {"copy": "x", "instead": true}]});
    ensure!(screen::Drawer::new(&state, &asker, &tap).await?.reply(&tap)["do"] == json!([{"page": "garden", "instead": true}, {"copy": "x"}]));
    ensure!(reply["do"] == json!([{"page": "book"}]) && reply["say"].as_str().map(str::len) == Some(200), "{reply}");
    Ok(())
}

#[tokio::test]
async fn buttons_menus_and_forms_reach_the_plugin_checked() -> Result<()> {
    let (scratch, _postgres, db) = isolated_database().await?;
    let mut fake = Fake::feature("acts", "Acts", &[], &write_about(&scratch.0, "acts", |about| { about["feature"]["artist"] = json!(true); about["feature"]["companion"] = json!(true); })?).await;
    fake.on_feature(|what, question| match (what, question["act"].as_str()) {
        ("screen", _) => Told::Json(serde_json::from_str(SAMPLE).unwrap()),
        ("home", _) => Told::Json(json!({"card": {"title": "Three in bloom", "tap": {"page": "garden"}}})),
        ("panel", _) => Told::Json(json!({"blocks": [{"kind": "text", "text": question["song"]["title"]}], "colors": ["#000000", "#FFFFFF"]})),
        ("artist", _) => Told::Json(json!({"blocks": [{"kind": "text", "text": question["artist"]["name"]}, {"kind": "rows", "rows": [{"title": "Oslo", "tap": {"web": "http://tickets.example/"}}]}]})),
        ("companion", _) => Told::Json(json!({"companion": {"name": "Pip", "color": "#FFAA00", "frames": ["(o.o)\n ~", "\u{1b}(-.-)", 7], "dance": [], "pace": 1, "beat": 9, "held": ["(O.O)"], "acts": [{"frames": ["(._.)", "(.-.)"], "step": 9, "pace": 1}, {"frames": []}], "say": {"id": "1", "text": question["song"]["title"].as_str().unwrap_or("Hi"), "button": {"label": "Play it", "tap": {"play": [{"song": SONG}]}}}, "tap": {"act": "water"}, "buttons": [{"label": "Out", "tap": {"web": "http://bad.example"}}]}})),
        ("act", Some("water")) => Told::Json(json!({"say": "Watered", "refresh": true})),
        ("act", Some("rename")) => Told::Refused(json!({"error": "That name is taken.", "field": "name"})),
        ("act", Some("plant" | "plant_best" | "admin.rain" | "daily")) => Told::Json(json!({})),
        ("act", Some("lost")) => Told::Missing,
        _ => Told::Broken,
    });
    let (_, _server, port) = world(&db, &scratch.0, &[&fake]).await?;
    let act = "/api/features/acts/act";
    let send = |who: &'static str, body: Option<Value>| call(port, Some(who), "POST", act, body);
    ensure!(send("ada", tap("water", json!({"with": {"plant": "p42"}}))).await? == (200, json!({"say": "Watered", "refresh": true})));
    let got = asked(&fake, "act").pop().context("a question")?;
    ensure!(got["act"] == "water" && got["with"] == json!({"plant": "p42"}) && got["input"] == json!({}) && got["press"] == PRESS && got["from"] == json!({"place": "page", "page": "garden"}) && got["who"]["name"] == "ada", "{got}");

    ensure!(send("ada", tap("admin.rain", json!({}))).await?.0 == 403 && send("root", tap("admin.rain", json!({}))).await?.0 == 200);
    ensure!(send("ada", tap("water", json!({"from": {"place": "page", "page": "manage"}}))).await?.0 == 403);
    for odd in [json!({"from": {"place": "roof"}}), json!({"with": [1]}), json!({"input": {"a": {"b": 1}}}), json!({"input": {"a": "x".repeat(2001)}})] {
        ensure!(send("ada", tap("water", odd.clone())).await?.0 == 400, "{odd}");
    }
    ensure!(send("ada", tap("lost", json!({}))).await? == (404, json!({"error": "That isn’t here any more."})));

    // A form is checked once Mint has shown it.
    ensure!(call(port, Some("ada"), "GET", "/api/features/acts/screen/garden", None).await?.0 == 200);
    let (status, why) = send("ada", tap("rename", json!({"input": {"name": "x".repeat(41)}}))).await?;
    ensure!(status == 422 && why == json!({"error": "Up to 40 letters fit here.", "field": "name"}), "{why}");
    ensure!(send("ada", tap("rename", json!({"input": {}}))).await?.1["field"] == "name");
    let before = asked(&fake, "act").len();
    ensure!(send("ada", tap("rename", json!({"input": {"name": " Ada’s ", "more": 1}}))).await? == (422, json!({"error": "That name is taken.", "field": "name"})));
    let acts = asked(&fake, "act");
    ensure!(acts.len() == before + 1 && acts[before]["input"] == json!({"name": "Ada’s"}), "{acts:?}");
    ensure!(send("ada", tap("daily", json!({"input": {"on": true}}))).await?.0 == 200);

    // Menus of songs and albums; only songs this member can play go along.
    let menu = |act: &str, about: Value| tap(act, json!({"from": {"place": "menu"}, "about": about}));
    ensure!(send("ada", menu("plant", json!({"kind": "song", "id": SONG}))).await?.0 == 200);
    let song = asked(&fake, "act").pop().context("a question")?["about"].clone();
    ensure!(song == json!({"kind": "song", "song": {"id": SONG, "title": "Clair de Lune", "artist": "Claude Debussy", "album": "Suite bergamasque", "seconds": 300, "color": null}}), "{song}");
    ensure!(send("ada", menu("plant_best", json!({"kind": "album", "title": "Suite", "songs": [SONG, Uuid::from_u128(5)]}))).await?.0 == 200);
    ensure!(asked(&fake, "act").pop().context("a question")?["about"]["songs"].as_array().map(Vec::len) == Some(1));
    for (wrong, status) in [(menu("plant", json!({"kind": "album", "songs": [SONG]})), 400), (menu("plant", json!({"kind": "song", "id": Uuid::from_u128(5)})), 404)] {
        ensure!(send("ada", wrong.clone()).await?.0 == status, "{wrong:?}");
    }
    // The form of a sheet that an entry opened still says it comes from the menu.
    ensure!(send("ada", menu("water", json!({"kind": "song", "id": SONG}))).await?.0 == 200);

    let (_, cards) = call(port, Some("ada"), "GET", "/api/features/home", None).await?;
    ensure!(cards == json!({"cards": [{"feature": "acts", "card": {"title": "Three in bloom", "tap": {"page": "garden"}}}]}), "{cards}");
    let (status, panel) = call(port, Some("ada"), "GET", &format!("/api/features/acts/panel?song={SONG}&wide=1"), None).await?;
    ensure!(status == 200 && panel == json!({"blocks": [{"kind": "text", "text": "Clair de Lune"}], "colors": ["#000000", "#ffffff"]}), "{panel}");
    ensure!(call(port, Some("ada"), "GET", &format!("/api/features/acts/panel?song={}", Uuid::from_u128(5)), None).await?.0 == 404);
    let page = |name: &str| format!("/api/features/acts/artist?name={name}&wide=1");
    let (status, part) = call(port, Some("ada"), "GET", &page("Sigur%20R%C3%B3s%20%26%20Co"), None).await?;
    ensure!(status == 200 && part == json!({"blocks": [{"kind": "text", "text": "Sigur Rós & Co"}]}), "{status} {part}");
    let question = asked(&fake, "artist").pop().context("a question")?;
    ensure!(question["artist"] == json!({"name": "Sigur Rós & Co"}) && question["app"]["wide"] == true && question["who"]["name"] == "ada", "{question}");
    for (who, name, wanted) in [(None, "Ada", 401), (Some("ada"), "", 400), (Some("ada"), "a%0Ab", 400)] { ensure!(call(port, who, "GET", &page(name), None).await?.0 == wanted, "{name}"); }
    ensure!(send("ada", tap("water", json!({"from": {"place": "artist"}}))).await?.0 == 200);

    let (status, pet) = call(port, Some("ada"), "GET", "/api/features/acts/companion", None).await?;
    ensure!(status == 200 && pet["companion"]["frames"] == json!(["(o.o)\n ~   ", "(-.-)"]) && pet["companion"]["tap"]["act"] == "water" && pet["companion"]["pace"] == 250 && pet["companion"]["say"]["text"] == "Hi" && pet["companion"]["dance"].is_null(), "companion {status} {pet}");
    let pet = &pet["companion"];
    ensure!(pet["acts"] == json!([{"frames": ["(._.)", "(.-.)"], "step": 3, "pace": 120}]) && pet["beat"] == 200 && pet["held"] == json!(["(O.O)"]) && pet["say"]["button"]["tap"]["play"][0]["track"]["id"] == json!(SONG), "{pet}");
    // It hears what plays, but nothing of a private session.
    let listening = format!("/api/features/acts/companion?song={SONG}");
    let (_, pet) = call(port, Some("ada"), "GET", &listening, None).await?;
    ensure!(pet["companion"]["say"]["text"] == "Clair de Lune" && asked(&fake, "companion").pop().context("a question")?["song"]["id"] == json!(SONG), "{pet}");
    sqlx::query("INSERT INTO music_preferences(user_id,private_session) VALUES($1,true) ON CONFLICT(user_id) DO UPDATE SET private_session=true").bind(uuid(1)).execute(&db).await?;
    ensure!(call(port, Some("ada"), "GET", &listening, None).await?.1["companion"]["say"]["text"] == "Hi");
    ensure!(send("ada", tap("water", json!({"from": {"place": "companion"}}))).await?.0 == 200);

    // Down: a passing trouble of the plugin's, not of Mint's.
    fake.stop().await;
    let (status, why) = send("ben", tap("water", json!({}))).await?;
    ensure!(status == 424 && why == json!({"error": "The acts isn’t answering right now."}), "{status} {why}");
    let trouble: Option<String> = sqlx::query_scalar("SELECT trouble FROM plugins WHERE key='program:acts'").fetch_one(&db).await?;
    ensure!(trouble.as_deref() == Some(SILENT));
    ensure!(call(port, Some("ada"), "GET", "/api/features/home", None).await? == (200, json!({"cards": []})));
    let mut last = 0;
    for _ in 0..ACTS + 1 { last = send("root", tap("a b", json!({}))).await?.0; }
    ensure!(last == 429, "{last}");
    Ok(())
}

#[tokio::test]
async fn what_members_do_reaches_the_plugin_once_and_in_order() -> Result<()> {
    let (scratch, _postgres, db) = isolated_database().await?;
    let quiet = write_about(&scratch.0, "deaf", |about| { about["feature"]["hears"] = json!([]); about["feature"]["schedule"] = json!([]); })?;
    let (fake, deaf) = (Fake::feature("ears", "Ears", &[], &write_about(&scratch.0, "ears", |about| about["feature"]["schedule"] = json!([]))?).await, Fake::feature("deaf", "Deaf", &[], &quiet).await);
    let up = Arc::new(AtomicBool::new(false));
    let ready = up.clone();
    fake.on_feature(move |_, _| if ready.load(Ordering::Relaxed) { Told::Json(json!({"ok": true})) } else { Told::Broken });
    deaf.on_feature(|_, _| Told::Json(json!({"ok": true})));
    let (_, _server, port) = world(&db, &scratch.0, &[&fake, &deaf]).await?;
    let play = |user: u128, n: u128| { let db = db.clone(); async move {
        let mut tx = db.begin().await?;
        let input = music_state::HistoryInput { event_id: Uuid::from_u128(n), track_id: SONG, listened_ms: 298_000, completed: true, started_at: DateTime::from_timestamp_millis(1_766_000_000_000) };
        let recorded = music_state::record_history_in_tx(&mut tx, uuid(user), input).await.map_err(|_| anyhow::anyhow!("history"))?;
        tx.commit().await?;
        anyhow::Ok(recorded)
    } };
    let like = |user: u128, liked: bool| { let db = db.clone(); async move {
        let mut tx = db.begin().await?;
        music_state::set_like_in_tx(&mut tx, uuid(user), SONG, liked).await.map_err(|_| anyhow::anyhow!("likes"))?;
        tx.commit().await?;
        anyhow::Ok(())
    } };
    ensure!(play(1, 101).await? && !play(1, 101).await?);
    for liked in [true, true, false, false] { like(1, liked).await?; }
    // Who turned it off isn't heard any more, and the last it hears of them is that.
    let off = call(port, Some("ben"), "PUT", "/api/features/ears/settings", Some(json!({"on": false}))).await?;
    ensure!(off.0 == 200 && off.1["on"] == false);
    play(3, 102).await?;
    // It is down and nothing is lost.
    until("a first try", || async { Ok(!asked(&fake, "events").is_empty()) }).await?;
    up.store(true, Ordering::Relaxed);
    let heard = || -> Vec<Value> { asked(&fake, "events").last().and_then(|question| question["events"].as_array().cloned()).unwrap_or_default() };
    let waiting = || async { Ok(sqlx::query_scalar::<_, i64>("SELECT count(*) FROM plugin_events").fetch_one(&db).await? == 0) };
    until("the events", waiting).await?;
    let events = heard();
    let kinds: Vec<&str> = events.iter().filter_map(|event| event["kind"].as_str()).collect();
    ensure!(kinds == ["played", "liked", "unliked", "settings"], "{events:?}");
    let ben = alias(&db, "ears", 3).await?;
    ensure!(events[3]["who"]["id"] == ben.as_str() && events[3]["on"] == false, "{}", events[3]);
    let ada = alias(&db, "ears", 1).await?;
    ensure!(events[0]["at"] == 1_766_000_000_000i64 && events[0]["listened"] == 298 && events[0]["completed"] == true && events[0]["song"]["title"] == "Clair de Lune" && events[0]["who"]["id"] == ada.as_str() && events[0]["who"]["name"] == "ada", "{}", events[0]);

    let (status, mine) = call(port, Some("ada"), "PUT", "/api/features/ears/settings", Some(json!({"values": {"sky": "night"}}))).await?;
    ensure!(status == 200 && mine["fields"][1]["value"] == "night" && mine["knows"].as_array().map(Vec::len) == Some(3), "{mine}");
    until("the settings", waiting).await?;
    ensure!(heard()[0]["kind"] == "settings" && heard()[0]["who"]["settings"]["sky"] == "night" && heard()[0]["on"] == true);
    let told = asked(&fake, "events").len();
    call(port, Some("ada"), "PUT", "/api/features/ears/settings", Some(json!({"on": true, "notices": false, "values": {"sky": "night"}}))).await?;
    ensure!(waiting().await? && asked(&fake, "events").len() == told, "nothing of that is for the plugin");
    // Erased: a new stranger from now on, with nothing kept of the old one.
    let (status, after) = call(port, Some("ada"), "POST", "/api/features/ears/erase", Some(json!({}))).await?;
    ensure!(status == 200 && after["fields"][1]["value"] == "real" && after["on"] == true, "{after}");
    until("leaving", waiting).await?;
    ensure!(heard()[0]["kind"] == "left" && heard()[0]["why"] == "erased" && heard()[0]["who"] == json!({"id": ada}), "{:?}", heard());
    let anew = alias(&db, "ears", 1).await?;
    ensure!(anew != ada);
    // An account that is deleted takes what wasn't told yet with it.
    let mut tx = db.begin().await?;
    heard::note(&mut tx, uuid(1), "played", SONG, json!({})).await?;
    account_removal::remove(&mut tx, uuid(1), None).await?;
    tx.commit().await?;
    until("the last word", waiting).await?;
    ensure!(heard().len() == 1 && heard()[0]["why"] == "deleted" && heard()[0]["who"]["id"] == anew.as_str(), "{:?}", heard());
    ensure!(asked(&deaf, "events").is_empty(), "it didn’t ask to hear anything");
    Ok(())
}

#[tokio::test]
async fn news_and_messages_find_the_right_member() -> Result<()> {
    let (scratch, _postgres, db) = isolated_database().await?;
    let path = write_about(&scratch.0, "news", |about| about["feature"]["schedule"] = json!([]))?;
    let fake = Fake::feature("news", "News", &[], &path).await;
    fake.on_feature(|_, _| Told::Json(json!({"title": "Page", "blocks": []})));
    let (state, _server, port) = world(&db, &scratch.0, &[&fake]).await?;
    for who in ["ada", "root"] { ensure!(call(port, Some(who), "GET", "/api/features/news/screen/garden", None).await?.0 == 200); }
    call(port, Some("ben"), "GET", "/api/features/news/settings", None).await?;
    let (ada, ben) = (alias(&db, "news", 1).await?, alias(&db, "news", 3).await?);
    until("the first question", || async { Ok(!asked(&fake, "news").is_empty()) }).await?;
    write_about(&scratch.0, "news", |about| { about["version"] = json!("0.2.0"); about["feature"]["schedule"] = json!([]); about["feature"]["pages"][1]["name"] = json!("A plant"); })?;
    let lists = || locked(&SENT).iter().filter(|(to, _)| to == "mint:public").count();
    let before = lists();
    fake.start_again();
    until("a new list", || async { Ok(lists() > before && told(&state, Some(uuid(1)), false).await.0[0]["pages"][1]["name"] == "A plant") }).await?;
    let board = fake.board();
    board.changed(&ada, &["garden", "plant/p42", "manage", "nowhere"]);
    board.changed("everyone", &["neighbours"]);
    board.changed("admins", &["manage"]);
    board.changed("m_nobody", &["garden"]);
    let notice = |to: &str, key: &str, title: &str| board.tell(json!({"to": to, "notice": {"key": key, "title": title, "text": "It took five plays.", "icon": "flower", "page": "plant", "item": "p42", "picture": "art/a.png", "html": "<b>"}}));
    notice(&ada, "bloom:p42", "Clair de Lune is in bloom");
    notice(&ada, "bloom:p42", "Again");
    notice("everyone", "all", "To all");
    let first = format!("mint:user:{}", uuid(1));
    until("the news", || async { Ok(sent("news").len() >= 4) }).await?;
    let mut got: Vec<(String, Value)> = sent("news").into_iter().filter(|(_, event)| event["data"]["notice"].is_null()).map(|(to, event)| (to, event["data"]["changed"].clone())).collect();
    got.sort_by_key(|(to, changed)| format!("{to}{changed}"));
    ensure!(got == [("mint:admin".into(), json!(["manage"])), ("mint:members".into(), json!(["neighbours"])), (first.clone(), json!(["garden", "plant/p42"]))], "{got:?}");
    let messages: Vec<(String, Value)> = sent("news").into_iter().filter(|(_, event)| !event["data"]["notice"].is_null()).collect();
    ensure!(messages.len() == 1 && messages[0].0 == first && messages[0].1["data"]["notice"]["title"] == "Clair de Lune is in bloom" && messages[0].1["data"]["notice"].get("html").is_none(), "{messages:?}");

    let (told, ..) = told(&state, Some(uuid(1)), false).await;
    ensure!(told[0]["unseen"] == 1 && told[0]["pages"].as_array().map(Vec::len) == Some(5) && told[0]["notices"] == true, "{told}");
    let (_, list) = call(port, Some("ada"), "GET", "/api/features/notices", None).await?;
    let message = &list["notices"][0];
    ensure!(message["feature"] == "news" && message["seen"] == false && message["page"] == "plant" && message["item"] == "p42" && message["picture"].as_str().is_some_and(|url| url.starts_with("/api/plugins/")), "{list}");
    ensure!(call(port, Some("ben"), "GET", "/api/features/notices", None).await?.1 == json!({"notices": []}));
    ensure!(call(port, Some("ben"), "POST", "/api/features/notices/seen", Some(json!({"ids": [message["id"]]}))).await?.0 == 200);
    ensure!(call(port, Some("ada"), "GET", "/api/features/notices", None).await?.1["notices"][0]["seen"] == false, "only one’s own");
    ensure!(call(port, Some("ada"), "POST", "/api/features/notices/seen", Some(json!({"ids": [message["id"]]}))).await?.0 == 200);
    ensure!(call(port, Some("ada"), "GET", "/api/features/notices", None).await?.1["notices"][0]["seen"] == true);

    // Twenty a day, and none for somebody who doesn't want them.
    for n in 0..25 { notice(&ada, &format!("n{n}"), "Another"); }
    call(port, Some("ben"), "PUT", "/api/features/news/settings", Some(json!({"notices": false}))).await?;
    notice(&ben, "for ben", "Hello");
    board.changed(&ben, &["garden"]);
    until("the last news", || async { Ok(sent("news").iter().any(|(to, _)| *to == format!("mint:user:{}", uuid(3)))) }).await?;
    let counts: Vec<(Uuid, i64)> = sqlx::query_as("SELECT user_id,count(*) FROM plugin_notices GROUP BY user_id").fetch_all(&db).await?;
    ensure!(counts == [(uuid(1), 20)], "{counts:?}");
    let trouble: Option<String> = sqlx::query_scalar("SELECT trouble FROM plugins").fetch_one(&db).await?;
    ensure!(trouble.is_some_and(|trouble| trouble.contains("too many messages")));
    let (epoch, after): (Option<String>, i64) = sqlx::query_as("SELECT epoch,after FROM plugin_features").fetch_one(&db).await?;
    ensure!(epoch.is_some() && after >= 33, "{after}");

    // However much it says, each member hears of it once in a while. Everybody's news has no pages for administrators.
    let before = sent("news").len();
    for n in 0..400 { board.changed(&ada, &[&format!("plant/p{n}")]); board.changed("everyone", &["home", "manage"]); }
    board.changed(&ben, &["panel"]);
    until("the flood", || async { Ok(sent("news")[before..].iter().any(|(_, event)| event["data"]["changed"] == json!(["panel"]))) }).await?;
    let flood = sent("news")[before..].to_vec();
    ensure!(flood.len() <= 25, "{} events", flood.len());
    ensure!(flood.iter().filter(|(to, _)| *to == first).all(|(_, event)| event["data"]["changed"].as_array().is_some_and(|changed| changed.len() <= 50 && !changed.is_empty())));
    ensure!(flood.iter().any(|(to, event)| to == "mint:members" && event["data"]["changed"] == json!(["home"])) && flood.iter().any(|(to, event)| to == "mint:admin" && event["data"]["changed"] == json!(["manage"])), "{flood:?}");
    Ok(())
}

#[tokio::test]
async fn settings_are_checked_and_secrets_stay_in_mint() -> Result<()> {
    let _lock = crate::analysis_admin::tests::ENCRYPTION_KEY_LOCK.lock().await;
    let before = std::env::var_os("ENCRYPTION_KEY");
    std::env::set_var("ENCRYPTION_KEY", base64::engine::general_purpose::STANDARD.encode([66u8; 32]));
    let done = settings_and_secrets().await;
    match before { Some(key) => std::env::set_var("ENCRYPTION_KEY", key), None => std::env::remove_var("ENCRYPTION_KEY") }
    done
}

async fn settings_and_secrets() -> Result<()> {
    let (scratch, _postgres, db) = isolated_database().await?;
    let mut fake = Fake::feature("safe", "Safe", &[], &write_about(&scratch.0, "safe", |_| {})?).await;
    fake.on_feature(|_, _| Told::Json(json!({"title": "Page", "blocks": []})));
    let (_, _server, port) = world(&db, &scratch.0, &[&fake]).await?;
    let (mine, server) = ("/api/features/safe/settings", "/api/features/safe/server");
    for (values, field) in [(json!({"sky": "pink"}), "sky"), (json!({"auto": "yes"}), "auto"), (json!({"garden_name": "x".repeat(41)}), "garden_name"), (json!({"gone": 1}), "gone")] {
        let (status, why) = call(port, Some("ada"), "PUT", mine, Some(json!({"values": values}))).await?;
        ensure!(status == 422 && why["field"] == field && why["error"].is_string(), "{why}");
    }
    let (status, view) = call(port, Some("root"), "PUT", server, Some(json!({"values": {"waterings": 5, "magic_word": "chlorophyll"}}))).await?;
    ensure!(status == 200 && !view.to_string().contains("chlorophyll"), "{view}");
    ensure!(view["fields"][1]["value"] == 5 && view["fields"][3]["saved"] == true && view["fields"][3].get("value").is_none(), "{view}");
    ensure!(view["schedule"].as_array().map(Vec::len) == Some(3) && view["schedule"][0]["next"].is_string() && view["schedule"][0]["last"].is_null() && view["services"][0]["state"] == "stopped" && view["waiting"] == 0, "{view}");
    ensure!(view["pages"] == json!([{"id": "manage", "name": "Look after the gardens", "icon": "flower"}]) && view["asks"][0].as_str().is_some_and(|ask| ask.starts_with("Adds pages")), "{view}");
    let kept: String = sqlx::query_scalar("SELECT settings::text||secrets::text FROM plugin_features").fetch_one(&db).await?;
    ensure!(!kept.contains("chlorophyll") && kept.contains("magic_word"), "{kept}");
    call(port, Some("ada"), "GET", "/api/features/safe/screen/garden", None).await?;
    ensure!(asked(&fake, "screen")[0]["server"] == json!({"speed": "usual", "waterings": 5, "visitors": true, "magic_word": "chlorophyll"}));
    // Left empty it is taken away; not mentioned it stays.
    ensure!(call(port, Some("root"), "PUT", server, Some(json!({"values": {"speed": "fast"}}))).await?.1["fields"][3]["saved"] == true);
    ensure!(call(port, Some("root"), "PUT", server, Some(json!({"values": {"magic_word": ""}}))).await?.1["fields"][3]["saved"] == false);
    ensure!(call(port, Some("root"), "PUT", server, Some(json!({"values": {"magic_word": "again"}}))).await?.1["fields"][3]["saved"] == true);
    let (status, view) = call(port, Some("root"), "PUT", server, Some(json!({"values": {"magic_word": null, "waterings": null}}))).await?;
    ensure!(status == 200 && view["fields"][3]["saved"] == false && view["fields"][1]["value"] == 3, "{view}");
    // What is cleared is as it was in the beginning.
    ensure!(call(port, Some("ada"), "PUT", mine, Some(json!({"values": {"sky": "night", "garden_name": "Ada’s"}}))).await?.1["fields"][1]["value"] == "night");
    let (status, view) = call(port, Some("ada"), "PUT", mine, Some(json!({"values": {"sky": null, "garden_name": null}}))).await?;
    ensure!(status == 200 && view["fields"][0]["value"] == "" && view["fields"][1]["value"] == "real", "{view}");
    fake.stop().await;
    ensure!(call(port, Some("root"), "GET", server, None).await?.0 == 200, "also when it is down");
    Ok(())
}

#[tokio::test]
async fn work_at_set_times_is_done_once_and_late_if_need_be() -> Result<()> {
    let (scratch, _postgres, db) = isolated_database().await?;
    let fake = Fake::feature("clock", "Clock", &[], &write_about(&scratch.0, "clock", |_| {})?).await;
    fake.on_feature(|what, question| match (what, question["id"].as_str()) { ("tick", Some("night")) => Told::Broken, _ => Told::Json(json!({"ok": true})) });
    let ago = |minutes: i64| (Utc::now() - chrono::Duration::minutes(minutes)).timestamp_millis();
    // As it was when Mint stopped.
    let plugin: Uuid = sqlx::query_scalar("INSERT INTO plugins(key,url,manifest) VALUES('program:clock',$1,'{\"id\":\"clock\",\"name\":\"Clock\",\"resources\":[\"catalog\"]}') RETURNING id").bind(HOME).fetch_one(&db).await?;
    sqlx::query("INSERT INTO plugin_features(plugin_id,ticks) VALUES($1,$2)").bind(plugin).bind(json!({"weather": {"last": ago(310)}, "night": {"last": ago(30 * 60)}})).execute(&db).await?;
    let (_, _server, port) = world(&db, &scratch.0, &[&fake]).await?;
    let ticks = || async { anyhow::Ok(sqlx::query_scalar::<_, Value>("SELECT ticks FROM plugin_features").fetch_one(&db).await?) };
    until("the work", || async { let ticks = ticks().await?; Ok(ticks["night"]["trouble"].is_string() && ticks["bouquet"]["first"] == true) }).await?;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let asked = || asked(&fake, "tick");
    let of = |id: &str| asked().into_iter().filter(|tick| tick["id"] == id).collect::<Vec<_>>();
    ensure!(of("weather").len() == 1 && of("weather")[0]["late"] == true && of("weather")[0]["who"].is_null() && of("weather")[0]["server"]["waterings"] == 3, "{:?}", asked());
    ensure!(of("night").len() == 3 && of("bouquet").is_empty(), "{:?}", asked());
    let (_, view) = call(port, Some("root"), "GET", "/api/features/clock/server", None).await?;
    ensure!(view["schedule"][0]["last"].is_string() && view["schedule"][1]["trouble"] == SILENT && view["schedule"][2]["last"].is_null(), "{view}");
    ensure!(call(port, Some("root"), "POST", "/api/features/clock/run/bouquet", Some(json!({}))).await? == (200, json!({"ok": true})));
    ensure!(of("bouquet").len() == 1 && of("bouquet")[0]["late"] == false);
    ensure!(call(port, Some("root"), "POST", "/api/features/clock/run/night", Some(json!({}))).await?.0 == 424);
    ensure!(call(port, Some("root"), "POST", "/api/features/clock/run/nothing", Some(json!({}))).await?.0 == 404);
    Ok(())
}

#[tokio::test]
async fn a_feature_without_music_is_no_source_of_it_and_can_be_switched_off() -> Result<()> {
    let (scratch, _postgres, db) = isolated_database().await?;
    let fake = Fake::feature("alone", "Alone", &[], &write_about(&scratch.0, "alone", |about| { about["feature"]["pages"][0]["icon"] = json!("skull"); })?).await;
    let picture = { let mut out = std::io::Cursor::new(Vec::new()); image::RgbImage::from_pixel(320, 200, image::Rgb([20, 160, 90])).write_to(&mut out, image::ImageFormat::Png)?; out.into_inner() };
    let drawn = picture.clone();
    fake.on_catalog(move |path| if path == "art/bed.png" { Told::File("image/png", drawn.clone()) } else { Told::Missing });
    fake.on_feature(|_, _| Told::Json(json!({"title": "Page", "tint": "art/bed.png", "blocks": []})));
    let newer = Fake::feature("newer", "Newer", &[], &write_about(&scratch.0, "newer", |about| about["feature"]["contract"] = json!(2))?).await;
    let (state, _server, port) = world(&db, &scratch.0, &[&fake, &newer]).await?;
    ensure!(enabled(&state).await.is_empty() && super::super::home(&state, uuid(1)).await.is_empty());
    let sources = sources(&state).await;
    ensure!(sources["plugins"] == json!([]), "{sources}");
    let told = |state: State| async move { told(&state, Some(uuid(1)), false).await.0 };
    let features = told(state.clone()).await;
    ensure!(features.as_array().map(Vec::len) == Some(1) && features[0]["id"] == "alone" && features[0]["name"] == "The alone" && features[0]["on"] == true && features[0]["panel"] == json!({"name": "Plant", "icon": "sprout"}), "{features}");
    let (_, list) = call(port, Some("root"), "GET", "/api/admin/plugins", None).await?;
    let cards = list["plugins"].as_array().context("cards")?;
    ensure!(cards.len() == 2 && cards[0]["name"] == "The alone" && cards[0]["version"] == "0.1.0" && cards[0]["managed"] == "launcher" && cards[0]["feature"]["id"] == "alone" && cards[0]["shelves"] == json!([]), "{list}");
    ensure!(cards[0]["trouble"].as_str().is_some_and(|text| text.contains("icon")) && cards[1]["trouble"] == "The newer’s pages need a newer Mint.", "{list}");

    // Its pictures wear the theme, and keep their shape.
    let (_, page) = call(port, Some("ada"), "GET", "/api/features/alone/screen/garden", None).await?;
    let at = page["tint"].as_str().context("a picture")?.to_owned();
    let load = |more: &'static str| { let url = format!("http://127.0.0.1:{port}{at}{more}"); async move { anyhow::Ok(reqwest::get(url).await?.error_for_status()?.bytes().await?) } };
    ensure!(load("").await? == picture);
    let pixels = image::load_from_memory(&load("&look=pixel").await?)?;
    ensure!((pixels.width(), pixels.height()) == (612, 384), "{}x{}", pixels.width(), pixels.height());
    ensure!(raw_status(port, &at.replace("bed", "other")).await? == 403);

    // Off for me: only its settings are left.
    ensure!(call(port, Some("ada"), "PUT", "/api/features/alone/settings", Some(json!({"on": false}))).await?.0 == 200);
    ensure!(call(port, Some("ada"), "GET", "/api/features/alone/screen/garden", None).await?.0 == 404 && call(port, Some("ben"), "GET", "/api/features/alone/screen/garden", None).await?.0 == 200);
    ensure!(told(state.clone()).await[0]["on"] == false && call(port, Some("ada"), "GET", "/api/features/alone/settings", None).await?.0 == 200);
    // An administrator still looks after it.
    ensure!(call(port, Some("root"), "PUT", "/api/features/alone/settings", Some(json!({"on": false}))).await?.0 == 200);
    let root = |path: &'static str, body: Option<Value>| call(port, Some("root"), if body.is_some() { "POST" } else { "GET" }, path, body);
    ensure!(root("/api/features/alone/screen/manage", None).await?.0 == 200 && root("/api/features/alone/screen/garden", None).await?.0 == 404);
    let on = |page: &str, act: &str| Some(json!({"act": act, "from": {"place": "page", "page": page}, "press": PRESS}));
    ensure!(root("/api/features/alone/act", on("manage", "admin.rain")).await?.0 == 200 && root("/api/features/alone/act", on("garden", "water")).await?.0 == 404);
    // Off for everybody.
    let id = cards[0]["id"].as_str().context("an id")?;
    let lists = || locked(&SENT).iter().filter(|(to, _)| to == "mint:public").count();
    let before = lists();
    ensure!(call(port, Some("root"), "PUT", &format!("/api/admin/plugins/{id}"), Some(json!({"enabled": false}))).await?.0 == 200);
    ensure!(lists() > before && told(state.clone()).await == json!([]));
    ensure!(call(port, Some("ben"), "GET", "/api/features/alone/screen/garden", None).await?.0 == 404);
    ensure!(call(port, Some("ben"), "GET", "/api/features/newer/screen/garden", None).await?.0 == 404);
    Ok(())
}

#[tokio::test]
async fn one_member_cannot_take_every_turn() -> Result<()> {
    let (scratch, _postgres, db) = isolated_database().await?;
    let fake = Fake::feature("turns", "Turns", &[], &write_about(&scratch.0, "turns", |_| {})?).await;
    fake.on_feature(|_, _| Told::Json(json!({"title": "Page", "blocks": []})));
    let (state, _server, port) = world(&db, &scratch.0, &[&fake]).await?;
    let kit = find(&state, "turns").await?.context("the feature")?;
    let busy = kit.turns_of(uuid(1)).acquire_many_owned(AT_ONCE_EACH as u32).await?;
    ensure!(call(port, Some("ada"), "GET", "/api/features/turns/screen/garden", None).await?.0 == 429);
    ensure!(call(port, Some("ben"), "GET", "/api/features/turns/screen/garden", None).await?.0 == 200);
    drop(busy);
    ensure!(call(port, Some("ada"), "GET", "/api/features/turns/screen/garden", None).await?.0 == 200);
    Ok(())
}

#[tokio::test]
async fn a_plugin_of_another_maker_gets_nothing_that_was_kept() -> Result<()> {
    let (scratch, _postgres, db) = isolated_database().await?;
    let path = write_about(&scratch.0, "heir", |about| about["feature"]["schedule"] = json!([]))?;
    let fake = Fake::feature("heir", "Heir", &[], &path).await;
    fake.on_feature(|_, _| Told::Json(json!({"title": "Page", "blocks": []})));
    let (state, _server, port) = world(&db, &scratch.0, &[&fake]).await?;
    let visit = || call(port, Some("ada"), "GET", "/api/features/heir/screen/garden", None);
    visit().await?;
    let first = alias(&db, "heir", 1).await?;
    let id: Uuid = sqlx::query_scalar("UPDATE plugin_features SET settings='{\"waterings\":5}',secrets='{\"magic_word\":\"sealed\"}' RETURNING plugin_id").fetch_one(&db).await?;
    // The same maker, known from now on, also after an update or once it was installed again.
    ensure!(settle_in(&state, &fake.plugin_of("ada's key")).await && settle_in(&state, &fake.plugin_of("ada's key")).await && settle_in(&state, &fake.plugin()).await);
    ensure!(alias(&db, "heir", 1).await? == first);
    let kept = || async { anyhow::Ok(sqlx::query_as::<_, (Option<String>, Value, Value)>("SELECT maker,settings,secrets FROM plugin_features WHERE plugin_id=$1").bind(id).fetch_one(&db).await?) };
    ensure!(kept().await? == (Some("ada's key".into()), json!({"waterings": 5}), json!({"magic_word": "sealed"})));
    // Somebody else's: first it has to run, then it begins with nothing.
    let mut other = Fake::feature("heir", "Heir", &[], &path).await;
    let stranger = other.plugin_of("eve's key");
    other.stop().await;
    ensure!(!settle_in(&state, &stranger).await && alias(&db, "heir", 1).await? == first);
    ensure!(settle_in(&state, &fake.plugin_of("eve's key")).await);
    ensure!(kept().await? == (Some("eve's key".into()), json!({}), json!({})));
    ensure!(sqlx::query_scalar::<_, i64>("SELECT count(*) FROM plugin_members").fetch_one(&db).await? == 0);
    visit().await?;
    ensure!(alias(&db, "heir", 1).await? != first);
    Ok(())
}
