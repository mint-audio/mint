//! What a feature brings of its own: calls, the voice control, questions to Mint, work for others, perks and large files.
use super::tests::{alias, asked, until, world, write_about, SONG};
use super::*;
use crate::{analysis_read::tests::{isolated_database, uuid}, themes::tests::ask as call};
use anyhow::{ensure, Context, Result};
use mint_plugin::{fake::{Fake, Told}, Places};
use std::path::Path as Folder;

pub(super) fn places(folder: &Folder, id: &str) -> Result<Places> {
    let at = |name: &str| { let place = folder.join(format!("{id}-{name}")); std::fs::create_dir_all(&place).map(|()| place) };
    Ok(Places { data: Some(at("data")?), cache: Some(at("cache")?), packs: Some(at("packs")?), host: Some(folder.join(format!("{id}.sock"))), ..Places::default() })
}

const WAY: &str = r#"{"id": "way", "kind": "choice", "label": "Way", "options": [{"value": "none", "label": "None"}, {"value": "big", "label": "Big"}]}"#;

/// A plugin like the karaoke one.
fn singer(about: &mut Value) {
    about["feature"] = json!({
        "contract": 1, "icon": "singer", "player": {"voice": {"name": "Sing", "icon": "singer", "perk": "sing"}}, "may": ["songs", "server"], "gives": ["parts"],
        "perks": [{"id": "sing", "name": "Sing it yourself", "pitch": "Any song becomes karaoke.", "without": "Quieter singers are not part of your plan."}],
        "settings": {"server": [serde_json::from_str::<Value>(WAY).unwrap()]},
    });
}

