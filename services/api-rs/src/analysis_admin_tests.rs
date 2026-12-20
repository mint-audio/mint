use super::*;
use crate::analysis_read::tests::{fixture, isolated_database, serve, state, uuid};
use anyhow::{bail, ensure, Context, Result};
use std::{
    path::{Path as FsPath, PathBuf},
    process::{Child, Command, Stdio},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::sleep,
};

struct Redis(Child);

impl Drop for Redis {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

async fn isolated_redis(directory: &FsPath) -> Result<(Redis, redis::Client)> {
    let executable = std::env::var_os("MINT_TEST_REDIS_BIN")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("redis-server"));
    let socket = directory.join("redis.sock");
    let mut redis = Redis(
        Command::new(executable)
            .args(["--port", "0", "--unixsocket"])
            .arg(&socket)
            .args([
                "--unixsocketperm",
                "700",
                "--save",
                "",
                "--appendonly",
                "no",
            ])
            .arg("--dir")
            .arg(directory)
            .env("TMPDIR", directory.join("work"))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .context("starting isolated Redis")?,
    );
    let client = redis::Client::open(format!("redis+unix://{}", socket.display()))?;
    timeout(Duration::from_secs(10), async {
        loop {
            if redis.0.try_wait()?.is_some() {
                bail!("isolated Redis exited before readiness");
            }
            if let Ok(mut connection) = client.get_multiplexed_async_connection().await {
                let pong: Result<String, _> = redis::cmd("PING").query_async(&mut connection).await;
                if matches!(pong.as_deref(), Ok("PONG")) {
                    break Ok::<_, anyhow::Error>(());
                }
            }
            sleep(Duration::from_millis(30)).await;
        }
    })
    .await??;
    Ok((redis, client))
}

async fn request(
    port: u16,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> Result<(u16, Value, String)> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await?;
    let mut request = format!(
        "{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nContent-Length: {}\r\n",
        body.len()
    );
    for (name, value) in headers {
        request.push_str(&format!("{name}: {value}\r\n"));
    }
    request.push_str("\r\n");
    request.push_str(body);
    stream.write_all(request.as_bytes()).await?;
    let mut bytes = Vec::new();
    timeout(Duration::from_secs(20), stream.read_to_end(&mut bytes)).await??;
    let split = bytes
        .windows(4)
        .position(|value| value == b"\r\n\r\n")
        .context("HTTP response headers")?;
    let headers = std::str::from_utf8(&bytes[..split])?;
    ensure!(
        headers
            .to_ascii_lowercase()
            .contains("cache-control: private, no-store"),
        "{method} {path} was not private"
    );
    let status = headers
        .split_whitespace()
        .nth(1)
        .context("HTTP status")?
        .parse()?;
    let body = std::str::from_utf8(&bytes[split + 4..])?.to_owned();
    let value = if body.starts_with('{') || body.starts_with('[') {
        serde_json::from_str(&body).context("HTTP JSON")?
    } else {
        Value::Null
    };
    Ok((status, value, body))
}

async fn post(port: u16, cookie: &str, path: &str, body: &Value) -> Result<(u16, Value, String)> {
    request(
        port,
        "POST",
        path,
        &[
            ("Cookie", cookie),
            ("Origin", "https://allowed.example"),
            ("Content-Type", "application/json"),
        ],
        &body.to_string(),
    )
    .await
}

