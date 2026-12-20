//! A plugin that hosts the music: its sets, what it may ask, and the addresses of the DJ from before.
use super::own_tests::{ask_mint, places};
use super::tests::{alias, world, write_about, SONG};
use super::*;
use crate::{analysis_read::tests::{isolated_database, uuid}, themes::tests::ask as call};
use anyhow::{ensure, Result};
use mint_plugin::fake::{Fake, Told};

fn hosting(about: &mut Value) {
    about["feature"] = json!({
        "contract": 1, "icon": "disc", "colors": ["#1270e0", "#07357a"], "may": ["library", "new-songs", "dj"], "uses": ["mixer3"],
        "pages": [{"id": "admin", "name": "DJ", "for": "admins", "app": "admin.html"}],
        "player": {"host": {"name": "DJ", "card": {"kicker": "Your DJ", "title": "Play me something", "text": "A mix"}, "voices": {"app": "voice.html", "from": "https://models.example/a/"}}},
    });
}

#[tokio::test]
async fn a_set_is_filled_with_songs_the_member_can_play_and_a_private_session_teaches_nothing() -> Result<()> {
    let (scratch, _postgres, db) = isolated_database().await?;
    let about = write_about(&scratch.0, "dj", hosting)?;
    let web = about.parent().unwrap().join("web");
    std::fs::create_dir_all(&web)?;
    for name in ["admin.html", "voice.html"] { std::fs::write(web.join(name), "<!doctype html>")?; }
    let fake = Fake::feature("dj", "DJ", &[], &about).await.at(places(&scratch.0, "dj")?);
    let heard = Arc::new(Mutex::new(Vec::new()));
    let own = uuid(50);
    let kept = heard.clone();
    fake.on_feature(move |what, question| match (what, question["ask"]["do"].as_str().unwrap_or_default()) {
        ("host", "set") => { locked(&kept).push(question["ask"]["heard"].clone()); Told::Json(json!({"set": {"id": "s1", "name": "Yours", "say": "Hi.", "songs": [SONG, own, uuid(77), SONG, "x"]}, "chips": []})) }
        ("host", "heard") => { locked(&kept).push(question["ask"]["heard"].clone()); Told::Json(json!({})) }
        ("host", "hello") => Told::Json(json!({"people": [], "who": question["who"]})),
        _ => Told::Json(json!({"method": question["method"], "path": question["path"], "body": question["body"]})),
    });
    let mixer = Fake::feature("mixer3", "Mixer", &[], &write_about(&scratch.0, "mixer3", |about| about["feature"] = json!({"contract": 1, "dj": true}))?).await.at(places(&scratch.0, "mixer3")?);
    let (state, _server, port) = world(&db, &scratch.0, &[&fake, &mixer]).await?;
    sqlx::query("INSERT INTO tracks(id,title,artist,stage,file_path,duration_sec,source) VALUES($1,'Secret','Ben','ready','/synthetic/own.mp3',200,'upload')").bind(own).execute(&db).await?;
    sqlx::query("INSERT INTO user_tracks(user_id,track_id,origin) VALUES($1,$2,'upload')").bind(uuid(3)).bind(own).execute(&db).await?;
    let ada = Some("ada");

    let (_, _, host) = told(&state, Some(uuid(1)), false).await;
    ensure!(host == json!({"feature": "dj", "name": "DJ", "colors": ["#1270e0", "#07357a"], "card": {"kicker": "Your DJ", "title": "Play me something", "text": "A mix"},
        "voices": {"page": "voice.html", "from": "https://models.example/a/"}, "sets": "mixer3"}), "{host}");
    let open = call(port, ada, "GET", "/api/features/dj/open", None).await?.1;
    ensure!(open["voices"] == "voice.html" && open["pages"] == json!({}), "{open}");

    let ask = |question: Value| call(port, ada, "POST", "/api/features/dj/host", Some(question));
    ensure!(call(port, None, "POST", "/api/features/dj/host", Some(json!({"do": "hello"}))).await?.0 == 401);
    ensure!(ask(json!({"do": "erase"})).await?.0 == 400 && call(port, ada, "POST", "/api/features/mixer3/host", Some(json!({"do": "hello"}))).await?.0 == 404);
    ensure!(ask(json!({"do": "hello"})).await?.1["who"]["id"] == json!(alias(&db, "dj", 1).await?));
    let (status, answer) = ask(json!({"do": "set", "why": "next", "heard": [{"song": SONG, "what": "out"}]})).await?;
    let songs = answer["set"]["songs"].as_array().unwrap();
    ensure!(status == 200 && songs.len() == 1 && songs[0]["id"] == json!(SONG) && songs[0]["title"].is_string() && songs[0]["duration"].is_number(), "only what ada can play, once: {answer}");
    ask(json!({"do": "heard", "heard": [1]})).await?;
    sqlx::query("INSERT INTO music_preferences(user_id,private_session) VALUES($1,true) ON CONFLICT(user_id) DO UPDATE SET private_session=true").bind(uuid(1)).execute(&db).await?;
    ensure!(ask(json!({"do": "heard", "heard": [2]})).await?.0 == 200);
    ask(json!({"do": "set", "why": "next", "heard": [3]})).await?;
    ensure!(*locked(&heard) == [json!([{"song": SONG, "what": "out"}]), json!([1]), json!([])], "{:?}", locked(&heard));

    // Where the DJ was before.
    ensure!(call(port, ada, "GET", "/api/player/djx", None).await?.1["path"] == "djx");
    ensure!(call(port, ada, "POST", "/api/player/djx/script", Some(json!({"a": 1}))).await?.1 == json!({"method": "POST", "path": "djx/script", "body": {"a": 1}}));
    ensure!(call(port, ada, "GET", "/api/admin/djx", None).await?.0 == 403 && call(port, Some("root"), "GET", "/api/admin/djx", None).await?.1["path"] == "admin/djx");
    ensure!(call(port, Some("root"), "POST", "/api/admin/djx", Some(json!({"action": "fish"}))).await?.1["body"]["action"] == "fish");
    ensure!(call(port, ada, "POST", "/api/admin/djx", Some(json!({"action": "reset-library", "confirm": "RESET"}))).await?.0 == 403);
    ensure!(call(port, Some("root"), "POST", "/api/admin/djx", Some(json!({"action": "reset-library", "confirm": "reset"}))).await? == (400, json!({"error": "Type RESET to confirm"})));

    // Somebody who turned it off sees no host; without it older apps find a quiet one.
    sqlx::query("UPDATE plugin_members SET enabled=false WHERE user_id=$1").bind(uuid(1)).execute(&db).await?;
    ensure!(told(&state, Some(uuid(1)), false).await.2.is_null() && ask(json!({"do": "hello"})).await?.0 == 404);
    sqlx::query("UPDATE plugins SET enabled=false WHERE key='program:dj'").execute(&db).await?;
    ensure!(told(&state, Some(uuid(3)), false).await.2.is_null());
    let quiet = json!({"personas": [], "voice": {"enabled": false}, "writer": {"enabled": false}, "acquisition": {"enabled": false, "maxPerSession": 0}});
    ensure!(call(port, ada, "GET", "/api/player/djx", None).await? == (200, quiet) && call(port, None, "GET", "/api/player/djx", None).await?.0 == 401);
    Ok(())
}

