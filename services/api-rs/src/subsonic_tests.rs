use super::*;
use crate::analysis_read::tests::{isolated_database, state, uuid};

#[test]
fn xml_and_json_say_the_same() {
    let data = json!({"album": {"name": "Rock & \"Roll\" <1>\u{1}", "year": 1999, "coverArt": null,
        "song": [{"title": "One"}, {"title": "Two"}], "line": [{"start": 5, "value": "a\nb"}], "versions": [1, 2]}});
    let mut out = String::new();
    xml(&mut out, "r", &data, "");
    assert_eq!(out, "<r><album name=\"Rock &amp; &quot;Roll&quot; &lt;1&gt;\" year=\"1999\">\
        <line start=\"5\">a&#10;b</line><song title=\"One\"></song><song title=\"Two\"></song><versions>1</versions><versions>2</versions></album></r>");
}

#[test]
fn lyrics_lines_get_their_times() {
    assert_eq!(
        timed_lines("[ar:Someone]\n[00:12.5][01:02.345]<00:12.50>Sing <00:13.00>along\n[00:01]First", -2000),
        [json!({"start": 0, "value": "First"}), json!({"start": 10_500, "value": "Sing along"}), json!({"start": 60_345, "value": "Sing along"})]
    );
}

#[test]
fn converting_is_only_for_apps_that_need_it() {
    let (flac, mp3) = (json!({"suffix": "flac", "bitRate": 900}), json!({"suffix": "mp3", "bitRate": 320}));
    assert!(!wants_mp3(&flac, None, 0) && !wants_mp3(&flac, Some("raw"), 128) && !wants_mp3(&flac, Some("opus"), 0));
    assert!(wants_mp3(&flac, Some("mp3"), 0) && wants_mp3(&flac, None, 320) && wants_mp3(&mp3, None, 128));
    assert!(!wants_mp3(&mp3, Some("mp3"), 320));
}

const KEY: Option<[u8; 32]> = Some([7; 32]);

struct App<'a> {
    state: &'a State,
    sign_in: String,
}

impl App<'_> {
    async fn text(&self, call: &str, format: &str) -> (StatusCode, String) {
        let (name, query) = call.split_once('?').unwrap_or((call, ""));
        let request = Request::builder().uri(format!("/rest/{name}.view?{}&f={format}&c=test&{query}", self.sign_in)).body(Body::empty()).unwrap();
        let response = handle(self.state, &format!("{name}.view"), request, KEY).await;
        let status = response.status();
        (status, String::from_utf8(to_bytes(response.into_body(), 1 << 20).await.unwrap().to_vec()).unwrap())
    }
    async fn get(&self, call: &str) -> Value {
        serde_json::from_str::<Value>(&self.text(call, "json").await.1).unwrap()["subsonic-response"].take()
    }
    async fn fails(&self, call: &str) -> u64 {
        let answer = self.get(call).await;
        assert_eq!(answer["status"], "failed", "{call}: {answer}");
        answer["error"]["code"].as_u64().unwrap()
    }
}

fn names(list: &Value, key: &str) -> Vec<String> {
    list.as_array().unwrap_or_else(|| panic!("no list in {list}")).iter().map(|item| item[key].as_str().unwrap().to_owned()).collect()
}

async fn manage(state: &State, who: &str, method: &str, id: Option<&str>, body: &str, key: Option<[u8; 32]>) -> Result<Value, u16> {
    let request = Request::builder().method(method).uri("/api/music/other-apps")
        .header("cookie", format!("mint_session={who}")).header("origin", "https://allowed.example")
        .header("content-type", "application/json").body(Body::from(body.to_owned())).unwrap();
    subsonic_apps::manage_for_test(state, id, request, key).await
}