async fn wait_for_lock(pool: &PgPool, query: &str) -> Result<()> {
    timeout(Duration::from_secs(2), async {
        loop {
            let waiting: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM pg_stat_activity
                 WHERE datname=current_database() AND wait_event_type='Lock' AND query LIKE $1)",
            )
            .bind(query)
            .fetch_one(pool)
            .await?;
            if waiting {
                break Ok::<_, sqlx::Error>(());
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .context("waiting for isolated database lock")??;
    Ok(())
}

pub(crate) static ENCRYPTION_KEY_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[tokio::test]
async fn spotify_import_http_enforces_ownership_and_starts_pkce() -> Result<()> {
    let _env_lock = ENCRYPTION_KEY_LOCK.lock().await;
    let _restore_key = RestoreEncryptionKey(std::env::var_os("ENCRYPTION_KEY"));
    let _restore_import = RestoreImportFlag(std::env::var_os("MINT_API_SPOTIFY_IMPORT"));
    std::env::set_var("MINT_API_SPOTIFY_IMPORT", "true");
    std::env::set_var(
        "ENCRYPTION_KEY",
        "QkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkI=",
    );
    let (scratch, _postgres, pool) = isolated_database().await?;
    sqlx::query(
        "ALTER TABLE spotify_imports ADD COLUMN IF NOT EXISTS reader_claimed_until timestamptz",
    )
    .execute(&pool)
    .await?;
    let (_redis, redis_client) = isolated_redis(&scratch.0).await?;
    let mut app_state = state(pool.clone(), &scratch.0);
    app_state.redis = redis_client;
    let (_server, port) = serve(app_state).await?;
    let owner = uuid(910);
    let other = uuid(911);
    for (id, email, token) in [
        (owner, "import-owner@example.test", "import-owner"),
        (other, "import-other@example.test", "import-other"),
    ] {
        sqlx::query("INSERT INTO users(id,email,name,password_hash,status,role) VALUES($1,$2,'Fixture','unused','active','user')")
            .bind(id).bind(email).execute(&pool).await?;
        sqlx::query("INSERT INTO sessions(id,user_id,expires_at,user_agent) VALUES($1,$2,now()+interval '1 hour','browser fixture')")
            .bind(hash(token)).bind(id).execute(&pool).await?;
    }
    let key = spotify_admin::encryption_key().unwrap();
    let secret = spotify_admin::encrypt_secret(&key, "example-client-secret").unwrap();
    sqlx::query("INSERT INTO spotify_settings(id,client_id,client_secret_enc) VALUES('global','example-client-id',$1)")
        .bind(secret).execute(&pool).await?;
    let cookie = "mint_session=import-owner";
    assert_eq!(
        request(port, "GET", "/api/spotify-import", &[], "")
            .await?
            .0,
        401
    );
    std::env::set_var("MINT_API_SPOTIFY_IMPORT", "false");
    let (_, disabled, _) = request(
        port,
        "GET",
        "/api/spotify-import",
        &[("Cookie", cookie)],
        "",
    )
    .await?;
    assert_eq!(disabled["configured"], false);
    assert_eq!(
        post(port, cookie, "/api/spotify-import/start", &json!({}))
            .await?
            .0,
        503
    );
    std::env::set_var("MINT_API_SPOTIFY_IMPORT", "true");
    let (_, overview, _) = request(
        port,
        "GET",
        "/api/spotify-import",
        &[("Cookie", cookie)],
        "",
    )
    .await?;
    assert_eq!(overview["configured"], true);
    assert_eq!(overview["offer"], true);
    let (_, second, _) = request(
        port,
        "GET",
        "/api/spotify-import",
        &[("Cookie", cookie)],
        "",
    )
    .await?;
    assert_eq!(second["offer"], false);
    assert_eq!(
        request(
            port,
            "POST",
            "/api/spotify-import/start",
            &[("Cookie", cookie), ("Origin", "https://evil.example")],
            "{}"
        )
        .await?
        .0,
        403
    );
    let (status, started, _) = post(port, cookie, "/api/spotify-import/start", &json!({})).await?;
    assert_eq!(status, 200);
    let import = started["importId"].as_str().unwrap();
    let url = url::Url::parse(started["url"].as_str().unwrap())?;
    assert_eq!(
        url.origin().ascii_serialization(),
        "https://accounts.spotify.com"
    );
    let params: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
    assert_eq!(params["code_challenge_method"], "S256");
    let row = sqlx::query("SELECT verifier_enc,user_id FROM spotify_import_oauth WHERE hash=$1")
        .bind(hash(&params["state"]))
        .fetch_one(&pool)
        .await?;
    assert_eq!(row.get::<Uuid, _>("user_id"), owner);
    let verifier =
        spotify_admin::decrypt_secret(&key, &row.get::<String, _>("verifier_enc")).unwrap();
    assert_eq!(
        params["code_challenge"],
        URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
    );
    assert_eq!(
        request(
            port,
            "GET",
            &format!("/api/spotify-import/{import}"),
            &[("Cookie", "mint_session=import-other")],
            ""
        )
        .await?
        .0,
        404
    );
    assert_eq!(
        post(
            port,
            "mint_session=import-other",
            &format!("/api/spotify-import/{import}/cancel"),
            &json!({})
        )
        .await?
        .0,
        200
    );
    let status: String = sqlx::query_scalar("SELECT status FROM spotify_imports WHERE id=$1")
        .bind(Uuid::parse_str(import)?)
        .fetch_one(&pool)
        .await?;
    assert_eq!(status, "authorizing");
    let import_id = Uuid::parse_str(import)?;
    let source: Uuid = sqlx::query_scalar("INSERT INTO spotify_import_sources(import_id,kind,provider_id,title,selected,state) VALUES($1,'liked','liked','Liked',true,'fetched') RETURNING id")
        .bind(import_id).fetch_one(&pool).await?;
    let item: Uuid = sqlx::query_scalar("INSERT INTO spotify_import_items(import_id,source_id,position,kind,title,artists,status) VALUES($1,$2,0,'song','Song','[]'::jsonb,'failed') RETURNING id")
        .bind(import_id).bind(source).fetch_one(&pool).await?;
    let _upload_flag = RestoreVariable(
        "MINT_API_SPOTIFY_UPLOAD",
        std::env::var_os("MINT_API_SPOTIFY_UPLOAD"),
    );
    let _signing_key = RestoreVariable(
        "MINT_SIGNING_SECRET",
        std::env::var_os("MINT_SIGNING_SECRET"),
    );
    let _hub_url = RestoreVariable("HUB_URL", std::env::var_os("HUB_URL"));
    std::env::set_var("MINT_API_SPOTIFY_UPLOAD", "false");
    std::env::set_var(
        "MINT_SIGNING_SECRET",
        "test-signing-key-with-at-least-32-characters",
    );
    std::env::remove_var("HUB_URL");
    let upload_route = format!("/api/spotify-import/items/{item}/upload");
    assert_eq!(post(port, cookie, &upload_route, &json!({})).await?.0, 503);
    std::env::set_var("MINT_API_SPOTIFY_UPLOAD", "true");
    let (status, grant, _) = post(port, cookie, &upload_route, &json!({})).await?;
    assert_eq!(status, 200);
    assert_eq!(
        grant["url"],
        format!("https://allowed.example/ingest/spotify-import/{item}")
    );
    let (payload, signature) = grant["token"].as_str().unwrap().split_once('.').unwrap();
    use hmac::{Hmac, Mac};
    let mut mac =
        <Hmac<Sha256> as Mac>::new_from_slice(b"test-signing-key-with-at-least-32-characters")
            .unwrap();
    mac.update(payload.as_bytes());
    mac.verify_slice(&URL_SAFE_NO_PAD.decode(signature)?)
        .unwrap();
    let claim: Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload)?)?;
    assert_eq!(claim["itemId"], item.to_string());
    assert_eq!(claim["userId"], owner.to_string());
    assert_eq!(claim["p"], "spotify-import-upload");
    std::env::set_var("HUB_URL", "http://192.168.1.20:3000");
    let (status, refused, _) = post(port, cookie, &upload_route, &json!({})).await?;
    assert_eq!(status, 503);
    assert!(refused["error"].as_str().unwrap().contains("https://"));
    std::env::remove_var("HUB_URL");

    let unread: Uuid = sqlx::query_scalar("INSERT INTO spotify_import_sources(import_id,kind,provider_id,title,selected,state,error) VALUES($1,'album','unread','Unread album',true,'failed','Spotify could not be read. Start the import again.') RETURNING id")
        .bind(import_id).fetch_one(&pool).await?;
    let album: Uuid = sqlx::query_scalar("INSERT INTO spotify_import_items(import_id,source_id,position,kind,title,artists,status,reason) VALUES($1,$2,0,'album','Unread album','[]'::jsonb,'failed','Spotify could not be read. Start the import again.') RETURNING id")
        .bind(import_id).bind(unread).fetch_one(&pool).await?;
    let (status, refused, _) = post(
        port,
        cookie,
        &format!("/api/spotify-import/items/{album}/retry"),
        &json!({}),
    )
    .await?;
    assert_eq!(status, 409);
    assert!(refused["error"]
        .as_str()
        .unwrap()
        .contains("Start a new import"));
    let state: (String, String) = sqlx::query_as("SELECT t.status,s.state FROM spotify_import_items t JOIN spotify_import_sources s ON s.id=t.source_id WHERE t.id=$1")
        .bind(album).fetch_one(&pool).await?;
    assert_eq!(state, ("failed".to_owned(), "failed".to_owned()));
    let (status, view, _) = request(
        port,
        "GET",
        &format!("/api/spotify-import/{import_id}"),
        &[("Cookie", cookie)],
        "",
    )
    .await?;
    assert_eq!(status, 200);
    let failed = view["failed"].as_array().unwrap();
    let entry = |id: Uuid| failed.iter().find(|f| f["id"] == id.to_string()).unwrap();
    assert_eq!(entry(album)["canRetry"], false);
    assert_eq!(entry(item)["canRetry"], true);
    assert_eq!(entry(item)["canAttachSource"], true);
    assert_eq!(
        post(
            port,
            cookie,
            &format!("/api/spotify-import/items/{item}/retry"),
            &json!({})
        )
        .await?
        .0,
        200
    );
    let retried: String = sqlx::query_scalar("SELECT status FROM spotify_import_items WHERE id=$1")
        .bind(item)
        .fetch_one(&pool)
        .await?;
    assert_eq!(retried, "pending");
    Ok(())
}

