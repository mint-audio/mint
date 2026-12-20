use super::*;
use crate::analysis_read::tests::isolated_database;
use crate::song_requests::admit;
use anyhow::ensure;
use axum::routing::get;

const ARTIST: &str = "UC0000000000000000000000";
const OTHER: &str = "UC1111111111111111111111";

fn track(position: u32, video_id: &str, title: &str) -> serde_json::Value {
    json!({"position":position,"title":title,"video_id":video_id,
        "music_video_type":"MUSIC_VIDEO_TYPE_ATV","duration_seconds":180,
        "artist":"Fixture Artist","artist_ids":[ARTIST],
        "thumbnail_url":"https://lh3.googleusercontent.com/album=w544","audio_verified":true})
}

fn album_fixture() -> serde_json::Value {
    let mut music_video = track(2, "fixture_002", "Music video");
    music_video["music_video_type"] = json!("MUSIC_VIDEO_TYPE_UGC");
    let mut no_duration = track(3, "fixture_003", "No duration");
    no_duration["duration_seconds"] = json!(null);
    let mut no_ids = track(4, "fixture_004", "No artist ids");
    no_ids["artist_ids"] = json!(["UC_short"]);
    let mut unverified = track(5, "fixture_005", "Unverified");
    unverified["audio_verified"] = json!(false);
    let mut official_video = track(8, "fixture_006", "Closing");
    official_video["music_video_type"] = json!("MUSIC_VIDEO_TYPE_OMV");
    let omv = |position: u32, video_id: &str, title: &str| {
        let mut row = track(position, video_id, title);
        row["music_video_type"] = json!("MUSIC_VIDEO_TYPE_OMV");
        row["duration_seconds"] = json!(231);
        row
    };
    json!({"source":"ytmusic","browse_id":"MPREb_fixture01","title":"Fixture Album",
        "artist":"Fixture Artist","artist_ids":[ARTIST],"year":"2024","album_type":"Album",
        "thumbnail_url":"https://lh3.googleusercontent.com/album=w544","complete":false,
        "tracks":[track(1, "fixture_001", "Opening"), music_video, no_duration, no_ids, unverified,
            {"position":6,"title":"Missing","video_id":null,"unavailable":true},
            track(7, "fixture_001", "Opening"), official_video,
            omv(9, "fixture_007", "Beaches"), omv(10, "fixture_008", "Ambiguous"),
            omv(11, "fixture_009", "Stranger"), omv(12, "fixture_010", "Longer")]})
}

fn artist_fixture() -> serde_json::Value {
    // Live artist shelves omit durations; only some rows carry them.
    let song = |video_id: &str, kind: &str, duration: Option<u32>| {
        json!({"source":"ytmusic","kind":"song","provider_id":video_id,"title":"Single",
            "artist":null,"album":"Fixture Album","video_id":video_id,"music_video_type":kind,
            "duration_seconds":duration,"artist_ids":[ARTIST],"audio_verified":duration.is_some(),
            "thumbnail_url":"https://i.ytimg.com/vi/x/hq.jpg"})
    };
    json!({"source":"ytmusic","browse_id":ARTIST,"name":"Fixture Artist","complete":false,
        "radio_playlist_id":"not-exposed","items":[
            song("fixture_101", "MUSIC_VIDEO_TYPE_ATV", None),
            song("fixture_102", "MUSIC_VIDEO_TYPE_UGC", None),
            song("fixture_103", "MUSIC_VIDEO_TYPE_OMV", None),
            song("fixture_104", "MUSIC_VIDEO_TYPE_OMV", Some(150)),
            song("fixture_105", "MUSIC_VIDEO_TYPE_OMV", None),
            {"source":"ytmusic","kind":"album","provider_id":"MPREb_fixture01","title":"Fixture Album",
             "artist":null,"album":null,"year":"2024","album_type":"single"}]})
}