/// A question on the socket of a plugin.
pub(super) async fn ask_mint(socket: &Folder, what: &str, question: Value) -> Result<(u16, Value)> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut stream = tokio::net::UnixStream::connect(socket).await?;
    let body = question.to_string();
    stream.write_all(format!("POST /v1/{what} HTTP/1.1\r\nhost: mint\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).as_bytes()).await?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer).await?;
    let (head, body) = answer.split_once("\r\n\r\n").context("an answer")?;
    Ok((head.split(' ').nth(1).context("a status")?.parse()?, serde_json::from_str(body).unwrap_or_default()))
}

#[tokio::test]
async fn own_calls_are_checked_and_what_runs_in_an_app_is_not_passed_on() -> Result<()> {
    let (scratch, _postgres, db) = isolated_database().await?;
    let (mine, others) = (places(&scratch.0, "calls")?, places(&scratch.0, "other")?);
    let (song, strange) = (mine.cache.clone().unwrap().join("song.ogg"), others.cache.clone().unwrap().join("song.ogg"));
    for file in [&song, &strange] { std::fs::write(file, b"0123456789")?; }
    let link = mine.cache.clone().unwrap().join("link.ogg");
    std::os::unix::fs::symlink(&strange, &link)?;
    let fake = Fake::feature("calls", "Calls", &[], &write_about(&scratch.0, "calls", |about| {
        singer(about);
        about["feature"]["knows"] = json!(["names"]);
    })?).await.at(mine);
    let files = (song.clone(), strange.clone(), link);
    fake.on_feature(move |what, question| match (what, question["path"].as_str().unwrap_or_default()) {
        ("call", "echo" | "admin/echo") => Told::Json(question.clone()),
        ("call", "bytes") => Told::File("audio/ogg", b"sound".to_vec()),
        ("call", "stream") => Told::Stream("audio/ogg", vec![7; 300_000]),
        ("call", "mine") => Told::Own("audio/ogg", files.0.clone()),
        ("call", "theirs") => Told::Own("audio/ogg", files.1.clone()),
        ("call", "linked") => Told::Own("audio/ogg", files.2.clone()),
        ("call", "up") => Told::Own("audio/ogg", files.0.join("../../other-cache/song.ogg")),
        ("call", "passwd") => Told::Own("text/plain", "/etc/passwd".into()),
        ("call", "page") => Told::File("text/html", b"<script>".to_vec()),
        ("call", "drawing") => Told::File("image/svg+xml", b"<svg/>".to_vec()),
        ("call", "own-page") => Told::Own("text/html", files.0.clone()),
        ("call", "wrong") => Told::Status(409, json!({"error": "It is there already."})),
        ("call", "logout") => Told::Status(401, json!({"error": "Go away."})),
        ("call", "broken") => Told::Broken,
        ("call", "plan") => Told::Status(402, json!({"perk": "sing"})),
        _ => Told::Missing,
    });
    let (state, _server, port) = world(&db, &scratch.0, &[&fake]).await?;
    let at = |path: &str| format!("/api/features/calls/call/{path}");
    let get = |who: &'static str, path: &str| { let path = at(path); async move { call(port, Some(who), "GET", &path, None).await } };

    ensure!(call(port, None, "GET", &at("echo"), None).await?.0 == 401);
    let (status, echo) = get("ada", "echo?a=1&b=x%20y&ui=2").await?;
    ensure!(status == 200 && echo["method"] == "GET" && echo["path"] == "echo" && echo["query"] == json!({"a": "1", "b": "x y", "ui": "2"}) && echo["body"].is_null() && echo["app"]["ui"] == 2, "{echo}");
    ensure!(echo["who"]["id"] == alias(&db, "calls", 1).await? && echo["who"]["name"] == "ada" && echo["who"]["perks"] == json!(["sing"]) && echo["server"] == json!({"way": "none"}), "{echo}");
    let (status, echo) = call(port, Some("ada"), "PATCH", &at("echo"), Some(json!({"deep": [1, {"x": null}]}))).await?;
    ensure!(status == 200 && echo["method"] == "PATCH" && echo["body"] == json!({"deep": [1, {"x": null}]}), "{echo}");

    // Only plain names, and pages for administrators stay theirs.
    for path in ["..%2fscreen", "a/../b", "a//b", ".hidden", "a%20b", "a/%2e%2e/b"] { ensure!(get("ada", path).await?.0 == 404, "{path}"); }
    ensure!(get("ada", "admin/echo").await?.0 == 403 && get("root", "admin/echo").await?.0 == 200);
    ensure!(asked(&fake, "call").len() == 3, "nothing of that got to the plugin: {:?}", asked(&fake, "call"));

    let http = reqwest::Client::new();
    let load = |path: &str, range: Option<&'static str>| {
        let request = http.get(format!("http://127.0.0.1:{port}{}", at(path))).header("cookie", "mint_session=ada");
        let request = match range { Some(range) => request.header("range", range), None => request };
        async move { anyhow::Ok(request.send().await?) }
    };
    let answer = load("bytes", None).await?;
    ensure!(answer.status() == 200 && answer.headers()["content-type"] == "audio/ogg" && answer.headers()["x-content-type-options"] == "nosniff" && answer.headers()["content-length"] == "5", "{answer:?}");
    ensure!(answer.headers()["content-security-policy"] == "default-src 'none'; sandbox" && answer.headers()["cache-control"] == "private, no-cache" && &answer.bytes().await?[..] == b"sound");
    ensure!(load("stream", None).await?.bytes().await?.len() == 300_000);
    ensure!(load("bytes", Some("bytes=1-2")).await?.status() == 200 && asked(&fake, "call").last().is_some_and(|call| call["range"] == "bytes=1-2"), "the plugin decides about pieces of what it sends");
    // A file that is only named comes from Mint, in pieces if a player wants that.
    let answer = load("mine", Some("bytes=2-4")).await?;
    ensure!(answer.status() == 206 && answer.headers()["content-range"] == "bytes 2-4/10" && answer.headers().contains_key("etag") && &answer.bytes().await?[..] == b"234");
    for path in ["theirs", "linked", "up", "passwd"] {
        let answer = load(path, None).await?;
        ensure!(answer.status() == 404 && !answer.text().await?.contains("0123"), "{path}");
    }
    for path in ["page", "drawing", "own-page", "broken", "logout"] { ensure!(load(path, None).await?.status() == 424, "{path}"); }
    ensure!(get("ada", "wrong").await? == (409, json!({"error": "It is there already."})));
    ensure!(get("ada", "nowhere").await?.0 == 404);

    // So many at once, then somebody waits.
    let kit = find(&state, "calls").await?.context("the feature")?;
    let mut taken = Vec::new();
    for _ in 0..8 { taken.push(kit.live.sends.place(kit.plugin.id, uuid(1)).await.map_err(|_| anyhow::anyhow!("too early"))?); }
    ensure!(load("mine", None).await?.status() == 429 && get("ada", "echo").await?.0 == 200 && kit.live.sends.place(kit.plugin.id, uuid(3)).await.is_ok());
    drop(taken);
    ensure!(load("mine", None).await?.status() == 200);

    // Off for this member: nothing answers.
    ensure!(call(port, Some("ada"), "PUT", "/api/features/calls/settings", Some(json!({"on": false}))).await?.0 == 200);
    ensure!(get("ada", "echo").await?.0 == 404 && get("ben", "echo").await?.0 == 200);
    Ok(())
}