#[tokio::test]
async fn song_lists_import_without_an_account_and_missed_songs_are_found_by_hand() -> Result<()> {
    let _env_lock = ENCRYPTION_KEY_LOCK.lock().await;
    let _restore_import = RestoreImportFlag(std::env::var_os("MINT_API_SPOTIFY_IMPORT"));
    std::env::set_var("MINT_API_SPOTIFY_IMPORT", "true");
    let (scratch, _postgres, pool) = isolated_database().await?;
    let (_redis, redis_client) = isolated_redis(&scratch.0).await?;
    let mut app_state = state(pool.clone(), &scratch.0);
    app_state.redis = redis_client;
    let (_server, port) = serve(app_state).await?;
    let (owner, other) = (uuid(920), uuid(921));
    for (id, token) in [(owner, "list-owner"), (other, "list-other")] {
        sqlx::query("INSERT INTO users(id,email,name,password_hash,status,role) VALUES($1,$2,'Fixture','unused','active','user')")
            .bind(id).bind(format!("{token}@example.test")).execute(&pool).await?;
        sqlx::query("INSERT INTO sessions(id,user_id,expires_at,user_agent) VALUES($1,$2,now()+interval '1 hour','browser fixture')")
            .bind(hash(token)).bind(id).execute(&pool).await?;
    }
    let (cookie, stranger) = ("mint_session=list-owner", "mint_session=list-other");
    let route = "/api/spotify-import/list";
    let body = json!({"playlists":[
        {"title":"Road trip","songs":[{"title":"One","artists":["A"],"durationMs":180000},{"title":"No artist"},{"title":"Two","artists":["B"]}]},
        {"title":"Liked Songs","liked":true,"songs":[{"title":"Three","artists":["C"]}]}]});
    std::env::set_var("MINT_API_SPOTIFY_IMPORT", "false");
    assert_eq!(post(port, cookie, route, &body).await?.0, 503);
    std::env::set_var("MINT_API_SPOTIFY_IMPORT", "true");
    for refused in [json!({}), json!({"playlists":[{"title":"x","songs":[{"title":" "}]}]}), json!({"link":"https://example.test/playlist"})] {
        assert_eq!(post(port, cookie, route, &refused).await?.0, 400, "{refused}");
    }
    let (status, started, _) = post(port, cookie, route, &body).await?;
    assert_eq!(status, 200, "{started}");
    assert_eq!((&started["status"], &started["provider"]), (&json!("running"), &json!("list")));
    assert_eq!(started["counts"], json!({"pending":3,"imported":0,"failed":1}));
    let import = started["id"].as_str().unwrap().to_owned();
    let (_, again, _) = post(port, cookie, route, &body).await?;
    assert_ne!(again["id"], started["id"]);
    let playlists: Vec<(String, Uuid)> = sqlx::query_as("SELECT title,id FROM music_collections WHERE owner_id=$1")
        .bind(owner).fetch_all(&pool).await?;
    assert_eq!(playlists.len(), 1, "the same list tops up the same playlist");
    assert_eq!(playlists[0].0, "Road trip");
    let overview = request(port, "GET", "/api/spotify-import", &[("Cookie", cookie)], "").await?.1;
    assert_eq!((&overview["lists"], &overview["configured"]), (&json!(true), &json!(false)));

    let heard = json!({"playlists":[],"history":[{"title":"Heard","artists":["A"],"plays":[[28_000_000,200],[28_000_010,200]]}]});
    let (status, heard, _) = post(port, cookie, route, &heard).await?;
    assert_eq!((status, &heard["sources"][0]["kind"], &heard["counts"]["pending"]), (200, &json!("plays"), &json!(1)), "{heard}");
    let plays = "SELECT plays FROM spotify_import_items WHERE import_id=$1";
    let heard = Uuid::parse_str(heard["id"].as_str().unwrap())?;
    let kept: Option<Value> = sqlx::query_scalar(plays).bind(heard).fetch_one(&pool).await?;
    assert_eq!(kept, Some(json!([[28_000_000, 200], [28_000_010, 200]])));
    crate::music_state::delete_history(&pool, owner, None).await?;
    let kept: Option<Value> = sqlx::query_scalar(plays).bind(heard).fetch_one(&pool).await?;
    assert_eq!(kept, None, "cleared history must not come back");

    let missed = started["failed"][0]["id"].as_str().unwrap().to_owned();
    let track: Uuid = sqlx::query_scalar("INSERT INTO tracks(title,artist,stage) VALUES('Found','A','queued') RETURNING id")
        .fetch_one(&pool).await?;
    let hidden: Uuid = sqlx::query_scalar("INSERT INTO tracks(title,artist,stage,source) VALUES('Private','A','ready','upload') RETURNING id")
        .fetch_one(&pool).await?;
    let pick = format!("/api/spotify-import/items/{missed}/source");
    assert_eq!(post(port, stranger, &pick, &json!({"trackId":track})).await?.0, 404);
    assert_eq!(post(port, cookie, &pick, &json!({"trackId":hidden})).await?.0, 404);
    assert_eq!(post(port, cookie, &pick, &json!({"trackId":track})).await?.0, 200);
    assert_eq!(post(port, cookie, &pick, &json!({"trackId":track})).await?.0, 409);
    let entries: Vec<Uuid> = sqlx::query_scalar("SELECT track_id FROM music_entries WHERE collection_id=$1")
        .bind(playlists[0].1).fetch_all(&pool).await?;
    assert_eq!(entries, [track]);

    let import_id = Uuid::parse_str(&import)?;
    sqlx::query("UPDATE spotify_import_items SET status='failed',attempts=6 WHERE import_id=$1 AND status='pending'")
        .bind(import_id).execute(&pool).await?;
    sqlx::query("UPDATE spotify_imports SET status='done' WHERE id=$1").bind(import_id).execute(&pool).await?;
    let retry = format!("/api/spotify-import/{import}/retry");
    assert_eq!(post(port, stranger, &retry, &json!({})).await?.0, 404);
    assert_eq!(post(port, cookie, &retry, &json!({})).await?.0, 200);
    let view = request(port, "GET", &format!("/api/spotify-import/{import}"), &[("Cookie", cookie)], "").await?.1;
    assert_eq!(view["status"], "running");
    assert_eq!(view["counts"], json!({"pending":3,"imported":1,"failed":0}));
    Ok(())
}

#[tokio::test]
async fn spotify_import_callback_consumes_state_and_encrypts_token() -> Result<()> {
    let _env_lock = ENCRYPTION_KEY_LOCK.lock().await;
    let _restore_key = RestoreEncryptionKey(std::env::var_os("ENCRYPTION_KEY"));
    std::env::set_var(
        "ENCRYPTION_KEY",
        "QkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkI=",
    );
    let (scratch, _postgres, pool) = isolated_database().await?;
    sqlx::query(
        "ALTER TABLE spotify_imports ADD COLUMN IF NOT EXISTS reader_claimed_until timestamptz",
    )
    .execute(&pool)
    .await?;
    let app_state = state(pool.clone(), &scratch.0);
    let user = uuid(912);
    sqlx::query("INSERT INTO users(id,email,name,password_hash,status,role) VALUES($1,'callback@example.test','Fixture','unused','active','user')")
        .bind(user).execute(&pool).await?;
    let key = spotify_admin::encryption_key().unwrap();
    sqlx::query("INSERT INTO spotify_settings(id,client_id,client_secret_enc) VALUES('global','test-client',$1)")
        .bind(spotify_admin::encrypt_secret(&key, "test-secret").unwrap()).execute(&pool).await?;
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO spotify_imports(user_id,status) VALUES($1,'authorizing') RETURNING id",
    )
    .bind(user)
    .fetch_one(&pool)
    .await?;
    sqlx::query("INSERT INTO spotify_import_oauth(hash,user_id,import_id,verifier_enc,expires_at) VALUES($1,$2,$3,$4,now()+interval '10 minutes')")
        .bind(hash("test-state")).bind(user).bind(id)
        .bind(spotify_admin::encrypt_secret(&key, "test-verifier").unwrap()).execute(&pool).await?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let endpoint = format!("http://{}/token", listener.local_addr()?);
    let app = Router::new().route("/token", axum::routing::post(|| async {
        Json(json!({"access_token":"fake-access-token","expires_in":3600,"scope":"user-library-read playlist-read-private playlist-read-collaborative"}))
    }));
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    assert_eq!(
        crate::spotify_import::complete_at(&app_state, "test-state", "test-code", Some(&endpoint)).await,
        Some((id, true))
    );
    assert_eq!(
        crate::spotify_import::complete_at(&app_state, "test-state", "test-code", Some(&endpoint)).await,
        None
    );
    let denied: Uuid = sqlx::query_scalar(
        "INSERT INTO spotify_imports(user_id,status) VALUES($1,'authorizing') RETURNING id",
    )
    .bind(user)
    .fetch_one(&pool)
    .await?;
    sqlx::query("INSERT INTO spotify_import_oauth(hash,user_id,import_id,verifier_enc,expires_at) VALUES($1,$2,$3,$4,now()+interval '10 minutes')")
        .bind(hash("denied-state")).bind(user).bind(denied)
        .bind(spotify_admin::encrypt_secret(&key, "test-verifier").unwrap()).execute(&pool).await?;
    assert_eq!(
        crate::spotify_import::complete_at(
            &app_state,
            "denied-state",
            "test-code",
            Some(&format!("{endpoint}-denied"))
        )
        .await,
        Some((denied, false))
    );
    let failed =
        sqlx::query("SELECT status,access_token_enc,error FROM spotify_imports WHERE id=$1")
            .bind(denied)
            .fetch_one(&pool)
            .await?;
    assert_eq!(failed.get::<String, _>("status"), "failed");
    assert!(failed
        .get::<Option<String>, _>("access_token_enc")
        .is_none());
    assert_eq!(
        failed.get::<Option<String>, _>("error").as_deref(),
        Some("Spotify did not complete authorization.")
    );
    let row = sqlx::query("SELECT status,access_token_enc,updated_at < now()-interval '50 minutes' AS backdated FROM spotify_imports WHERE id=$1")
        .bind(id).fetch_one(&pool).await?;
    assert_eq!(row.get::<String, _>("status"), "scanning");
    assert!(row.get::<bool, _>("backdated"));
    let encrypted: String = row.get("access_token_enc");
    assert_eq!(
        spotify_admin::decrypt_secret(&key, &encrypted).unwrap(),
        "fake-access-token"
    );
    server.abort();
    Ok(())
}

