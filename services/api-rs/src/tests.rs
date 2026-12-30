use super::*;

#[tokio::test]
async fn conversion_errors_are_explicit_and_redacted() {
    for (status, expected, message) in [
        (
            tonic::Status::resource_exhausted("/secret/path"),
            StatusCode::SERVICE_UNAVAILABLE,
            "busy",
        ),
        (
            tonic::Status::unavailable("/secret/path"),
            StatusCode::SERVICE_UNAVAILABLE,
            "unavailable",
        ),
        (
            tonic::Status::unimplemented("/secret/path"),
            StatusCode::SERVICE_UNAVAILABLE,
            "unavailable",
        ),
        (
            tonic::Status::deadline_exceeded("/secret/path"),
            StatusCode::GATEWAY_TIMEOUT,
            "timed out",
        ),
        (
            tonic::Status::failed_precondition("/secret/path"),
            StatusCode::UNPROCESSABLE_ENTITY,
            "could not be converted",
        ),
    ] {
        let response = conversion_error(status);
        assert_eq!(response.status(), expected);
        let body = axum::body::to_bytes(response.into_body(), 4096)
            .await
            .unwrap();
        let text = std::str::from_utf8(&body).unwrap();
        assert!(text.contains(message) && !text.contains("/secret/path"));
    }
}
use tower::ServiceExt;

#[tokio::test]
async fn upload_ownership_and_public_artwork_are_private() -> anyhow::Result<()> {
    let (scratch, _postgres, pool) = analysis_read::tests::isolated_database().await?;
    let owner = Uuid::new_v4();
    let other = Uuid::new_v4();
    let upload = Uuid::new_v4();
    let orphan = Uuid::new_v4();
    let shared = Uuid::new_v4();
    let import = Uuid::new_v4();
    let source = Uuid::new_v4();
    sqlx::query("INSERT INTO users(id,email,name,password_hash,status) VALUES($1,'owner@example.invalid','Owner','unused','active'),($2,'other@example.invalid','Other','unused','active')")
        .bind(owner).bind(other).execute(&pool).await?;
    sqlx::query("INSERT INTO tracks(id,title,artist,source,stage,file_path) VALUES($1,'Upload','Fixture','upload','ready','/acquired/upload.mp3'),($2,'Orphan','Fixture','upload','ready','/acquired/orphan.mp3'),($3,'Shared','Fixture',NULL,'ready','/acquired/shared.mp3')")
        .bind(upload).bind(orphan).bind(shared).execute(&pool).await?;
    sqlx::query("INSERT INTO spotify_imports(id,user_id,status) VALUES($1,$2,'running')")
        .bind(import)
        .bind(owner)
        .execute(&pool)
        .await?;
    sqlx::query("INSERT INTO spotify_import_sources(id,import_id,kind,provider_id,title) VALUES($1,$2,'liked','fixture','Fixture')")
        .bind(source).bind(import).execute(&pool).await?;
    sqlx::query("INSERT INTO spotify_import_items(import_id,source_id,position,kind,title,artists,user_track_id) VALUES($1,$2,0,'song','Upload','[]'::jsonb,$3)")
        .bind(import).bind(source).bind(upload).execute(&pool).await?;

    let query = format!(
        "SELECT t.id FROM tracks t WHERE t.id=ANY($1) AND {} ORDER BY t.id",
        local_track::upload_access("$2")
    );
    let pool_ref = &pool;
    let query_ref = &query;
    let visible = move |user| async move {
        sqlx::query_scalar::<_, Uuid>(query_ref)
            .bind([upload, orphan, shared].as_slice())
            .bind(user)
            .fetch_all(pool_ref)
            .await
    };
    let owner_tracks = visible(owner).await?;
    assert!(owner_tracks.contains(&upload) && owner_tracks.contains(&shared));
    assert!(!owner_tracks.contains(&orphan));
    assert_eq!(visible(other).await?, vec![shared]);

    let mut state = analysis_read::tests::state(pool.clone(), &scratch.0);
    state.acquired_dir = Some("/acquired".into());
    for (user, id, expected) in [
        (owner, upload, StatusCode::SERVICE_UNAVAILABLE),
        (other, upload, StatusCode::NOT_FOUND),
        (other, orphan, StatusCode::NOT_FOUND),
        (other, shared, StatusCode::SERVICE_UNAVAILABLE),
    ] {
        let response = serve_audio(
            state.clone(),
            id,
            Method::HEAD,
            HeaderMap::new(),
            PlaybackSession {
                user_id: user,
                hash: "fixture".into(),
            },
            None,
        )
        .await;
        assert_eq!(response.status(), expected);
    }
    sqlx::query("INSERT INTO user_tracks(user_id,track_id,origin) VALUES($1,$2,'upload')")
        .bind(owner)
        .bind(upload)
        .execute(&pool)
        .await?;
    sqlx::query("DELETE FROM spotify_imports WHERE id=$1")
        .bind(import)
        .execute(&pool)
        .await?;
    assert!(visible(owner).await?.contains(&upload));
    assert_eq!(visible(other).await?, vec![shared]);
    for kind in [ArtworkKind::Album, ArtworkKind::Artist] {
        let response = serve_artwork(
            state.clone(),
            None,
            upload,
            kind,
            Method::GET,
            HeaderMap::new(),
        )
        .await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        assert_ne!(
            response.headers().get(header::CACHE_CONTROL),
            Some(&HeaderValue::from_static(
                "public, max-age=300, stale-while-revalidate=86400"
            ))
        );
    }
    pool.close().await;
    Ok(())
}