#[tokio::test]
async fn another_app_plays_the_library_until_its_password_is_removed() -> anyhow::Result<()> {
    let (scratch, _postgres, db) = isolated_database().await?;
    let state = state(db.clone(), &scratch.0);
    let root = scratch.0.join("indexed").display().to_string();
    for (n, name) in [(1, "ada"), (2, "bob")] {
        sqlx::query("INSERT INTO users(id,email,name,password_hash,status,role) VALUES($1,$2,$3,'x','active','user')")
            .bind(uuid(n)).bind(format!("{name}@example.invalid")).bind(name).execute(&db).await?;
        sqlx::query("INSERT INTO sessions(id,user_id,expires_at,user_agent) VALUES($1,$2,now()+interval '1 hour','browser fixture')")
            .bind(hash(name)).bind(uuid(n)).execute(&db).await?;
    }
    for (n, file, title, artist, album, source) in [
        (11, "Ann/First/01 Zebra.flac", "Zebra", "Ann", Some("First"), None),
        (12, "Ann/First/02 Apple.flac", "Apple", "Ann, Guest", Some("First"), None),
        (13, "Ann/loose.mp3", "Loose", "Ann", None, None),
        (14, "Bé/Other/01 Café.mp3", "Café", "Bé", Some("Other"), None),
        (15, "Ann/private.mp3", "Private", "Ann", None, Some("upload")),
    ] {
        sqlx::query("INSERT INTO tracks(id,title,artist,album,stage,existing_library_key,existing_file_path,duration_sec,bytes,year,source,ready_at) \
            VALUES($1,$2,$3,$4,'ready','mint-fs:' || $5,$6 || '/' || $5,100,1000000,2000,$7::text::source,now()+$8*interval '1 second')")
            .bind(uuid(n)).bind(title).bind(artist).bind(album).bind(file).bind(&root).bind(source).bind(n as i32).execute(&db).await?;
    }
    sqlx::query("INSERT INTO tracks(id,title,artist,stage) VALUES($1,'Still coming','Ann','queued')").bind(uuid(16)).execute(&db).await?;

    // Passwords.
    assert_eq!(manage(&state, "ada", "GET", None, "", None).await, Ok(json!({"enabled": false, "username": "", "apps": [], "password": null})));
    assert_eq!(manage(&state, "ada", "POST", None, r#"{"name":"Car"}"#, None).await, Err(404));
    assert_eq!(manage(&state, "nobody", "GET", None, "", KEY).await, Err(401));
    assert_eq!(manage(&state, "ada", "POST", None, r#"{"name":" "}"#, KEY).await, Err(400));
    let made = manage(&state, "ada", "POST", None, r#"{"name":" Car "}"#, KEY).await.unwrap();
    let password = made["password"].as_str().unwrap().to_owned();
    let id = made["apps"][0]["id"].as_str().unwrap().to_owned();
    assert_eq!((&made["apps"][0]["name"], &made["username"]), (&json!("Car"), &json!("ada@example.invalid")));
    assert!(manage(&state, "ada", "GET", None, "", KEY).await.unwrap()["password"].is_null());
    let kept: String = sqlx::query_scalar("SELECT password_enc FROM subsonic_apps").fetch_one(&db).await?;
    assert!(!kept.contains(&password));
    assert_eq!(manage(&state, &id, "GET", None, "", KEY).await, Err(401), "an app's session is no cookie");

    // Signing in.
    let app = |sign_in: String| App { state: &state, sign_in };
    let ada = app(format!("u=ADA@example.invalid&t={}&s=salt", hex::encode(<md5::Md5 as Digest>::digest(format!("{password}salt")))));
    assert_eq!(ada.get("ping").await["status"], "ok");
    assert_eq!(app(format!("u=ada@example.invalid&p={password}")).get("ping").await["status"], "ok");
    assert_eq!(app(format!("u=ada@example.invalid&p=enc:{}", hex::encode(&password))).get("ping").await["status"], "ok");
    for (sign_in, code) in [("u=ada@example.invalid&p=x".into(), 40), (format!("u=bob@example.invalid&p={password}"), 40), ("u=ada@example.invalid".into(), 10), (String::new(), 10)] {
        assert_eq!(app(sign_in).fails("getArtists").await, code);
    }
    assert_eq!(app(String::new()).get("getOpenSubsonicExtensions").await["status"], "ok");
    let off = handle(&state, "ping", Request::builder().uri("/rest/ping").body(Body::empty())?, None).await;
    assert_eq!(off.status(), StatusCode::NOT_FOUND);
    let (_, text) = ada.text("ping", "xml").await;
    assert!(text.starts_with("<?xml") && text.contains("xmlns=\"http://subsonic.org/restapi\"") && text.contains("status=\"ok\""), "{text}");

    // Browsing.
    let artists = ada.get("getArtists").await;
    assert_eq!(names(&artists["artists"]["index"], "name"), ["A", "B"]);
    let ann = &artists["artists"]["index"][0]["artist"][0];
    assert_eq!((&ann["name"], &ann["albumCount"]), (&json!("Ann"), &json!(2)));
    let ann = ada.get(&format!("getArtist?id={}", ann["id"].as_str().unwrap())).await;
    assert_eq!(names(&ann["artist"]["album"], "name"), ["First", NO_ALBUM]);
    let loose = ada.get(&format!("getAlbum?id={}", ann["artist"]["album"][1]["id"].as_str().unwrap())).await;
    assert_eq!(names(&loose["album"]["song"], "title"), ["Loose"], "someone else's upload stays private");
    let first = ann["artist"]["album"][0]["id"].as_str().unwrap();
    let album = ada.get(&format!("getAlbum?id={first}")).await;
    assert_eq!(names(&album["album"]["song"], "title"), ["Zebra", "Apple"], "a library's own order");
    assert_eq!(album["album"]["song"][1]["albumId"], first, "a guest doesn't split the album");
    assert_eq!(album["album"]["song"][0]["bitRate"], 80);
    assert!(!album.to_string().contains(&root), "file paths stay on the server");
    assert_eq!(names(&ada.get("getMusicDirectory?id=1").await["directory"]["child"], "title"), ["Ann", "Bé"]);
    assert_eq!(names(&ada.get(&format!("getMusicDirectory?id={first}")).await["directory"]["child"], "title"), ["Zebra", "Apple"]);
    assert_eq!(names(&ada.get("getAlbumList2?type=newest").await["albumList2"]["album"], "name"), ["Other", "First"]);
    assert_eq!(names(&ada.get("getAlbumList2?type=byYear&fromYear=2001&toYear=1990&size=1&offset=1").await["albumList2"]["album"], "name"), ["Other"]);
    assert_eq!(ada.get("getRandomSongs?size=3").await["randomSongs"]["song"].as_array().unwrap().len(), 3);
    assert_eq!(ada.get(&format!("getSimilarSongs2?id={}", uuid(11))).await["similarSongs2"]["song"].as_array().unwrap().len(), 2);
    assert_eq!(names(&ada.get("getTopSongs?artist=B%C3%A9").await["topSongs"]["song"], "title"), ["Café"]);
    let found = ada.get("search3?query=cafe").await;
    assert_eq!(names(&found["searchResult3"]["song"], "title"), ["Café"]);
    assert_eq!(names(&ada.get("search3?query=fir").await["searchResult3"]["album"], "name"), ["First"]);
    assert_eq!(names(&ada.get("search3?query=ann").await["searchResult3"]["artist"], "name"), ["Ann"]);
    assert_eq!(ada.get("search3?query=zebra").await["searchResult3"]["album"], json!([]), "a song's title doesn't find its album");
    let all = ada.get("search3?query=%22%22&songCount=2&songOffset=2&artistCount=0").await;
    assert_eq!(names(&all["searchResult3"]["song"], "title"), ["Loose", "Zebra"], "an empty search pages through everything");
    assert_eq!(ada.fails(&format!("getSong?id={}", uuid(15))).await, 70);
    assert_eq!(ada.fails("getAlbum?id=nonsense").await, 70);
    assert_eq!(ada.fails("getVideos").await, 0);

    // Likes and plays.
    ada.get(&format!("star?id={}&id={}", uuid(11), uuid(14))).await;
    ada.get(&format!("unstar?id={}", uuid(14))).await;
    assert_eq!(names(&ada.get("getStarred2").await["starred2"]["song"], "title"), ["Zebra"]);
    assert_eq!(ada.fails(&format!("star?albumId={first}")).await, 0);
    for _ in 0..2 {
        assert_eq!(ada.get(&format!("scrobble?id={}&time=1700000000000", uuid(14))).await["status"], "ok");
    }
    ada.get(&format!("scrobble?id={}&submission=false", uuid(11))).await;
    let plays: Vec<(i32, bool)> = sqlx::query_as("SELECT listened_ms,completed FROM music_history").fetch_all(&db).await?;
    assert_eq!(plays, [(100_000, true)], "a play sent twice counts once");
    assert_eq!(names(&ada.get("getAlbumList?type=recent").await["albumList"]["album"], "name"), ["Other"]);

    // Playlists.
    let made = ada.get(&format!("createPlaylist?name=Road&songId={}&songId={}&songId={}", uuid(11), uuid(12), uuid(11))).await;
    let list = made["playlist"]["id"].as_str().unwrap().to_owned();
    assert_eq!(names(&made["playlist"]["entry"], "title"), ["Zebra", "Apple", "Zebra"]);
    assert_eq!(made["playlist"]["owner"], "ada@example.invalid");
    // A song that isn't ready yet sits first but is not shown, so indexes skip it.
    sqlx::query("INSERT INTO music_entries(collection_id,track_id,position) VALUES($1::text::uuid,$2,-1)").bind(&list).bind(uuid(16)).execute(&db).await?;
    ada.get(&format!("updatePlaylist?playlistId={list}&name=Trip&comment=Hi&songIndexToRemove=0&songIdToAdd={}", uuid(14))).await;
    let changed = ada.get(&format!("getPlaylist?id={list}")).await;
    assert_eq!((&changed["playlist"]["name"], &changed["playlist"]["comment"]), (&json!("Trip"), &json!("Hi")));
    assert_eq!(names(&changed["playlist"]["entry"], "title"), ["Apple", "Zebra", "Café"]);
    ada.get(&format!("createPlaylist?playlistId={list}&songId={}", uuid(13))).await;
    assert_eq!(ada.get("getPlaylists").await["playlists"]["playlist"][0]["songCount"], 1);
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM music_entries").fetch_one(&db).await?;
    assert_eq!(left, 2, "the song still coming is kept");
    for rules in [r#"{"order":"newest","limit":5,"liked":true}"#, r#"{"order":"gone"}"#] {
        sqlx::query("INSERT INTO music_collections(owner_id,title,rules) VALUES($1,'Smart',$2::text::jsonb)").bind(uuid(1)).bind(rules).execute(&db).await?;
    }
    let lists = ada.get("getPlaylists").await["playlists"]["playlist"].take();
    assert_eq!(names(&lists, "name"), ["Smart", "Trip"], "rules that no longer work hide only themselves");
    assert_eq!((&lists[0]["songCount"], &lists[0]["readonly"]), (&json!(1), &json!(true)));
    let smart = format!("id={}", lists[0]["id"].as_str().unwrap());
    assert_eq!(names(&ada.get(&format!("getPlaylist?{smart}")).await["playlist"]["entry"], "title"), ["Zebra"]);
    assert_eq!(ada.fails(&format!("updatePlaylist?playlist{}&songIdToAdd={}", smart.replace("id", "Id"), uuid(11))).await, 0);

    let bobs = manage(&state, "bob", "POST", None, r#"{"name":"Phone"}"#, KEY).await.unwrap();
    let bob = app(format!("u=bob@example.invalid&p={}", bobs["password"].as_str().unwrap()));
    assert_eq!(bob.get("getPlaylists").await["playlists"]["playlist"], json!([]));
    // Other apps show your own library, so a public playlist of somebody else isn't there either.
    assert_eq!(bob.fails(&format!("getPlaylist?id={list}")).await, 70);
    assert_eq!(bob.fails(&format!("deletePlaylist?id={list}")).await, 50);
    sqlx::query("UPDATE music_collections SET on_profile=false").execute(&db).await?;
    for call in ["getPlaylist?id=", "deletePlaylist?id=", "updatePlaylist?name=Mine&playlistId="] {
        assert_eq!(bob.fails(&format!("{call}{list}")).await, 70, "{call}");
    }
    assert_eq!(ada.get(&format!("deletePlaylist?id={list}")).await["status"], "ok");

    // The file service isn't running here, so getting as far as asking it is success.
    assert_eq!(ada.text(&format!("stream?id={}", uuid(11)), "json").await.0, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(ada.fails(&format!("stream?id={}", uuid(15))).await, 70);

    // Ending it.
    assert_eq!(manage(&state, "bob", "DELETE", Some(&id), "", KEY).await.unwrap()["apps"].as_array().unwrap().len(), 1);
    assert_eq!(ada.get("ping").await["status"], "ok", "only its own member can remove an app");
    assert_eq!(manage(&state, "ada", "DELETE", Some(&hash("ada")), "", KEY).await.unwrap()["apps"].as_array().unwrap().len(), 1);
    assert_eq!(manage(&state, "ada", "DELETE", Some(&id), "", KEY).await.unwrap()["apps"], json!([]));
    assert_eq!(ada.fails("ping").await, 40);
    sqlx::query("UPDATE users SET status='disabled' WHERE id=$1").bind(uuid(2)).execute(&db).await?;
    assert_eq!(bob.fails("ping").await, 40);
    for n in 0..11 {
        let made = manage(&state, "ada", "POST", None, &format!(r#"{{"name":"App {n}"}}"#), KEY).await;
        assert_eq!(made.is_ok(), n < 10, "{n}");
    }
    db.close().await;
    Ok(())
}
