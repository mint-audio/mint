// Reuse the metadata process fixture and its disposable database guard.
include!("player_metadata.rs");

async fn method_status(port: u16, method: &str, path: &str) -> Result<u16> {
    let mut socket = TcpStream::connect(("127.0.0.1", port)).await?;
    socket.write_all(format!("{method} {path} HTTP/1.1\r\nHost: localhost\r\nCookie: mint_session=admin-cookie\r\nConnection: close\r\nContent-Length: 0\r\n\r\n").as_bytes()).await?;
    let mut bytes = Vec::new();
    timeout(Duration::from_secs(15), socket.read_to_end(&mut bytes)).await??;
    Ok(std::str::from_utf8(&bytes)?
        .split_whitespace()
        .nth(1)
        .context("missing status")?
        .parse()?)
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL and task-owned Redis and media binaries"]
async fn browser_metadata_process_contract() -> Result<()> {
    let mut url = database_url(&std::env::var("API_TEST_DATABASE_URL")?)?;
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .connect(url.as_str())
        .await?;
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let db = format!("mint_browser_metadata_{}_{}", std::process::id(), nonce);
    sqlx::query(&format!("CREATE DATABASE \"{db}\" TEMPLATE template0"))
        .execute(&admin)
        .await?;
    let result: Result<()> = async {
        url.set_path(&db);
        let pool = PgPoolOptions::new().max_connections(5).connect(url.as_str()).await?;
        migrate(&pool).await?;
        let salt = SaltString::encode_b64(b"browser-fixture").map_err(|_| anyhow::anyhow!("invalid salt"))?;
        let password = Argon2::default().hash_password(b"correct password", &salt)
            .map_err(|_| anyhow::anyhow!("hashing failed"))?.to_string();
        sqlx::query("INSERT INTO users(id,email,name,password_hash,status,role) VALUES
          ('00000000-0000-4000-8000-000000000001','admin@example.com','Admin',$1,'active','admin'),
          ('00000000-0000-4000-8000-000000000011','user@example.com','User',$1,'active','user'),
          ('00000000-0000-4000-8000-000000000012','disabled@example.com','Disabled',$1,'disabled','user')")
            .bind(password).execute(&pool).await?;
        for (token, user, expiry) in [
            ("admin-cookie", "00000000-0000-4000-8000-000000000001", "1 hour"),
            ("user-cookie", "00000000-0000-4000-8000-000000000011", "1 hour"),
            ("expired-cookie", "00000000-0000-4000-8000-000000000001", "-1 hour"),
            ("disabled-cookie", "00000000-0000-4000-8000-000000000012", "1 hour"),
            ("revoke-cookie", "00000000-0000-4000-8000-000000000001", "1 hour"),
        ] {
            sqlx::query("INSERT INTO sessions(id,user_id,expires_at,user_agent) VALUES ($1,$2,now()+$3::text::interval,'browser')")
                .bind(hex::encode(Sha256::digest(token.as_bytes())))
                .bind(uuid::Uuid::parse_str(user)?).bind(expiry).execute(&pool).await?;
        }
        let fixture = Fixture(std::env::current_dir()?.join(format!("browser-metadata-{}-{nonce}", std::process::id())));
        std::fs::create_dir(&fixture.0)?;
        let root = fixture.0.join("indexed");
        let acquired = fixture.0.join("acquired");
        std::fs::create_dir(&root)?;
        std::fs::create_dir(&acquired)?;
        sqlx::query("INSERT INTO tracks(id,title,artist,album,duration_sec,existing_library_key,existing_file_path,stage,created_at) VALUES
          ('00000000-0000-4000-8000-000000000002','Title','Artist','Album',12,'mint-fs:track.mp3',$1,'ready','2020-01-02T03:04:05Z')")
            .bind(root.join("track.mp3").to_string_lossy().to_string()).execute(&pool).await?;
        for (id, path, stage) in [
            ("00000000-0000-4000-8000-000000000003", acquired.join("track.FLAC").to_string_lossy().to_string(), "ready"),
            ("00000000-0000-4000-8000-000000000004", acquired.join("bad.txt").to_string_lossy().to_string(), "ready"),
            ("00000000-0000-4000-8000-000000000005", format!("{}/../indexed/track.mp3", acquired.display()), "ready"),
            ("00000000-0000-4000-8000-000000000006", acquired.join("queued.mp3").to_string_lossy().to_string(), "queued"),
            ("00000000-0000-4000-8000-000000000007", format!("{}/{}", acquired.display(), "x".repeat(4100)), "ready"),
            ("00000000-0000-4000-8000-000000000008", fixture.0.join("outside.mp3").to_string_lossy().to_string(), "ready"),
        ] {
            sqlx::query("INSERT INTO tracks(id,title,artist,file_path,stage,created_at) VALUES($1,'Acquired','Artist',$2,$3::text::stage,'2020-01-02T03:04:05Z')")
                .bind(uuid::Uuid::parse_str(id)?).bind(path).bind(stage).execute(&pool).await?;
        }
        sqlx::query("INSERT INTO tracks(id,title,artist,existing_library_key,existing_file_path,file_path,stage,created_at) VALUES
          ('00000000-0000-4000-8000-000000000009','Fallback','Artist',NULL,$1,NULL,'ready','2020-01-02T03:04:05Z'),
          ('00000000-0000-4000-8000-00000000000a','Selected','Artist','mint-fs:other.mp3',$2,$1,'ready','2020-01-02T03:04:05Z')")
            .bind(acquired.join("track.FLAC").to_string_lossy().to_string())
            .bind(root.join("track.mp3").to_string_lossy().to_string()).execute(&pool).await?;
        let (rp, mp, ap, off, unconfigured) = (port()?, port()?, port()?, port()?, port()?);
        let _redis = Process(Command::new(std::env::var("API_TEST_REDIS_SERVER")?).args(["--bind","127.0.0.1","--port",&rp.to_string(),"--save","","--appendonly","no"]).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?);
        let _media = Process(Command::new(std::env::var("API_TEST_MEDIA")?).env("MUSIC_DIR",&root)
            .env_remove("MEDIA_ACQUIRED_DIR").env_remove("MEDIA_MP3_CACHE_DIR").env_remove("MEDIA_MP3_FFMPEG")
            .env("MEDIA_GRPC_LISTEN",format!("127.0.0.1:{mp}")).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?);
        ready(rp).await?; ready(mp).await?;
        // A stand-in for LibreTranslate.
        let words = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let translate_url = format!("http://{}", words.local_addr()?);
        tokio::spawn(async move {
            use axum::{routing::post, Json, Router};
            let app = Router::new()
                .route("/detect", post(|| async { Json(serde_json::json!([{"language":"es","confidence":90}])) }))
                .route("/translate", post(|Json(body): Json<serde_json::Value>| async move {
                    let lines = body["q"].as_array().unwrap().iter().map(|line| format!("{} in {}", line.as_str().unwrap(), body["target"].as_str().unwrap()));
                    Json(serde_json::json!({"translatedText": lines.collect::<Vec<_>>()}))
                }));
            axum::serve(words, app).await
        });
        let start = |port: u16, enabled: bool, use_acquired: bool| -> Result<Process> {
            let mut cmd = Command::new(env!("CARGO_BIN_EXE_mint-native-api"));
            cmd.env_remove("MINT_SIGNING_SECRET").env("MINT_LYRICS_PROVIDER","off")
                .env("DATABASE_URL",url.as_str()).env("REDIS_URL",format!("redis://127.0.0.1:{rp}/"))
                .env("MEDIA_GRPC_URL",format!("http://127.0.0.1:{mp}")).env("EXISTING_MUSIC_DIR",&root)
                .env("PUBLIC_URL","https://allowed.example")
                .env("LISTEN",format!("127.0.0.1:{port}")).stdout(Stdio::null()).stderr(Stdio::null());
            if enabled { cmd.env("MINT_API_BROWSER_AUDIO","true"); } else { cmd.env_remove("MINT_API_BROWSER_AUDIO"); }
            if use_acquired { cmd.env("MINT_API_ACQUIRED_DIR",&acquired).env("MINT_TRANSLATE_URL",&translate_url); } else { cmd.env_remove("MINT_API_ACQUIRED_DIR"); }
            Ok(Process(cmd.spawn()?))
        };
        let _api = start(ap,true,true)?; let _off_api = start(off,false,true)?;
        let _unconfigured_api = start(unconfigured,true,false)?;
        ready(ap).await?; ready(off).await?; ready(unconfigured).await?;
        let admin_cookie = "Cookie: mint_session=admin-cookie\r\n";
        let user_cookie = "Cookie: mint_session=user-cookie\r\n";
        let info = "/api/player/info/00000000-0000-4000-8000-000000000002";
        let lyrics = "/api/player/lyrics/00000000-0000-4000-8000-000000000002";
        for path in [info, lyrics] {
            ensure!(request(off,"GET",path,admin_cookie,"").await?.0 == 404);
            for method in ["HEAD", "POST", "PUT", "PATCH", "DELETE"] {
                ensure!(method_status(ap,method,path).await? == 405);
            }
            for credentials in ["", "Cookie: mint_session=invalid\r\n", "Cookie: mint_session=expired-cookie\r\n",
                "Cookie: mint_session=disabled-cookie\r\n", "Authorization: Bearer retired-client-token\r\n"] {
                let denied = request(ap,"GET",path,credentials,"").await?;
                ensure!(denied.0 == 401 && denied.2 == serde_json::json!({"error":"Approved membership required"})
                    && denied.1.to_ascii_lowercase().contains("cache-control: private, no-store"));
            }
        }
        let indexed = request(ap,"GET",info,admin_cookie,"").await?;
        ensure!(indexed.0 == 200 && indexed.1.to_ascii_lowercase().contains("cache-control: private, no-store"));
        ensure!(indexed.2 == serde_json::json!({"track":{
            "id":"00000000-0000-4000-8000-000000000002","title":"Title","artist":"Artist","album":"Album",
            "year":null,"source":null,"codec":null,"existingCodec":null,"duration":12,"existingDuration":null,
            "bytes":null,"createdAt":"2020-01-02T03:04:05.000Z","musicbrainzRecordingId":null,"musicbrainzReleaseGroupId":null,"origin":null
        }}), "unexpected indexed metadata: {}", indexed.2);
        let acquired_info = request(ap,"GET","/api/player/info/00000000-0000-4000-8000-000000000003",admin_cookie,"").await?;
        let mut expected = indexed.2.clone();
        expected["track"]["id"] = "00000000-0000-4000-8000-000000000003".into();
        expected["track"]["title"] = "Acquired".into();
        expected["track"]["album"] = serde_json::Value::Null;
        expected["track"]["duration"] = serde_json::Value::Null;
        ensure!(acquired_info.0 == 200 && acquired_info.2 == expected);
        for id in ["00000000-0000-4000-8000-000000000009", "00000000-0000-4000-8000-00000000000a"] {
            let path = format!("/api/player/info/{id}");
            ensure!(request(ap,"GET",&path,admin_cookie,"").await?.0 == 200);
            ensure!(request(unconfigured,"GET",&path,admin_cookie,"").await?.0 == 404);
        }
        for kind in ["info", "lyrics"] {
            let invalid = request(ap,"GET",&format!("/api/player/{kind}/invalid"),admin_cookie,"").await?;
            ensure!(invalid.0 == 400 && invalid.2 == serde_json::json!({"error":"Invalid track"}));
        }
        for suffix in ["004","005","006","007","008"] {
            for kind in ["info","lyrics"] {
                let path = format!("/api/player/{kind}/00000000-0000-4000-8000-000000000{suffix}");
                let response = request(ap,"GET",&path,admin_cookie,"").await?;
                let message = if kind == "info" { "Track unavailable" } else { "This track is not available for playback." };
                ensure!(response.0 == 404 && response.2 == serde_json::json!({"error":message}), "unsafe track accepted: {path}");
            }
        }
        let missing = request(ap,"GET","/api/player/lyrics/00000000-0000-4000-8000-000000000003",admin_cookie,"").await?;
        ensure!(missing.0 == 200 && missing.2 == serde_json::json!({"lyrics":null,"alternatives":[],"warnings":["Lyrics lookup and match search are unavailable; no lyrics provider is configured."],"offsetMs":0,"admin":true}));
        sqlx::raw_sql(r#"INSERT INTO lyric_matches(user_id,track_id,lyrics,offset_ms) VALUES
          ('00000000-0000-4000-8000-000000000001','00000000-0000-4000-8000-000000000002','{"plainLyrics":"saved"}',-500),
          ('00000000-0000-4000-8000-000000000011','00000000-0000-4000-8000-000000000002',NULL,700)"#).execute(&pool).await?;
        let saved = request(ap,"GET",lyrics,admin_cookie,"").await?;
        ensure!(saved.0 == 200 && saved.2 == serde_json::json!({"lyrics":{"plainLyrics":"saved"},"offsetMs":-500,"corrected":true,"admin":true,"translate":true}));
        let translation = format!("{lyrics}/translation?to=en-GB");
        let translated = request(ap,"GET",&translation,admin_cookie,"").await?;
        ensure!(translated.0 == 200 && translated.2 == serde_json::json!({"language":"es","lines":{"saved":"saved in en"}}), "{}", translated.2);
        ensure!(request(ap,"GET",&format!("{lyrics}/translation?to=es"),admin_cookie,"").await?.2 == serde_json::json!({"language":"es","lines":{}}));
        ensure!(request(ap,"GET",&format!("{lyrics}/translation?to=nonsense"),admin_cookie,"").await?.0 == 400);
        ensure!(request(ap,"GET",&translation,user_cookie,"").await?.0 == 404, "a member without lyrics has nothing to translate");
        ensure!(request(ap,"GET",&translation,"","").await?.0 == 401);
        ensure!(request(unconfigured,"GET",&translation,admin_cookie,"").await?.2 == serde_json::json!({"error":"Translation is not set up."}));
        ensure!(request(unconfigured,"GET",lyrics,admin_cookie,"").await?.2["translate"].is_null());
        let isolated = request(ap,"GET",lyrics,user_cookie,"").await?;
        ensure!(isolated.0 == 200 && isolated.2 == serde_json::json!({"lyrics":null,"alternatives":[],"warnings":["Lyrics lookup and match search are unavailable; no lyrics provider is configured."],"offsetMs":700,"admin":false}));
        sqlx::query("UPDATE tracks SET codec=repeat('x',262145) WHERE id='00000000-0000-4000-8000-000000000002'").execute(&pool).await?;
        ensure!(request(ap,"GET",info,admin_cookie,"").await?.0 == 503);
        sqlx::query("UPDATE lyric_matches SET lyrics=to_jsonb(repeat('x',1048577)) WHERE user_id='00000000-0000-4000-8000-000000000001'").execute(&pool).await?;
        let oversized = request(ap,"GET",lyrics,admin_cookie,"").await?;
        ensure!(oversized.0 == 503 && oversized.2 == serde_json::json!({"error":"Lyrics are unavailable right now. Check your connection and try again."}));
        for _ in 0..29 { request(ap,"GET",lyrics,user_cookie,"").await?; }
        let limited = request(ap,"GET",lyrics,user_cookie,"").await?;
        ensure!(limited.0 == 429 && limited.2 == serde_json::json!({"error":"Too many lyrics requests. Try again in a minute."})
            && limited.1.to_ascii_lowercase().contains("retry-after: 60"));
        let mut lock = pool.begin().await?;
        sqlx::query("LOCK TABLE tracks IN ACCESS EXCLUSIVE MODE").execute(&mut *lock).await?;
        let pending = tokio::spawn(async move { request(ap,"GET",info,"Cookie: mint_session=revoke-cookie\r\n","").await });
        sleep(Duration::from_millis(300)).await;
        ensure!(!pending.is_finished(), "metadata read did not block");
        sqlx::query("DELETE FROM sessions WHERE id=$1").bind(hex::encode(Sha256::digest(b"revoke-cookie"))).execute(&pool).await?;
        lock.rollback().await?;
        ensure!(pending.await??.0 == 401, "revoked blocked read returned data");
        sqlx::query("UPDATE users SET status='disabled' WHERE id='00000000-0000-4000-8000-000000000001'").execute(&pool).await?;
        for path in [info, lyrics] { ensure!(request(ap,"GET",path,admin_cookie,"").await?.0 == 401); }
        pool.close().await;
        Ok(())
    }.await;
    sqlx::query(&format!("DROP DATABASE \"{db}\" WITH (FORCE)"))
        .execute(&admin)
        .await?;
    result
}
