//! Pages with code of a plugin's own, and what a plugin may ask about the library of a member.
use super::own_tests::{ask_mint, places};
use super::tests::{alias, world, write_about, SONG};
use super::*;
use crate::{analysis_read::tests::{isolated_database, uuid}, themes::tests::ask as call};
use anyhow::{ensure, Result};
use mint_plugin::fake::{Fake, Told};

const PAGE: &[u8] = b"<!doctype html><script type=module src=app.js></script>";

fn mixing(about: &mut Value) {
    about["feature"] = json!({
        "contract": 1, "icon": "disc", "may": ["songs", "library", "save-playlists", "mixes"], "dj": true, "shelf": true,
        "pages": [{"id": "mix", "name": "Mix", "menu": "main", "app": "index.html"}, {"id": "desk", "name": "Desk", "for": "admins", "app": "desk.html"}],
        "actions": [{"id": "mix", "name": "Mix it", "on": ["song", "playlist", "queue"], "opens": "mix"}],
    });
}

#[tokio::test]
async fn pages_of_a_plugin_are_sealed_and_their_addresses_are_for_one_member() -> Result<()> {
    let (scratch, _postgres, db) = isolated_database().await?;
    let mine = places(&scratch.0, "sealed")?;
    let song = mine.cache.clone().unwrap().join("song.ogg");
    std::fs::write(&song, b"0123456789")?;
    let about = write_about(&scratch.0, "sealed", mixing)?;
    let web = about.parent().unwrap().join("web");
    std::fs::create_dir_all(web.join("parts"))?;
    for (name, text) in [("index.html", PAGE), ("desk.html", PAGE), ("app.js", b"1"), ("parts/a.css", b"a{}")] { std::fs::write(web.join(name), text)?; }
    let fake = Fake::feature("sealed", "Sealed", &[], &about).await.at(mine);
    let file = song.clone();
    fake.on_feature(move |_, question| match question["path"].as_str().unwrap_or_default() {
        "song" if question["who"]["perks"].is_null() => Told::Own("audio/ogg", file.clone()),
        "who" => Told::Json(question["who"].clone()),
        _ => Told::Missing,
    });
    let plain = Fake::feature("plain", "Plain", &[], &write_about(&scratch.0, "plain", |_| {})?).await.at(places(&scratch.0, "plain")?);
    let (state, _server, port) = world(&db, &scratch.0, &[&fake, &plain]).await?;

    let (features, ..) = told(&state, Some(uuid(1)), false).await;
    let told = features.as_array().unwrap().iter().find(|known| known["id"] == "sealed").unwrap().clone();
    ensure!(told["pages"] == json!([{"id": "mix", "name": "Mix", "icon": "disc", "menu": true, "admin": false, "app": true, "main": true}]) && told["dj"] == true && told["shelf"] == true, "{told}");
    ensure!(told["actions"][0]["opens"] == "mix" && told["actions"][0]["on"] == json!(["song", "playlist", "queue"]), "{told}");

    ensure!(call(port, None, "GET", "/api/features/sealed/open", None).await?.0 == 401);
    ensure!(call(port, Some("ada"), "GET", "/api/features/plain/open", None).await?.0 == 404, "it has no page of its own");
    let (status, opened) = call(port, Some("ada"), "GET", "/api/features/sealed/open", None).await?;
    ensure!(status == 200 && opened["pages"] == json!({"mix": "index.html"}), "{opened}");
    ensure!(call(port, Some("root"), "GET", "/api/features/sealed/open", None).await?.1["pages"]["desk"] == "desk.html");
    let (files, media) = (opened["files"].as_str().unwrap().to_owned(), opened["media"].as_str().unwrap().to_owned());

    // Without any cookie, as the frame asks.
    let http = reqwest::Client::new();
    let get = |path: String, range: Option<&'static str>| {
        let request = http.get(format!("http://127.0.0.1:{port}{path}")).header("origin", "null");
        let request = match range { Some(range) => request.header("range", range), None => request };
        async move { anyhow::Ok(request.send().await?) }
    };
    let page = get(format!("{files}index.html"), None).await?;
    let policy = page.headers()["content-security-policy"].to_str()?.to_owned();
    ensure!(page.status() == 200 && page.headers()["content-type"] == "text/html; charset=utf-8" && page.headers()["access-control-allow-origin"] == "*" && !page.headers().contains_key("set-cookie"));
    ensure!(policy.starts_with("sandbox allow-scripts allow-forms; default-src 'none'; ") && !policy.contains("same-origin") && !policy.contains("'self'") && policy.contains(&format!("connect-src http://127.0.0.1:{port}{files} ")), "{policy}");
    let style = get(format!("{files}parts/a.css"), None).await?;
    ensure!(style.headers()["cache-control"].to_str()?.contains("immutable") && style.headers()["content-security-policy"] == "default-src 'none'; sandbox");
    for path in ["../plugin.json", "..%2fplugin.json", "%2e%2e/plugin.json", "parts/../../plugin.json", "parts", "nothing.js", ".hidden.js", "plugin.json"] {
        let answer = get(format!("{files}{path}"), None).await?;
        ensure!(answer.status() != 200 && !answer.text().await?.contains("contract"), "{path}");
    }
    std::os::unix::fs::symlink(scratch.0.join("plain/plugin.json"), web.join("parts/link.json"))?;
    ensure!(get(format!("{files}parts/link.json"), None).await?.status() == 404, "nothing outside of the folder");
    ensure!(get("/api/features/sealed/app/0123/index.html".into(), None).await?.status() == 404 && get(files.replace("sealed", "plain") + "index.html", None).await?.status() == 404);

    // Its sound, in pieces, with the rights of whoever opened it, and only of this plugin.
    let piece = get(format!("{media}song"), Some("bytes=2-4")).await?;
    ensure!(piece.status() == 206 && piece.headers()["access-control-allow-origin"] == "*" && &piece.bytes().await?[..] == b"234");
    let who: Value = serde_json::from_str(&get(format!("{media}who"), None).await?.text().await?)?;
    ensure!(who["id"] == alias(&db, "sealed", 1).await?, "{who}");
    ensure!(get(media.replace("sealed", "plain") + "song", None).await?.status() == 404, "an address of another plugin");
    ensure!(get("/api/features/sealed/open/0123456789abcdef/song".into(), None).await?.status() == 404);
    ensure!(get(format!("{media}admin/all"), None).await?.status() == 403);
    ensure!(http.post(format!("http://127.0.0.1:{port}{media}song")).send().await?.status() == 405, "nothing is changed this way");
    let may = http.request(reqwest::Method::OPTIONS, format!("http://127.0.0.1:{port}{media}song")).send().await?;
    ensure!(may.status() == 204 && may.headers()["access-control-allow-headers"].to_str()?.contains("range"));
    // It ends with the session.
    sqlx::query("DELETE FROM sessions WHERE user_id=$1").bind(uuid(1)).execute(&db).await?;
    ensure!(get(format!("{media}song"), None).await?.status() == 404);
    Ok(())
}