#[tokio::test]
async fn the_singer_gets_quieter_only_where_a_feature_does_it() -> Result<()> {
    let (scratch, _postgres, db) = isolated_database().await?;
    let mine = places(&scratch.0, "singer")?;
    let copy = mine.cache.clone().unwrap().join("copy.ogg");
    std::fs::write(&copy, b"0123456789")?;
    let fake = Fake::feature("singer", "Singer", &[], &write_about(&scratch.0, "singer", singer)?).await.at(mine);
    let file = copy.clone();
    fake.on_feature(move |what, question| match what {
        "voice" if question["want"] == true => Told::Json(json!({"state": "working"})),
        "voice" => Told::Json(json!({"state": "ready", "file": file})),
        _ => Told::Missing,
    });
    let (state, _server, port) = world(&db, &scratch.0, &[&fake]).await?;
    sqlx::query("INSERT INTO tracks(id,title,artist,stage,file_path,requested_by,private) VALUES($1,'Mine','ben','ready','/synthetic/mine.mp3',$2,true)").bind(uuid(9)).bind(uuid(3)).execute(&db).await.ok();
    let at = format!("/api/player/sing/{SONG}");
    let (_, voice, _) = told(&state, Some(uuid(1)), false).await;
    ensure!(voice == json!({"feature": "singer", "name": "Sing", "icon": "singer"}), "{voice}");
    ensure!(call(port, None, "GET", &at, None).await?.0 == 401);
    ensure!(call(port, Some("ada"), "GET", &at, None).await? == (200, json!({"state": "ready"})));
    ensure!(call(port, Some("ada"), "POST", &at, None).await? == (200, json!({"state": "working"})));
    let question = &asked(&fake, "voice")[0];
    ensure!(question["song"]["id"] == json!(SONG) && question["song"]["title"] == "Clair de Lune" && question["song"]["file"].as_str().is_some_and(|file| file.ends_with("/synthetic/clair.mp3")), "{question}");
    let load = || reqwest::Client::new().get(format!("http://127.0.0.1:{port}{at}/file")).header("cookie", "mint_session=ada").header("range", "bytes=3-").send();
    let answer = load().await?;
    ensure!(answer.status() == 206 && answer.headers()["content-type"] == "audio/ogg" && answer.headers()["etag"].len() > 4 && &answer.bytes().await?[..] == b"3456789");
    ensure!(call(port, Some("ada"), "GET", &format!("/api/player/sing/{}", uuid(77)), None).await?.0 == 404 && call(port, Some("ada"), "GET", "/api/player/sing/nothing", None).await?.0 == 400);

    // Off for this member, or off for all: as if it had never been there.
    ensure!(call(port, Some("ada"), "PUT", "/api/features/singer/settings", Some(json!({"on": false}))).await?.0 == 200);
    ensure!(told(&state, Some(uuid(1)), false).await.1.is_null() && !told(&state, Some(uuid(3)), false).await.1.is_null());
    ensure!(call(port, Some("ada"), "GET", &at, None).await? == (200, json!({"state": "none"})) && load().await?.status() == 200, "no file, only the word");
    ensure!(call(port, Some("ada"), "PUT", "/api/features/singer/settings", Some(json!({"on": true}))).await?.0 == 200);
    fake.on_feature(|_, _| Told::Broken);
    ensure!(call(port, Some("ada"), "GET", &at, None).await? == (200, json!({"state": "none"})), "it has a problem");
    sqlx::query("UPDATE plugins SET enabled=false").execute(&db).await?;
    ensure!(told(&state, Some(uuid(1)), false).await.1.is_null() && perks(&state).await.is_empty());
    ensure!(call(port, Some("ada"), "POST", &at, None).await? == (200, json!({"state": "none"})));
    Ok(())
}

