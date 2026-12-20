use super::*;
use crate::{app, with_ytmusic_search, AppState};
use axum::{
    body::{to_bytes, Body},
    http::Request,
    Router,
};
use mint_plugin::{
    fake::{item, said, Fake},
    music::{
        Album, Artist, ArtistReleases, Credit, Lyrics, MusicPage, MusicSource, PlaylistSongs,
        TrackOccurrence,
    },
};
use tower::ServiceExt;

const ARTIST: &str = "UCabcdefghijklmnopqrstuv";

fn access(plugin: &Fake) -> SearchAccess {
    SearchAccess::new(Some(plugin.music()))
}

fn catalog(access: SearchAccess) -> Router {
    with_ytmusic_search(app(AppState::new(None).unwrap()), access)
}

fn page(items: Vec<MusicItem>) -> MusicPage {
    MusicPage {
        items,
        has_more: false,
        continuation: None,
        corrected: None,
    }
}

/// An art track with everything that makes its audio verified.
fn song(id: &str, title: &str, seconds: u32) -> MusicItem {
    MusicItem {
        artist: Some("Synthetic artist".into()),
        album: Some("Synthetic album".into()),
        music_video_type: Some("MUSIC_VIDEO_TYPE_ATV".into()),
        duration_seconds: Some(seconds),
        artist_ids: vec![ARTIST.into()],
        ..item(MusicKind::Song, id, title)
    }
}

fn artist_page(id: &str, name: &str, items: Vec<MusicItem>) -> Artist {
    Artist {
        source: MusicSource::default(),
        browse_id: id.into(),
        name: name.into(),
        radio_playlist_id: None,
        thumbnail_url: None,
        items,
        songs_browse_id: None,
        release_lists: Vec::new(),
    }
}

fn track(position: usize, id: &str, title: &str) -> TrackOccurrence {
    TrackOccurrence {
        position,
        video_id: Some(id.into()),
        title: title.into(),
        unavailable: false,
        music_video_type: None,
        duration_seconds: None,
        artist: None,
        artist_ids: Vec::new(),
        explicit: false,
    }
}

fn album_page(tracks: Vec<TrackOccurrence>) -> Album {
    Album {
        source: MusicSource::default(),
        browse_id: "MPRE_album".into(),
        title: "Synthetic album".into(),
        thumbnail_url: None,
        artist: None,
        artist_ids: Vec::new(),
        year: None,
        album_type: None,
        tracks,
    }
}

async fn request(router: Router, uri: &str) -> (StatusCode, Value) {
    let response = router
        .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}

