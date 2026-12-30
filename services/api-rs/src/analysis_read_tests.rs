use super::*;
use anyhow::{bail, ensure, Context, Result};
use std::{
    path::{Path as FsPath, PathBuf},
    process::{Child, Command, Stdio},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::JoinHandle,
    time::sleep,
};

pub(crate) struct Scratch(pub(crate) PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub(crate) struct Postgres(Child);

impl Drop for Postgres {
    fn drop(&mut self) {
        if !Command::new("kill")
            .arg("-INT")
            .arg(self.0.id().to_string())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
        {
            let _ = self.0.kill();
        }
        let _ = self.0.wait();
    }
}

pub(crate) struct Server(JoinHandle<()>);

impl Drop for Server {
    fn drop(&mut self) {
        self.0.abort();
    }
}

fn pg_binary(name: &str) -> PathBuf {
    std::env::var_os("MINT_TEST_POSTGRES_BIN")
        .map(PathBuf::from)
        .map_or_else(|| PathBuf::from(name), |bin| bin.join(name))
}

pub(crate) async fn isolated_database() -> Result<(Scratch, Postgres, PgPool)> {
    let mut nonce = [0; 8];
    OsRng.fill_bytes(&mut nonce);
    let directory = std::env::var_os("MINT_TEST_SCRATCH_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")))
        .join(format!(
            ".analysis-read-{}-{}",
            std::process::id(),
            hex::encode(nonce)
        ));
    std::fs::create_dir(&directory)?;
    let scratch = Scratch(directory);
    let data = scratch.0.join("data");
    let socket = scratch.0.join("socket");
    let work = scratch.0.join("work");
    std::fs::create_dir(&socket)?;
    std::fs::create_dir(&work)?;
    let mut init = Command::new(pg_binary("initdb"));
    init.arg("-D")
        .arg(&data)
        .args([
            "-U",
            "fixture",
            "-A",
            "trust",
            "--encoding=UTF8",
            "--locale=C",
            "--no-sync",
            "--no-instructions",
        ])
        .env("TMPDIR", &work);
    if let Some(share) = std::env::var_os("MINT_TEST_POSTGRES_SHARE") {
        init.arg("-L").arg(share);
    }
    let output = init
        .output()
        .context("starting isolated PostgreSQL initdb")?;
    ensure!(
        output.status.success(),
        "isolated initdb failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let mut postgres = Postgres(
        Command::new(pg_binary("postgres"))
            .arg("-D")
            .arg(&data)
            .arg("-k")
            .arg(&socket)
            .args([
                "-p",
                "5432",
                "-c",
                "listen_addresses=",
                "-c",
                "unix_socket_permissions=0700",
                "-c",
                "max_connections=12",
                "-c",
                "shared_buffers=16MB",
                "-c",
                "fsync=off",
                "-c",
                "synchronous_commit=off",
            ])
            .env("TMPDIR", &work)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .context("starting isolated PostgreSQL")?,
    );
    let options = sqlx::postgres::PgConnectOptions::new_without_pgpass()
        .host("localhost")
        .socket(&socket)
        .port(5432)
        .username("fixture")
        .password("")
        .ssl_mode(sqlx::postgres::PgSslMode::Disable)
        .database("postgres");
    let admin = timeout(Duration::from_secs(20), async {
        loop {
            if postgres.0.try_wait()?.is_some() {
                bail!("isolated PostgreSQL exited before readiness");
            }
            if let Ok(pool) = PgPoolOptions::new()
                .max_connections(2)
                .acquire_timeout(Duration::from_millis(300))
                .connect_with(options.clone())
                .await
            {
                break Ok::<_, anyhow::Error>(pool);
            }
            sleep(Duration::from_millis(50)).await;
        }
    })
    .await??;
    sqlx::raw_sql("CREATE DATABASE analysis_read_fixture TEMPLATE template0")
        .execute(&admin)
        .await?;
    admin.close().await;
    let pool = PgPoolOptions::new()
        .max_connections(8)
        .connect_with(options.database("analysis_read_fixture"))
        .await?;
    migrate(&pool).await?;
    Ok((scratch, postgres, pool))
}

