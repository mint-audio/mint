use super::*;
use crate::analysis_read::tests::{isolated_database, state, uuid};
use axum::{extract::Request as AxumRequest, Router};
use std::sync::atomic::{AtomicUsize, Ordering};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nfixture";
const JPEG: &[u8] = b"\xff\xd8\xff\xe0fixture-jpeg";
const HOSTS: [&str; 6] = [
    "coverartarchive.org",
    "archive.org",
    "ia800.us.archive.org",
    "i.ytimg.com",
    "yt3.ggpht.com",
    "evil.example",
];

struct Mock {
    port: u16,
    calls: Arc<AtomicUsize>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Mock {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn mock() -> Mock {
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = calls.clone();
    let app = Router::new().fallback(move |request: AxumRequest| {
        let counted = counted.clone();
        async move {
            counted.fetch_add(1, Ordering::SeqCst);
            let host = request.headers()[header::HOST].to_str().unwrap();
            let host = host.split(':').next().unwrap().to_owned();
            let path = request.uri().path().to_owned();
            let image = |bytes: Vec<u8>| (StatusCode::OK, bytes).into_response();
            let redirect =
                |to: &str| (StatusCode::FOUND, [(header::LOCATION, to.to_owned())]).into_response();
            match (host.as_str(), path.as_str()) {
                ("evil.example", _) => image(PNG.to_vec()),
                ("archive.org", "/redirect-evil") => redirect("https://evil.example/x.png"),
                ("archive.org", "/redirect-port") => {
                    redirect("https://ia800.us.archive.org:8443/x")
                }
                ("archive.org", "/redirect-ok") => redirect("https://ia800.us.archive.org/ok.png"),
                ("archive.org", "/loop") => redirect("/loop"),
                ("ia800.us.archive.org", "/ok.png") => image(PNG.to_vec()),
                ("archive.org", "/large.png") => {
                    let mut bytes = PNG.to_vec();
                    bytes.resize(MAX_IMAGE + 1, 0);
                    image(bytes)
                }
                ("archive.org", "/svg") => image(b"<svg xmlns=\"x\"/>".to_vec()),
                ("archive.org", "/busy") => StatusCode::SERVICE_UNAVAILABLE.into_response(),
                ("coverartarchive.org", path) if path.ends_with("/front-500") => {
                    image(b"not an image".to_vec())
                }
                ("i.ytimg.com", "/vi/fixture_001/hqdefault.jpg") => image(JPEG.to_vec()),
                ("yt3.ggpht.com", "/artist=s512") => image(PNG.to_vec()),
                ("127.0.0.1", path) => match path.strip_prefix("/v1/ytmusic/artists/") {
                    Some("UC0000000000000000000001") => Json(serde_json::json!({
                        "source":"ytmusic","browse_id":"UC0000000000000000000001",
                        "thumbnail_url":"https://yt3.ggpht.com/artist=s512"
                    }))
                    .into_response(),
                    Some("UC0000000000000000000002") => Json(serde_json::json!({
                        "thumbnail_url":"https://coverartarchive.org/not-an-artist-host"
                    }))
                    .into_response(),
                    _ => Json(serde_json::json!({"thumbnail_url":null})).into_response(),
                },
                _ => StatusCode::NOT_FOUND.into_response(),
            }
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    Mock { port, calls, task }
}

fn fetcher(mock: &Mock) -> PublicArtwork {
    let catalog = url::Url::parse(&format!("http://127.0.0.1:{}/", mock.port)).unwrap();
    PublicArtwork::for_test(mock.port, Some(catalog), &HOSTS)
}

fn url(value: &str) -> url::Url {
    allowed_url(value).unwrap()
}

fn found(result: Fetch<Arc<PublicImage>>) -> Option<Arc<PublicImage>> {
    match result {
        Fetch::Found(image) => Some(image),
        _ => None,
    }
}

#[test]
fn only_allowlisted_https_sources_become_candidates() {
    for value in [
        "https://coverartarchive.org/x",
        "https://archive.org/x",
        "https://ia800.us.archive.org/x",
        "https://i.ytimg.com/vi/x/hqdefault.jpg",
        "https://lh3.googleusercontent.com/x",
        "https://yt3.googleusercontent.com/x",
    ] {
        assert!(allowed_url(value).is_some(), "{value}");
    }
    for value in [
        "http://coverartarchive.org/x",
        "https://user:pass@archive.org/x",
        "https://archive.org:8443/x",
        "https://evilarchive.org/x",
        "https://archive.org.evil.example/x",
        "https://.archive.org/x",
        "https://127.0.0.1/x",
        "https://example.com/x",
        "file:///etc/passwd",
    ] {
        assert!(allowed_url(value).is_none(), "{value}");
    }
    let mbid = "6F6E4F5A-0000-4000-8000-000000000001";
    let candidates = album_candidates(
        Some("https://archive.org/cover.png#frag"),
        Some(mbid),
        Some("fixture_001"),
    );
    assert_eq!(
        candidates.iter().map(url::Url::as_str).collect::<Vec<_>>(),
        [
            "https://archive.org/cover.png",
            "https://coverartarchive.org/release-group/6f6e4f5a-0000-4000-8000-000000000001/front-500",
            "https://i.ytimg.com/vi/fixture_001/maxresdefault.jpg",
            "https://i.ytimg.com/vi/fixture_001/hqdefault.jpg",
        ]
    );
    assert!(album_candidates(
        Some("https://example.com/cover.png"),
        Some("not-a-uuid"),
        Some("../../secret")
    )
    .is_empty());
    assert!(album_candidates(None, None, Some("fixture_0012")).is_empty());
}

#[tokio::test]
async fn fetcher_enforces_redirect_allowlist_size_and_raster_rules() {
    let mock = mock().await;
    let public = fetcher(&mock);
    let ok = found(public.image(&url("https://archive.org/redirect-ok")).await).unwrap();
    assert_eq!((&ok.bytes[..], ok.content_type), (PNG, "image/png"));
    for path in [
        "/redirect-evil",
        "/redirect-port",
        "/loop",
        "/large.png",
        "/svg",
        "/missing",
    ] {
        assert!(
            matches!(
                public
                    .image(&url(&format!("https://archive.org{path}")))
                    .await,
                Fetch::Missing
            ),
            "{path}"
        );
    }
    assert!(matches!(
        public.image(&url("https://archive.org/busy")).await,
        Fetch::Unavailable
    ));
    let before = mock.calls.load(Ordering::SeqCst);
    assert!(found(public.image(&url("https://archive.org/redirect-ok")).await).is_some());
    assert!(matches!(
        public.image(&url("https://archive.org/svg")).await,
        Fetch::Missing
    ));
    assert_eq!(
        mock.calls.load(Ordering::SeqCst),
        before,
        "positive and negative results are cached"
    );
}

#[tokio::test]
async fn fallback_order_skips_missing_sources_and_reports_transient_failures() {
    let mock = mock().await;
    let public = fetcher(&mock);
    let candidates = album_candidates(
        Some("https://archive.org/missing"),
        Some("00000000-0000-4000-8000-000000000001"),
        Some("fixture_001"),
    );
    let image = found(public.first_image(&candidates).await).unwrap();
    assert_eq!((&image.bytes[..], image.content_type), (JPEG, "image/jpeg"));
    assert!(matches!(
        public
            .first_image(&[
                url("https://archive.org/busy"),
                url("https://archive.org/svg")
            ])
            .await,
        Fetch::Unavailable
    ));
    assert!(matches!(
        public.first_image(&[url("https://archive.org/svg")]).await,
        Fetch::Missing
    ));
}

#[tokio::test]
async fn artwork_route_falls_back_to_public_album_and_artist_art() -> anyhow::Result<()> {
    let mock = mock().await;
    let public = fetcher(&mock);
    let (scratch, _postgres, pool) = isolated_database().await?;
    sqlx::query("INSERT INTO users(id,email,name,password_hash,status) VALUES($1,'art@example.test','Fixture','unused','active')")
        .bind(uuid(1)).execute(&pool).await?;
    sqlx::query(
        "INSERT INTO tracks(id,title,artist,youtube_video_id,source,stage) VALUES
         ($1,'Cobalt','Artist','fixture_001','cobalt','ready'),
         ($2,'Bare','Artist','fixture_xx2',NULL,'ready'),
         ($3,'Wrong host','Artist','fixture_xx3','cobalt','ready')",
    )
    .bind(uuid(2))
    .bind(uuid(3))
    .bind(uuid(4))
    .execute(&pool)
    .await?;
    for (track, artist) in [
        (uuid(2), "UC0000000000000000000001"),
        (uuid(4), "UC0000000000000000000002"),
    ] {
        sqlx::query("INSERT INTO acquisition_jobs(track_id,requested_by,state,source_snapshot) VALUES($1,$2,'complete',$3)")
            .bind(track)
            .bind(uuid(1))
            .bind(serde_json::json!({"artist_ids":["not-a-channel", artist]}))
            .execute(&pool)
            .await?;
    }
    let state = state(pool, &scratch.0);
    let get = |id, kind, method, headers| {
        serve_artwork(state.clone(), Some(&public), id, kind, method, headers)
    };
    let album = get(uuid(2), ArtworkKind::Album, Method::GET, HeaderMap::new()).await;
    assert_eq!(album.status(), StatusCode::OK);
    assert_eq!(album.headers()[header::CONTENT_TYPE], "image/jpeg");
    assert_eq!(album.headers()[header::CACHE_CONTROL], CACHE_CONTROL);
    assert_eq!(album.headers()["x-content-type-options"], "nosniff");
    let etag = album.headers()[header::ETAG].clone();
    assert_eq!(
        &axum::body::to_bytes(album.into_body(), MAX_IMAGE).await?[..],
        JPEG
    );
    let head = get(uuid(2), ArtworkKind::Album, Method::HEAD, HeaderMap::new()).await;
    assert_eq!(head.status(), StatusCode::OK);
    assert!(axum::body::to_bytes(head.into_body(), 16).await?.is_empty());
    let mut conditional = HeaderMap::new();
    conditional.insert(header::IF_NONE_MATCH, etag);
    let cached = get(uuid(2), ArtworkKind::Album, Method::GET, conditional).await;
    assert_eq!(cached.status(), StatusCode::NOT_MODIFIED);

    let artist = get(uuid(2), ArtworkKind::Artist, Method::GET, HeaderMap::new()).await;
    assert_eq!(artist.status(), StatusCode::OK);
    assert_eq!(
        &axum::body::to_bytes(artist.into_body(), MAX_IMAGE).await?[..],
        PNG
    );
    for (id, kind) in [
        (uuid(3), ArtworkKind::Album),
        (uuid(3), ArtworkKind::Artist),
        (uuid(4), ArtworkKind::Artist),
        (uuid(9), ArtworkKind::Album),
    ] {
        let response = get(id, kind, Method::GET, HeaderMap::new()).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    }
    let without_catalog = PublicArtwork::for_test(mock.port, None, &HOSTS);
    let response = serve_artwork(
        state.clone(),
        Some(&without_catalog),
        uuid(2),
        ArtworkKind::Artist,
        Method::GET,
        HeaderMap::new(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    Ok(())
}
