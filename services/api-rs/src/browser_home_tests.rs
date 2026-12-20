use super::*;
use crate::analysis_read::tests::{isolated_database, serve, state, uuid};
use anyhow::{ensure, Context, Result};
use axum::routing::get;
use serde_json::Value;
use std::{
    path::Path as FsPath,
    sync::atomic::{AtomicUsize, Ordering},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

async fn get_home(port: u16, cookie: &str) -> Result<(u16, String, Value)> {
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port)).await?;
    stream
        .write_all(
            format!(
                "GET /api/music/home HTTP/1.1\r\nHost: localhost\r\n{cookie}Connection: close\r\nContent-Length: 0\r\n\r\n"
            )
            .as_bytes(),
        )
        .await?;
    let mut response = Vec::new();
    timeout(Duration::from_secs(15), stream.read_to_end(&mut response)).await??;
    let split = response
        .windows(4)
        .position(|bytes| bytes == b"\r\n\r\n")
        .context("HTTP response headers")?;
    let headers = String::from_utf8(response[..split].to_vec())?.to_ascii_lowercase();
    let status = headers
        .split_whitespace()
        .nth(1)
        .context("HTTP status")?
        .parse()?;
    Ok((
        status,
        headers,
        serde_json::from_slice(&response[split + 4..])?,
    ))
}

async fn user(pool: &PgPool, id: Uuid, token: &str) -> Result<()> {
    sqlx::query("INSERT INTO users(id,email,name,password_hash,status) VALUES($1,$2,'Fixture','unused','active')")
        .bind(id).bind(format!("{id}@example.test")).execute(pool).await?;
    sqlx::query("INSERT INTO sessions(id,user_id,expires_at,user_agent) VALUES($1,$2,now()+interval '1 hour','web')")
        .bind(hash(token)).bind(id).execute(pool).await?;
    Ok(())
}

/// A playable acquired track, `age` minutes after a fixed epoch (larger is newer).
async fn track(
    pool: &PgPool,
    dir: &FsPath,
    (artist, album, title): (&str, &str, &str),
    age: i64,
    video_id: Option<&str>,
) -> Result<Uuid> {
    let path = dir.join("acquired").join(format!("{}.mp3", Uuid::new_v4()));
    Ok(sqlx::query_scalar(
        "INSERT INTO tracks(title,artist,album,stage,file_path,duration_sec,youtube_video_id,ready_at) \
         VALUES($1,$2,$3,'ready',$4,60,$5,timestamptz '2026-01-01' + make_interval(mins => $6::int)) RETURNING id",
    )
    .bind(title)
    .bind(artist)
    .bind(album)
    .bind(path.to_string_lossy().to_string())
    .bind(video_id)
    .bind(age as i32)
    .fetch_one(pool)
    .await?)
}

async fn play(pool: &PgPool, user: Uuid, track: Uuid, minutes_ago: i64) -> Result<()> {
    sqlx::query("INSERT INTO music_history(user_id,track_id,listened_ms,completed,created_at) VALUES($1,$2,60000,true,now()-make_interval(mins => $3::int))")
        .bind(user).bind(track).bind(minutes_ago as i32).execute(pool).await?;
    Ok(())
}

fn ids(shelf: &Value) -> Vec<String> {
    shelf["items"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|item| {
            item["id"]
                .as_str()
                .or(item["trackId"].as_str())
                .unwrap_or_default()
                .to_owned()
        })
        .collect()
}

fn shelf_ids(home: &Value) -> Vec<&str> {
    home["shelves"]
        .as_array()
        .unwrap()
        .iter()
        .map(|shelf| shelf["id"].as_str().unwrap())
        .collect()
}

fn find<'a>(home: &'a Value, id: &str) -> &'a Value {
    home["shelves"]
        .as_array()
        .unwrap()
        .iter()
        .find(|shelf| shelf["id"] == id)
        .unwrap_or(&Value::Null)
}