async fn migrate(pool: &PgPool) -> Result<()> {
    mint_bootstrap::migrate(pool).await?;
    Ok(())
}

pub(crate) fn state(pool: PgPool, directory: &FsPath) -> State {
    State {
        db: pool,
        redis: redis::Client::open("redis://127.0.0.1:9/").unwrap(),
        media: Endpoint::from_static("http://127.0.0.1:9").connect_lazy(),
        music_dir: directory.join("indexed"),
        acquired_dir: Some(directory.join("acquired")),
        browser_origins: Arc::new(vec!["https://allowed.example".into()]),
        password_slots: Arc::new(Semaphore::new(1)),
        login_slots: Arc::new(Semaphore::new(1)),
        stream_slots: Arc::new(Semaphore::new(1)),
        artwork_slots: Arc::new(Semaphore::new(1)),
        dummy_hash: Arc::new(String::new()),
        browser_audio: true,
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

pub(crate) async fn serve(state: State) -> Result<(Server, u16)> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let server = Server(tokio::spawn(async move {
        axum::serve(listener, router(state)).await.unwrap();
    }));
    Ok((server, port))
}

async fn request(port: u16, method: &str, path: &str, token: Option<&str>) -> Result<(u16, Value)> {
    let authorization = token
        .map(|token| format!("Cookie: mint_session={token}\r\n"))
        .unwrap_or_default();
    request_with_headers(port, method, path, &authorization).await
}

async fn request_with_headers(
    port: u16,
    method: &str,
    path: &str,
    authorization: &str,
) -> Result<(u16, Value)> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await?;
    stream
        .write_all(
            format!(
                "{method} {path} HTTP/1.1\r\nHost: localhost\r\n{authorization}Connection: close\r\nContent-Length: 0\r\n\r\n"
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
    let headers = std::str::from_utf8(&response[..split])?;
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
    let body = if response.len() == split + 4 {
        Value::Null
    } else {
        serde_json::from_slice(&response[split + 4..]).context("HTTP JSON")?
    };
    Ok((status, body))
}

pub(crate) fn uuid(number: u128) -> Uuid {
    Uuid::from_u128(0x00000000000040008000000000000000 | number)
}

fn token(device: &str, secret: char) -> String {
    format!("analysis-{device}-{}", secret.to_string().repeat(43))
}

pub(crate) fn fixture(version: i32) -> Value {
    let corpus: Vec<Value> = serde_json::from_str(include_str!(
        "../../analysis-rs/tests/node-schema-corpus.json"
    ))
    .unwrap();
    let name = format!("v{version} baseline");
    let mut value = corpus
        .into_iter()
        .find(|case| case["name"] == name)
        .unwrap()["input"]
        .clone();
    value["durationSec"] = json!(203.5);
    value["integratedLufs"] = json!(-14.2);
    value["truePeakDbtp"] = json!(-1.5);
    value["energy"] = json!({"rms":0.2,"peak":0.8,"dynamicRangeDb":12.5,
        "PRIVATE_ENERGY":"PRIVATE_NESTED"});
    value["waveform"] = json!([0.0, 0.25, 1.0]);
    value["tempo"]["bpm"] = json!(123.0);
    value["tempo"]["confidence"] = json!(0.8);
    value["tempo"]["PRIVATE_TEMPO"] = json!("PRIVATE_NESTED");
    value["key"]["name"] = json!("C major");
    value["key"]["PRIVATE_KEY"] = json!("PRIVATE_NESTED");
    value["fingerprint"]["PRIVATE_PATH"] = json!("PRIVATE_FINGERPRINT");
    value["similarity"]["PRIVATE_WORKER"] = json!("PRIVATE_VECTOR");
    value["provenance"]["notes"] = json!(["PRIVATE_PROVENANCE"]);
    value["PRIVATE_ROOT"] = json!("PRIVATE_UNKNOWN");
    if version >= 2 {
        value["lraLu"] = json!(5.5);
        value["crestFactorDb"] = json!(8.5);
        value["shortTermMaxLufs"] = json!(-10.0);
        value["energy"]["spectralCentroidHz"] = json!(1000.0);
        value["energy"]["spectralRolloffHz"] = json!(2500.0);
        value["energy"]["spectralFlux"] = json!(0.25);
        value["energy"]["spectralFlatness"] = json!(0.3);
        value["energy"]["zeroCrossingRate"] = json!(0.1);
        value["tempo"]["timeSignature"] = json!("3/4");
        value["tempo"]["tempoStability"] = json!(0.7);
        value["key"]["camelot"] = json!("8A");
        value["key"]["scale"] = json!("major");
        value["structure"]["PRIVATE_STRUCTURE"] = json!("PRIVATE_NESTED");
        value["classification"]["genres"] = json!([{"name":"Rock","confidence":0.9,
            "subgenre":"PRIVATE_SUBGENRE","PRIVATE_GENRE":"PRIVATE_NESTED"}]);
        value["classification"]["moods"] =
            json!([{"name":"chill","confidence":0.7,"PRIVATE_MOOD":"PRIVATE_NESTED"}]);
        value["classification"]["voiceInstrumental"]["PRIVATE_VOCAL"] = json!("PRIVATE_NESTED");
    }
    if version == 3 {
        value["rhythm"]["PRIVATE_RHYTHM"] = json!("PRIVATE_NESTED");
        value["sections"] = json!([{"startSec":0,"endSec":30,"label":"A","energy":0.4,
            "loudnessDb":-18.0,"PRIVATE_SECTION":"PRIVATE_NESTED"}]);
        value["hook"] =
            json!({"startSec":40,"endSec":60,"confidence":0.6,"PRIVATE_HOOK":"PRIVATE_NESTED"});
        value["attributes"]["PRIVATE_ATTRIBUTES"] = json!("PRIVATE_NESTED");
        value["tags"] = json!([{"name":"House","kind":"genre","score":0.7,"source":"essentia",
            "PRIVATE_TAG":"PRIVATE_NESTED"}]);
        value["embedding"] = json!({"model":"PRIVATE_MODEL","dim":8,"encoding":"f16le-base64",
            "vector":"AAAAAAAAAAAAAAAAAAAAAA=="});
        value["chromaprint"] =
            json!({"algorithm":2,"durationSec":30,"fingerprint":"PRIVATEFINGERPRINT"});
    }
    value
}

async fn set_result(
    pool: &PgPool,
    track: Uuid,
    version: i32,
    status: &str,
    text: Option<String>,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO track_analysis(track_id,version,status,result,error,attempts) \
         VALUES($1,$2,$3,$4::text::jsonb,'PRIVATE_INTERNAL_ERROR',42) \
         ON CONFLICT(track_id) DO UPDATE SET version=$2,status=$3,result=$4::text::jsonb,\
         error='PRIVATE_INTERNAL_ERROR',attempts=42",
    )
    .bind(track)
    .bind(version)
    .bind(status)
    .bind(text)
    .execute(pool)
    .await?;
    Ok(())
}

async fn case(
    pool: &PgPool,
    port: u16,
    token: &str,
    version: i32,
    status: &str,
    stored: Option<Value>,
) -> Result<Value> {
    set_result(
        pool,
        uuid(2),
        version,
        status,
        stored.as_ref().map(Value::to_string),
    )
    .await?;
    let path = format!("/api/player/analysis/{}", uuid(2));
    let (http, actual) = request(port, "GET", &path, Some(token)).await?;
    ensure!(http == 200, "analysis read returned {http}");
    ensure!(
        !actual.to_string().contains("PRIVATE"),
        "consumer data leaked"
    );
    Ok(actual)
}

#[tokio::test]
async fn browser_analysis_real_http_and_postgres() -> Result<()> {
    let (scratch, _postgres, pool) = isolated_database().await?;
    let device = "11111111-1111-4111-8111-111111111111";
    let admin_device = "22222222-2222-4222-8222-222222222222";
    let wrong_device = "33333333-3333-4333-8333-333333333333";
    let user_token = token(device, 'A');
    let admin_token = token(admin_device, 'B');
    let wrong_token = token(wrong_device, 'C');
    let blocked_token = token(device, 'D');
    for (user, email, role) in [
        (uuid(1), "user@example.test", "user"),
        (uuid(11), "admin@example.test", "admin"),
    ] {
        sqlx::query("INSERT INTO users(id,email,name,password_hash,status,role) VALUES($1,$2,'Fixture','unused','active',$3::text::role)")
            .bind(user).bind(email).bind(role).execute(&pool).await?;
    }
    for (user, token, bound_device) in [
        (uuid(1), &user_token, device),
        (uuid(11), &admin_token, admin_device),
        (uuid(1), &wrong_token, device),
        (uuid(1), &blocked_token, device),
    ] {
        sqlx::query("INSERT INTO sessions(id,user_id,expires_at,user_agent) VALUES($1,$2,now()+interval '1 hour',$3)")
            .bind(hash(token)).bind(user).bind(format!("native:{bound_device}:fixture")).execute(&pool).await?;
    }
    let browser_cookie = "Cookie: mint_session=browser-analysis-fixture\r\n";
    sqlx::query("INSERT INTO sessions(id,user_id,expires_at,user_agent) VALUES($1,$2,now()+interval '1 hour','web')")
        .bind(hash("browser-analysis-fixture")).bind(uuid(1)).execute(&pool).await?;
    let root = scratch.0.join("indexed");
    let acquired = scratch.0.join("acquired");
    for (track, key, existing, selected, stage) in [
        (
            uuid(2),
            Some("mint-fs:album/track.flac".to_owned()),
            Some(root.join("album/track.flac")),
            None,
            "ready",
        ),
        (
            uuid(3),
            None,
            None,
            Some(acquired.join("song.MP3")),
            "analyzing",
        ),
        (
            uuid(4),
            Some("mint-fs:album/other.flac".to_owned()),
            Some(root.join("album/other.flac")),
            Some(scratch.0.join("outside.mp3")),
            "ready",
        ),
        (
            uuid(5),
            None,
            None,
            Some(acquired.join("queued.mp3")),
            "queued",
        ),
    ] {
        sqlx::query("INSERT INTO tracks(id,title,artist,existing_library_key,existing_file_path,file_path,stage) VALUES($1,'Synthetic','Fixture',$2,$3,$4,$5::text::stage)")
            .bind(track).bind(key).bind(existing.map(|path| path.to_string_lossy().to_string()))
            .bind(selected.map(|path| path.to_string_lossy().to_string())).bind(stage).execute(&pool).await?;
    }
    let app_state = state(pool.clone(), &scratch.0);
    let (_server, port) = serve(app_state.clone()).await?;
    let path = format!("/api/player/analysis/{}", uuid(2));
    let browser = &path;
    assert_eq!(request(port, "GET", &path, None).await?.0, 401);
    assert_eq!(
        request(
            port,
            "GET",
            "/api/player/analysis/not-a-uuid",
            Some(&user_token)
        )
        .await?
        .0,
        400
    );
    assert_eq!(
        request(port, "GET", "/api/player/analysis/x%5Cy", Some(&user_token))
            .await?
            .0,
        400
    );
    assert_eq!(
        request(port, "GET", &path, Some(&user_token)).await?.1,
        json!({"status":"missing","version":null,"upgrading":false,"result":null})
    );
    assert_eq!(
        request_with_headers(port, "GET", browser, browser_cookie).await?,
        (
            200,
            json!({"status":"missing","version":null,"upgrading":false,"result":null})
        )
    );
    assert_eq!(
        request_with_headers(
            port,
            "GET",
            "/api/player/analysis/not-a-uuid",
            browser_cookie
        )
        .await?
        .0,
        400
    );
    assert_eq!(
        request_with_headers(
            port,
            "GET",
            &format!("/api/player/analysis/{}", uuid(5)),
            browser_cookie
        )
        .await?
        .0,
        404
    );
    assert_eq!(
        request(
            port,
            "GET",
            &format!("/api/player/analysis/{}", uuid(3)),
            Some(&user_token)
        )
        .await?
        .0,
        200
    );
    for track in [uuid(4), uuid(5), uuid(999)] {
        assert_eq!(
            request(
                port,
                "GET",
                &format!("/api/player/analysis/{track}"),
                Some(&user_token)
            )
            .await?
            .0,
            404
        );
    }
    let mut no_acquired = app_state;
    no_acquired.acquired_dir = None;
    let (_without_acquired, no_acquired_port) = serve(no_acquired).await?;
    assert_eq!(
        request(
            no_acquired_port,
            "GET",
            &format!("/api/player/analysis/{}", uuid(3)),
            Some(&user_token)
        )
        .await?
        .0,
        404
    );
    for selected in [
        format!("{}/../indexed/song.mp3", acquired.display()),
        acquired.join("bad.txt").to_string_lossy().to_string(),
        root.join("album/mismatch.flac")
            .to_string_lossy()
            .to_string(),
        format!("{}/bad\\path.mp3", acquired.display()),
        format!("{}/{}", acquired.display(), "x".repeat(4100)),
        String::new(),
    ] {
        sqlx::query("UPDATE tracks SET file_path=$1 WHERE id=$2")
            .bind(selected)
            .bind(uuid(2))
            .execute(&pool)
            .await?;
        assert_eq!(request(port, "GET", &path, Some(&user_token)).await?.0, 404);
    }
    sqlx::query("UPDATE tracks SET file_path=$1 WHERE id=$2")
        .bind(acquired.join("selected.flac").to_string_lossy().to_string())
        .bind(uuid(2))
        .execute(&pool)
        .await?;
    assert_eq!(request(port, "GET", &path, Some(&user_token)).await?.0, 200);
    assert_eq!(
        request(no_acquired_port, "GET", &path, Some(&user_token))
            .await?
            .0,
        404
    );
    sqlx::query("UPDATE tracks SET file_path=NULL WHERE id=$1")
        .bind(uuid(2))
        .execute(&pool)
        .await?;

    let v1 = fixture(1);
    let v2 = fixture(2);
    let v1_response = case(&pool, port, &user_token, 1, "complete", Some(v1.clone())).await?;
    assert_eq!(v1_response["result"]["durationSec"], 203.5);
    assert!(v1_response["result"].get("lraLu").is_none());
    let (status, browser_v1) = request_with_headers(port, "GET", browser, browser_cookie).await?;
    assert_eq!(status, 200);
    assert_eq!(browser_v1["result"]["version"], 1);
    assert!(!browser_v1.to_string().contains("PRIVATE"));
    let v2_response = case(&pool, port, &user_token, 2, "complete", Some(v2.clone())).await?;
    assert!(v2_response["result"].get("energy").is_none());
    assert_eq!(
        v2_response["result"]["classification"]["genres"][0],
        json!({"name":"Rock","confidence":0.9})
    );
    assert!(v2_response["result"]["classification"]
        .get("voiceInstrumental")
        .is_some());
    assert!(v2_response["result"]["tempo"]
        .get("timeSignature")
        .is_some());
    assert!(v2_response["result"]["key"]["camelot"] == "8A");
    assert!(v2_response["result"].get("shortTermMaxLufs").is_none());
    let (status, browser_v2) = request_with_headers(port, "GET", browser, browser_cookie).await?;
    assert_eq!(status, 200);
    assert_eq!(browser_v2["result"]["version"], 2);
    assert_eq!(browser_v2["result"]["key"]["camelot"], "8A");
    assert!(browser_v2["result"]["classification"]["voiceInstrumental"].is_object());
    assert!(!browser_v2.to_string().contains("PRIVATE"));
    for field in ["fingerprint", "similarity", "provenance", "energy"] {
        assert!(browser_v2["result"].get(field).is_none());
    }
    let v3_response = case(&pool, port, &user_token, 3, "complete", Some(fixture(3))).await?;
    assert_eq!(v3_response["result"]["version"], 3);
    assert_eq!(v3_response["result"]["sections"][0]["label"], "A");
    for field in ["embedding", "chromaprint", "tags"] {
        assert!(v3_response["result"].get(field).is_none());
    }
    let (status, browser_v3) = request_with_headers(port, "GET", browser, browser_cookie).await?;
    assert_eq!(status, 200);
    assert_eq!(browser_v3["result"]["hook"]["startSec"], 40);
    assert!(browser_v3["result"]["rhythm"]["beats"].is_array());
    assert!(!browser_v3.to_string().contains("PRIVATE"));
    for field in ["embedding", "chromaprint", "tags", "fingerprint"] {
        assert!(browser_v3["result"].get(field).is_none());
    }
    case(&pool, port, &user_token, 2, "complete", Some(v2.clone())).await?;
    for field in [
        "fingerprint",
        "similarity",
        "provenance",
        "error",
        "attempts",
        "workerId",
        "filePath",
    ] {
        assert!(v2_response["result"].get(field).is_none());
    }
    let admin = request(port, "GET", &path, Some(&admin_token)).await?;
    assert_eq!(admin, (200, v2_response.clone()));
    assert_eq!(
        request(port, "POST", &path, Some(&admin_token)).await?.0,
        403
    );
    assert_eq!(
        request(port, "GET", &path, Some(&user_token)).await?.1,
        v2_response
    );
    sqlx::query("DELETE FROM sessions WHERE id=$1")
        .bind(hash("browser-analysis-fixture"))
        .execute(&pool)
        .await?;
    assert_eq!(
        request_with_headers(port, "GET", browser, browser_cookie)
            .await?
            .0,
        401
    );
    let completed_old = case(&pool, port, &user_token, 2, "complete", Some(v1.clone())).await?;
    assert_eq!(completed_old["version"], 1);
    assert_eq!(completed_old["upgrading"], false);
    for status in ["pending", "running"] {
        let old = case(&pool, port, &user_token, 2, status, Some(v1.clone())).await?;
        assert_eq!(
            (old["version"].clone(), old["upgrading"].clone()),
            (json!(1), json!(true))
        );
        let previous = case(&pool, port, &user_token, 2, status, Some(v2.clone())).await?;
        assert_eq!(previous["upgrading"], true);
        let current = case(&pool, port, &user_token, 3, status, Some(fixture(3))).await?;
        assert_eq!(current["upgrading"], false);
        let empty = case(&pool, port, &user_token, 2, status, None).await?;
        assert!(empty["result"].is_null());
    }
    for status in ["failed", "cancelled"] {
        let failed = case(&pool, port, &user_token, 2, status, Some(v1.clone())).await?;
        assert!(failed["result"].is_null());
        assert_eq!(failed["version"], 2);
    }
    for version in [0, -1] {
        let old = case(
            &pool,
            port,
            &user_token,
            version,
            "complete",
            Some(v1.clone()),
        )
        .await?;
        assert_eq!(
            old,
            json!({"status":"missing","version":null,"upgrading":false,"result":null})
        );
    }
    let mut future = v2.clone();
    future["version"] = json!(3);
    let invalid = case(&pool, port, &user_token, 3, "complete", Some(future)).await?;
    assert_eq!(invalid["version"], 3);
    assert!(invalid["result"].is_null());
    for bad in [json!({"version":2}), {
        let mut bad = v2.clone();
        bad["energy"]["rms"] = json!(-1);
        bad
    }] {
        assert!(
            case(&pool, port, &user_token, 2, "complete", Some(bad),).await?["result"].is_null()
        );
    }
    let mut defaulted = v2.clone();
    defaulted.as_object_mut().unwrap().remove("lraLu");
    defaulted.as_object_mut().unwrap().remove("crestFactorDb");
    defaulted["energy"]
        .as_object_mut()
        .unwrap()
        .remove("spectralFlux");
    let defaults = case(&pool, port, &user_token, 2, "complete", Some(defaulted)).await?;
    assert!(defaults["result"]["lraLu"].is_null() && defaults["result"]["crestFactorDb"].is_null());
    assert!(defaults["result"].get("energy").is_none());
    for (field, maximum) in [("key", 20), ("provenance", 300), ("genre", 60)] {
        for count in [maximum, maximum + 1] {
            let mut input = v2.clone();
            match field {
                "key" => input["key"]["name"] = json!("🎵".repeat(count)),
                "provenance" => input["provenance"]["notes"] = json!(["🎵".repeat(count)]),
                _ => input["classification"]["genres"][0]["subgenre"] = json!("🎵".repeat(count)),
            }
            let response = case(&pool, port, &user_token, 2, "complete", Some(input)).await?;
            assert_eq!(response["result"].is_null(), count > maximum);
        }
    }

    let oversized = v2.to_string().replacen(
        '{',
        &format!(
            r#"{{"padding":"{}","#,
            "x".repeat(MAX_RESULT_BYTES as usize + 1)
        ),
        1,
    );
    set_result(&pool, uuid(2), 2, "complete", Some(oversized)).await?;
    assert_eq!(
        request(port, "GET", &path, Some(&user_token)).await?.1,
        json!({"status":"complete","version":2,"upgrading":false,"result":null})
    );
    let deep = format!("{}0{}", "[".repeat(130), "]".repeat(130));
    let raw = v2
        .to_string()
        .replacen('{', &format!(r#"{{"unknown":{deep},"#), 1);
    set_result(&pool, uuid(2), 2, "complete", Some(raw)).await?;
    assert!(request(port, "GET", &path, Some(&user_token)).await?.1["result"].is_null());
    let bounded = format!("{}0{}", "[".repeat(100), "]".repeat(100));
    let raw = v2
        .to_string()
        .replacen('{', &format!(r#"{{"unknown":{bounded},"#), 1);
    set_result(&pool, uuid(2), 2, "complete", Some(raw)).await?;
    assert!(request(port, "GET", &path, Some(&user_token)).await?.1["result"].is_object());
    sqlx::raw_sql("ALTER TABLE track_analysis RENAME TO hidden_analysis")
        .execute(&pool)
        .await?;
    let failed = request(port, "GET", &path, Some(&user_token)).await?;
    assert_eq!(
        failed,
        (503, json!({"error":"Track analysis is unavailable."}))
    );
    sqlx::raw_sql("ALTER TABLE hidden_analysis RENAME TO track_analysis")
        .execute(&pool)
        .await?;

    let mut lock = pool.begin().await?;
    sqlx::raw_sql("LOCK TABLE track_analysis IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *lock)
        .await?;
    let path_copy = path.clone();
    let blocked_copy = blocked_token.clone();
    let pending =
        tokio::spawn(async move { request(port, "GET", &path_copy, Some(&blocked_copy)).await });
    sleep(Duration::from_millis(250)).await;
    ensure!(!pending.is_finished(), "analysis read was not blocked");
    sqlx::query("DELETE FROM sessions WHERE id=$1")
        .bind(hash(&blocked_token))
        .execute(&pool)
        .await?;
    lock.rollback().await?;
    assert_eq!(pending.await??.0, 401);
    sqlx::query("UPDATE users SET status='disabled' WHERE id=$1")
        .bind(uuid(1))
        .execute(&pool)
        .await?;
    assert_eq!(request(port, "GET", &path, Some(&user_token)).await?.0, 401);
    pool.close().await;
    Ok(())
}