struct RestoreEncryptionKey(Option<std::ffi::OsString>);

struct RestoreImportFlag(Option<std::ffi::OsString>);

struct RestoreVariable(&'static str, Option<std::ffi::OsString>);

impl Drop for RestoreVariable {
    fn drop(&mut self) {
        match self.1.take() {
            Some(value) => std::env::set_var(self.0, value),
            None => std::env::remove_var(self.0),
        }
    }
}

impl Drop for RestoreImportFlag {
    fn drop(&mut self) {
        match self.0.take() {
            Some(value) => std::env::set_var("MINT_API_SPOTIFY_IMPORT", value),
            None => std::env::remove_var("MINT_API_SPOTIFY_IMPORT"),
        }
    }
}

impl Drop for RestoreEncryptionKey {
    fn drop(&mut self) {
        match self.0.take() {
            Some(value) => std::env::set_var("ENCRYPTION_KEY", value),
            None => std::env::remove_var("ENCRYPTION_KEY"),
        }
    }
}

#[tokio::test]
async fn spotify_admin_settings_match_the_browser_contract() -> Result<()> {
    let _env_lock = ENCRYPTION_KEY_LOCK.lock().await;
    let original_key = std::env::var_os("ENCRYPTION_KEY");
    std::env::set_var(
        "ENCRYPTION_KEY",
        "QkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkI=",
    );
    let _restore_key = RestoreEncryptionKey(original_key);

    let (scratch, _postgres, pool) = isolated_database().await?;
    let (_redis, redis_client) = isolated_redis(&scratch.0).await?;
    let mut app_state = state(pool.clone(), &scratch.0);
    app_state.redis = redis_client;
    let (_server, port) = serve(app_state).await?;

    let admin = "mint_session=spotify-admin-fixture";
    let user = "mint_session=spotify-user-fixture";
    for (id, email, role, token) in [
        (
            uuid(901),
            "spotify-admin@example.test",
            "admin",
            "spotify-admin-fixture",
        ),
        (
            uuid(902),
            "spotify-user@example.test",
            "user",
            "spotify-user-fixture",
        ),
    ] {
        sqlx::query("INSERT INTO users(id,email,name,password_hash,status,role) VALUES($1,$2,'Fixture','unused','active',$3::text::role)")
            .bind(id).bind(email).bind(role).execute(&pool).await?;
        sqlx::query("INSERT INTO sessions(id,user_id,expires_at,user_agent) VALUES($1,$2,now()+interval '1 hour','browser fixture')")
            .bind(hash(token)).bind(id).execute(&pool).await?;
    }

    let route = "/api/admin/spotify";
    assert_eq!(request(port, "GET", route, &[], "").await?.0, 401);
    assert_eq!(
        request(port, "GET", route, &[("Cookie", user)], "")
            .await?
            .0,
        403
    );
    let (status, initial, _) = request(port, "GET", route, &[("Cookie", admin)], "").await?;
    assert_eq!(status, 200);
    assert_eq!(
        initial["settings"]["importRedirectUri"],
        "https://allowed.example/api/oauth/spotify/import/callback"
    );
    assert_eq!(
        initial["settings"]["linkRedirectUri"],
        "https://allowed.example/api/oauth/spotify/callback"
    );
    assert_ne!(initial["settings"]["source"], "admin");

    let payload = json!({
        "clientId": "SpotifyClientId123",
        "clientSecret": "SpotifyClientSecret123"
    });
    let json_headers = [
        ("Cookie", admin),
        ("Origin", "https://allowed.example"),
        ("Content-Type", "application/json"),
    ];
    assert_eq!(
        request(
            port,
            "POST",
            route,
            &[
                ("Cookie", admin),
                ("Origin", "https://evil.example"),
                ("Content-Type", "application/json"),
            ],
            &payload.to_string()
        )
        .await?
        .0,
        403
    );
    assert_eq!(
        request(port, "POST", route, &json_headers, "{").await?.0,
        400
    );
    assert_eq!(
        request(
            port,
            "POST",
            route,
            &json_headers,
            &json!({"clientId":"SpotifyClientId123"}).to_string()
        )
        .await?
        .0,
        400
    );
    let (status, saved, raw) =
        request(port, "POST", route, &json_headers, &payload.to_string()).await?;
    assert_eq!(status, 200);
    assert_eq!(saved["settings"]["clientId"], "SpotifyClientId123");
    assert_eq!(saved["settings"]["secretHint"], "t123");
    assert_eq!(saved["settings"]["source"], "admin");
    assert!(!raw.contains("SpotifyClientSecret123"));

    let stored: String =
        sqlx::query_scalar("SELECT client_secret_enc FROM spotify_settings WHERE id='global'")
            .fetch_one(&pool)
            .await?;
    assert_ne!(stored, "SpotifyClientSecret123");
    assert_eq!(stored.split('.').count(), 3);

    let update = json!({"clientId":"UpdatedSpotifyClient456"});
    let (status, updated, _) =
        request(port, "POST", route, &json_headers, &update.to_string()).await?;
    assert_eq!(status, 200);
    assert_eq!(updated["settings"]["clientId"], "UpdatedSpotifyClient456");
    assert_eq!(updated["settings"]["secretHint"], "t123");
    let stored_after_update: String =
        sqlx::query_scalar("SELECT client_secret_enc FROM spotify_settings WHERE id='global'")
            .fetch_one(&pool)
            .await?;
    assert_eq!(stored_after_update, stored);

    let (status, deleted, _) = request(port, "DELETE", route, &json_headers, "").await?;
    assert_eq!(status, 200);
    assert_ne!(deleted["settings"]["source"], "admin");
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM spotify_settings WHERE id='global'")
        .fetch_one(&pool)
        .await?;
    assert_eq!(count, 0);
    Ok(())
}

#[tokio::test]
async fn analysis_admin_real_http_and_postgres() -> Result<()> {
    let (scratch, _postgres, pool) = isolated_database().await?;
    let (_redis, redis_client) = isolated_redis(&scratch.0).await?;
    let mut app_state = state(pool.clone(), &scratch.0);
    app_state.redis = redis_client.clone();
    app_state.browser_audio = false;
    app_state.browser_queue = false;
    app_state.browser_auth = false;
    let (_server, port) = serve(app_state.clone()).await?;

    let admin = "mint_session=admin-fixture-token";
    let user = "mint_session=user-fixture-token";
    let second_admin = "mint_session=second-admin-fixture";
    let race_admin = "mint_session=race-admin-fixture";
    for (id, email, role, token) in [
        (
            uuid(1),
            "admin@example.test",
            "admin",
            "admin-fixture-token",
        ),
        (uuid(2), "user@example.test", "user", "user-fixture-token"),
        (
            uuid(3),
            "second@example.test",
            "admin",
            "second-admin-fixture",
        ),
        (uuid(4), "race@example.test", "admin", "race-admin-fixture"),
    ] {
        sqlx::query("INSERT INTO users(id,email,name,password_hash,status,role) VALUES($1,$2,'Fixture','unused','active',$3::text::role)")
            .bind(id).bind(email).bind(role).execute(&pool).await?;
        sqlx::query("INSERT INTO sessions(id,user_id,expires_at,user_agent) VALUES($1,$2,now()+interval '1 hour','browser fixture')")
            .bind(hash(token)).bind(id).execute(&pool).await?;
    }
    for id in [101, 102, 103, 104, 105, 106, 107] {
        let path = scratch.0.join(format!("indexed/{id}.flac"));
        sqlx::query("INSERT INTO tracks(id,title,artist,existing_file_path,stage) VALUES($1,$2,'Fixture',$3,$4::text::stage)")
            .bind(uuid(id))
            .bind(format!("Synthetic {id}"))
            .bind(path.to_string_lossy().to_string())
            .bind(if id == 106 { "queued" } else { "ready" })
            .execute(&pool).await?;
    }
    let v1 = fixture(1);
    let v2 = fixture(2);
    for (id, version, status, result, failure) in [
        (101, 2, "complete", &v2, None),
        (
            102,
            1,
            "failed",
            &v1,
            Some("SECRET_TRACK_ERROR /private/music"),
        ),
        (103, 2, "running", &v1, None),
        (104, 1, "cancelled", &v1, None),
        (107, 1, "complete", &v1, None),
    ] {
        sqlx::query("INSERT INTO track_analysis(track_id,version,status,attempts,result,error) VALUES($1,$2,$3,7,$4,$5)")
            .bind(uuid(id)).bind(version).bind(status).bind(sqlx::types::Json(result))
            .bind(failure).execute(&pool).await?;
    }
    sqlx::query(
        "UPDATE track_analysis SET lease_id=$2,lease_expires_at=now()+interval '1 minute'
         WHERE track_id=$1",
    )
    .bind(uuid(103))
    .bind(uuid(900))
    .execute(&pool)
    .await?;
    sqlx::query(
        "INSERT INTO analysis_workers(id,mode,seen_at,error,completed_count,failed_count,
           avg_duration_ms,active_track_id,engine_version,capabilities,last_error)
         VALUES
          ('SECRET_WORKER_ID/private','local',now(),'SECRET_WORKER_ERROR /private/music',12,2,500,$1,
           'SECRET_ENGINE','[\"dsp-v2\",\"SECRET_CAPABILITY\",\"ebur128\"]'::jsonb,'SECRET_LAST_ERROR'),
          ('old-remote','remote',now()-interval '2 minutes',NULL,4,0,100,NULL,'mint-dsp-v2','[]'::jsonb,NULL),
          ('coordinator','coordinator',now(),NULL,0,0,0,NULL,'scheduler','[]'::jsonb,NULL),
          ('v3-remote','remote',now(),NULL,1,0,200,NULL,'mint-dsp-v3','[]'::jsonb,NULL),
          ('stale','remote',now()-interval '25 hours',NULL,0,0,0,NULL,'mint-dsp-v2','[]'::jsonb,NULL)",
    )
    .bind(uuid(101))
    .execute(&pool)
    .await?;

    let root = "/api/player/analysis";
    let track = format!("{root}/{}", uuid(102));
    assert_eq!(request(port, "GET", root, &[], "").await?.0, 401);
    assert_eq!(
        request(port, "GET", root, &[("Cookie", user)], "").await?.0,
        403
    );
    assert_eq!(
        request(
            port,
            "GET",
            root,
            &[("Authorization", "Bearer mn1.fixture")],
            ""
        )
        .await?
        .0,
        401
    );
    assert_eq!(
        request(port, "DELETE", root, &[("Cookie", admin)], "")
            .await?
            .0,
        405
    );
    assert_eq!(
        request(port, "GET", &track, &[("Cookie", admin)], "")
            .await?
            .0,
        404
    );
    let (_, diagnostics, raw) = request(port, "GET", root, &[("Cookie", admin)], "").await?;
    assert_eq!(diagnostics["version"], 3);
    assert_eq!(diagnostics["total"], 6);
    assert_eq!(diagnostics["covered"], 3);
    assert_eq!(diagnostics["v2Covered"], 1);
    assert_eq!(diagnostics["v1Covered"], 2);
    assert_eq!(diagnostics["statuses"]["complete"], 2);
    assert_eq!(diagnostics["statuses"]["running"], 1);
    let workers = diagnostics["workers"].as_array().context("workers")?;
    assert_eq!(workers.len(), 4);
    let engine = |id: &str| {
        workers
            .iter()
            .find(|worker| worker["id"] == id)
            .map(|worker| worker["engineVersion"].clone())
    };
    assert_eq!(engine("v3-remote"), Some(json!("mint-dsp-v3")));
    assert_eq!(engine("old-remote"), Some(json!("mint-dsp-v2")));
    assert_eq!(engine("coordinator"), Some(json!("scheduler")));
    assert!(workers
        .iter()
        .filter(|worker| worker["id"].as_str().unwrap_or("").starts_with("worker-"))
        .all(|worker| worker.get("engineVersion").is_none()));
    assert!(workers
        .iter()
        .any(|worker| worker["mode"] == "local" && worker["online"] == true));
    assert!(workers
        .iter()
        .any(|worker| worker["mode"] == "remote" && worker["online"] == false));
    assert!(workers
        .iter()
        .any(|worker| worker["mode"] == "coordinator" && worker["online"] == true));
    assert!(workers.iter().any(|worker| worker["id"] == "old-remote"));
    assert!(workers
        .iter()
        .any(|worker| worker["id"].as_str().unwrap_or("").starts_with("worker-")));
    assert!(raw.contains("dsp-v2"));
    assert!(
        !raw.contains("SECRET_"),
        "diagnostics leaked a private field"
    );
    assert!(!raw.contains("/private/music"));
    assert!(diagnostics["recent"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["trackId"] == uuid(102).to_string() && entry["error"].is_string()));

    sqlx::query("INSERT INTO tracks(id,title,artist,source,stage,file_path) VALUES($1,'Private upload','Fixture','upload','ready','/acquired/private.mp3')")
        .bind(uuid(108)).execute(&pool).await?;
    sqlx::query("INSERT INTO user_tracks(user_id,track_id,origin) VALUES($1,$2,'upload')")
        .bind(uuid(3))
        .bind(uuid(108))
        .execute(&pool)
        .await?;
    sqlx::query("INSERT INTO track_analysis(track_id,version,status,attempts,result) VALUES($1,2,'complete',1,$2)")
        .bind(uuid(108)).bind(sqlx::types::Json(&v2)).execute(&pool).await?;
    sqlx::query("INSERT INTO analysis_workers(id,mode,seen_at,active_track_id) VALUES('private-upload-worker','local',now(),$1)")
        .bind(uuid(108)).execute(&pool).await?;
    let (_, hidden, _) = request(port, "GET", root, &[("Cookie", admin)], "").await?;
    let hidden_worker = hidden["workers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|worker| worker["id"] == "private-upload-worker")
        .unwrap();
    assert!(hidden_worker["activeTrackId"].is_null());
    assert!(!hidden["recent"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["trackId"] == uuid(108).to_string()));
    assert_eq!(
        post(
            port,
            admin,
            &format!("{root}/{}", uuid(108)),
            &json!({"action":"cancel"})
        )
        .await?
        .0,
        404
    );
    let (_, visible, _) = request(port, "GET", root, &[("Cookie", second_admin)], "").await?;
    assert!(visible["workers"]
        .as_array()
        .unwrap()
        .iter()
        .any(|worker| worker["id"] == "private-upload-worker"
            && worker["activeTrackId"] == uuid(108).to_string()));
    assert!(visible["recent"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["trackId"] == uuid(108).to_string()));
    sqlx::query("DELETE FROM analysis_workers WHERE id='private-upload-worker'")
        .execute(&pool)
        .await?;
    sqlx::query("DELETE FROM tracks WHERE id=$1")
        .bind(uuid(108))
        .execute(&pool)
        .await?;

    let controls = json!({
        "enabled": true, "paused": true, "executionMode": "hybrid", "concurrency": 3,
        "maxDurationSec": 600, "timeoutSec": 30, "intervalSec": 10,
        "startHourUtc": 22, "endHourUtc": 6
    });
    let mut controls_with_extra = controls.clone();
    controls_with_extra["unknown"] = json!("SECRET_IGNORED_CONTROL");
    let settings = json!({"action":"settings","controls":controls_with_extra});
    for (headers, expected) in [
        (
            vec![
                ("Cookie", user),
                ("Origin", "https://allowed.example"),
                ("Content-Type", "application/json"),
            ],
            403,
        ),
        (
            vec![
                ("Cookie", admin),
                ("Origin", "https://evil.example"),
                ("Content-Type", "application/json"),
            ],
            403,
        ),
        (
            vec![("Cookie", admin), ("Content-Type", "application/json")],
            403,
        ),
        (
            vec![
                ("Cookie", admin),
                ("Origin", "https://allowed.example"),
                ("Origin", "https://evil.example"),
                ("Content-Type", "application/json"),
            ],
            403,
        ),
        (
            vec![
                ("Cookie", admin),
                ("Origin", "https://allowed.example"),
                ("Content-Type", "text/plain"),
            ],
            415,
        ),
    ] {
        assert_eq!(
            request(port, "POST", root, &headers, &settings.to_string())
                .await?
                .0,
            expected
        );
    }
    let json_headers = [
        ("Cookie", admin),
        ("Origin", "https://allowed.example"),
        ("Content-Type", "application/json"),
    ];
    assert_eq!(
        request(port, "POST", root, &json_headers, "{").await?.0,
        400
    );
    assert_eq!(
        request(port, "POST", root, &json_headers, &"x".repeat(9000))
            .await?
            .0,
        400
    );
    assert_eq!(
        post(
            port,
            admin,
            root,
            &json!({"action":"settings","controls":{"enabled":true}})
        )
        .await?
        .0,
        400
    );
    let mut bad_controls = controls.clone();
    bad_controls["concurrency"] = json!(5);
    assert_eq!(
        post(
            port,
            admin,
            root,
            &json!({"action":"settings","controls":bad_controls})
        )
        .await?
        .0,
        400
    );
    assert_eq!(
        post(
            port,
            admin,
            root,
            &json!({"action":"backfill","extra":true})
        )
        .await?
        .0,
        400
    );
    assert_eq!(
        post(
            port,
            admin,
            "/api/player/analysis/not-a-uuid",
            &json!({"action":"retry"})
        )
        .await?
        .0,
        400
    );
    assert_eq!(
        post(port, admin, &track, &json!({"action":"retry","extra":true}))
            .await?
            .0,
        400
    );
    let (status, body, _) = post(port, admin, root, &settings).await?;
    assert_eq!(status, 200);
    assert_eq!(body["controls"], controls);
    let stored: sqlx::types::Json<Value> =
        sqlx::query_scalar("SELECT controls FROM analysis_settings WHERE id='global'")
            .fetch_one(&pool)
            .await?;
    assert_eq!(stored.0, controls);
    let (_, diagnostics, _) = request(port, "GET", root, &[("Cookie", admin)], "").await?;
    let mut effective_controls = controls.clone();
    if remote_only() {
        effective_controls["executionMode"] = json!("remote-only");
    }
    assert_eq!(diagnostics["controls"], effective_controls);
    let oversized_settings = json!({"unknown": "SECRET_OVERSIZED".repeat(1000)});
    sqlx::query("UPDATE analysis_settings SET controls=$1 WHERE id='global'")
        .bind(sqlx::types::Json(&oversized_settings))
        .execute(&pool)
        .await?;
    let (status, diagnostics, raw) = request(port, "GET", root, &[("Cookie", admin)], "").await?;
    assert_eq!(status, 200);
    assert_eq!(
        diagnostics["controls"],
        serde_json::to_value(Controls::from_json(None, remote_only()))?
    );
    assert!(!raw.contains("SECRET_OVERSIZED"));
    let deep_settings = format!("{}0{}", "[".repeat(150), "]".repeat(150));
    sqlx::query("UPDATE analysis_settings SET controls=$1::jsonb WHERE id='global'")
        .bind(deep_settings)
        .execute(&pool)
        .await?;
    let (status, diagnostics, _) = request(port, "GET", root, &[("Cookie", admin)], "").await?;
    assert_eq!(status, 200);
    assert_eq!(
        diagnostics["controls"],
        serde_json::to_value(Controls::from_json(None, remote_only()))?
    );
    sqlx::query("UPDATE analysis_settings SET controls=$1 WHERE id='global'")
        .bind(sqlx::types::Json(&controls))
        .execute(&pool)
        .await?;
    sqlx::query("UPDATE track_analysis SET result=$1 WHERE track_id=$2")
        .bind(sqlx::types::Json(
            json!({"version":"not-a-number","private":"SECRET_CORRUPT"}),
        ))
        .bind(uuid(103))
        .execute(&pool)
        .await?;
    let (status, diagnostics, raw) = request(port, "GET", root, &[("Cookie", admin)], "").await?;
    assert_eq!(status, 200);
    assert_eq!(diagnostics["v1Covered"], 1);
    assert!(!raw.contains("SECRET_CORRUPT"));
    sqlx::query("UPDATE track_analysis SET result=$1 WHERE track_id=$2")
        .bind(sqlx::types::Json(&v1))
        .bind(uuid(103))
        .execute(&pool)
        .await?;

    let (status, body, _) = post(port, admin, &track, &json!({"action":"retry"})).await?;
    assert_eq!(status, 200);
    assert_eq!(body["queued"], 1);
    let saved: sqlx::types::Json<Value> =
        sqlx::query_scalar("SELECT result FROM track_analysis WHERE track_id=$1")
            .bind(uuid(102))
            .fetch_one(&pool)
            .await?;
    assert_eq!(saved.0, v1);
    let running = format!("{root}/{}", uuid(103));
    assert_eq!(
        post(port, admin, &running, &json!({"action":"refresh"}))
            .await?
            .1["queued"],
        0
    );
    assert_eq!(
        post(port, admin, &running, &json!({"action":"cancel"}))
            .await?
            .1["cancelled"],
        1
    );
    let lease: Option<Uuid> =
        sqlx::query_scalar("SELECT lease_id FROM track_analysis WHERE track_id=$1")
            .bind(uuid(103))
            .fetch_one(&pool)
            .await?;
    assert!(lease.is_none());
    assert_eq!(
        post(port, admin, &running, &json!({"action":"refresh"}))
            .await?
            .1["queued"],
        1
    );
    let saved: sqlx::types::Json<Value> =
        sqlx::query_scalar("SELECT result FROM track_analysis WHERE track_id=$1")
            .bind(uuid(103))
            .fetch_one(&pool)
            .await?;
    assert_eq!(saved.0, v1);
    let (_, body, _) = post(port, admin, root, &json!({"action":"backfill"})).await?;
    assert_eq!(body["queued"], 1);
    assert_eq!(body["batchLimit"], 500);
    let (status, body, _) = post(port, admin, root, &json!({"action":"process-all"})).await?;
    assert_eq!(status, 202);
    assert_eq!(body["backfill"]["mode"], "missing");
    assert_eq!(body["backfill"]["status"], "queuing");
    assert_eq!(body["backfill"]["total"], 6);
    assert_eq!(
        post(port, admin, root, &json!({"action":"upgrade-v1"}))
            .await?
            .0,
        409
    );
    let (_, cancelled, _) = post(port, admin, root, &json!({"action":"cancel-all"})).await?;
    assert!(cancelled["cancelled"].as_u64().unwrap() >= 3);
    let status: String =
        sqlx::query_scalar("SELECT status FROM analysis_backfills WHERE id='global'")
            .fetch_one(&pool)
            .await?;
    assert_eq!(status, "cancelled");
    for (action, mode) in [("upgrade-v1", "upgrade-v1"), ("reprocess-all", "all")] {
        let (status, body, _) = post(port, admin, root, &json!({"action":action})).await?;
        assert_eq!(status, 202);
        assert_eq!(body["backfill"]["mode"], mode);
        assert_eq!(
            post(port, admin, root, &json!({"action":"cancel-all"}))
                .await?
                .0,
            200
        );
    }
    sqlx::query("UPDATE track_analysis SET status='failed' WHERE track_id=$1")
        .bind(uuid(102))
        .execute(&pool)
        .await?;
    assert_eq!(
        post(port, admin, root, &json!({"action":"retry-failed"}))
            .await?
            .1["queued"],
        1
    );
    assert!(
        post(port, admin, root, &json!({"action":"refresh"}))
            .await?
            .1["queued"]
            .as_u64()
            .unwrap()
            > 0
    );
    let saved: sqlx::types::Json<Value> =
        sqlx::query_scalar("SELECT result FROM track_analysis WHERE track_id=$1")
            .bind(uuid(101))
            .fetch_one(&pool)
            .await?;
    assert_eq!(saved.0, v2);

    sqlx::query(
        "INSERT INTO tracks(id,title,artist,existing_file_path,stage)
         SELECT md5('analysis-admin-batch-' || n::text)::uuid,'Batch','Fixture',
           '/fixture/batch.flac','ready' FROM generate_series(1,501) AS n",
    )
    .execute(&pool)
    .await?;
    assert_eq!(
        post(port, admin, root, &json!({"action":"backfill"}))
            .await?
            .1["queued"],
        500
    );
    assert_eq!(
        post(port, admin, root, &json!({"action":"backfill"}))
            .await?
            .1["queued"],
        1
    );

    let mut connection = redis_client.get_multiplexed_async_connection().await?;
    for (key, count) in [
        (format!("mint:rl:analysis-admin:{}", uuid(3)), 29),
        (format!("mint:rl:analysis-change:{}", uuid(3)), 59),
    ] {
        let _: () = redis::cmd("SET")
            .arg(key)
            .arg(count)
            .arg("EX")
            .arg(60)
            .query_async(&mut connection)
            .await?;
    }
    assert_eq!(
        post(port, second_admin, root, &json!({"action":"backfill"}))
            .await?
            .0,
        200
    );
    assert_eq!(
        post(port, second_admin, root, &json!({"action":"backfill"}))
            .await?
            .0,
        429
    );
    assert_eq!(
        post(port, second_admin, &track, &json!({"action":"cancel"}))
            .await?
            .0,
        200
    );
    assert_eq!(
        post(port, second_admin, &track, &json!({"action":"cancel"}))
            .await?
            .0,
        429
    );

    let mut other_state = app_state;
    other_state.redis = redis::Client::open(format!(
        "redis+unix://{}",
        scratch.0.join("missing-redis.sock").display()
    ))?;
    let (_without_redis, no_redis_port) = serve(other_state).await?;
    assert_eq!(
        post(
            no_redis_port,
            race_admin,
            root,
            &json!({"action":"cancel-all"})
        )
        .await?
        .0,
        503
    );

    let mut downgrade = pool.begin().await?;
    sqlx::query("UPDATE users SET role='user' WHERE id=$1")
        .bind(uuid(4))
        .execute(&mut *downgrade)
        .await?;
    let blocked_request = tokio::spawn(async move {
        post(
            port,
            race_admin,
            "/api/player/analysis",
            &json!({"action":"cancel-all"}),
        )
        .await
    });
    wait_for_lock(&pool, "SELECT id FROM users WHERE id=%").await?;
    downgrade.commit().await?;
    assert_eq!(blocked_request.await??.0, 403);
    sqlx::query("UPDATE users SET role='admin' WHERE id=$1")
        .bind(uuid(4))
        .execute(&pool)
        .await?;

    let revoked_token = "revoked-before-guard";
    let revoked_cookie = "mint_session=revoked-before-guard";
    sqlx::query(
        "INSERT INTO sessions(id,user_id,expires_at) VALUES($1,$2,now()+interval '1 hour')",
    )
    .bind(hash(revoked_token))
    .bind(uuid(4))
    .execute(&pool)
    .await?;
    let mut revoke_before_guard = pool.begin().await?;
    sqlx::query("DELETE FROM sessions WHERE id=$1")
        .bind(hash(revoked_token))
        .execute(&mut *revoke_before_guard)
        .await?;
    let blocked_request = tokio::spawn(async move {
        post(
            port,
            revoked_cookie,
            "/api/player/analysis",
            &json!({"action":"cancel-all"}),
        )
        .await
    });
    wait_for_lock(&pool, "SELECT id FROM sessions WHERE id=%").await?;
    revoke_before_guard.commit().await?;
    assert_eq!(blocked_request.await??.0, 401);

    let mut hold_jobs = pool.begin().await?;
    sqlx::query("LOCK TABLE track_analysis IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *hold_jobs)
        .await?;
    let guarded_request = tokio::spawn(async move {
        post(
            port,
            race_admin,
            "/api/player/analysis",
            &json!({"action":"cancel-all"}),
        )
        .await
    });
    wait_for_lock(&pool, "update track_analysis set status='cancelled'%").await?;
    let revoke_pool = pool.clone();
    let revocation = tokio::spawn(async move {
        sqlx::query("DELETE FROM sessions WHERE id=$1")
            .bind(hash("race-admin-fixture"))
            .execute(&revoke_pool)
            .await
    });
    sleep(Duration::from_millis(100)).await;
    assert!(
        !revocation.is_finished(),
        "revocation must wait for the guarded write"
    );
    hold_jobs.commit().await?;
    assert_eq!(guarded_request.await??.0, 200);
    revocation.await??;
    assert_eq!(
        post(port, race_admin, root, &json!({"action":"cancel-all"}))
            .await?
            .0,
        401
    );
    assert_eq!(
        request(port, "GET", root, &[("Cookie", race_admin)], "")
            .await?
            .0,
        401
    );

    let read_token = "read-revoked-during-query";
    let read_cookie = "mint_session=read-revoked-during-query";
    sqlx::query(
        "INSERT INTO sessions(id,user_id,expires_at) VALUES($1,$2,now()+interval '1 hour')",
    )
    .bind(hash(read_token))
    .bind(uuid(4))
    .execute(&pool)
    .await?;
    let mut hold_diagnostics = pool.begin().await?;
    sqlx::query("LOCK TABLE track_analysis IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *hold_diagnostics)
        .await?;
    let blocked_read = tokio::spawn(async move {
        request(
            port,
            "GET",
            "/api/player/analysis",
            &[("Cookie", read_cookie)],
            "",
        )
        .await
    });
    wait_for_lock(&pool, "SELECT count(*) FILTER%").await?;
    sqlx::query("DELETE FROM sessions WHERE id=$1")
        .bind(hash(read_token))
        .execute(&pool)
        .await?;
    hold_diagnostics.commit().await?;
    assert_eq!(blocked_read.await??.0, 401);

    sqlx::query("UPDATE users SET status='disabled' WHERE id=$1")
        .bind(uuid(2))
        .execute(&pool)
        .await?;
    assert_eq!(
        request(port, "GET", root, &[("Cookie", user)], "").await?.0,
        401
    );
    sqlx::query("DROP TABLE analysis_settings")
        .execute(&pool)
        .await?;
    let (status, body, raw) = request(port, "GET", root, &[("Cookie", admin)], "").await?;
    assert_eq!(status, 503);
    assert!(body.get("error").is_some());
    assert!(!raw.contains("SECRET_"));
    assert_eq!(
        post(
            port,
            admin,
            root,
            &json!({"action":"settings","controls":controls})
        )
        .await?
        .0,
        503
    );
    Ok(())
}

async fn song_admin_fixture(pool: &PgPool) -> Result<()> {
    for (id, token, role) in [(uuid(930), "song-admin", "admin"), (uuid(931), "song-member", "user")] {
        sqlx::query("INSERT INTO users(id,email,name,password_hash,status,role) VALUES($1,$2,'Fixture','unused','active',$3::role)")
            .bind(id).bind(format!("{token}@example.test")).bind(role).execute(pool).await?;
        sqlx::query("INSERT INTO sessions(id,user_id,expires_at,user_agent) VALUES($1,$2,now()+interval '1 hour','browser fixture')")
            .bind(hash(token)).bind(id).execute(pool).await?;
    }
    Ok(())
}

const SONG_ADMIN: &str = "mint_session=song-admin";
const SONG_MEMBER: &str = "mint_session=song-member";

#[tokio::test]
async fn only_administrators_pick_versions_and_reports_lead_to_the_song() -> Result<()> {
    let (scratch, _postgres, pool) = isolated_database().await?;
    let (_redis, redis_client) = isolated_redis(&scratch.0).await?;
    let mut app_state = state(pool.clone(), &scratch.0);
    app_state.redis = redis_client;
    let (_server, port) = serve(app_state).await?;
    song_admin_fixture(&pool).await?;
    let ours: Uuid = sqlx::query_scalar("INSERT INTO tracks(title,artist,stage,source,youtube_video_id) VALUES('Song','A','ready','cobalt','fixture_001') RETURNING id")
        .fetch_one(&pool).await?;
    let own: Uuid = sqlx::query_scalar("INSERT INTO tracks(title,artist,stage,existing_file_path) VALUES('Own','A','ready','/music/own.flac') RETURNING id")
        .fetch_one(&pool).await?;
    sqlx::query("INSERT INTO acquisition_jobs(track_id,requested_by,state,swap_source) VALUES($1,$2,'complete','{}')")
        .bind(ours).bind(uuid(931)).execute(&pool).await?;
    let get = |cookie: &'static str, path: String| async move {
        request(port, "GET", &path, &[("Cookie", cookie)], "").await
    };
    let path = format!("/api/admin/songs/{ours}/versions");
    assert_eq!(get(SONG_MEMBER, format!("{path}?status")).await?.0, 403);
    assert_eq!(post(port, SONG_MEMBER, &path, &json!({"videoId":"fixture_002"})).await?.0, 403);
    assert_eq!(get(SONG_MEMBER, "/api/admin/songs/preview/fixture_002".into()).await?.0, 403);
    let (status, view, _) = get(SONG_ADMIN, format!("{path}?status")).await?;
    assert_eq!((status, &view["pending"], &view["error"]), (200, &json!(true), &Value::Null), "{view}");
    sqlx::query("UPDATE acquisition_jobs SET swap_error='No audio.'").execute(&pool).await?;
    let view = get(SONG_ADMIN, format!("{path}?status")).await?.1;
    assert_eq!((&view["pending"], &view["error"]), (&json!(false), &json!("No audio.")));
    assert_eq!(get(SONG_ADMIN, format!("/api/admin/songs/{own}/versions")).await?.0, 409);
    assert_eq!(get(SONG_ADMIN, format!("/api/admin/songs/{}/versions", uuid(1))).await?.0, 404);
    assert_eq!(post(port, SONG_ADMIN, &path, &json!({"videoId":"../x"})).await?.0, 400);

    for track in [json!(ours), json!(uuid(1)), json!("nonsense")] {
        let body = json!({"category":"music-info","message":"This is the live one","context":"Song — A","trackId":track});
        assert_eq!(post(port, SONG_MEMBER, "/api/issue-reports", &body).await?.0, 201);
    }
    let reports = get(SONG_ADMIN, "/api/admin/issue-reports".into()).await?.1;
    let tracks: Vec<&Value> = reports["open"].as_array().unwrap().iter().map(|r| &r["trackId"]).collect();
    assert_eq!(tracks, [&Value::Null, &Value::Null, &json!(ours)]);
    Ok(())
}

#[tokio::test]
async fn removing_songs_shows_who_uses_them_and_keeps_the_rest() -> Result<()> {
    let (scratch, _postgres, pool) = isolated_database().await?;
    let (_redis, redis_client) = isolated_redis(&scratch.0).await?;
    let acquired = scratch.0.join("acquired");
    std::fs::create_dir(&acquired)?;
    let mut app_state = state(pool.clone(), &scratch.0);
    app_state.redis = redis_client;
    app_state.acquired_dir = Some(acquired.clone());
    let (_server, port) = serve(app_state).await?;
    song_admin_fixture(&pool).await?;
    let outside = scratch.0.join("own.flac");
    std::fs::write(&outside, b"own")?;
    let file = |name: &str| acquired.join(name);
    // Old enough to count as unused; `c` is new and `own` is in the owner's folder.
    for (id, title, source, existing, path, age) in [
        (940, "a", "cobalt", None, file("a.opus"), 40),
        (941, "b", "cobalt", None, file("b.opus"), 40),
        (942, "c", "cobalt", None, file("c.opus"), 1),
        (943, "own", "lidarr", Some(outside.clone()), outside.clone(), 40),
        (944, "mine", "upload", None, file("mine.opus"), 40),
        (945, "odd", "cobalt", None, outside.clone(), 40),
    ] {
        std::fs::write(&path, b"1234")?;
        sqlx::query("INSERT INTO tracks(id,title,artist,album,stage,source,existing_file_path,file_path,bytes,created_at)
                     VALUES($1,$2,'A, B','Record','ready',$3::source,$4,$5,4,now()-make_interval(days=>$6))")
            .bind(uuid(id)).bind(title).bind(source)
            .bind(existing.as_ref().map(|p| p.display().to_string())).bind(path.display().to_string()).bind(age)
            .execute(&pool).await?;
    }
    sqlx::query("INSERT INTO music_likes(user_id,track_id) VALUES($1,$2)").bind(uuid(931)).bind(uuid(940)).execute(&pool).await?;
    let queue: Uuid = sqlx::query_scalar("INSERT INTO playback_queues(user_id,total) VALUES($1,3) RETURNING id").bind(uuid(931)).fetch_one(&pool).await?;
    for (position, id) in [(0, 942), (1, 940), (2, 943)] {
        sqlx::query("INSERT INTO playback_queue_entries(queue_id,track_id,position,original_position) VALUES($1,$2,$3,$3)")
            .bind(queue).bind(uuid(id)).bind(position).execute(&pool).await?;
    }
    let path = "/api/admin/songs/removal";
    let usage = |query: String| async move {
        request(port, "GET", &format!("{path}?{query}"), &[("Cookie", SONG_ADMIN)], "").await
    };
    let left = || async {
        sqlx::query_scalar::<_, String>("SELECT string_agg(title,' ' ORDER BY title) FROM tracks").fetch_one(&pool).await
    };
    assert_eq!(request(port, "GET", &format!("{path}?unused=true"), &[("Cookie", SONG_MEMBER)], "").await?.0, 403);
    assert_eq!(post(port, SONG_MEMBER, path, &json!({"unused":true})).await?.0, 403);
    for nothing in [json!({}), json!({"unused":false}), json!({"song":"x"}), json!({"album":"al_x"})] {
        assert_eq!(post(port, SONG_ADMIN, path, &nothing).await?.0, 400, "{nothing}");
    }
    assert_eq!(left().await?, "a b c mine odd own");

    // Unused leaves alone what is liked, new, queued, somebody's own or an upload.
    let (status, view, _) = usage("unused=true".into()).await?;
    assert_eq!((status, &view["songs"], &view["bytes"]), (200, &json!(2), &json!(8)), "{view}");
    assert_eq!(post(port, SONG_ADMIN, path, &json!({"unused":true})).await?.1, json!({"removed":2,"more":false}));
    assert_eq!(left().await?, "a c mine own");
    assert!(!file("b.opus").exists() && outside.exists(), "only files in Mint's folder go");

    let view = usage(format!("song={}", uuid(940))).await?.1;
    assert_eq!(view, json!({"songs":1,"bytes":4,"kept":0,"likes":1,"playlists":0,"listeners":0}));
    assert_eq!(post(port, SONG_ADMIN, path, &json!({"song":uuid(943)})).await?.1["removed"], json!(0));
    assert_eq!(post(port, SONG_ADMIN, path, &json!({"song":uuid(940)})).await?.1["removed"], json!(1));
    let queue: Vec<(i32, i32)> = sqlx::query_as("SELECT e.position,q.total FROM playback_queue_entries e JOIN playback_queues q ON q.id=e.queue_id ORDER BY 1")
        .fetch_all(&pool).await?;
    assert_eq!(queue, [(0, 2), (1, 2)], "the queue has no gap");

    let album = crate::catalog::album_id("A", "Record");
    let view = usage(format!("album={album}")).await?.1;
    assert_eq!((&view["songs"], &view["kept"]), (&json!(1), &json!(2)), "{view}");
    assert_eq!(post(port, SONG_ADMIN, path, &json!({"album":album})).await?.1["removed"], json!(1));
    assert_eq!(left().await?, "mine own");
    Ok(())
}