#[tokio::test]
async fn a_library_is_only_told_with_the_word_for_it_and_the_rights_of_the_member() -> Result<()> {
    let (scratch, _postgres, db) = isolated_database().await?;
    let mixer = Fake::feature("mixer2", "Mixer", &[], &write_about(&scratch.0, "mixer2", mixing)?).await.at(places(&scratch.0, "mixer2")?);
    let nosy = Fake::feature("nosy", "Nosy", &[], &write_about(&scratch.0, "nosy", |about| about["feature"] = json!({"contract": 1, "may": ["songs"]}))?).await.at(places(&scratch.0, "nosy")?);
    let (state, _server, _port) = world(&db, &scratch.0, &[&mixer, &nosy]).await?;
    for fake in [&mixer, &nosy] { let (state, plugin) = (state.clone(), fake.plugin()); tokio::spawn(async move { host::run(&state, &plugin).await }); }
    let (socket, closed) = (scratch.0.join("mixer2.sock"), scratch.0.join("nosy.sock"));
    super::tests::until("the socket", || async { Ok(socket.exists() && closed.exists()) }).await?;

    let (status, everybody) = ask_mint(&socket, "members", json!({})).await?;
    ensure!(status == 200 && everybody["members"].as_array().is_some_and(|all| all.len() >= 3), "{everybody}");
    let (ada, ben) = (alias(&db, "mixer2", 1).await?, alias(&db, "mixer2", 3).await?);

    // Ben's own file, which only ben can play.
    let own = uuid(50);
    sqlx::query("INSERT INTO tracks(id,title,artist,stage,file_path,duration_sec,source) VALUES($1,'Secret Song (Demo)','Ben','ready','/synthetic/own.mp3',200,'upload')").bind(own).execute(&db).await?;
    sqlx::query("INSERT INTO user_tracks(user_id,track_id,origin) VALUES($1,$2,'upload')").bind(uuid(3)).bind(own).execute(&db).await?;
    sqlx::query("INSERT INTO music_likes(user_id,track_id) VALUES($1,$2)").bind(uuid(1)).bind(SONG).execute(&db).await?;

    for what in ["loved", "library", "collection", "like", "arrange", "playlists", "members", "find", "save-playlist", "mixes"] {
        ensure!(ask_mint(&closed, what, json!({"who": ada, "songs": [SONG]})).await?.0 == 403, "{what}");
        if !["members", "mixes"].contains(&what) { ensure!(ask_mint(&socket, what, json!({"who": "m_nobody", "songs": [SONG], "titles": []})).await?.0 == 404, "{what}"); }
    }
    ensure!(ask_mint(&socket, "loved", json!({"who": ada})).await?.1 == json!({"songs": [{"id": SONG, "liked": true, "plays": 0}]}));
    ensure!(ask_mint(&socket, "loved", json!({"who": ben})).await?.1 == json!({"songs": []}));
    ensure!(ask_mint(&socket, "library", json!({"who": ada})).await?.1 == json!({"songs": [SONG]}));
    ensure!(ask_mint(&socket, "library", json!({"who": ben, "not": [SONG]})).await?.1 == json!({"songs": [own]}));
    let asks = json!({"who": ada, "songs": [own, SONG, uuid(77)], "want": ["closed", "art", "words", "sound"]});
    let (_, answer) = ask_mint(&socket, "songs", asks).await?;
    ensure!(answer["closed"] == json!([own]) && answer["gone"] == json!([uuid(77)]) && answer["songs"].as_array().is_some_and(|songs| songs.len() == 1 && songs[0]["art"] == true && songs[0]["words"].is_null()), "{answer}");
    ensure!(ask_mint(&socket, "here", json!({"who": ada, "songs": [own, SONG]})).await?.1 == json!({"songs": [SONG]}), "ben's is there, but not for ada");
    ensure!(ask_mint(&socket, "here", json!({"who": ben, "songs": [own], "seconds": [60, 199]})).await?.1 == json!({"songs": []}));
    ensure!(ask_mint(&socket, "here", json!({"who": ben, "songs": [own], "seconds": [60]})).await?.0 == 400);
    let titles = json!([{"title": "clair de lune", "artist": "Claude Debussy"}, {"title": "Secret Song", "artist": "Ben"}]);
    let found = |who: &str| { let question = json!({"who": who, "titles": titles}); let socket = socket.clone(); async move { ask_mint(&socket, "find", question).await } };
    ensure!(found(&ada).await?.1["songs"][1].is_null() && found(&ada).await?.1["songs"][0]["id"] == json!(SONG) && found(&ben).await?.1["songs"][1]["id"] == json!(own));
    let (_, order) = ask_mint(&socket, "arrange", json!({"who": ada, "songs": [own, SONG], "size": 2, "vibe": "party"})).await?;
    ensure!(order["songs"].as_array().is_some_and(|songs| !songs.contains(&json!(own))), "{order}");
    ensure!(ask_mint(&socket, "arrange", json!({"who": ada, "songs": [SONG], "size": 2, "vibe": "loud"})).await?.0 == 400);

    // A playlist of ben's that ada hears, but can't change.
    let (status, list) = ask_mint(&socket, "save-playlist", json!({"who": ben, "title": "Shared", "songs": [SONG, own]})).await?;
    ensure!(status == 200 && list["title"] == "Shared", "{list}");
    let id = Uuid::parse_str(list["id"].as_str().unwrap())?;
    ensure!(ask_mint(&socket, "playlists", json!({"who": ada})).await?.1 == json!({"playlists": []}));
    sqlx::query("UPDATE music_collections SET on_profile=false WHERE id=$1").bind(id).execute(&db).await?;
    ensure!(ask_mint(&socket, "collection", json!({"who": ada, "collection": {"kind": "playlist", "id": id}})).await?.0 != 200, "not theirs to open");
    sqlx::query("INSERT INTO music_members(collection_id,user_id,can_edit,accepted) VALUES($1,$2,false,true)").bind(id).bind(uuid(1)).execute(&db).await?;
    ensure!(ask_mint(&socket, "playlists", json!({"who": ada})).await?.1 == json!({"playlists": [{"id": id, "title": "Shared", "mine": false, "edit": false}]}));
    ensure!(ask_mint(&socket, "collection", json!({"who": ada, "collection": {"kind": "playlist", "id": id}})).await?.1 == json!({"songs": [SONG]}));
    ensure!(ask_mint(&socket, "here", json!({"playlists": [id, uuid(77)], "members": [ada, "m_gone"]})).await?.1 == json!({"playlists": [id], "members": [ada]}));

    // The mixes from before go over with their owner's alias, and stay where they are.
    let recipe = json!({"songs": [{"id": SONG}, {"id": own}], "vibe": "party", "bold": "club", "stay": "medium"});
    sqlx::query("INSERT INTO music_mixes(owner_id,collection_id,title,recipe,revision,kept,source,heard) VALUES($1,$2,'Old',$3,4,true,'liked',true)").bind(uuid(3)).bind(id).bind(&recipe).execute(&db).await?;
    let (_, mixes) = ask_mint(&socket, "mixes", json!({})).await?;
    let mix = &mixes["mixes"][0];
    ensure!(mix["owner"] == json!(ben) && mix["playlist"] == json!(id) && mix["recipe"] == recipe && mix["revision"] == 4 && mix["kept"] == true && mix["heard"] == true && mix["source"] == "liked", "{mixes}");
    ensure!(ask_mint(&socket, "mixes", json!({"after": mix["id"]})).await?.1 == json!({"mixes": []}));
    ensure!(sqlx::query_scalar::<_, i64>("SELECT count(*) FROM music_mixes").fetch_one(&db).await? == 1);
    Ok(())
}