fn artist_songs_fixture() -> serde_json::Value {
    let song = |video_id: &str, title: &str, kind: &str, duration: u32| {
        json!({"source":"ytmusic","kind":"song","provider_id":video_id,"title":title,
            "artist":"Guest, Fixture Artist","album":"Fixture Album","video_id":video_id,
            "music_video_type":kind,"duration_seconds":duration,"artist_ids":[OTHER, ARTIST],
            "audio_verified":kind != "MUSIC_VIDEO_TYPE_UGC",
            "thumbnail_url":"https://yt3.googleusercontent.com/song=w544-h544"})
    };
    let mut beaches = song("fixture_202", "Beaches", "MUSIC_VIDEO_TYPE_OMV", 231);
    beaches["artist"] = json!("Fixture Artist");
    beaches["artist_ids"] = json!([ARTIST]);
    json!({"source":"ytmusic","browse_id":ARTIST,"name":"Fixture Artist",
        "songs_browse_id":"VLOLAK5uy_fixture000000000000000000000000","complete":true,
        "items":[song("fixture_201", "Deep cut", "MUSIC_VIDEO_TYPE_ATV", 180), beaches,
            song("fixture_203", "Fan upload", "MUSIC_VIDEO_TYPE_UGC", 200),
            song("fixture_101", "Single", "MUSIC_VIDEO_TYPE_ATV", 200)]})
}

fn source_for(album: &serde_json::Value, title: &str) -> PinnedSong {
    let album: YtAlbum = serde_json::from_value(album.clone()).unwrap();
    let track = album.tracks.iter().find(|t| t.title == title).unwrap();
    album_track_source(&album, track).unwrap().0
}