#[tokio::test]
async fn a_plugin_asks_mint_only_what_it_may() -> Result<()> {
    let (scratch, _postgres, db) = isolated_database().await?;
    let (singer_at, mixer_at, plain_at) = (places(&scratch.0, "giver")?, places(&scratch.0, "mixer")?, places(&scratch.0, "plain")?);
    let parts = singer_at.cache.clone().unwrap().join("parts.ogg");
    std::fs::write(&parts, b"parts")?;
    let giver = Fake::feature("giver", "Giver", &[], &write_about(&scratch.0, "giver", singer)?).await.at(singer_at.clone());
    let (file, known) = (parts.clone(), uuid(50).to_string());
    giver.on_feature(move |what, question| match (what, question["question"]["do"].as_str()) {
        ("give", Some("state")) => Told::Json(json!({"able": true, "busy": false, "apart": [known], "never": []})),
        ("give", Some("make")) => Told::Json(json!({"state": "ready", "file": file})),
        ("give", Some("steal")) => Told::Json(json!({"state": "ready", "file": "/etc/passwd"})),
        _ => Told::Missing,
    });
    let mixer = Fake::feature("mixer", "Mixer", &[], &write_about(&scratch.0, "mixer", |about| about["feature"] = json!({"contract": 1, "needs": ["giver"], "may": ["songs"]}))?).await.at(mixer_at.clone());
    let plain = Fake::feature("plain", "Plain", &[], &write_about(&scratch.0, "plain", |about| about["feature"] = json!({"contract": 1}))?).await.at(plain_at.clone());
    let (_state, _server, port) = world(&db, &scratch.0, &[&giver, &mixer, &plain]).await?;
    for fake in ["giver", "mixer", "plain"] { for who in ["ada", "ben"] { call(port, Some(who), "GET", &format!("/api/features/{fake}/settings"), None).await?; } }
    let (giver_socket, mixer_socket, plain_socket) = (singer_at.host.unwrap(), mixer_at.host.unwrap(), plain_at.host.unwrap());
    until("the sockets", || async { Ok(giver_socket.exists() && mixer_socket.exists() && plain_socket.exists()) }).await?;

    let ada = alias(&db, "giver", 1).await?;
    let (status, answer) = ask_mint(&giver_socket, "songs", json!({"who": ada, "songs": [SONG, uuid(77)], "want": ["file"]})).await?;
    ensure!(status == 200 && answer["songs"].as_array().map(Vec::len) == Some(1) && answer["songs"][0]["file"].as_str().is_some_and(|file| file.ends_with("clair.mp3")), "{answer}");
    let (_, answer) = ask_mint(&giver_socket, "songs", json!({"who": ada, "songs": [SONG]})).await?;
    ensure!(answer["songs"][0]["title"] == "Clair de Lune" && answer["songs"][0].get("file").is_none(), "{answer}");
    ensure!(ask_mint(&giver_socket, "here", json!({"songs": [SONG, uuid(77)]})).await? == (200, json!({"songs": [SONG]})));
    let (status, space) = ask_mint(&giver_socket, "space", json!({})).await?;
    ensure!(status == 200 && space["free"].as_u64() > Some(0) && space["full"].is_boolean(), "{space}");

    // An alias is worth nothing at another plugin, and nothing without the word for it.
    ensure!(ask_mint(&mixer_socket, "songs", json!({"who": ada, "songs": [SONG]})).await?.0 == 404);
    ensure!(ask_mint(&mixer_socket, "space", json!({})).await?.0 == 403);
    let theirs = alias(&db, "plain", 1).await?;
    for (what, question) in [("songs", json!({"who": theirs, "songs": [SONG]})), ("here", json!({"songs": []})), ("space", json!({})), ("give/parts", json!({"do": "state"}))] {
        ensure!(ask_mint(&plain_socket, what, question).await?.0 == 403, "{what}");
    }
    ensure!(ask_mint(&giver_socket, "passwords", json!({})).await?.0 == 404 && ask_mint(&giver_socket, "songs", json!({"who": ada, "songs": ["x"]})).await?.0 == 400);
    ensure!(ask_mint(&giver_socket, "give/parts", json!({"do": "state"})).await?.0 == 403, "it needs nobody");

    // Work of the other plugin, for a member of this one. Mint looks the song up.
    let ada = alias(&db, "mixer", 1).await?;
    let (status, answer) = ask_mint(&mixer_socket, "give/parts", json!({"do": "make", "who": ada, "song": SONG, "wait": 1})).await?;
    ensure!(status == 200 && answer["state"] == "ready" && answer["file"] == json!(parts.canonicalize()?), "{answer}");
    let question = asked(&giver, "give").into_iter().rfind(|question| question["question"]["do"] == "make").context("the work")?;
    ensure!(question["work"] == "parts" && question["question"]["song"]["id"] == json!(SONG) && question["question"]["song"]["file"].is_string() && !question.to_string().contains(&ada), "{question}");
    ensure!(ask_mint(&mixer_socket, "give/parts", json!({"do": "make", "who": ada, "song": uuid(77)})).await?.0 == 404);
    ensure!(ask_mint(&mixer_socket, "give/parts", json!({"do": "steal", "who": ada, "song": SONG})).await?.0 == 424, "only files of its own");
    ensure!(ask_mint(&mixer_socket, "give/other", json!({})).await?.0 == 424);

    // A member who turned it off is nobody any more; a plugin that is off asks nothing.
    ensure!(call(port, Some("ada"), "PUT", "/api/features/mixer/settings", Some(json!({"on": false}))).await?.0 == 200);
    ensure!(ask_mint(&mixer_socket, "songs", json!({"who": ada, "songs": [SONG]})).await?.0 == 404);
    sqlx::query("UPDATE plugins SET enabled=false WHERE key='program:mixer'").execute(&db).await?;
    ensure!(ask_mint(&mixer_socket, "songs", json!({"who": alias(&db, "mixer", 3).await?, "songs": [SONG]})).await?.0 == 403);
    let (_, view) = call(port, Some("root"), "GET", "/api/features/mixer/server", None).await?;
    ensure!(view["needs"] == json!([]), "{view}");
    sqlx::query("UPDATE plugins SET enabled=false WHERE key='program:giver'").execute(&db).await?;
    ensure!(call(port, Some("root"), "GET", "/api/features/mixer/server", None).await?.1["needs"] == json!(["giver"]));
    Ok(())
}