/// The artist page's name, and where the catalogue says it came from.
async fn read_artist(router: Router) -> (String, String) {
    let response = router
        .oneshot(
            Request::builder()
                .uri(format!("/v1/ytmusic/artists/{ARTIST}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let state = response.headers()["x-mint-cache"]
        .to_str()
        .unwrap()
        .to_owned();
    let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    let body: Value = serde_json::from_slice(&bytes).unwrap();
    (state, body["name"].as_str().unwrap().to_owned())
}

#[tokio::test]
async fn explicitly_scoped_search_is_disabled_by_default() {
    let router = app(AppState::new(None).unwrap());
    let (status, body) = request(
        router,
        "/v1/search?q=beabadoobee&source=ytmusic&kind=artist",
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["code"], "ytmusic_disabled");
    assert_eq!(enabled_setting(None), Ok(false));
    assert_eq!(enabled_setting(Some("true")), Ok(true));
    assert!(enabled_setting(Some("yes")).is_err());
}

#[tokio::test]
async fn search_and_artist_details_use_same_source_scoped_provider() {
    let plugin = Fake::start().await;
    plugin.on_music(|call| {
        assert_eq!(call.question, json!({"query":"beabadoobee","kind":"artist"}));
        said(page(vec![
            MusicItem {
                thumbnail_url: Some("https://lh3.googleusercontent.com/first=w544-h544-l90-rj".into()),
                ..item(MusicKind::Artist, "UC_first", "First")
            },
            item(MusicKind::Artist, "UC_second", "Second"),
        ]))
    });
    let router = catalog(access(&plugin));
    let (status, body) = request(
        router.clone(),
        "/v1/search?q=beabadoobee&source=ytmusic&kind=artist&limit=1",
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["source_scope"], "ytmusic");
    assert_eq!(body["results"].as_array().unwrap().len(), 1);
    assert_eq!(body["results"][0]["key"], "ytmusic:global:artist:UC_first");
    assert_eq!(body["results"][0]["title"], "First");
    assert_eq!(body["results"][0]["artist"], "");
    assert_eq!(
        body["results"][0]["thumbnail_url"],
        "https://lh3.googleusercontent.com/first=w544-h544-l90-rj"
    );
    assert!(body["results"][0].get("music_video_type").is_none());
    assert!(body["results"][0].get("artist_ids").is_none());
    assert_eq!(body["has_more"], true);
    assert_eq!(plugin.count("search_page"), 1);
    let (status, _) = request(
        router,
        "/v1/search?q=x&source=ytmusic&kind=artist&country=us",
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(plugin.calls().len(), 1);
}

#[tokio::test]
async fn search_goes_on_with_the_token_of_a_whole_page() {
    let plugin = Fake::start().await;
    plugin.on_music(|call| match call.what {
        "search_page" => said(MusicPage {
            has_more: true,
            continuation: Some("page-2".into()),
            ..page(vec![song("AbCdEfGhI_1", "One", 180), song("BbCdEfGhI_1", "Two", 180)])
        }),
        "search_more" => {
            assert_eq!(call.question, json!({"token":"page-2","kind":"song"}));
            said(page(vec![song("CbCdEfGhI_1", "Three", 180)]))
        }
        other => panic!("{other}"),
    });
    let router = catalog(access(&plugin));
    let uri = "/v1/search?q=fixture&source=ytmusic&kind=song";
    let (_, body) = request(router.clone(), &format!("{uri}&limit=1")).await;
    assert_eq!(body["has_more"], true);
    assert!(body.get("next").is_none_or(Value::is_null), "results would be skipped");
    let (_, body) = request(router.clone(), uri).await;
    assert_eq!(body["next"], "page-2");
    let (status, body) = request(router, &format!("{uri}&page=page-2")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["results"][0]["title"], "Three");
    assert_eq!(body["has_more"], false);
}

#[tokio::test]
async fn artist_detail_exposes_artist_and_item_thumbnails() {
    let plugin = Fake::start().await;
    plugin.on_music(|_| {
        let mut album = item(MusicKind::Album, "MPRE_album", "Album");
        album.thumbnail_url = Some("https://i.ytimg.com/vi/AbCdEfGhI_1/hqdefault.jpg".into());
        let mut artist = artist_page(
            ARTIST,
            "Synthetic artist",
            vec![album, item(MusicKind::Album, "MPRE_other", "Other")],
        );
        artist.thumbnail_url = Some("https://yt3.googleusercontent.com/face=w544-h544-p-l90-rj".into());
        artist.radio_playlist_id = Some("RD_test".into());
        said(artist)
    });
    let (status, body) =
        request(catalog(access(&plugin)), &format!("/v1/ytmusic/artists/{ARTIST}")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["browse_id"], ARTIST);
    assert_eq!(body["radio_playlist_id"], "RD_test");
    assert_eq!(body["complete"], false);
    assert_eq!(
        body["thumbnail_url"],
        "https://yt3.googleusercontent.com/face=w544-h544-p-l90-rj"
    );
    assert_eq!(
        body["items"][0]["thumbnail_url"],
        "https://i.ytimg.com/vi/AbCdEfGhI_1/hqdefault.jpg"
    );
    assert_eq!(body["items"][1]["thumbnail_url"], Value::Null);
}

#[tokio::test]
async fn album_detail_preserves_duplicate_occurrences() {
    let plugin = Fake::start().await;
    plugin.on_music(|_| said(album_page(vec![track(1, "video_1", "one"), track(2, "video_1", "again")])));
    let (status, body) =
        request(catalog(access(&plugin)), "/v1/ytmusic/albums/MPRE_album").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["source"], "ytmusic");
    assert_eq!(body["tracks"].as_array().unwrap().len(), 2);
    assert_eq!(body["tracks"][1]["position"], 2);
    assert_eq!(body["tracks"][0]["video_id"], body["tracks"][1]["video_id"]);
    assert_eq!(body["thumbnail_url"], Value::Null);
    assert_eq!(body["complete"], false);
}

#[tokio::test]
async fn provider_failures_keep_their_meaning_and_are_never_cached() {
    let http = |status, retry_after_seconds| Error::Http {
        status,
        retry_after_seconds,
    };
    let mut plugin = Fake::start().await;
    let router = catalog(access(&plugin));
    let read = |router: Router| async move {
        let response = router
            .oneshot(
                Request::builder()
                    .uri("/v1/search?q=x&source=ytmusic&kind=song")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status().as_u16();
        let retry = response
            .headers()
            .get(header::RETRY_AFTER)
            .map(|value| value.to_str().unwrap().to_owned());
        let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        (status, body["code"].as_str().unwrap().to_owned(), retry)
    };
    let cases = [
        (http(429, Some(120)), 429, "ytmusic_deferred", Some("120")),
        (http(403, Some(3600)), 503, "ytmusic_deferred", Some("3600")),
        (http(500, None), 502, "ytmusic_unavailable", None),
        (Error::Transport, 502, "ytmusic_unavailable", None),
        (Error::InvalidResponse, 502, "ytmusic_invalid_response", None),
        (Error::ResponseTooLarge, 502, "ytmusic_invalid_response", None),
        (Error::Timeout, 503, "provider_unavailable", None),
    ];
    for (asked, (failure, status, code, retry)) in cases.into_iter().enumerate() {
        plugin.on_music(move |_| Err(failure.clone()));
        let expected = (status, code.to_owned(), retry.map(str::to_owned));
        assert_eq!(read(router.clone()).await, expected);
        assert_eq!(plugin.calls().len(), asked + 1, "asked once each time");
    }
    plugin.stop().await;
    assert_eq!(
        read(router).await,
        (502, "ytmusic_unavailable".to_owned(), None),
        "a plugin that is down is a failure, not an empty result"
    );
}

#[tokio::test]
async fn song_search_keeps_order_and_explicit_artist_credit() {
    let plugin = Fake::start().await;
    plugin.on_music(|_| {
        let song = |id: &str, title: &str| MusicItem {
            artist: Some("Fictional artist".into()),
            album: Some("Fictional album".into()),
            ..item(MusicKind::Song, id, title)
        };
        said(page(vec![song("video_1", "One"), song("video_2", "Two")]))
    });
    let (status, body) = request(
        catalog(access(&plugin)),
        "/v1/search?q=fixture&source=ytmusic&kind=song",
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["results"][0]["title"], "One");
    assert_eq!(body["results"][1]["title"], "Two");
    assert_eq!(body["results"][0]["artist"], "Fictional artist");
    assert_eq!(body["results"][0]["album"], "Fictional album");
    assert_eq!(body["results"][0]["audio_verified"], false);
    assert_eq!(body["results"][0]["artist_ids"], json!([]));
    assert!(body["results"][0].get("music_video_type").is_none());
    assert!(body["results"][0].get("duration_seconds").is_none());
    assert!(body["results"][0].get("video_id").is_none());
}

#[tokio::test]
async fn song_search_exposes_only_bounded_selected_source_evidence() {
    let plugin = Fake::start().await;
    plugin.on_music(|_| {
        let verified = song("AbCdEfGhI_1", "Synthetic song", 222);
        let bare = item(MusicKind::Song, "AbCdEfGhI_1", "Synthetic song");
        said(page(vec![
            verified.clone(),
            MusicItem {
                music_video_type: Some("MUSIC_VIDEO_TYPE_OMV".into()),
                duration_seconds: Some(7200),
                artist_ids: vec![format!("MPLA{ARTIST}")],
                ..verified.clone()
            },
            MusicItem {
                music_video_type: Some("MUSIC_VIDEO_TYPE_UGC".into()),
                duration_seconds: Some(7201),
                artist_ids: Vec::new(),
                ..verified
            },
            bare.clone(),
            MusicItem {
                video_id: None,
                ..bare
            },
        ]))
    });
    let (status, body) = request(
        catalog(access(&plugin)),
        "/v1/search?q=fixture&source=ytmusic&kind=song",
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["source_scope"], "ytmusic");
    assert_eq!(body["mode"], "provider");
    assert_eq!(body["degraded"], false);
    assert_eq!(body["has_more"], false);
    let rows = body["results"].as_array().unwrap();
    assert_eq!(rows.len(), 5);
    assert_eq!(rows[0]["key"], "ytmusic:global:song:AbCdEfGhI_1");
    assert_eq!(rows[0]["provider_id"], "AbCdEfGhI_1");
    assert_eq!(
        rows[0]["url"],
        "https://music.youtube.com/watch?v=AbCdEfGhI_1"
    );
    assert_eq!(rows[0]["video_id"], "AbCdEfGhI_1");
    assert_eq!(rows[0]["music_video_type"], "MUSIC_VIDEO_TYPE_ATV");
    assert_eq!(rows[0]["duration_seconds"], 222);
    assert_eq!(rows[0]["artist_ids"], json!(["UCabcdefghijklmnopqrstuv"]));
    assert_eq!(rows[0]["audio_verified"], true);
    assert_eq!(rows[1]["music_video_type"], "MUSIC_VIDEO_TYPE_OMV");
    assert_eq!(rows[1]["duration_seconds"], 7200);
    assert_eq!(
        rows[1]["artist_ids"],
        json!(["MPLAUCabcdefghijklmnopqrstuv"])
    );
    assert_eq!(rows[2]["music_video_type"], "MUSIC_VIDEO_TYPE_UGC");
    assert_eq!(rows[2]["duration_seconds"], 7201);
    assert_eq!(rows[2]["artist_ids"], json!([]));
    for row in &rows[1..] {
        assert_eq!(row["audio_verified"], false);
    }
    assert!(rows[3].get("music_video_type").is_none());
    assert!(rows[3].get("duration_seconds").is_none());
    assert!(rows[4].get("video_id").is_none());
    assert!(rows[4].get("music_video_type").is_none());
    assert!(rows[4].get("duration_seconds").is_none());
    assert_eq!(rows[4]["artist_ids"], json!([]));
}

#[tokio::test]
async fn artist_detail_song_items_carry_search_evidence_and_album_items_year() {
    let plugin = Fake::start().await;
    plugin.on_music(|_| {
        said(artist_page(
            ARTIST,
            "Synthetic artist",
            vec![
                song("AbCdEfGhI_1", "Verified", 222),
                song("BbCdEfGhI_1", "Too long", 3601),
                MusicItem {
                    year: Some("2022".into()),
                    album_type: Some("ep".into()),
                    ..item(MusicKind::Album, "MPRE_album", "Synthetic album")
                },
            ],
        ))
    });
    let (status, body) =
        request(catalog(access(&plugin)), &format!("/v1/ytmusic/artists/{ARTIST}")).await;
    assert_eq!(status, StatusCode::OK);
    let items = body["items"].as_array().unwrap();
    assert_eq!(
        items[0],
        json!({"source":"ytmusic","kind":"song","provider_id":"AbCdEfGhI_1","title":"Verified",
            "artist":"Synthetic artist","album":"Synthetic album","thumbnail_url":null,"explicit":false,
            "video_id":"AbCdEfGhI_1","music_video_type":"MUSIC_VIDEO_TYPE_ATV",
            "duration_seconds":222,"artist_ids":["UCabcdefghijklmnopqrstuv"],"audio_verified":true})
    );
    assert_eq!(items[1]["duration_seconds"], 3601);
    assert_eq!(items[1]["audio_verified"], false);
    assert_eq!(items[2]["kind"], "album");
    assert_eq!(items[2]["year"], "2022");
    assert_eq!(items[2]["album_type"], "ep");
    assert_eq!(items[2]["artist"], Value::Null);
    assert!(items[2].get("audio_verified").is_none());
}

#[tokio::test]
async fn album_detail_exposes_header_identity_and_track_evidence() {
    let plugin = Fake::start().await;
    plugin.on_music(|_| {
        let track = |position, id: &str, title: &str, kind: &str, seconds| TrackOccurrence {
            music_video_type: Some(format!("MUSIC_VIDEO_TYPE_{kind}")),
            duration_seconds: Some(seconds),
            artist: Some("Synthetic artist".into()),
            artist_ids: vec![ARTIST.into()],
            ..track(position, id, title)
        };
        said(Album {
            thumbnail_url: Some("https://lh3.googleusercontent.com/cover=w544-h544".into()),
            artist: Some("Synthetic artist".into()),
            artist_ids: vec![ARTIST.into()],
            year: Some("2023".into()),
            album_type: Some("Album".into()),
            ..album_page(vec![
                track(1, "AbCdEfGhI_1", "One", "ATV", 222),
                TrackOccurrence {
                    artist: Some("Guest".into()),
                    artist_ids: vec!["MPLAUCbbcdefghijklmnopqrstuv".into()],
                    ..track(2, "BbCdEfGhI_1", "Two", "OMV", 120)
                },
                track(3, "CbCdEfGhI_1", "Three", "UGC", 120),
            ])
        })
    });
    let (status, body) =
        request(catalog(access(&plugin)), "/v1/ytmusic/albums/MPRE_album").await;
    assert_eq!(status, StatusCode::OK);
    let cover = "https://lh3.googleusercontent.com/cover=w544-h544";
    assert_eq!(body["artist"], "Synthetic artist");
    assert_eq!(body["artist_ids"], json!(["UCabcdefghijklmnopqrstuv"]));
    assert_eq!(body["year"], "2023");
    assert_eq!(body["album_type"], "Album");
    assert_eq!(body["thumbnail_url"], cover);
    assert_eq!(
        body["tracks"][0],
        json!({"position":1,"video_id":"AbCdEfGhI_1","title":"One","unavailable":false,
            "audio_verified":true,"music_video_type":"MUSIC_VIDEO_TYPE_ATV","duration_seconds":222,
            "artist":"Synthetic artist","artist_ids":["UCabcdefghijklmnopqrstuv"],"explicit":false,"thumbnail_url":cover})
    );
    assert_eq!(body["tracks"][1]["artist"], "Guest");
    assert_eq!(
        body["tracks"][1]["artist_ids"],
        json!(["MPLAUCbbcdefghijklmnopqrstuv"])
    );
    assert_eq!(
        body["tracks"][1]["music_video_type"],
        "MUSIC_VIDEO_TYPE_OMV"
    );
    assert_eq!(body["tracks"][1]["audio_verified"], true);
    assert_eq!(
        body["tracks"][2]["music_video_type"],
        "MUSIC_VIDEO_TYPE_UGC"
    );
    assert_eq!(body["tracks"][2]["audio_verified"], false);
}

#[tokio::test]
async fn artist_songs_follow_the_songs_playlist_bounded_and_cached() {
    const LIST: &str = "VLOLAK5uy_synthetic0000000000000000000000";
    let plugin = Fake::start().await;
    plugin.on_music(|call| match call.what {
        "artist" => {
            let id = call.question["browse_id"].as_str().unwrap();
            let shelf = song("AbCdEfGhI_1", "Shelf song", 180);
            let mut artist = artist_page(id, "Synthetic artist", vec![shelf]);
            artist.songs_browse_id = (id == ARTIST).then(|| LIST.into());
            said(artist)
        }
        "playlist_songs" => {
            assert_eq!(call.question["browse_id"], LIST);
            let limit = call.question["limit"].as_u64().unwrap() as usize;
            let mut items = vec![
                song("AbCdEfGhI_1", "One", 180),
                song("BbCdEfGhI_1", "Two", 120),
                song("CbCdEfGhI_1", "Three", 240),
            ];
            let complete = items.len() <= limit;
            items.truncate(limit);
            said(PlaylistSongs {
                browse_id: LIST.into(),
                title: None,
                items,
                complete,
            })
        }
        other => panic!("{other}"),
    });
    let router = catalog(access(&plugin));
    let uri = "/v1/ytmusic/artists/UCabcdefghijklmnopqrstuv/songs?limit=200";
    let (status, body) = request(router.clone(), uri).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["browse_id"], "UCabcdefghijklmnopqrstuv");
    assert_eq!(body["name"], "Synthetic artist");
    assert_eq!(body["songs_browse_id"], LIST);
    assert_eq!(body["complete"], true);
    let titles: Vec<_> = body["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["title"].as_str().unwrap())
        .collect();
    assert_eq!(titles, ["One", "Two", "Three"]);
    assert_eq!(
        body["items"][0],
        json!({"source":"ytmusic","kind":"song","provider_id":"AbCdEfGhI_1","title":"One",
            "artist":"Synthetic artist","album":"Synthetic album","thumbnail_url":null,"explicit":false,
            "video_id":"AbCdEfGhI_1","music_video_type":"MUSIC_VIDEO_TYPE_ATV",
            "duration_seconds":180,"artist_ids":["UCabcdefghijklmnopqrstuv"],"audio_verified":true})
    );
    assert_eq!((plugin.count("artist"), plugin.count("playlist_songs")), (1, 1));
    let (status, cached) = request(router.clone(), uri).await;
    assert_eq!((status, &cached), (StatusCode::OK, &body));
    assert_eq!(plugin.calls().len(), 2, "served from cache");

    let (status, limited) = request(
        router.clone(),
        "/v1/ytmusic/artists/UCabcdefghijklmnopqrstuv/songs?limit=1",
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(limited["items"].as_array().unwrap().len(), 1);
    assert_eq!(limited["complete"], false);
    assert_eq!(plugin.calls().len(), 4);

    let (status, fallback) = request(
        router.clone(),
        "/v1/ytmusic/artists/UCbbcdefghijklmnopqrstuv/songs",
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(fallback["songs_browse_id"], Value::Null);
    assert_eq!(fallback["items"][0]["title"], "Shelf song");
    assert_eq!(fallback["complete"], false);

    for invalid in [
        "/v1/ytmusic/artists/UCabcdefghijklmnopqrstuv/songs?limit=0",
        "/v1/ytmusic/artists/UCabcdefghijklmnopqrstuv/songs?limit=501",
        "/v1/ytmusic/artists/UCabcdefghijklmnopqrstuv/songs?limit=x",
        "/v1/ytmusic/artists/UCabcdefghijklmnopqrstuv/songs?other=1",
        "/v1/ytmusic/artists/VLnot-an-artist/songs",
    ] {
        let (status, _) = request(router.clone(), invalid).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{invalid}");
    }
    let (status, body) = request(
        app(AppState::new(None).unwrap()),
        "/v1/ytmusic/artists/UCabcdefghijklmnopqrstuv/songs",
    )
    .await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::SERVICE_UNAVAILABLE, Some("ytmusic_disabled"))
    );
}

#[tokio::test]
async fn lyrics_are_answered_and_not_kept() {
    let plugin = Fake::start().await;
    plugin.on_music(|call| {
        said((call.video_id() == "abcdefghijk").then(|| Lyrics {
            plain: Some("Line one\nLine two".into()),
            synced_lrc: None,
            source: Some("LyricFind".into()),
        }))
    });
    let router = catalog(access(&plugin));
    let (status, body) = request(router.clone(), "/v1/ytmusic/lyrics/abcdefghijk").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        json!({"source":"ytmusic","video_id":"abcdefghijk","lyrics":{
            "plain":"Line one\nLine two","synced_lrc":null,"attribution":"LyricFind"}})
    );
    let (_, none) = request(router.clone(), "/v1/ytmusic/lyrics/Abcdefghijk").await;
    assert_eq!(
        none,
        json!({"source":"ytmusic","video_id":"Abcdefghijk","lyrics":null})
    );
    let _ = request(router.clone(), "/v1/ytmusic/lyrics/abcdefghijk").await;
    assert_eq!(plugin.count("lyrics"), 3);
    let (status, _) = request(router, "/v1/ytmusic/lyrics/not-a-video-id").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, body) = request(
        app(AppState::new(None).unwrap()),
        "/v1/ytmusic/lyrics/abcdefghijk",
    )
    .await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::SERVICE_UNAVAILABLE, Some("ytmusic_disabled"))
    );
}