async fn catalog() -> (url::Url, tokio::task::JoinHandle<()>) {
    let app = axum::Router::new()
        .route(
            "/v1/ytmusic/albums/{id}",
            get(|Path(id): Path<String>| async move {
                let mut album = album_fixture();
                album["browse_id"] = json!(id);
                Json(album)
            }),
        )
        .route(
            "/v1/ytmusic/artists/{id}",
            get(|| async { Json(artist_fixture()) }),
        )
        .route(
            "/v1/ytmusic/artists/{id}/songs",
            get(|RawQuery(query): RawQuery| async move {
                assert_eq!(query.as_deref(), Some("limit=500"));
                Json(artist_songs_fixture())
            }),
        )
        .route(
            "/v1/search",
            get(|RawQuery(query): RawQuery| async move {
                let query = query.unwrap_or_default();
                let row = |kind: &str, id: &str, title: &str, artist: &str| {
                    json!({"key":format!("ytmusic:global:{kind}:{id}"),"source":"ytmusic","kind":kind,
                        "provider_id":id,"title":title,"artist":artist,"album":null})
                };
                let song = |id: &str, verified: bool| {
                    json!({"key":format!("ytmusic:global:song:{id}"),"source":"ytmusic","kind":"song",
                        "provider_id":id,"title":"Single","artist":"Fixture Artist","album":null,
                        "music_video_type":"MUSIC_VIDEO_TYPE_ATV","duration_seconds":200,
                        "artist_ids":[ARTIST],"audio_verified":verified})
                };
                let atv = |id: &str, title: &str, duration: u32, artist_id: &str| {
                    json!({"key":format!("ytmusic:global:song:{id}"),"source":"ytmusic","kind":"song",
                        "provider_id":id,"title":title,"artist":"Fixture Artist","album":"Fixture Album",
                        "music_video_type":"MUSIC_VIDEO_TYPE_ATV","duration_seconds":duration,
                        "artist_ids":[artist_id],"audio_verified":true})
                };
                let results = if query.contains("q=Fixture+Artist+Single&") {
                    let mut omv = song("fixture_105", true);
                    omv["music_video_type"] = json!("MUSIC_VIDEO_TYPE_OMV");
                    omv["duration_seconds"] = json!(260);
                    vec![song("fixture_101", true), song("fixture_103", false), omv]
                } else if query.contains("q=Fixture+Artist+Beaches&") {
                    let mut ugc = atv("beaches_ugc", "Beaches", 231, ARTIST);
                    ugc["music_video_type"] = json!("MUSIC_VIDEO_TYPE_UGC");
                    let mut unverified = atv("beaches_unv", "Beaches", 231, ARTIST);
                    unverified["audio_verified"] = json!(false);
                    vec![ugc, unverified, atv("beaches_liv", "Beaches (Live)", 231, ARTIST),
                        atv("beaches_atv", " beaches ", 230, ARTIST),
                        atv("beaches_atv", "Beaches", 230, ARTIST)]
                } else if query.contains("q=Fixture+Artist+Ambiguous&") {
                    vec![atv("ambig_one_1", "Ambiguous", 231, ARTIST),
                        atv("ambig_two_2", "Ambiguous", 232, ARTIST)]
                } else if query.contains("q=Fixture+Artist+Stranger&") {
                    vec![atv("stranger_at", "Stranger", 231, OTHER)]
                } else if query.contains("q=Fixture+Artist+Longer&") {
                    vec![atv("longer_atv1", "Longer", 200, ARTIST)]
                } else if query.contains("kind=song") {
                    vec![song("fixture_003", false)]
                } else if query.contains("kind=artist") {
                    vec![
                        row("artist", OTHER, "Fixture Artist Band", ""),
                        row("artist", ARTIST, " fixture   ARTIST ", ""),
                    ]
                } else {
                    vec![
                        row("album", "MPREb_wrongartist", "Fixture Album", "Someone Else"),
                        row("album", "MPREb_deluxe", "Fixture Album (Deluxe)", "Fixture Artist"),
                        row("album", "MPREb_fixture01", "fixture album", "Fixture  Artist"),
                    ]
                };
                Json(json!({"source_scope":"ytmusic","has_more":false,"results":results}))
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = super::super::browser_catalog_search::origin(&format!(
        "http://{}",
        listener.local_addr().unwrap()
    ))
    .unwrap();
    (
        origin,
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() }),
    )
}

async fn admitted(
    origin: &url::Url,
    context: &SongContext,
    video_id: &str,
) -> Result<(PinnedSong, Option<String>), StatusCode> {
    let picked = verify_and_pick(origin, context, video_id, false).await?;
    Ok((picked.source, picked.artwork))
}

#[test]
fn browse_ids_and_names_are_strict() {
    assert!(valid_album_browse_id("MPREb_x-1"));
    for id in [
        "MPRE",
        "OLAK5uy_x",
        "MPREb/../x",
        &format!("MPRE{}", "a".repeat(61)),
    ] {
        assert!(!valid_album_browse_id(id), "{id}");
    }
    assert!(valid_artist_browse_id(ARTIST));
    assert!(valid_artist_browse_id(&format!("MPLA{ARTIST}")));
    assert!(!valid_artist_browse_id("UC_fixture"));
    assert!(!valid_artist_browse_id(&format!("MPLAMPLA{ARTIST}")));
    assert_eq!(normalize("  Fixture \t  ARTIST "), "fixture artist");
    assert_eq!(
        link_input(Some("artist=A&album=B".into()), &["artist", "album"]),
        Some(vec!["A".into(), "B".into()])
    );
    for raw in [
        "artist=A",
        "artist=A&album=B&x=1",
        "artist=A&artist=B&album=C",
        "artist=%20&album=B",
        "artist=%0A&album=B",
    ] {
        assert!(
            link_input(Some(raw.into()), &["artist", "album"]).is_none(),
            "{raw}"
        );
    }
    let long = format!("name={}", "a".repeat(201));
    assert!(link_input(Some(long), &["name"]).is_none());
}

#[tokio::test]
async fn album_and_artist_contexts_admit_only_verified_rows() {
    let (origin, task) = catalog().await;
    let album = SongContext::Album("MPREb_fixture01".into());
    let (source, artwork) = admitted(&origin, &album, "fixture_001").await.unwrap();
    assert_eq!(
        (
            source.title.as_str(),
            source.artist.as_str(),
            source.album.as_deref()
        ),
        ("Opening", "Fixture Artist", Some("Fixture Album"))
    );
    assert_eq!(source.duration, 180);
    assert_eq!(source.artist_ids, [ARTIST]);
    assert_eq!(
        artwork.as_deref(),
        Some("https://lh3.googleusercontent.com/album=w544")
    );
    let (official, _) = admitted(&origin, &album, "fixture_006").await.unwrap();
    assert_eq!(official.music_video_type, "MUSIC_VIDEO_TYPE_OMV");
    for rejected in [
        "fixture_002",
        "fixture_003",
        "fixture_004",
        "fixture_005",
        "missing_999",
    ] {
        assert_eq!(
            admitted(&origin, &album, rejected).await.err(),
            Some(StatusCode::CONFLICT),
            "{rejected}"
        );
    }
    let artist = SongContext::Artist(ARTIST.into());
    let (source, _) = admitted(&origin, &artist, "fixture_101").await.unwrap();
    assert_eq!(source.artist, "Fixture Artist");
    assert_eq!(source.album.as_deref(), Some("Fixture Album"));
    assert_eq!(
        source.duration, 200,
        "duration comes from the verified search row"
    );
    let (source, _) = admitted(&origin, &artist, "fixture_104").await.unwrap();
    assert_eq!(
        (source.video_id.as_str(), source.duration),
        ("fixture_104", 150),
        "an ATV counterpart 50s away is not the same recording"
    );
    // No row duration: the unique ATV row from the same (single) search replaces the OMV.
    let (source, _) = admitted(&origin, &artist, "fixture_105").await.unwrap();
    assert_eq!(
        (
            source.video_id.as_str(),
            source.music_video_type.as_str(),
            source.duration
        ),
        ("fixture_101", "MUSIC_VIDEO_TYPE_ATV", 200)
    );
    for rejected in ["fixture_102", "fixture_103"] {
        assert_eq!(
            admitted(&origin, &artist, rejected).await.err(),
            Some(StatusCode::CONFLICT),
            "{rejected}"
        );
    }
    assert_eq!(
        admitted(&origin, &artist, "fixture_001").await.err(),
        Some(StatusCode::CONFLICT)
    );
    let candidates = album_candidates(&query_album(&origin, "MPREb_fixture01").await.unwrap());
    let summary: Vec<_> = candidates
        .iter()
        .map(|c| (c.video_id.as_str(), c.source.is_some()))
        .collect();
    assert_eq!(
        summary,
        [
            ("fixture_001", true),
            ("fixture_002", false),
            ("fixture_003", false),
            ("fixture_004", false),
            ("fixture_005", false),
            ("fixture_006", true),
            ("fixture_007", true),
            ("fixture_008", true),
            ("fixture_009", true),
            ("fixture_010", true)
        ]
    );
    task.abort();
}

#[tokio::test]
async fn omv_rows_are_admitted_as_their_unique_atv_counterpart() {
    let (origin, task) = catalog().await;
    let album = SongContext::Album("MPREb_fixture01".into());
    let (source, artwork) = admitted(&origin, &album, "fixture_007").await.unwrap();
    assert_eq!(
        source.snapshot(),
        json!({"version":1,"provider":"ytmusic","video_id":"beaches_atv",
            "title":"Beaches","artist":"Fixture Artist","album":"Fixture Album",
            "music_video_type":"MUSIC_VIDEO_TYPE_ATV","duration_seconds":230,
            "artist_ids":[ARTIST]})
    );
    assert_eq!(
        artwork.as_deref(),
        Some("https://lh3.googleusercontent.com/album=w544")
    );
    // Ambiguous, artist-id mismatch, and duration mismatch all keep the OMV source.
    for kept in ["fixture_008", "fixture_009", "fixture_010"] {
        let (source, _) = admitted(&origin, &album, kept).await.unwrap();
        assert_eq!(
            (source.video_id.as_str(), source.music_video_type.as_str()),
            (kept, "MUSIC_VIDEO_TYPE_OMV")
        );
    }

    let album = query_album(&origin, "MPREb_fixture01").await.unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let candidates = substitute_album_candidates(&origin, album_candidates(&album), deadline, false).await;
    let summary: Vec<_> = candidates
        .iter()
        .map(|c| {
            (
                c.video_id.as_str(),
                c.source.as_ref().map(|(s, _)| s.video_id.as_str()),
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            ("fixture_001", Some("fixture_001")),
            ("fixture_002", None),
            ("fixture_003", None),
            ("fixture_004", None),
            ("fixture_005", None),
            ("fixture_006", Some("fixture_006")),
            ("fixture_007", Some("beaches_atv")),
            ("fixture_008", Some("fixture_008")),
            ("fixture_009", Some("fixture_009")),
            ("fixture_010", Some("fixture_010")),
        ]
    );
    task.abort();
    // An unreachable catalog keeps every OMV source.
    let expired = substitute_album_candidates(
        &origin,
        album_candidates(&album),
        tokio::time::Instant::now() + Duration::from_secs(5),
        false,
    )
    .await;
    assert_eq!(
        expired[6].source.as_ref().map(|(s, _)| s.video_id.as_str()),
        Some("fixture_007")
    );
}

#[test]
fn conflicting_duplicate_rows_are_not_importable() {
    let mut album: YtAlbum = serde_json::from_value(album_fixture()).unwrap();
    album.tracks[6].title = "Different".into();
    let candidates = album_candidates(&album);
    assert!(candidates[0].source.is_none());
}

#[tokio::test]
async fn pages_are_annotated_with_library_state_and_links_are_exact() -> anyhow::Result<()> {
    let (_scratch, _postgres, pool) = isolated_database().await?;
    let (origin, task) = catalog().await;
    sqlx::query("INSERT INTO users(id,email,name,password_hash,status) VALUES($1,'links@example.test','Fixture','unused','active')")
        .bind(Uuid::from_u128(7)).execute(&pool).await?;
    let album = query_album(&origin, "MPREb_fixture01")
        .await
        .map_err(|_| anyhow::anyhow!("album"))?;
    let mut tx = pool.begin().await?;
    let (source, _) = album_track_source(&album, &album.tracks[0]).unwrap();
    let accepted = admit(&mut tx, Uuid::from_u128(7), source, None)
        .await
        .map_err(|_| anyhow::anyhow!("admission failed"))?;
    tx.commit().await?;
    let view = serde_json::to_value(album_view(&pool, Uuid::from_u128(7), album).await?)?;
    ensure!(view["artist"] == "Fixture Artist" && view["year"] == "2024");
    ensure!(view["album_type"] == "Album" && view["tracks"].as_array().unwrap().len() == 12);
    let first = &view["tracks"][0];
    ensure!(first["importable"] == true);
    ensure!(first["library"]["trackId"] == accepted.track_id.to_string());
    ensure!(first["library"]["stage"] == "queued" && first["library"]["progress"] == 0.0);
    ensure!(view["tracks"][6]["library"] == first["library"]);
    ensure!(view["tracks"][1]["importable"] == false && view["tracks"][1]["library"].is_null());
    ensure!(view["tracks"][5]["video_id"].is_null() && view["tracks"][5]["importable"] == false);
    ensure!(!view.to_string().contains("audio_verified"));

    // A track admitted as the ATV counterpart annotates the album's OMV row by metadata.
    let mut substituted = source_for(&album_fixture(), "Beaches");
    substituted.video_id = "beaches_atv".into();
    let mut tx = pool.begin().await?;
    let beaches = admit(&mut tx, Uuid::from_u128(7), substituted, None)
        .await
        .map_err(|_| anyhow::anyhow!("substituted admission failed"))?;
    tx.commit().await?;
    let album = query_album(&origin, "MPREb_fixture01")
        .await
        .map_err(|_| anyhow::anyhow!("album"))?;
    let view = serde_json::to_value(album_view(&pool, Uuid::from_u128(7), album).await?)?;
    ensure!(view["tracks"][8]["video_id"] == "fixture_007");
    ensure!(view["tracks"][8]["library"]["trackId"] == beaches.track_id.to_string());
    ensure!(view["tracks"][9]["library"].is_null());
    ensure!(view["tracks"][0]["library"]["trackId"] == accepted.track_id.to_string());

    // A replaced video still finds its song, once, and the clean version is not the explicit one.
    sqlx::query("UPDATE tracks SET youtube_video_id='replacement',blocked_video_ids='{fixture_007}',explicit=false WHERE id=$1")
        .bind(beaches.track_id).execute(&pool).await?;
    let row = |video_id, explicit| PageRow {
        video_id: Some(video_id), title: "beaches", artist: Some("Fixture Artist"), album: Some("Fixture Album"), explicit,
    };
    let refs = library_refs(&pool, Uuid::from_u128(7), &[row("fixture_007", true), row("unknown_001", false), row("unknown_001", true)]).await?;
    let found: Vec<_> = refs.iter().map(|found| found.as_ref().map(|found| found.track_id)).collect();
    ensure!(found == [Some(beaches.track_id), Some(beaches.track_id), None]);

    let artist = query_artist(&origin, ARTIST)
        .await
        .map_err(|_| anyhow::anyhow!("artist"))?;
    let view = serde_json::to_value(artist_view(&pool, Uuid::from_u128(7), artist).await?)?;
    ensure!(view["items"][0]["importable"] == true && view["items"][0]["library"].is_null());
    ensure!(view["items"][0]["video_id"] == "fixture_101");
    ensure!(view["items"][0]["duration_seconds"].is_null());
    ensure!(view["items"][0]["artist_ids"][0] == ARTIST);
    ensure!(view["items"][1]["importable"] == false);
    ensure!(view["items"][2]["importable"] == true && view["items"][3]["importable"] == true);
    ensure!(view["items"][4]["importable"] == true);
    ensure!(view["items"][5]["year"] == "2024" && view["items"][5]["importable"] == false);
    ensure!(view["items"][5]["album_type"] == "single");
    ensure!(!view.to_string().contains("not-exposed"));

    ensure!(
        snapshot_artist_id(&pool, "  fixture   artist")
            .await?
            .as_deref()
            == Some(ARTIST)
    );
    ensure!(snapshot_artist_id(&pool, "Fixture").await?.is_none());
    let search = |name: &'static str| {
        let origin = origin.clone();
        async move { search_artist_id(&origin, name).await }
    };
    ensure!(search("Fixture Artist").await == Ok(Some(ARTIST.into())));
    ensure!(search("Fixture").await == Ok(None));
    ensure!(
        search_album_id(&origin, "fixture artist", "FIXTURE ALBUM").await
            == Ok(Some("MPREb_fixture01".into()))
    );
    ensure!(search_album_id(&origin, "Other", "Fixture Album").await == Ok(None));
    ensure!(album_id_of(&origin, "Fixture Artist, A Guest", "Fixture Album").await == Ok(Some("MPREb_fixture01".into())));
    ensure!(album_id_of(&origin, "Other, Fixture Artist", "Fixture Album").await == Ok(None));
    ensure!(search_album_id(&origin, "Fixture Artist", "Fixture").await == Ok(None));
    task.abort();
    pool.close().await;
    Ok(())
}

#[tokio::test]
async fn artist_context_admits_songs_from_the_full_songs_list() {
    let (origin, task) = catalog().await;
    let artist = SongContext::Artist(ARTIST.into());
    let (source, artwork) = admitted(&origin, &artist, "fixture_201").await.unwrap();
    assert_eq!(
        source.snapshot(),
        json!({"version":1,"provider":"ytmusic","video_id":"fixture_201",
            "title":"Deep cut","artist":"Guest, Fixture Artist","album":"Fixture Album",
            "music_video_type":"MUSIC_VIDEO_TYPE_ATV","duration_seconds":180,
            "artist_ids":[OTHER, ARTIST]})
    );
    assert_eq!(
        artwork.as_deref(),
        Some("https://yt3.googleusercontent.com/song=w544-h544")
    );
    // An official video from the songs list is still admitted as its ATV upload.
    let (source, _) = admitted(&origin, &artist, "fixture_202").await.unwrap();
    assert_eq!(
        (source.video_id.as_str(), source.duration),
        ("beaches_atv", 230)
    );
    // Rows on the artist page itself keep their page evidence (duration from search).
    let (source, _) = admitted(&origin, &artist, "fixture_101").await.unwrap();
    assert_eq!(source.duration, 200);
    for rejected in ["fixture_203", "missing_999"] {
        assert_eq!(
            admitted(&origin, &artist, rejected).await.err(),
            Some(StatusCode::CONFLICT),
            "{rejected}"
        );
    }
    assert!(
        query_artist_songs(&origin, OTHER).await.is_err(),
        "browse id must match"
    );
    assert!(query_artist_songs(&origin, "VLnot-an-artist")
        .await
        .is_err());
    task.abort();
}

#[tokio::test]
async fn artist_songs_are_annotated_like_the_artist_page() -> anyhow::Result<()> {
    let (_scratch, _postgres, pool) = isolated_database().await?;
    let (origin, task) = catalog().await;
    sqlx::query("INSERT INTO users(id,email,name,password_hash,status) VALUES($1,'songs@example.test','Fixture','unused','active')")
        .bind(Uuid::from_u128(8)).execute(&pool).await?;
    let artist = SongContext::Artist(ARTIST.into());
    let (source, _) = admitted(&origin, &artist, "fixture_201")
        .await
        .map_err(|_| anyhow::anyhow!("verification failed"))?;
    let mut tx = pool.begin().await?;
    let accepted = admit(&mut tx, Uuid::from_u128(8), source, None)
        .await
        .map_err(|_| anyhow::anyhow!("admission failed"))?;
    tx.commit().await?;
    let songs = query_artist_songs(&origin, ARTIST)
        .await
        .map_err(|_| anyhow::anyhow!("songs"))?;
    let view = serde_json::to_value(artist_songs_view(&pool, Uuid::from_u128(8), songs).await?)?;
    ensure!(view["browse_id"] == ARTIST && view["name"] == "Fixture Artist");
    ensure!(view["songs_browse_id"] == "VLOLAK5uy_fixture000000000000000000000000");
    ensure!(view["complete"] == true && view["songs"].as_array().unwrap().len() == 4);
    let first = &view["songs"][0];
    ensure!(first["kind"] == "song" && first["importable"] == true);
    ensure!(first["duration_seconds"] == 180 && first["album"] == "Fixture Album");
    ensure!(first["library"]["trackId"] == accepted.track_id.to_string());
    ensure!(view["songs"][1]["importable"] == true && view["songs"][1]["library"].is_null());
    ensure!(view["songs"][2]["importable"] == false);
    ensure!(!view.to_string().contains("audio_verified"));
    // A chart leaves out what the listener blocked.
    let chart = async || {
        let songs = query_artist_songs(&origin, ARTIST).await.map_err(|_| anyhow::anyhow!("songs"))?;
        Ok::<_, anyhow::Error>(chart_view(&pool, Uuid::from_u128(8), songs, "global").await?)
    };
    ensure!(chart().await?.len() == 4);
    sqlx::query("INSERT INTO music_exclusions(user_id,track_id) VALUES($1,$2)")
        .bind(Uuid::from_u128(8)).bind(accepted.track_id).execute(&pool).await?;
    ensure!(chart().await?.len() == 3);
    sqlx::query("INSERT INTO music_artist_exclusions(user_id,artist) VALUES($1,'fixture artist')")
        .bind(Uuid::from_u128(8)).execute(&pool).await?;
    ensure!(chart().await?.iter().all(|song| song["artist"] != "Fixture Artist"));
    task.abort();
    pool.close().await;
    Ok(())
}