#[tokio::test]
async fn a_host_learns_the_taste_of_its_members_and_gets_the_old_settings() -> Result<()> {
    let (scratch, _postgres, db) = isolated_database().await?;
    let fake = Fake::feature("dj2", "DJ", &[], &write_about(&scratch.0, "dj2", hosting)?).await.at(places(&scratch.0, "dj2")?);
    let nosy = Fake::feature("nosy2", "Nosy", &[], &write_about(&scratch.0, "nosy2", |about| about["feature"] = json!({"contract": 1, "may": ["mixes"]}))?).await.at(places(&scratch.0, "nosy2")?);
    let (state, _server, _port) = world(&db, &scratch.0, &[&fake, &nosy]).await?;
    for fake in [&fake, &nosy] { let (state, plugin) = (state.clone(), fake.plugin()); tokio::spawn(async move { host::run(&state, &plugin).await }); }
    let (socket, closed) = (scratch.0.join("dj2.sock"), scratch.0.join("nosy2.sock"));
    super::tests::until("the socket", || async { Ok(socket.exists() && closed.exists()) }).await?;
    ask_mint(&socket, "members", json!({})).await?;
    let (ada, ben) = (alias(&db, "dj2", 1).await?, alias(&db, "dj2", 3).await?);
    let own = uuid(50);
    sqlx::query("INSERT INTO tracks(id,title,artist,stage,file_path,duration_sec,source) VALUES($1,'Secret','Ben','ready','/synthetic/own.mp3',200,'upload')").bind(own).execute(&db).await?;
    sqlx::query("INSERT INTO user_tracks(user_id,track_id,origin) VALUES($1,$2,'upload')").bind(uuid(3)).bind(own).execute(&db).await?;
    sqlx::query("INSERT INTO music_likes(user_id,track_id) VALUES($1,$2)").bind(uuid(1)).bind(SONG).execute(&db).await?;
    sqlx::query("INSERT INTO music_exclusions(user_id,track_id) VALUES($1,$2)").bind(uuid(3)).bind(own).execute(&db).await?;
    sqlx::query("INSERT INTO music_artist_exclusions(user_id,artist) VALUES($1,'ben')").bind(uuid(3)).execute(&db).await?;
    sqlx::query("INSERT INTO djx_settings(key,value) VALUES('fish','{\"apiKey\":\"k\",\"model\":\"s1\"}'),('growth','{\"enabled\":true}')").execute(&db).await?;

    for what in ["taste", "new-song", "dj-settings", "songs"] { ensure!(ask_mint(&closed, what, json!({"who": ada, "songs": []})).await?.0 == 403, "{what}"); }
    let (_, taste) = ask_mint(&socket, "taste", json!({"who": ada})).await?;
    ensure!(taste["songs"].as_array().is_some_and(|songs| songs.len() == 1 && songs[0]["id"] == json!(SONG) && songs[0]["liked"] == true && songs[0]["artist"].is_string()) && taste["total"] == 1, "{taste}");
    let (_, taste) = ask_mint(&socket, "taste", json!({"who": ben})).await?;
    ensure!(taste["songs"].as_array().is_some_and(|songs| songs.len() == 2) && taste["not"] == json!({"songs": [own], "artists": ["ben"]}), "{taste}");
    let (_, order) = ask_mint(&socket, "arrange", json!({"who": ada, "songs": [own, SONG], "size": 5, "flow": "calm"})).await?;
    ensure!(order["songs"].as_array().is_some_and(|songs| !songs.contains(&json!(own))), "{order}");
    ensure!(ask_mint(&socket, "arrange", json!({"who": ada, "songs": [SONG], "size": 5, "flow": "wild"})).await?.0 == 400);
    // It reads names, but no files.
    ensure!(ask_mint(&socket, "songs", json!({"who": ada, "songs": [SONG]})).await?.1["songs"][0]["title"].is_string());
    ensure!(ask_mint(&socket, "songs", json!({"who": ada, "songs": [SONG], "want": ["file"]})).await?.0 == 403);
    ensure!(ask_mint(&socket, "dj-settings", json!({})).await?.1 == json!({"fish": {"apiKey": "k", "model": "s1"}}));
    // Without a catalog there is nothing new to ask for; how far others are is told to who asked for them.
    ensure!(ask_mint(&socket, "new-song", json!({"who": ada, "artists": ["Ben"]})).await?.1 == json!({"song": null}));
    ensure!(ask_mint(&socket, "new-song", json!({"who": ben, "songs": [own, SONG]})).await?.1 == json!({"songs": [{"id": own, "state": "ready"}]}));
    Ok(())
}