#[tokio::test]
async fn large_files_are_fetched_when_somebody_asks_and_carried_on_with() -> Result<()> {
    use axum::{extract::Request, routing::get};
    let (scratch, _postgres, db) = isolated_database().await?;
    // The first answer breaks in the middle; the second question has to ask for the rest.
    let seen = Arc::new(Mutex::new(Vec::<Option<String>>::new()));
    let asked = seen.clone();
    let model: Vec<u8> = (0..200_000u32).map(|n| n as u8).collect();
    let sha = hex::encode(Sha256::digest(&model));
    let serves = model.clone();
    let router = Router::new().route("/model", get(move |request: Request| {
        let range = request.headers().get("range").and_then(|range| range.to_str().ok()).map(str::to_owned);
        locked(&asked).push(range.clone());
        let model = serves.clone();
        async move {
            match range.and_then(|range| range.strip_prefix("bytes=")?.strip_suffix('-')?.parse::<usize>().ok()) {
                Some(from) => (StatusCode::PARTIAL_CONTENT, model[from..].to_vec()).into_response(),
                None => {
                    let pieces = async_stream::stream! { yield Ok(model[..50_000].to_vec()); tokio::time::sleep(Duration::from_millis(100)).await; yield Err(std::io::Error::other("gone")); };
                    axum::body::Body::from_stream(pieces).into_response()
                }
            }
        }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let source = listener.local_addr()?.port();
    tokio::spawn(async move { axum::serve(listener, router).await });

    let mine = places(&scratch.0, "packs")?;
    let root = mine.packs.clone().unwrap();
    std::fs::create_dir_all(root.join("old"))?;
    let path = write_about(&scratch.0, "packs", |about| {
        singer(about);
        about["feature"]["packs"] = json!([{"id": "big", "name": "Big", "when": {"way": "big"}, "files": [{"url": "https://models.example/model", "sha256": sha, "bytes": 200_000, "to": "big.onnx"}]}]);
    })?;
    packs::INSTEAD.set(format!("http://127.0.0.1:{source}")).ok();
    let fake = Fake::feature("packs", "Packs", &[], &path).await.at(mine);
    let (_state, _server, port) = world(&db, &scratch.0, &[&fake]).await?;
    let at = "/api/features/packs/server";
    let (_, view) = call(port, Some("root"), "GET", at, None).await?;
    ensure!(view["packs"][0]["state"] == "missing" && view["packs"][0]["chosen"] == false && view["packs"][0]["size"] == "1 MB", "{view}");
    let start = "/api/features/packs/packs/big";
    ensure!(call(port, Some("ada"), "POST", start, None).await?.0 == 403 && call(port, Some("root"), "POST", start, None).await?.0 == 409, "nobody chose it");
    ensure!(call(port, Some("root"), "PUT", at, Some(json!({"values": {"way": "big"}}))).await?.0 == 200 && locked(&seen).is_empty(), "nothing is fetched by itself");
    ensure!(call(port, Some("root"), "POST", start, None).await?.0 == 200);
    until("the file", || async { Ok(call(port, Some("root"), "GET", at, None).await?.1["packs"][0]["state"] == "ready") }).await?;
    ensure!(std::fs::read(root.join("big/big.onnx"))? == model && !root.join("old").exists() && !root.join("downloads").exists());
    let seen = locked(&seen).clone();
    ensure!(seen.len() == 2 && seen[0].is_none() && seen[1].as_deref().is_some_and(|range| range.starts_with("bytes=") && range != "bytes=0-"), "{seen:?}");
    Ok(())
}
