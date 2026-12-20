//! A stand-in for a service that people bring their music over from.
use super::{tests::{asked, world, write_about}, *};
use crate::{analysis_admin::tests::{isolated_redis, ENCRYPTION_KEY_LOCK}, analysis_read::tests::{isolated_database, serve, uuid}, themes::tests::ask as call};
use anyhow::{ensure, Result};
use mint_pipeline_index::spotify_import::Services;
use mint_plugin::{fake::{Fake, Told}, import::{Kind, Why}};

struct Put(&'static str, Option<std::ffi::OsString>);

impl Put {
    fn set(name: &'static str, value: &str) -> Self {
        let before = Self(name, std::env::var_os(name));
        std::env::set_var(name, value);
        before
    }
}

impl Drop for Put {
    fn drop(&mut self) {
        match self.1.take() { Some(value) => std::env::set_var(self.0, value), None => std::env::remove_var(self.0) }
    }
}

fn answers(what: &str, question: &Value) -> Told {
    match what {
        "import/link" if question["link"].as_str().is_some_and(|link| link.contains("secret")) => Told::Refused(json!({"error": "That list is private.", "why": "missing"})),
        "import/link" if question["link"].as_str().is_some_and(|link| link.contains("down")) => Told::Broken,
        "import/link" => Told::Json(json!({"key": "road", "title": "Road trip", "note": "Only the first two.", "songs": [
            {"title": "One", "artists": ["A"], "album": "An album", "durationMs": 180_000}, {"title": "No artist"}, {"title": "A talk", "artists": ["B"], "unavailable": "Not a song."}]})),
        "import/sign-in" if question["server"]["client_id"] == "elsewhere" => Told::Json(json!({"url": "https://evil.example/authorize", "keep": "x"})),
        "import/sign-in" => Told::Json(json!({"url": format!("https://accounts.spotify.com/authorize?state={}", question["state"].as_str().unwrap()), "keep": "proof"})),
        "import/signed-in" if question["code"] == "right" && question["keep"] == "proof" => Told::Json(json!({"token": "opens"})),
        "import/signed-in" => Told::Refused(json!({"error": "The service said no.", "why": "denied"})),
        "import/lists" => Told::Json(json!({"lists": [{"kind": "liked", "id": "liked", "title": "Liked", "total": 3}], "next": "2"})),
        "import/songs" => Told::Refused(json!({"error": "Later.", "why": "rate_limited"})),
        "events" => Told::Json(json!({"ok": true})),
        _ => Told::Missing,
    }
}

fn spotify(about: &mut Value) {
    about["name"] = json!("Spotify");
    about["does"] = json!(["import", "feature"]);
    about["import"] = json!({"hosts": ["open.spotify.com"], "schemes": ["spotify"], "example": "https://open.spotify.com/playlist/…", "account": {"host": "accounts.spotify.com", "needs": ["client_id", "client_secret"]}});
    about["feature"] = json!({"contract": 1, "may": ["spotify"], "settings": {"server": [
        {"id": "client_id", "kind": "text", "label": "Client ID", "max": 128, "default": "", "help": "Go back to {callback}"},
        {"id": "client_secret", "kind": "secret", "label": "Client secret"},
        {"id": "mode", "kind": "choice", "label": "Mode", "default": "development", "options": [{"value": "development", "label": "D"}, {"value": "extended", "label": "E"}]}]}});
}

fn videos(about: &mut Value) {
    about["name"] = json!("Videos");
    about["does"] = json!(["import"]);
    about["feature"].take();
    about["import"] = json!({"hosts": ["videos.example"]});
}

#[tokio::test]
async fn music_comes_over_through_the_plugin_of_its_service() -> Result<()> {
    let _lock = ENCRYPTION_KEY_LOCK.lock().await;
    let _key = Put::set("ENCRYPTION_KEY", "QkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkI=");
    let _on = Put::set("MINT_API_SPOTIFY_IMPORT", "true");
    let (_id, _secret, _mode) = (Put::set("SPOTIFY_CLIENT_ID", ""), Put::set("SPOTIFY_CLIENT_SECRET", ""), Put::set("SPOTIFY_API_MODE", "extended"));
    let (scratch, _postgres, db) = isolated_database().await?;
    let key = secrets::encryption_key().unwrap();
    // It was set up when Spotify was a part of Mint.
    sqlx::query("INSERT INTO spotify_settings(id,client_id,client_secret_enc) VALUES('global','old-client',$1)").bind(secrets::encrypt_secret(&key, "old-secret").unwrap()).execute(&db).await?;
    let fake = Fake::importer("spotify", "Spotify", &[FEATURE], &write_about(&scratch.0, "spotify", spotify)?).await;
    let plain = Fake::importer("videos", "Videos", &[], &write_about(&scratch.0, "videos", videos)?).await;
    fake.on_feature(answers);
    plain.on_feature(answers);
    let (mut state, _first, _) = world(&db, &scratch.0, &[&fake]).await?;
    let (_redis, redis) = isolated_redis(&scratch.0).await?;
    state.redis = redis;
    state.programs = Arc::new(vec![plain.plugin(), fake.plugin()].into());
    let (_server, port) = serve(state.clone()).await?;

    let (status, seen) = call(port, Some("ada"), "GET", "/api/spotify-import", None).await?;
    ensure!(status == 200 && seen["configured"] == true && seen["providers"]["spotify"] == true && seen["offer"] == true, "{seen}");
    ensure!(call(port, Some("ada"), "GET", "/api/spotify-import", None).await?.1["offer"] == false, "it is offered once");
    ensure!(seen["services"] == json!([{"id": "videos", "name": "Videos", "links": true, "example": null, "account": false},
        {"id": "spotify", "name": "Spotify", "links": true, "example": "https://open.spotify.com/playlist/…", "account": true}]), "{seen}");

    // Links go to the plugin they are for, and to no other.
    let paste = |link: &str| Some(json!({"link": link}));
    let (status, import) = call(port, Some("ada"), "POST", "/api/spotify-import/list", paste(" https://videos.example/list?x=1 ")).await?;
    ensure!(status == 200 && import["provider"] == "list" && import["service"] == "Videos" && import["error"] == "Only the first two.", "{import}");
    ensure!(import["counts"] == json!({"pending": 1, "imported": 0, "failed": 1}), "{import}");
    ensure!(asked(&plain, "import/link") == [json!({"link": "https://videos.example/list?x=1", "server": {}})] && asked(&fake, "import/link").is_empty());
    let playlist: (String, String) = sqlx::query_as("SELECT title,description FROM music_collections WHERE owner_id=$1").bind(uuid(1)).fetch_one(&db).await?;
    ensure!(playlist == ("Road trip".into(), "Imported from Videos".into()), "{playlist:?}");
    let (status, import) = call(port, Some("ada"), "POST", "/api/spotify-import/list", paste("spotify:playlist:road")).await?;
    ensure!(status == 200 && import["provider"] == "spotify" && import["service"] == "Spotify", "{import}");
    ensure!(asked(&fake, "import/link")[0]["server"] == json!({"client_id": "old-client", "client_secret": "old-secret", "mode": "extended"}), "what was set up before is there");
    for (link, expected, says) in [("https://videos.example/secret", 422, "That list is private."), ("https://videos.example/down", 422, "Videos could not be reached"), ("https://elsewhere.example/x", 400, "Use a link to a Videos or Spotify playlist."), ("https://videos.example.evil.test/x", 400, "Use a link"), ("http://127.0.0.1/x", 400, "Use a link"), ("hello", 400, "Use a link")] {
        let (status, refused) = call(port, Some("ada"), "POST", "/api/spotify-import/list", paste(link)).await?;
        ensure!(status == expected && refused["error"].as_str().unwrap_or_default().contains(says), "{link}: {status} {refused}");
    }

    // Signing in: also from an app that doesn't name a service.
    for service in [json!({}), json!({"service": "spotify"})] {
        let (status, begun) = call(port, Some("ada"), "POST", "/api/spotify-import/start", Some(service)).await?;
        ensure!(status == 200 && begun["url"].as_str().unwrap_or_default().starts_with("https://accounts.spotify.com/authorize?state="), "{begun}");
    }
    ensure!(call(port, Some("ada"), "POST", "/api/spotify-import/start", Some(json!({"service": "videos"}))).await?.0 == 503);
    let signs: Vec<Value> = asked(&fake, "import/sign-in");
    ensure!(signs[0]["callback"].as_str().unwrap().ends_with("/api/oauth/spotify/import/callback"), "{signs:?}");
    let (first, second) = (signs[0]["state"].as_str().unwrap(), signs[1]["state"].as_str().unwrap());
    ensure!(spotify_import::complete(&state, "videos", first, "right").await.is_none(), "only the service somebody went to brings them back");
    let (signed, true) = spotify_import::complete(&state, "spotify", first, "right").await.unwrap() else { anyhow::bail!("it must go on") };
    ensure!(spotify_import::complete(&state, "spotify", first, "right").await.is_none(), "once");
    let (denied, false) = spotify_import::complete(&state, "spotify", second, "wrong").await.unwrap() else { anyhow::bail!("it must not go on") };
    let kept = |id: Uuid| sqlx::query_as::<_, (String, Option<String>, Option<String>, Option<String>)>("SELECT status,access_token_enc,error,error_kind FROM spotify_imports WHERE id=$1").bind(id).fetch_one(&db);
    let (status, token, ..) = kept(signed).await?;
    ensure!(status == "scanning" && secrets::decrypt_secret(&key, &token.unwrap()).unwrap() == "opens");
    ensure!(kept(denied).await? == ("failed".into(), None, Some("The service said no.".into()), Some("denied".into())));

    // What the reader in the background gets.
    let readers = imports::Readers::new(state.clone());
    let lists = readers.lists("spotify", "opens", None).await.unwrap();
    ensure!(lists.entries[0].kind == Kind::Liked && lists.next.as_deref() == Some("2"));
    let refused = readers.songs("spotify", "opens", Kind::Liked, "liked", Some("2")).await.unwrap_err();
    ensure!(refused.why == Why::RateLimited && refused.message == "Later." && asked(&fake, "import/songs")[0]["after"] == "2");
    ensure!(readers.lists("gone", "opens", None).await.unwrap_err().message.contains("isn’t running"));

    // An address it never named, and settings that administrators see and change.
    let path = "/api/features/spotify/server";
    let (_, settings) = call(port, Some("root"), "GET", path, None).await?;
    ensure!(settings["fields"][0]["help"].as_str().unwrap().ends_with("/api/oauth/spotify/import/callback") && !settings.to_string().contains("old-secret"), "{settings}");
    ensure!(settings["asks"].to_string().contains("Members can sign in at accounts.spotify.com"), "{settings}");
    call(port, Some("root"), "PUT", path, Some(json!({"values": {"client_id": "elsewhere"}}))).await?;
    let (status, refused) = call(port, Some("ada"), "POST", "/api/spotify-import/start", None).await?;
    ensure!(status == 503 && refused["error"].as_str().unwrap().contains("can’t use"), "{refused}");
    call(port, Some("root"), "PUT", path, Some(json!({"values": {"client_id": ""}}))).await?;
    ensure!(settle_in(&state, &fake.plugin()).await);
    let (_, seen) = call(port, Some("ada"), "GET", "/api/spotify-import", None).await?;
    ensure!(seen["configured"] == false && seen["services"][1]["account"] == false && seen["lists"] == true, "what was cleared stays cleared: {seen}");

    // Switched off it does nothing.
    sqlx::query("UPDATE plugins SET enabled=false WHERE key='program:spotify'").execute(&db).await?;
    ensure!(call(port, Some("ada"), "GET", "/api/spotify-import", None).await?.1["services"].as_array().unwrap().len() == 1);
    let (_, refused) = call(port, Some("ada"), "POST", "/api/spotify-import/list", paste("spotify:playlist:road")).await?;
    ensure!(refused["error"] == "Use a link to a Videos playlist.", "{refused}");
    ensure!(readers.lists("spotify", "opens", None).await.is_err());
    Ok(())
}