#[tokio::test]
async fn the_old_addresses_of_mixes_lead_to_the_plugin_and_are_calm_without_it() -> Result<()> {
    let (scratch, _postgres, db) = isolated_database().await?;
    let mix = Fake::feature("mix", "Mix", &[], &write_about(&scratch.0, "mix", mixing)?).await.at(places(&scratch.0, "mix")?);
    mix.on_feature(|_, question| Told::Json(json!({"method": question["method"], "path": question["path"], "body": question["body"]})));
    let (_state, _server, port) = world(&db, &scratch.0, &[&mix]).await?;
    let ada = Some("ada");
    ensure!(call(port, None, "GET", "/api/player/mixes", None).await?.0 == 401);
    ensure!(call(port, ada, "GET", "/api/player/mixes", None).await?.1["path"] == "mixes");
    let id = uuid(9);
    for (method, rest, body) in [("POST", "".into(), json!({"title": "x"})), ("GET", format!("/{id}"), Value::Null), ("PUT", format!("/{id}"), json!({"kept": true})), ("DELETE", format!("/{id}"), Value::Null), ("POST", format!("/{id}/try/2"), json!({})), ("GET", format!("/{id}/sound/1.m4a"), Value::Null)] {
        let (status, said) = call(port, ada, method, &format!("/api/player/mixes{rest}"), Some(body.clone()).filter(|body| !body.is_null())).await?;
        ensure!(status == 200 && said == json!({"method": method, "path": format!("mixes{rest}"), "body": body}), "{method} {rest}: {status} {said}");
    }
    sqlx::query("UPDATE plugins SET enabled=false WHERE key='program:mix'").execute(&db).await?;
    ensure!(call(port, ada, "GET", "/api/player/mixes", None).await? == (200, json!({"able": false, "mixes": []})));
    ensure!(call(port, None, "GET", "/api/player/mixes", None).await?.0 == 401);
    ensure!(call(port, ada, "POST", "/api/player/mixes", Some(json!({}))).await?.0 == 404 && call(port, ada, "GET", &format!("/api/player/mixes/{id}"), None).await?.0 == 404);
    Ok(())
}