#[tokio::test]
async fn home_composes_personal_shelves_without_leaking_other_users() -> Result<()> {
    let (scratch, _postgres, pool) = isolated_database().await?;
    let (owner, other) = (uuid(1), uuid(2));
    user(&pool, owner, "home-owner").await?;
    user(&pool, other, "home-other").await?;
    let dir = &scratch.0;
    let one = track(&pool, dir, ("Alpha", "One", "A1"), 1, None).await?;
    let two = track(&pool, dir, ("Alpha", "Two", "A2"), 2, None).await?;
    let solo = track(&pool, dir, ("Beta", "Solo", "B1"), 3, None).await?;
    let gamma = track(&pool, dir, ("Gamma", "Private", "G1"), 4, None).await?;
    sqlx::query("UPDATE tracks SET artwork_url='https://i.ytimg.com/vi/solo/hq.jpg' WHERE id=$1")
        .bind(solo)
        .execute(&pool)
        .await?;
    let queued: Uuid = sqlx::query_scalar("INSERT INTO tracks(title,artist,album,stage) VALUES('Q','Hidden','Pending','queued') RETURNING id")
        .fetch_one(&pool).await?;
    play(&pool, owner, one, 30).await?;
    play(&pool, owner, one, 29).await?;
    play(&pool, owner, two, 20).await?;
    play(&pool, owner, solo, 10).await?;
    play(&pool, owner, queued, 5).await?;
    for minutes in 1..=5 {
        play(&pool, other, gamma, minutes).await?;
    }
    let delta = track(&pool, dir, ("Delta", "Dx", "D1"), 5, None).await?;
    let zeta = track(&pool, dir, ("Zeta", "Nobody", "Z1"), 6, None).await?;
    let mut epsilon = Vec::new();
    for index in 0..3 {
        epsilon.push(
            track(
                &pool,
                dir,
                ("Epsilon", "Theirs", &format!("E{index}")),
                7,
                None,
            )
            .await?,
        );
    }
    // Library membership: owner requested One and Delta; the other user requested Epsilon.
    sqlx::query("INSERT INTO user_tracks(user_id,track_id,origin,liked_at) VALUES($1,$2,'request','2026-02-01'),($1,$3,'request','2026-02-02')")
        .bind(owner).bind(one).bind(delta).execute(&pool).await?;
    for track in &epsilon {
        sqlx::query("INSERT INTO user_tracks(user_id,track_id,origin,liked_at) VALUES($1,$2,'request','2026-05-01')")
            .bind(other).bind(track).execute(&pool).await?;
    }
    sqlx::query("INSERT INTO music_likes(user_id,track_id,created_at) VALUES($1,$2,'2026-03-01'),($3,$4,'2026-05-02')")
        .bind(owner)
        .bind(two)
        .bind(other)
        .bind(gamma)
        .execute(&pool)
        .await?;
    let mine: Uuid = sqlx::query_scalar("INSERT INTO music_collections(owner_id,title,artwork_url,updated_at) VALUES($1,'Mix','https://evil.example/x.jpg','2026-04-01') RETURNING id")
        .bind(owner).fetch_one(&pool).await?;
    let theirs: Uuid = sqlx::query_scalar(
        "INSERT INTO music_collections(owner_id,title,updated_at) VALUES($1,'Secret','2026-01-01') RETURNING id",
    )
    .bind(other)
    .fetch_one(&pool)
    .await?;
    sqlx::query("INSERT INTO music_entries(collection_id,track_id,position) VALUES($1,$2,0),($3,$2,0),($3,$4,1)")
        .bind(mine).bind(solo).bind(theirs).bind(gamma).execute(&pool).await?;
    // A pending (unaccepted) invite must not pull the other user's playlist into the owner's library.
    sqlx::query("INSERT INTO music_members(collection_id,user_id,accepted) VALUES($1,$2,false)")
        .bind(theirs)
        .bind(owner)
        .execute(&pool)
        .await?;

    let (_server, port) = serve(state(pool.clone(), dir)).await?;
    let (status, headers, _) = get_home(port, "").await?;
    ensure!(status == 401 && headers.contains("cache-control: private, no-store"));
    let (status, headers, home) = get_home(port, "Cookie: mint_session=home-owner\r\n").await?;
    ensure!(status == 200, "{home}");
    ensure!(headers.contains("cache-control: private, no-store"));
    // The catalog is not configured in tests, so only library shelves are present.
    ensure!(
        shelf_ids(&home)
            == [
                "jump-back-in",
                "recently-added",
                "top-artists",
                "liked-recent"
            ],
        "{home}"
    );
    let album = |artist: &str, name: &str| catalog::album_id(artist, name);
    let alpha = catalog::artist_id("Alpha");
    ensure!(
        ids(find(&home, "jump-back-in"))
            == [
                album("Beta", "Solo"),
                mine.to_string(),
                album("Alpha", "Two"),
                album("Alpha", "One"),
                alpha.clone()
            ],
        "{home}"
    );
    let picks: Vec<&str> = home["quickPicks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tile| tile["id"].as_str().unwrap())
        .collect();
    let gamma_album = album("Gamma", "Private");
    ensure!(
        picks
            == [
                "liked",
                &album("Beta", "Solo"),
                &mine.to_string(),
                &album("Alpha", "Two"),
                &album("Alpha", "One"),
                &alpha,
                &album("Delta", "Dx"),
            ],
        "{home}"
    );
    let liked = &home["quickPicks"][0];
    ensure!(
        liked["kind"] == "liked"
            && liked["href"] == "/app/collection?tab=likes"
            && liked["subtitle"] == "1 song"
    );
    let playlist = &home["quickPicks"][2];
    ensure!(
        playlist["kind"] == "playlist"
            && playlist["href"] == format!("/app/collection/{mine}")
            && playlist["imageUrl"] == format!("/api/artwork/{solo}"),
        "unsafe artwork is replaced: {playlist}"
    );
    let solo_tile = &home["quickPicks"][1];
    ensure!(
        solo_tile["kind"] == "album"
            && solo_tile["subtitle"] == "Beta"
            && solo_tile["href"]
                == format!("/app/library/albums/{}?type=track", album("Beta", "Solo")),
        "{solo_tile}"
    );
    ensure!(
        ids(find(&home, "recently-added"))
            == [
                album("Beta", "Solo"),
                album("Alpha", "Two"),
                album("Delta", "Dx"),
                album("Alpha", "One")
            ],
        "recently added is the owner's own library, newest first: {home}"
    );
    // Plays and the fallback are personal: the other user's Gamma plays and Epsilon library
    // (more tracks than any of the owner's artists) and unowned library artists never appear.
    let top = ids(find(&home, "top-artists"));
    ensure!(
        top == [
            alpha.clone(),
            catalog::artist_id("Beta"),
            catalog::artist_id("Delta")
        ],
        "{top:?}"
    );
    ensure!(
        find(&home, "top-artists")["items"][2]["imageUrl"]
            == format!("/api/artwork/{delta}?variant=artist")
    );
    let liked_songs = &find(&home, "liked-recent")["items"];
    ensure!(liked_songs.as_array().unwrap().len() == 1);
    let song = &liked_songs[0];
    ensure!(
        song["kind"] == "song"
            && song["trackId"] == two.to_string()
            && song["library"]["stage"] == "ready"
            && song["importable"] == false
            && song["libraryAlbumId"] == album("Alpha", "Two")
            && song["context"] == serde_json::json!({}),
        "{song}"
    );
    let text = home.to_string();
    ensure!(
        !text.contains(&theirs.to_string())
            && !text.contains("Secret")
            && !text.contains("Pending")
    );
    for leaked in ["Gamma", "Epsilon", "Zeta", "Hidden"] {
        ensure!(!text.contains(leaked), "{leaked} leaked: {home}");
    }
    for leaked in epsilon.iter().chain([&gamma, &zeta]) {
        ensure!(!text.contains(&leaked.to_string()), "{leaked} leaked");
    }

    let (_, _, home) = get_home(port, "Cookie: mint_session=home-other\r\n").await?;
    ensure!(
        ids(find(&home, "jump-back-in")) == [gamma_album.clone(), theirs.to_string()],
        "{home}"
    );
    ensure!(ids(find(&home, "liked-recent")) == [gamma.to_string()]);
    ensure!(
        ids(find(&home, "recently-added"))
            == [
                gamma_album.clone(),
                album("Epsilon", "Theirs"),
                album("Beta", "Solo")
            ],
        "{home}"
    );
    ensure!(
        ids(find(&home, "top-artists"))
            == [
                catalog::artist_id("Gamma"),
                catalog::artist_id("Epsilon"),
                catalog::artist_id("Beta")
            ]
    );
    let text = home.to_string();
    ensure!(!text.contains(&mine.to_string()) && !text.contains(&two.to_string()));
    for leaked in ["Alpha", "Delta", "Zeta"] {
        ensure!(!text.contains(leaked), "{leaked} leaked: {home}");
    }

    // A new user sees nothing from the shared library or other users.
    user(&pool, uuid(3), "home-new").await?;
    let (_, _, home) = get_home(port, "Cookie: mint_session=home-new\r\n").await?;
    ensure!(
        shelf_ids(&home).is_empty() && home["quickPicks"] == json!([]),
        "{home}"
    );
    pool.close().await;
    Ok(())
}

#[tokio::test]
async fn mixes_appear_once_there_is_enough_to_play() -> Result<()> {
    let (scratch, _postgres, pool) = isolated_database().await?;
    let (owner, other) = (uuid(1), uuid(2));
    user(&pool, owner, "mix-owner").await?;
    user(&pool, other, "mix-other").await?;
    let dir = &scratch.0;
    let app = state(pool.clone(), dir);
    let mixes = || async {
        build(&app, owner, None, tokio::time::Instant::now() + BUDGET).await.unwrap().mixes
    };
    let acquired = dir.join("acquired");
    let mix = |mode: &'static str| {
        let (pool, dir, acquired) = (pool.clone(), dir.clone(), acquired.clone());
        async move {
            super::super::discovery::discover(&pool, owner, &dir.join("music"), Some(&acquired), mode, &[], 50)
                .await
                .unwrap()
                .items
                .into_iter()
                .map(|song| song.track.id)
                .collect::<Vec<_>>()
        }
    };
    ensure!(mixes().await.is_empty() && mix("daily").await.is_empty());

    let mut known = Vec::new();
    for index in 0..MIX_SONGS {
        let song = track(&pool, dir, ("Alpha", "One", &format!("A{index}")), index, None).await?;
        play(&pool, owner, song, 60 * 24 * 10).await?;
        known.push(song);
    }
    let unheard = track(&pool, dir, ("Alpha", "Two", "New"), 20, None).await?;
    let skipped = track(&pool, dir, ("Alpha", "Two", "Skipped"), 21, None).await?;
    let stranger = track(&pool, dir, ("Beta", "Three", "Theirs"), 22, None).await?;
    play(&pool, other, stranger, 5).await?;
    sqlx::query("INSERT INTO music_history(user_id,track_id,listened_ms,completed,created_at) VALUES($1,$2,4000,false,now()-interval '20 days')")
        .bind(owner).bind(skipped).execute(&pool).await?;
    ensure!(mixes().await == ["daily", "rediscover", "recap"]);
    let daily = mix("daily").await;
    ensure!(
        known.iter().all(|song| daily.contains(song)) && daily.contains(&unheard),
        "{daily:?}"
    );
    ensure!(!daily.contains(&skipped) && !daily.contains(&stranger));
    ensure!(daily == mix("daily").await, "the mix stays the same all day");
    let again = mix("rediscover").await;
    ensure!(again.len() == known.len() && !again.contains(&skipped), "{again:?}");

    // Songs skipped within seconds are not favourites, however often they came on.
    let tired = track(&pool, dir, ("Gamma", "Four", "Tired"), 23, None).await?;
    sqlx::query("INSERT INTO music_history(user_id,track_id,listened_ms,completed,created_at) SELECT $1,$2,4000,false,now()-make_interval(mins => n) FROM generate_series(1,20) n")
        .bind(owner).bind(tired).execute(&pool).await?;
    let home = serde_json::to_value(build(&app, owner, None, tokio::time::Instant::now() + BUDGET).await.unwrap())?;
    let top: Vec<_> = find(&home, "top-artists")["items"].as_array().unwrap().iter().map(|tile| tile["title"].clone()).collect();
    ensure!(top == ["Alpha"] && !home["quickPicks"].to_string().contains("Four"), "{home}");
    let learned = serde_json::to_value(taste::songs(&pool, owner).await?)?;
    ensure!(learned.as_array().unwrap().len() == known.len() + 2);
    ensure!(
        learned[0]["id"] == tired.to_string() && learned[0]["artist"] == "Gamma"
            && learned[0]["plays"] == 0 && learned[0]["skips"] == 20 && learned[0]["completed"] == 0,
        "{learned}"
    );

    // Blocking a song, or its artist, keeps it out of Home and the mixes; allowing it brings it back.
    let (_server, port) = serve(app.clone()).await?;
    let choose = |method: &'static str, path: String| async move {
        let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port)).await?;
        stream
            .write_all(format!("{method} /api/music/exclusions/{path} HTTP/1.1\r\nHost: localhost\r\nOrigin: https://allowed.example\r\nCookie: mint_session=mix-owner\r\nConnection: close\r\nContent-Length: 0\r\n\r\n").as_bytes())
            .await?;
        let mut answer = String::new();
        stream.read_to_string(&mut answer).await?;
        ensure!(answer.starts_with("HTTP/1.1 200"), "{answer}");
        Ok(())
    };
    choose("PUT", known[1].to_string()).await?;
    ensure!(mixes().await.is_empty() && !mix("daily").await.contains(&known[1]));
    choose("DELETE", known[1].to_string()).await?;
    ensure!(mixes().await == ["daily", "rediscover", "recap"]);
    choose("PUT", format!("{}/artist", known[1])).await?;
    let (_, _, home) = get_home(port, "Cookie: mint_session=mix-owner\r\n").await?;
    ensure!(!home.to_string().contains("Alpha") && mix("daily").await.is_empty(), "{home}");
    let profile = music_state::music_profile(&pool, owner).await.unwrap();
    ensure!(profile.excluded_artists == ["alpha"] && profile.exclusions.is_empty());
    choose("DELETE", format!("{}/artist", known[0])).await?;
    ensure!(mixes().await == ["daily", "rediscover", "recap"]);

    // Playing one again takes it off the shelf.
    play(&pool, owner, known[0], 5).await?;
    ensure!(mixes().await == ["daily", "recap"] && !mix("rediscover").await.contains(&known[0]));

    // A year on, last year's songs come back: most played first, nothing from outside that week, no skips.
    sqlx::query("INSERT INTO music_history(user_id,track_id,listened_ms,completed,created_at) \
        SELECT $1,id,60000,true,now()-interval '1 year'-interval '2 days' FROM unnest($2::uuid[]) id \
        UNION ALL SELECT $1,$3,60000,true,now()-interval '1 year'+interval '1 day' \
        UNION ALL SELECT $1,$4,60000,true,now()-interval '1 year'-interval '5 days' \
        UNION ALL SELECT $1,$5,900,false,now()-interval '1 year'")
        .bind(owner).bind(&known).bind(known[3]).bind(unheard).bind(skipped).execute(&pool).await?;
    ensure!(mixes().await.contains(&"last-year"));
    let last_year = mix("last-year").await;
    ensure!(last_year[0] == known[3] && last_year.len() == known.len(), "{last_year:?}");
    ensure!(!last_year.contains(&unheard) && !last_year.contains(&skipped));
    pool.close().await;
    Ok(())
}