pub(super) fn test_state() -> State {
    State {
        db: PgPoolOptions::new()
            .connect_lazy("postgres://unused@127.0.0.1/unused")
            .unwrap(),
        redis: redis::Client::open("redis://127.0.0.1/").unwrap(),
        media: Endpoint::from_static("http://127.0.0.1:50051").connect_lazy(),
        music_dir: "/music".into(),
        acquired_dir: None,
        browser_origins: Arc::new(vec!["https://allowed.example".into()]),
        password_slots: Arc::new(Semaphore::new(1)),
        login_slots: Arc::new(Semaphore::new(1)),
        stream_slots: Arc::new(Semaphore::new(1)),
        artwork_slots: Arc::new(Semaphore::new(1)),
        dummy_hash: Arc::new(String::new()),
        browser_audio: false,
        browser_queue: false,
        browser_auth: false,
        browser_auth_policy: browser_auth::BrowserAuthPolicy::default(),
        public_library: false,
        trust_proxy: false,
        programs: Default::default(),
        stem: None,
        links: Default::default(),
    }
}

#[test]
fn web_cookie_validation() {
    let make = |values: &[&str]| {
        let mut headers = HeaderMap::new();
        for value in values {
            headers.append(header::COOKIE, HeaderValue::from_str(value).unwrap());
        }
        web_cookie_hash(&headers)
    };
    assert_eq!(
        make(&["other=1; mint_session=token%2Bvalue"]),
        Some(hash("token+value"))
    );
    assert_eq!(make(&["mint_session=a+b"]), Some(hash("a+b")));
    for values in [
        vec!["other=1"],
        vec!["mint_session="],
        vec!["mint_session=abc; mint_session=def"],
        vec!["mint_session=abc", "mint_session=abc"],
        vec!["mint_session"],
        vec!["mint_session =abc"],
        vec!["mint_session=abc "],
        vec!["mint_session=abc; mint_session =def"],
        vec!["mint_session=%"],
        vec!["mint_session=%GG"],
        vec!["mint_session=%FF"],
        vec!["mint_session=%00"],
        vec!["mint_session=mn1.device.secret"],
        vec!["mint_session=%6Dn1.device.secret"],
    ] {
        assert_eq!(make(&values), None);
    }
}

#[tokio::test]
async fn browser_audio_is_opt_in_and_private() {
    let uri = "/api/player/audio/00000000-0000-4000-8000-000000000002";
    let disabled = router(test_state())
        .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(disabled.status(), StatusCode::NOT_FOUND);
    let mut state = test_state();
    state.browser_audio = true;
    let app = router(state);
    for method in [Method::GET, Method::HEAD, Method::POST] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(method.clone())
                    .uri(uri)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            if method == Method::POST {
                StatusCode::METHOD_NOT_ALLOWED
            } else {
                StatusCode::UNAUTHORIZED
            }
        );
        assert_eq!(
            response.headers()[header::CACHE_CONTROL],
            "private, no-store"
        );
    }
}

#[tokio::test]
async fn browser_lyrics_corrections_are_opt_in_and_private() {
    let uri = "/api/player/lyrics/00000000-0000-4000-8000-000000000002/matches";
    let disabled = router(test_state())
        .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(disabled.status(), StatusCode::NOT_FOUND);

    let mut state = test_state();
    state.browser_audio = true;
    let app = router(state);
    for method in [Method::GET, Method::HEAD, Method::POST] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(uri)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(
            response.headers()[header::CACHE_CONTROL],
            "private, no-store"
        );
    }
}

#[tokio::test]
async fn browser_queue_is_opt_in_and_private() {
    let uri = "/api/player/queue";
    let disabled = router(test_state())
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(uri)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(disabled.status(), StatusCode::NOT_FOUND);
    let app = router(test_state().with_browser_queue(true));
    for path in [uri, "/api/player/queue/invalid", "/api/player/queue/a/b"] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri(path)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(
            response.headers()[header::CACHE_CONTROL],
            "private, no-store"
        );
    }
}

#[test]
fn range_checks() {
    assert_eq!(range(None, 10), Some((0, 9, false)));
    assert_eq!(range(Some("bytes=3-20"), 10), Some((3, 9, true)));
    assert_eq!(range(Some("bytes=-3"), 10), Some((7, 9, true)));
    for value in [
        "bytes=-0",
        "bytes=10-",
        "bytes=2-1",
        "bytes=0-1,4-5",
        "bytes=-",
        "bytes=18446744073709551616-",
    ] {
        assert_eq!(range(Some(value), 10), None);
    }
}