#[tokio::test]
async fn credits_are_named_by_role() {
    let plugin = Fake::start().await;
    plugin.on_music(|_| {
        said([Credit {
            role: "Written by".into(),
            names: vec!["A. One".into(), "B. Two".into()],
        }])
    });
    let router = catalog(access(&plugin));
    let (status, body) = request(router.clone(), "/v1/ytmusic/credits/abcdefghijk").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        json!({"source":"ytmusic","video_id":"abcdefghijk",
            "credits":[{"role":"Written by","names":["A. One","B. Two"]}]})
    );
    let (status, _) = request(router, "/v1/ytmusic/credits/not-a-video-id").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn artist_and_album_pages_are_cached_coalesced_and_refreshed_while_stale() {
    let plugin = Arc::new(Fake::start().await);
    let version = std::sync::atomic::AtomicUsize::new(0);
    plugin.on_music(move |_| {
        let call = version.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
        if call == 4 {
            return Err(Error::Http {
                status: 500,
                retry_after_seconds: None,
            });
        }
        said(artist_page(ARTIST, &format!("Artist v{call}"), Vec::new()))
    });

    let router = catalog(access(&plugin));
    let (first, second) = tokio::join!(read_artist(router.clone()), read_artist(router.clone()));
    assert_eq!(
        (first.1.as_str(), second.1.as_str()),
        ("Artist v1", "Artist v1")
    );
    assert_eq!(plugin.calls().len(), 1, "concurrent opens share one read");
    assert_eq!(read_artist(router).await, ("hit".into(), "Artist v1".into()));
    assert_eq!(plugin.calls().len(), 1);

    static OLD: CacheKind = CacheKind { name: "Old", fresh: Duration::ZERO, keep: Duration::from_secs(60), stretch: 0 };
    let router = catalog(SearchAccess {
        kind: |_| &OLD,
        ..access(&plugin)
    });
    assert_eq!(
        read_artist(router.clone()).await,
        ("miss".into(), "Artist v2".into())
    );
    assert_eq!(
        read_artist(router.clone()).await,
        ("stale".into(), "Artist v2".into())
    );
    let settled = |calls: usize| {
        let plugin = plugin.clone();
        async move {
            for _ in 0..100 {
                if plugin.calls().len() >= calls {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                    return;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            panic!("background refresh did not run");
        }
    };
    settled(3).await;
    assert_eq!(
        read_artist(router.clone()).await,
        ("stale".into(), "Artist v3".into())
    );
    settled(4).await;
    assert_eq!(
        read_artist(router.clone()).await,
        ("stale".into(), "Artist v3".into()),
        "a failed refresh keeps serving the previous page"
    );
    let background: Vec<_> = plugin.calls().iter().map(|call| call.background).collect();
    assert_eq!(
        background[..4],
        [false, false, true, true],
        "a refresh lets waiting listeners go first"
    );
}

#[tokio::test]
async fn a_background_caller_stays_one_for_the_plugin() {
    let plugin = Fake::start().await;
    plugin.on_music(|_| said(artist_page(ARTIST, "Synthetic artist", Vec::new())));
    refresh::refresh(catalog(access(&plugin)), &format!("artist:{ARTIST}")).await;
    let calls = plugin.calls();
    assert_eq!((calls.len(), calls[0].background), (1, true));
}

struct TestDir(PathBuf);

impl TestDir {
    fn new() -> Self {
        Self(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/test-page-cache").join(uuid::Uuid::new_v4().to_string()))
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[tokio::test]
async fn cached_pages_persist_to_disk_and_survive_a_restart() {
    let dir = TestDir::new();
    let plugin = Fake::start().await;
    plugin.on_music(|_| said(artist_page(ARTIST, "Disk artist", Vec::new())));
    let start = || catalog(access(&plugin).with_cache_dir(Some(dir.0.clone())));
    assert_eq!(read_artist(start()).await, ("miss".into(), "Disk artist".into()));
    for _ in 0..100 {
        if std::fs::read_dir(&dir.0).unwrap().count() > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(read_artist(start()).await, ("hit".into(), "Disk artist".into()));
    assert_eq!(
        plugin.calls().len(),
        1,
        "the restarted catalog read the disk copy"
    );
}

#[test]
fn cache_dir_setting_defaults_to_the_user_cache_and_accepts_off() {
    assert_eq!(
        cache_dir_setting(None, Some("/xdg"), Some("/home/u")),
        Ok(Some(PathBuf::from("/xdg/mint/ytmusic")))
    );
    assert_eq!(
        cache_dir_setting(Some(""), None, Some("/home/u")),
        Ok(Some(PathBuf::from("/home/u/.cache/mint/ytmusic")))
    );
    assert_eq!(cache_dir_setting(None, Some("relative"), None), Ok(None));
    assert_eq!(cache_dir_setting(Some("OFF"), Some("/xdg"), None), Ok(None));
    assert_eq!(
        cache_dir_setting(Some("/var/cache/mint"), None, None),
        Ok(Some(PathBuf::from("/var/cache/mint")))
    );
    assert!(cache_dir_setting(Some("cache"), None, None).is_err());
}

#[tokio::test]
async fn search_without_a_kind_is_one_mixed_lookup_with_the_spelling_passed_on() {
    let plugin = Fake::start().await;
    plugin.on_music(|call| {
        assert_eq!(call.question, json!({"query":"fixtur band"}));
        said(MusicPage {
            corrected: Some("fixture band".into()),
            ..page(vec![
                item(MusicKind::Artist, "UC_band", "Fixture Band"),
                item(MusicKind::Album, "MPREb_album", "Fixture Album"),
            ])
        })
    });
    let router = catalog(access(&plugin));
    for _ in 0..2 {
        let (status, body) =
            request(router.clone(), "/v1/search?q=fixtur+band&source=ytmusic").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["corrected"], "fixture band");
        assert_eq!(body["results"][0]["key"], "ytmusic:global:artist:UC_band");
        assert_eq!(
            body["results"][1]["key"],
            "ytmusic:global:album:MPREb_album"
        );
    }
    assert_eq!(plugin.count("search_mixed"), 1);
}

#[tokio::test]
async fn artist_releases_and_charts_keep_their_order_and_say_whether_they_are_complete() {
    let plugin = Fake::start().await;
    plugin.on_music(|call| match call.what {
        "artist_releases" => {
            let release = |id: &str, title: &str, kind: &str| MusicItem {
                album_type: Some(kind.into()),
                ..item(MusicKind::Album, id, title)
            };
            said(ArtistReleases {
                browse_id: ARTIST.into(),
                name: "Synthetic artist".into(),
                items: vec![
                    release("MPREb_a1", "Newest album", "album"),
                    release("MPREb_s1", "Only single", "single"),
                ],
                complete: true,
            })
        }
        "playlist_songs" => {
            let list = call.question["browse_id"].as_str().unwrap();
            said(PlaylistSongs {
                browse_id: list.into(),
                title: Some("A list".into()),
                items: vec![song("BbCdEfGhI_1", "First", 180), song("AbCdEfGhI_1", "Second", 180)],
                complete: false,
            })
        }
        other => panic!("{other}"),
    });
    let router = catalog(access(&plugin));
    let (status, body) =
        request(router.clone(), &format!("/v1/ytmusic/artists/{ARTIST}/releases")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["name"], "Synthetic artist");
    assert_eq!(body["complete"], true);
    let found: Vec<_> = body["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| (item["title"].as_str().unwrap(), item["album_type"].as_str().unwrap()))
        .collect();
    assert_eq!(found, [("Newest album", "album"), ("Only single", "single")]);

    let (status, body) = request(router.clone(), "/v1/ytmusic/charts/us").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["name"], "Top 100 Songs United States");
    assert_eq!(body["songs_browse_id"], "VLPL4fGSI1pDJn6O1LS0XSdF3RyO0Rq_LDeI");
    assert_eq!(body["items"][0]["title"], "First");
    assert_eq!(body["complete"], false);
    assert_eq!(plugin.calls().last().unwrap().question["limit"], 100);

    let (status, body) = request(router, "/v1/ytmusic/playlists/PLsynthetic0000").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["browse_id"], "PLsynthetic0000");
    assert_eq!(body["name"], "A list");
    assert_eq!(
        plugin.calls().last().unwrap().question,
        json!({"browse_id":"VLPLsynthetic0000","limit":500})
    );
}