const TOP: &str = "UCaaaaaaaaaaaaaaaaaaaaaa";
/// The same artist under an id of its own, as artist pages are cached across tests.
const PICKED: &str = "UCdddddddddddddddddddddd";
const RELATED: &str = "UCbbbbbbbbbbbbbbbbbbbbbb";

fn artist_page(current: i32) -> Value {
    let song = |id: &str, kind: &str| {
        json!({"source":"ytmusic","kind":"song","provider_id":id,"title":format!("Song {id}"),
            "artist":null,"album":"Owned","video_id":id,"music_video_type":kind,
            "duration_seconds":null,"artist_ids":[TOP],"audio_verified":false,
            "thumbnail_url":"https://i.ytimg.com/vi/x/hq.jpg"})
    };
    let album = |id: &str, title: &str, year: Option<String>| {
        json!({"source":"ytmusic","kind":"album","provider_id":id,"title":title,"artist":null,
            "album":null,"year":year,"thumbnail_url":"https://evil.example/a.jpg"})
    };
    let artist = |id: &str, title: &str| {
        json!({"source":"ytmusic","kind":"artist","provider_id":id,"title":title,"artist":null,
            "album":null,"thumbnail_url":"https://yt3.ggpht.com/a"})
    };
    json!({"source":"ytmusic","browse_id":TOP,"name":"Catalog Star","complete":false,"items":[
        song("home_vid_01", "MUSIC_VIDEO_TYPE_ATV"), song("home_vid_02", "MUSIC_VIDEO_TYPE_UGC"),
        song("home_vid_03", "MUSIC_VIDEO_TYPE_OMV"),
        album("MPREb_old", "Old", Some("2019".into())), album("MPREb_owned", " owned ", Some(current.to_string())),
        album("MPREb_new", "New", Some(current.to_string())), album("MPREb_undated", "Undated", None),
        artist(RELATED, "Neighbour"), artist(TOP, "Self"), artist("UC_short", "Invalid")]})
}