#[test]
fn indexed_path_must_match_root_and_source() {
    let root = std::path::Path::new("/music");
    let check = |key: &str, path: &str, file: Option<&str>| {
        media_id(
            root,
            Some(key.into()),
            Some(path.into()),
            file.map(str::to_owned),
        )
    };
    assert_eq!(
        check("mint-fs:a/b.flac", "/music/a/b.flac", None).as_deref(),
        Some("a/b.flac")
    );
    assert!(check("mint-fs:../secret.flac", "/music/../secret.flac", None).is_none());
    assert!(check("mint-fs:a/b.flac", "/music/a/b.flac", Some("/other")).is_none());
    assert!(check("mint-fs:a/b.flac", "/else/a/b.flac", None).is_none());
}

#[test]
fn acquired_sources_use_selected_path_without_unsafe_fallback() {
    let indexed = std::path::Path::new("/music");
    let acquired = std::path::Path::new("/acquired");
    let resolve = |existing: Option<&str>, file: Option<&str>, acquired_root| {
        media_source(
            indexed,
            acquired_root,
            Some("mint-fs:track.flac".into()),
            existing.map(str::to_owned),
            file.map(str::to_owned),
        )
    };
    assert_eq!(
        resolve(Some("/music/track.flac"), None, Some(acquired)),
        Ok((proto::MediaRoot::Indexed, "track.flac".into()))
    );
    assert_eq!(
        resolve(
            Some("/music/track.flac"),
            Some("/acquired/track.flac"),
            Some(acquired)
        ),
        Ok((proto::MediaRoot::Acquired, "track.flac".into()))
    );
    assert_eq!(
        resolve(Some("/acquired/track.flac"), None, Some(acquired)),
        Ok((proto::MediaRoot::Acquired, "track.flac".into()))
    );
    for path in [
        "/acquired/../music/track.flac",
        "/acquired/./track.flac",
        "/acquired//track.flac",
        "/acquired/track\\name.flac",
        "/acquired-extra/track.flac",
        "/outside/track.flac",
        "track.flac",
    ] {
        assert_eq!(
            resolve(Some("/music/track.flac"), Some(path), Some(acquired)),
            Err(MediaSourceError::Unavailable)
        );
    }
    assert_eq!(
        resolve(Some("/music/track.flac"), Some(""), Some(acquired)),
        Err(MediaSourceError::Missing)
    );
    assert_eq!(
        resolve(Some("/acquired/track.flac"), None, None),
        Err(MediaSourceError::Unavailable)
    );
    assert_eq!(
        resolve(Some("/music/other.flac"), None, Some(acquired)),
        Err(MediaSourceError::InvalidIndexed)
    );
    assert!(!valid_root(std::path::Path::new("/acquired/../music")));
    assert!(!valid_root(std::path::Path::new("acquired")));
    assert!(valid_root_pair(indexed, acquired));
    assert!(!valid_root_pair(indexed, indexed));
    assert!(!valid_root_pair(
        indexed,
        std::path::Path::new("/music/acquired")
    ));
    assert!(!valid_root_pair(indexed, std::path::Path::new("/")));
    assert!(!valid_root_pair(
        indexed,
        std::path::Path::new("/acquired/../other")
    ));
}

#[test]
fn artwork_mime_and_size_are_checked() {
    assert!(valid_artwork(b"\x89PNG\r\n\x1a\nabc", "image/png"));
    assert!(!valid_artwork(b"\x89PNG\r\n\x1a\nabc", "image/jpeg"));
    assert!(!valid_artwork(b"<svg/>", "image/svg+xml"));
    let mut oversized = vec![0; 1024 * 1024 + 1];
    oversized[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
    assert!(!valid_artwork(&oversized, "image/png"));
}

#[tokio::test]
async fn public_artwork_keeps_its_cache_policy() {
    let res = router(test_state())
        .oneshot(
            Request::builder()
                .uri("/api/artwork/not-a-uuid")
                .header(header::ORIGIN, "https://evil.example")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    assert_eq!(res.headers()[header::CACHE_CONTROL], "no-store");
}

#[tokio::test]
async fn a_busy_server_lets_listeners_wait_a_moment_and_go_first() {
    let slots = Arc::new(Semaphore::new(1));
    let busy = slots.clone().try_acquire_owned().unwrap();
    let start = tokio::time::Instant::now();
    assert!(soon(slots.clone().acquire_owned()).await.is_none());
    assert!(start.elapsed() >= BUSY_WAIT);

    let listener = tokio::spawn(soon(slots.clone().acquire_owned()));
    tokio::time::sleep(Duration::from_millis(50)).await;
    drop(busy);
    // The freed place is already the waiting listener's, so a volunteer can't jump in.
    assert!(slots.clone().try_acquire_owned().is_err());
    assert!(listener.await.unwrap().is_some());
    assert!(slots.try_acquire().is_ok());
}