async fn mock_catalog(
    fail: bool,
    pages: std::sync::Arc<AtomicUsize>,
) -> (url::Url, tokio::task::JoinHandle<()>) {
    let current = Utc::now().year();
    let app = axum::Router::new()
        .route(
            "/v1/ytmusic/artists/{id}",
            get(move |Path(id): Path<String>| {
                let pages = pages.clone();
                async move {
                    pages.fetch_add(1, Ordering::SeqCst);
                    if fail || ![TOP, PICKED].contains(&id.as_str()) {
                        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
                    }
                    artist_page(current).to_string().replace(TOP, &id).into_response()
                }
            }),
        )
        .route(
            "/v1/search",
            get(move || async move {
                if fail {
                    return StatusCode::INTERNAL_SERVER_ERROR.into_response();
                }
                Json(json!({"source_scope":"ytmusic","has_more":false,"results":[
                    {"key":format!("ytmusic:global:artist:{TOP}"),"source":"ytmusic","kind":"artist",
                     "provider_id":TOP,"title":"catalog  star","artist":"","album":null}]}))
                .into_response()
            }),
        )
        .route(
            "/v1/ytmusic/charts/global",
            get(move || async move {
                if fail {
                    return StatusCode::INTERNAL_SERVER_ERROR.into_response();
                }
                let song = |id: &str, artist: &str, ids: &[&str]| {
                    json!({"source":"ytmusic","kind":"song","provider_id":id,"title":id,"artist":artist,
                        "album":null,"video_id":id,"thumbnail_url":"https://i.ytimg.com/vi/x/hq.jpg","artist_ids":ids})
                };
                Json(json!({"source":"ytmusic","browse_id":"global","name":"Top songs","complete":true,"items":[
                    song("chart_vid_1", "Catalog Star, Neighbour", &[PICKED, RELATED]),
                    song("chart_vid_2", "Neighbour", &[RELATED]),
                    song("chart_vid_3", "Catalog Star", &[PICKED]),
                    song("chart_vid_4", "A, B", &["UCcccccccccccccccccccccc", PICKED])]}))
                .into_response()
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin =
        browser_catalog_search::origin(&format!("http://{}", listener.local_addr().unwrap()))
            .unwrap();
    (
        origin,
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() }),
    )
}

#[tokio::test]
async fn catalog_shelves_follow_top_artists_and_degrade_silently() -> Result<()> {
    let (scratch, _postgres, pool) = isolated_database().await?;
    let owner = uuid(1);
    user(&pool, owner, "home-catalog").await?;
    let dir = &scratch.0;
    let owned = track(
        &pool,
        dir,
        ("Catalog Star", "Owned", "Song home_vid_03"),
        1,
        Some("home_vid_03"),
    )
    .await?;
    play(&pool, owner, owned, 1).await?;
    let app = state(pool.clone(), dir);
    let pages = std::sync::Arc::new(AtomicUsize::new(0));
    let (origin, task) = mock_catalog(false, pages.clone()).await;
    let deadline = || tokio::time::Instant::now() + BUDGET;
    let home = serde_json::to_value(build(&app, owner, Some(&origin), deadline()).await.unwrap())?;
    ensure!(
        shelf_ids(&home)
            == [
                "jump-back-in",
                "top-artists",
                &format!("more-like-{TOP}"),
                &format!("new-from-{TOP}"),
                &format!("popular-{TOP}")
            ],
        "{home}"
    );
    let related = find(&home, &format!("more-like-{TOP}"));
    ensure!(related["title"] == "More like Catalog Star" && related["kind"] == "artists");
    ensure!(ids(related) == [RELATED]);
    ensure!(
        related["items"][0]
            == json!({"kind":"ytArtist","id":RELATED,"title":"Neighbour","subtitle":"Artist",
                "imageUrl":"https://yt3.ggpht.com/a","href":format!("/app/artist/{RELATED}")})
    );
    let albums = find(&home, &format!("new-from-{TOP}"));
    ensure!(albums["title"] == "New from Catalog Star" && albums["kind"] == "cards");
    ensure!(
        ids(albums) == ["MPREb_new", "MPREb_old", "MPREb_undated"],
        "{albums}"
    );
    let new = &albums["items"][0];
    ensure!(
        new["kind"] == "ytAlbum"
            && new["href"] == "/app/album/MPREb_new"
            && new["imageUrl"].is_null()
            && new["subtitle"].as_str() == Some(Utc::now().year().to_string().as_str()),
        "{new}"
    );
    let popular = &find(&home, &format!("popular-{TOP}"))["items"];
    ensure!(popular.as_array().unwrap().len() == 3);
    ensure!(
        popular[0]["importable"] == true
            && popular[0]["videoId"] == "home_vid_01"
            && popular[0]["artist"] == "Catalog Star"
            && popular[0]["artistId"] == TOP
            && popular[0]["context"] == json!({"artistId":TOP})
            && popular[0]["library"].is_null()
            && popular[0]["trackId"].is_null(),
        "{popular}"
    );
    ensure!(popular[1]["importable"] == false);
    ensure!(
        popular[2]["trackId"] == owned.to_string()
            && popular[2]["library"]["trackId"] == owned.to_string()
            && popular[2]["library"]["stage"] == "ready",
        "{popular}"
    );
    // The artist page is cached for later requests.
    let again = serde_json::to_value(build(&app, owner, Some(&origin), deadline()).await.unwrap())?;
    ensure!(again == home && pages.load(Ordering::SeqCst) == 1);
    task.abort();

    // A failing catalog (fresh artist name, so no cache) still answers without catalog shelves.
    let other = track(&pool, dir, ("Unreachable Star", "Album", "U1"), 2, None).await?;
    for minutes in 0..3 {
        play(&pool, owner, other, minutes).await?;
    }
    let failures = std::sync::Arc::new(AtomicUsize::new(0));
    let (failing, task) = mock_catalog(true, failures).await;
    let home = serde_json::to_value(
        build(&app, owner, Some(&failing), deadline())
            .await
            .unwrap(),
    )?;
    ensure!(find(&home, "top-artists")["items"][0]["title"] == "Unreachable Star");
    // The cached second artist still contributes; the failing one is omitted silently.
    ensure!(
        !shelf_ids(&home)
            .iter()
            .any(|id| id.contains("UC") && !id.ends_with(TOP)),
        "{home}"
    );
    task.abort();
    let unreachable = browser_catalog_search::origin("http://127.0.0.1:9").unwrap();
    let started = Instant::now();
    let home = build(&app, uuid(1), Some(&unreachable), deadline())
        .await
        .unwrap();
    ensure!(started.elapsed() < BUDGET);
    ensure!(!home.quick_picks.is_empty());
    pool.close().await;
    Ok(())
}

#[tokio::test]
async fn a_new_listener_picks_artists_and_gets_a_home() -> Result<()> {
    let (scratch, _postgres, pool) = isolated_database().await?;
    let (owner, other) = (uuid(1), uuid(2));
    user(&pool, owner, "home-new").await?;
    user(&pool, other, "home-else").await?;
    let app = state(pool.clone(), &scratch.0);
    let (origin, task) = mock_catalog(false, Default::default()).await;
    let home = |id: Uuid| {
        let (app, origin) = (app.clone(), origin.clone());
        async move {
            let home = build(&app, id, Some(&origin), tokio::time::Instant::now() + BUDGET).await.unwrap();
            serde_json::to_value(home).unwrap()
        }
    };
    ensure!(shelf_ids(&home(owner).await).is_empty());

    // Each lead artist once; one without a page keeps the song's name and picture, if those are theirs alone.
    let tiles = serde_json::to_value(starter_tiles(&pool, owner, &origin).await)?;
    let shown: Vec<_> = tiles.as_array().unwrap().iter().map(|tile| (tile["id"].as_str().unwrap(), tile["title"].as_str().unwrap())).collect();
    ensure!(shown == [(PICKED, "Catalog Star"), (RELATED, "Neighbour")], "{tiles}");
    ensure!(tiles[1]["imageUrl"] == "https://i.ytimg.com/vi/x/hq.jpg" && tiles[0]["kind"] == "ytArtist");

    let pick = |id: &str, name: &str| starters::Pick { id: id.into(), name: name.into() };
    starters::save(&pool, owner, &[pick(RELATED, "Neighbour"), pick(PICKED, "Catalog Star")]).await?;
    starters::save(&pool, owner, &[pick(PICKED, "Catalog Star")]).await?;
    let picked = home(owner).await;
    ensure!(
        shelf_ids(&picked) == [format!("popular-{PICKED}"), format!("new-from-{PICKED}"), format!("more-like-{PICKED}")],
        "{picked}"
    );
    ensure!(shelf_ids(&home(other).await).is_empty(), "picks are private");

    // Blocking a picked artist takes their shelves, and their picture, away.
    sqlx::query("INSERT INTO music_artist_exclusions(user_id,artist) VALUES($1,'catalog star')")
        .bind(owner).execute(&pool).await?;
    ensure!(shelf_ids(&home(owner).await).is_empty());
    ensure!(starter_tiles(&pool, owner, &origin).await.unwrap().len() == 1);
    task.abort();

    let (failing, task) = mock_catalog(true, Default::default()).await;
    ensure!(starter_tiles(&pool, owner, &failing).await.is_none(), "a failure isn't an empty list");
    task.abort();
    pool.close().await;
    Ok(())
}

#[tokio::test]
async fn new_releases_come_from_followed_artists_newest_find_first() -> Result<()> {
    let (scratch, _postgres, pool) = isolated_database().await?;
    let (owner, other) = (uuid(1), uuid(2));
    user(&pool, owner, "home-releases").await?;
    user(&pool, other, "home-unfollowing").await?;
    for (artist, name) in [(TOP, "Star"), (RELATED, "Neighbour")] {
        sqlx::query("INSERT INTO music_followed_artists(user_id,artist_id,name,created_at) VALUES($1,$2,$3,now()-interval '30 days')")
            .bind(owner).bind(artist).bind(name).execute(&pool).await?;
        sqlx::query("INSERT INTO followed_artist_checks(artist_id) VALUES($1)")
            .bind(artist)
            .execute(&pool)
            .await?;
    }
    let this_year = Utc::now().year().to_string();
    for (artist, id, kind, year, position, fresh, days) in [
        (TOP, "MPREb_already", "album", this_year.as_str(), 0, false, 30),
        (TOP, "MPREb_classic", "album", "2001", 1, false, 30),
        (TOP, "MPREb_last_week", "single", this_year.as_str(), 0, true, 7),
        (RELATED, "MPREb_today", "ep", this_year.as_str(), 0, true, 0),
        // A release two followed artists share is shown once.
        (RELATED, "MPREb_already", "album", this_year.as_str(), 0, false, 30),
    ] {
        sqlx::query(
            "INSERT INTO artist_releases(artist_id,album_id,title,release_type,year,position,fresh,found_at)
             VALUES($1,$2,$2,$3,$4,$5,$6,now()-make_interval(days=>$7))",
        )
        .bind(artist)
        .bind(id)
        .bind(kind)
        .bind(year)
        .bind(position)
        .bind(fresh)
        .bind(days)
        .execute(&pool)
        .await?;
    }
    let app = state(pool.clone(), &scratch.0);
    let deadline = || tokio::time::Instant::now() + BUDGET;
    let home = serde_json::to_value(build(&app, owner, None, deadline()).await.unwrap())?;
    let shelf = find(&home, "new-releases");
    ensure!(
        ids(shelf) == ["MPREb_today", "MPREb_last_week", "MPREb_already"],
        "{shelf}"
    );
    ensure!(
        shelf["title"] == "New releases"
            && shelf["subtitle"] == "From artists you follow"
            && shelf["items"][0]["subtitle"] == "EP · Neighbour"
            && shelf["items"][0]["href"] == "/app/album/MPREb_today"
    );
    let home = serde_json::to_value(build(&app, other, None, deadline()).await.unwrap())?;
    ensure!(shelf_ids(&home).is_empty());
    pool.close().await;
    Ok(())
}

#[tokio::test]
async fn an_artist_found_in_the_library_is_remembered() -> Result<()> {
    let (scratch, _postgres, pool) = isolated_database().await?;
    let origin = "http://127.0.0.1:9".parse()?;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let find = || resolve_artist(&pool, &origin, "Remembered Artist", deadline);
    // Not found by an earlier search, but a song came in since.
    cache_put(artist_links(), "remembered artist".into(), None);
    ensure!(find().await.is_none());
    let listener = Uuid::from_u128(1);
    user(&pool, listener, "remembered").await?;
    let song = track(&pool, &scratch.0, ("Remembered Artist", "Album", "Song"), 1, None).await?;
    sqlx::query("INSERT INTO acquisition_jobs(track_id,requested_by,state,source_snapshot) VALUES($1,$2,'complete',$3)")
        .bind(song).bind(listener).bind(json!({"artist_ids": ["UCabcdefghijklmnopqrstuv"]})).execute(&pool).await?;
    ensure!(find().await.as_deref() == Some("UCabcdefghijklmnopqrstuv"));
    sqlx::query("DELETE FROM acquisition_jobs").execute(&pool).await?;
    ensure!(find().await.as_deref() == Some("UCabcdefghijklmnopqrstuv"));
    Ok(())
}
