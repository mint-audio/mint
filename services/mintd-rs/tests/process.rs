use std::{
    fs,
    net::TcpListener,
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

struct AnalysisFixture(PathBuf);

impl AnalysisFixture {
    fn new() -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join(format!(".startup-fixture-{}-{nonce}", std::process::id()));
        fs::create_dir(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        Self(path)
    }

    fn configure(&self, command: &mut Command) {
        command
            .env("MEDIA_GRPC_URL", "http://127.0.0.1:1")
            .env("EXISTING_MUSIC_DIR", "/fixture-original")
            .env("ANALYSIS_CACHE_DIR", &self.0)
            .env("FFMPEG_PATH", "/bin/true")
            .env("FFPROBE_PATH", "/bin/true");
    }
}

impl Drop for AnalysisFixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn acquisition_requires_index_and_explicit_authorized_source_without_leaks() {
    let command = |roles: &str| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_mintd-rs"));
        command
            .env_clear()
            .env("MINTD_ROLES", roles)
            .env("MINT_DATABASE_URL", "postgres://fixture@127.0.0.1/mint")
            .env("REDIS_URL", "redis://127.0.0.1/")
            .env("MEDIA_GRPC_URL", "http://127.0.0.1:1")
            .env("EXISTING_MUSIC_DIR", "/fixture-original")
            .env("MUSIC_DIR", "/fixture-acquired")
            .env("FFMPEG_PATH", "/bin/true")
            .env("FFPROBE_PATH", "/bin/true");
        command
    };
    let output = command("acquisition").output().unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("acquisition requires the index role"));
    let roles = "index,acquisition";
    let output = command(roles).output().unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("MINT_ACQUISITION_SOURCE"));
    for (source, authorized) in [("none", "true"), ("lidarr", "false"), ("lidarr", "TRUE")] {
        let output = command(roles)
            .env("MINT_ACQUISITION_SOURCE", source)
            .env("MINT_ACQUISITION_AUTHORIZED", authorized)
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("explicitly authorized"));
    }
    let fixture = AnalysisFixture::new();
    let plugins = fixture.0.join("plugins.json");
    fs::write(
        &plugins,
        r#"[{"id":"songs","name":"Songs","url":"http://127.0.0.1:1","token":"private-token","does":["download"]}]"#,
    )
    .unwrap();
    for (scratch, message) in [
        (None, "MINT_ACQUISITION_SCRATCH_DIR is required"),
        (
            Some("/fixture-acquired/scratch"),
            "scratch must be separate from acquired and original media",
        ),
    ] {
        let mut native = command(roles);
        native
            .env("MINT_ACQUISITION_SOURCE", "native")
            .env("MINT_ACQUISITION_AUTHORIZED", "true")
            .env("MINT_LOCAL_PLUGINS", &plugins);
        if let Some(scratch) = scratch {
            native.env("MINT_ACQUISITION_SCRATCH_DIR", scratch);
        }
        let output = native.output().unwrap();
        assert!(!output.status.success());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(message));
        assert!(!stderr.contains("can't be requested"));
        assert!(!stderr.contains("private-token"));
    }
    let output = command(roles)
        .env("MINT_ACQUISITION_SOURCE", "lidarr")
        .env("MINT_ACQUISITION_AUTHORIZED", "true")
        .env(
            "MINT_ACQUISITION_LIDARR_URL",
            "http://user:private-url-secret@127.0.0.1",
        )
        .env("MINT_ACQUISITION_LIDARR_API_KEY", "private-key-secret")
        .env("MINT_ACQUISITION_LIDARR_ROOT", "/fixture-source")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(stderr.contains("invalid authorized Lidarr configuration"));
    assert!(!stderr.contains("private-url-secret"));
    assert!(!stderr.contains("private-key-secret"));
}

#[test]
fn imports_without_a_plugin_are_off_and_say_so_once() {
    let fixture = AnalysisFixture::new();
    let broken = fixture.0.join("plugins.json");
    fs::write(&broken, "private-token").unwrap();
    // One with music of its own can still supply imported lists.
    let catalog = fixture.0.join("catalog.json");
    fs::write(&catalog, r#"[{"id":"songs","name":"Songs","url":"http://127.0.0.1:1","token":"private-token","does":["catalog"]}]"#).unwrap();
    for (list, said) in [(None, 1), (Some(&broken), 1), (Some(&catalog), 0)] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_mintd-rs"));
        command.env_clear();
        fixture.configure(&mut command);
        if let Some(list) = list {
            command.env("MINT_LOCAL_PLUGINS", list);
        }
        // Acquisition would ask for its scratch directory; the database is the next to be missed.
        let output = command
            .env("MINTD_ROLES", "index,acquisition")
            .env("MINT_DATABASE_URL", "not-a-database")
            .env("REDIS_URL", "redis://127.0.0.1:1/")
            .env("MINT_ACQUISITION_SOURCE", "native")
            .env("MINT_ACQUISITION_AUTHORIZED", "true")
            .output()
            .unwrap();
        assert!(!output.status.success());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(stderr.matches("songs can't be requested").count(), said, "{stderr}");
        assert!(!stderr.contains("MINT_ACQUISITION"), "{stderr}");
        assert_eq!(stderr.contains("Mint runs without plugins"), list == Some(&broken));
        assert!(!stderr.contains("private-token"));
    }
}

#[test]
fn an_old_stats_role_is_left_out() {
    let output = Command::new(env!("CARGO_BIN_EXE_mintd-rs"))
        .env_clear()
        .env("MINTD_ROLES", "stats,catalog")
        .env("MINT_DATABASE_URL", "postgres://one:secret@localhost/mint")
        .env(
            "CATALOG_DATABASE_URL",
            "postgres://two:secret@localhost/mint",
        )
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("The role stats is no longer part of Mint"), "{stderr}");
    assert!(stderr.contains("distinct databases"), "{stderr}");
    assert!(!stderr.contains("secret"), "{stderr}");
}

#[test]
fn invalid_dependency_fails_without_exposing_credentials() {
    let output = Command::new(env!("CARGO_BIN_EXE_mintd-rs"))
        .env_clear()
        .env("MINTD_ROLES", "catalog")
        .env(
            "MINT_DATABASE_URL",
            "postgres://user:mint-secret@127.0.0.1:1/mint",
        )
        .env("CATALOG_LISTEN", "127.0.0.1:0")
        .env("CATALOG_DATABASE_URL", "secret-must-not-leak")
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("invalid catalog database configuration"));
    assert!(!stderr.contains("secret-must-not-leak"));
    assert!(!stderr.contains("mint-secret"));
}

#[test]
fn listener_conflict_fails_without_opening_other_listeners() {
    let occupied = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = occupied.local_addr().unwrap().to_string();
    let other = TcpListener::bind("127.0.0.1:0").unwrap();
    let other_address = other.local_addr().unwrap();
    drop(other);
    let fixture = AnalysisFixture::new();
    let mut command = Command::new(env!("CARGO_BIN_EXE_mintd-rs"));
    command.env_clear();
    fixture.configure(&mut command);
    let output = command
        .env("MINTD_ROLES", "api,catalog")
        .env("MINT_DATABASE_URL", "postgres://fixture@127.0.0.1:1/mint")
        .env("REDIS_URL", "redis://127.0.0.1:1/")
        .env("PUBLIC_ORIGIN", "http://localhost")
        .env("API_LISTEN", other_address.to_string())
        .env("CATALOG_LISTEN", address)
        .env(
            "CATALOG_DATABASE_URL",
            "postgres://unused@127.0.0.1:1/catalog",
        )
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("listener bind failed"));
    assert!(TcpListener::bind(other_address).is_ok());
}

#[test]
fn worker_and_demand_reject_incomplete_configuration_without_leaking_secrets() {
    for (name, value) in [
        ("CATALOG_MUSICBRAINZ_ARTIST_WORKER", "true"),
        ("MUSICBRAINZ_ENABLED", "true"),
        ("CATALOG_RS_DEMAND_ENABLED", "true"),
        ("YTMUSIC_ENABLED", "true"),
        ("CATALOG_RS_DEMAND_ENABLED", "not-a-boolean"),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_mintd-rs"))
            .env_clear()
            .env("MINTD_ROLES", "catalog")
            .env(name, value)
            .env("CATALOG_DEMAND_TOKEN", "secret-token-must-not-be-logged")
            .output()
            .unwrap();
        assert!(!output.status.success());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!stderr.contains("secret-token-must-not-be-logged"));
    }
}

#[test]
fn malformed_worker_and_tokens_do_not_leak_configuration() {
    let output = Command::new(env!("CARGO_BIN_EXE_mintd-rs"))
        .env_clear()
        .env("MINTD_ROLES", "catalog")
        .env("CATALOG_LISTEN", "127.0.0.1:0")
        .env(
            "CATALOG_DATABASE_URL",
            "postgres://user:db-secret@127.0.0.1:1/catalog",
        )
        .env("CATALOG_MUSICBRAINZ_ARTIST_WORKER", "true")
        .env("MUSICBRAINZ_ENABLED", "true")
        .env(
            "MUSICBRAINZ_CONTACT",
            "https://user:contact-secret@example.org",
        )
        .env("MAX_ENTITIES", "1000")
        .env("SOURCE_INTERVAL_OVERRIDES", "musicbrainz=1")
        .env("PUBLIC_SOURCES", "")
        .env("YTMUSIC_ENABLED", "false")
        .env(
            "CATALOG_DEMAND_TOKEN",
            "token-secret-not-for-logs-123456789",
        )
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    for secret in ["db-secret", "contact-secret", "token-secret"] {
        assert!(!stderr.contains(secret));
    }
}

#[test]
fn browser_queue_flag_is_validated_before_startup() {
    for (role, flag, expected) in [
        (
            "api",
            "TRUE",
            "MINT_API_BROWSER_QUEUE must be true or false",
        ),
        ("api", "1", "MINT_API_BROWSER_QUEUE must be true or false"),
        (
            "index",
            "true",
            "MINT_API_BROWSER_QUEUE requires the api role",
        ),
        ("index", "false", "MINT_DATABASE_URL"),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_mintd-rs"))
            .env_clear()
            .env("MINTD_ROLES", role)
            .env("MINT_API_BROWSER_QUEUE", flag)
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains(expected));
    }
}

#[cfg(unix)]
#[test]
fn sigterm_cancels_initialization_and_releases_listener() {
    use std::{
        process::{Child, Stdio},
        thread,
        time::{Duration, Instant},
    };
    struct Guard(Child);
    impl Drop for Guard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let fake_db = TcpListener::bind("127.0.0.1:0").unwrap();
    fake_db.set_nonblocking(true).unwrap();
    let reserved = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = reserved.local_addr().unwrap();
    drop(reserved);
    let fixture = AnalysisFixture::new();
    let mut command = Command::new(env!("CARGO_BIN_EXE_mintd-rs"));
    command
        .env_clear()
        .env("MINTD_ROLES", "catalog")
        .env("CATALOG_LISTEN", address.to_string())
        .env(
            "MINT_DATABASE_URL",
            format!("postgres://test@{}/mint", fake_db.local_addr().unwrap()),
        )
        .env(
            "CATALOG_DATABASE_URL",
            "postgres://test@127.0.0.1:1/catalog",
        )
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    fixture.configure(&mut command);
    let mut child = Guard(command.spawn().unwrap());
    let deadline = Instant::now() + Duration::from_secs(5);
    let _connection = loop {
        match fake_db.accept() {
            Ok((connection, _)) => break connection,
            Err(error)
                if error.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline =>
            {
                thread::sleep(Duration::from_millis(10))
            }
            Err(error) => panic!("database connection not established: {error}"),
        }
    };
    assert!(TcpListener::bind(address).is_err());
    assert!(Command::new("kill")
        .args(["-TERM", &child.0.id().to_string()])
        .status()
        .unwrap()
        .success());
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(status) = child.0.try_wait().unwrap() {
            assert!(status.success());
            break;
        }
        assert!(Instant::now() < deadline, "process did not stop");
        thread::sleep(Duration::from_millis(10));
    }
    assert!(TcpListener::bind(address).is_ok());
}

mod browser_queue {
    use anyhow::{ensure, Context, Result};
    use sqlx::{postgres::PgPoolOptions, PgPool};
    use std::{
        path::{Path, PathBuf},
        process::{Child, Command, Stdio},
        time::{Duration, SystemTime, UNIX_EPOCH},
    };
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpStream,
        time::{sleep, timeout},
    };
    use url::Url;

    const USER_A: &str = "10000000-0000-4000-8000-000000000001";
    const USER_B: &str = "10000000-0000-4000-8000-000000000002";
    const TRACK_A: &str = "20000000-0000-4000-8000-000000000001";
    const TRACK_B: &str = "20000000-0000-4000-8000-000000000002";
    const SMART: &str = "30000000-0000-4000-8000-000000000001";

    struct Process(Child);
    impl Drop for Process {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    struct Directory(PathBuf);
    impl Drop for Directory {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn test_url(input: &str) -> Result<Url> {
        let url = Url::parse(input).map_err(|_| anyhow::anyhow!("invalid test database URL"))?;
        let authority = input
            .split_once("://")
            .map(|(_, rest)| rest.split('/').next().unwrap_or(""))
            .and_then(|authority| authority.rsplit('@').next())
            .unwrap_or("");
        let (host, port) = authority.split_once(':').unwrap_or((authority, ""));
        let path = input
            .split_once("://")
            .and_then(|(_, rest)| rest.split_once('/'))
            .map(|(_, path)| path);
        ensure!(
            matches!(url.scheme(), "postgres" | "postgresql")
                && host == "127.0.0.1"
                && (port.is_empty() || port.bytes().all(|b| b.is_ascii_digit()))
                && url.host_str() == Some("127.0.0.1")
                && url.path() == "/mint_library_test"
                && path == Some("mint_library_test")
                && url.query().is_none()
                && url.fragment().is_none(),
            "test database URL must target the local disposable mint_library_test"
        );
        Ok(url)
    }

    async fn migrate(pool: &PgPool) -> Result<()> {
        mint_bootstrap::migrate(pool).await?;
        Ok(())
    }

    fn ports() -> Result<[u16; 4]> {
        let listeners: Vec<_> = (0..4)
            .map(|_| std::net::TcpListener::bind("127.0.0.1:0"))
            .collect::<std::io::Result<_>>()?;
        Ok([
            listeners[0].local_addr()?.port(),
            listeners[1].local_addr()?.port(),
            listeners[2].local_addr()?.port(),
            listeners[3].local_addr()?.port(),
        ])
    }

    fn command(binary: &str, dir: &Path) -> Command {
        let mut command = Command::new(binary);
        command.env_clear().env("TMPDIR", dir);
        if let Some(path) = std::env::var_os("LD_LIBRARY_PATH") {
            command.env("LD_LIBRARY_PATH", path);
        }
        command.stdout(Stdio::null()).stderr(Stdio::null());
        command
    }

    async fn ready(process: &mut Process, port: u16) -> Result<()> {
        timeout(Duration::from_secs(30), async {
            loop {
                ensure!(process.0.try_wait()?.is_none(), "test process exited");
                if TcpStream::connect(("127.0.0.1", port)).await.is_ok() {
                    return Ok(());
                }
                sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .context("test process did not start")?
    }

    struct Response {
        status: u16,
        headers: String,
        body: String,
    }

    async fn request(
        port: u16,
        method: &str,
        path: &str,
        headers: &str,
        body: &str,
    ) -> Result<Response> {
        let mut socket = TcpStream::connect(("127.0.0.1", port)).await?;
        socket
            .write_all(
                format!(
                    "{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nContent-Length: {}\r\n{headers}\r\n{body}",
                    body.len()
                )
                .as_bytes(),
            )
            .await?;
        let mut bytes = Vec::new();
        timeout(Duration::from_secs(30), socket.read_to_end(&mut bytes)).await??;
        let split = bytes
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .context("invalid HTTP response")?;
        let headers = String::from_utf8(bytes[..split].to_vec())?;
        let status = headers
            .split_whitespace()
            .nth(1)
            .context("missing status")?
            .parse()?;
        Ok(Response {
            status,
            headers: headers.to_ascii_lowercase(),
            body: String::from_utf8(bytes[split + 4..].to_vec())?,
        })
    }

    async fn json_field(pool: &PgPool, body: &str, path: &str) -> Result<String> {
        sqlx::query_scalar("SELECT $1::text::jsonb #>> string_to_array($2::text,'.')")
            .bind(body)
            .bind(path)
            .fetch_one(pool)
            .await
            .context("missing JSON field")
    }

    async fn session(pool: &PgPool, token: &str, user: &str, expiry: &str) -> Result<()> {
        sqlx::query("INSERT INTO sessions(id,user_id,expires_at,user_agent) VALUES(encode(sha256(convert_to($1,'UTF8')),'hex'),$2::text::uuid,now()+$3::text::interval,'browser')")
            .bind(token).bind(user).bind(expiry).execute(pool).await?;
        Ok(())
    }

    async fn revoke(pool: &PgPool, token: &str) -> Result<()> {
        sqlx::query("DELETE FROM sessions WHERE id=encode(sha256(convert_to($1,'UTF8')),'hex')")
            .bind(token)
            .execute(pool)
            .await?;
        Ok(())
    }

    async fn run(pool: &PgPool, url: &Url, nonce: u128) -> Result<()> {
        let dir = Directory(std::env::current_dir()?.join(format!(
            "browser-queue-fixture-{}-{nonce}",
            std::process::id()
        )));
        std::fs::create_dir(&dir.0)?;
        let indexed = dir.0.join("indexed");
        let acquired = dir.0.join("acquired");
        std::fs::create_dir(&indexed)?;
        std::fs::create_dir(&acquired)?;
        let password = "$argon2id$v=19$m=19456,t=2,p=1$FluA6vs3xpXTbc+fZwBSoQ$EW9n4W2xnKsPSpR/b8un2yQbDc4fT3pg2qsb5KhiX5Y";
        sqlx::query("INSERT INTO users(id,email,name,password_hash,status) VALUES
            ('10000000-0000-4000-8000-000000000001','queue-a@example.invalid','A',$1,'active'),
            ('10000000-0000-4000-8000-000000000002','queue-b@example.invalid','B',$1,'active'),
            ('10000000-0000-4000-8000-000000000003','disabled@example.invalid','Disabled',$1,'disabled')")
            .bind(password).execute(pool).await?;
        for (token, user, expiry) in [
            ("browser-a", USER_A, "1 hour"),
            ("browser-b", USER_B, "1 hour"),
            ("browser-race", USER_A, "1 hour"),
            ("browser-read", USER_A, "1 hour"),
            ("expired", USER_A, "-1 hour"),
            ("disabled", "10000000-0000-4000-8000-000000000003", "1 hour"),
        ] {
            session(pool, token, user, expiry).await?;
        }
        sqlx::query("INSERT INTO tracks(id,title,artist,album,year,stage,existing_library_key,existing_file_path,file_path) VALUES
            ('20000000-0000-4000-8000-000000000001','Alpha','Fixture','Album',2021,'ready','mint-fs:alpha.mp3',$1,NULL),
            ('20000000-0000-4000-8000-000000000002','Beta','Fixture','Album',2022,'ready',NULL,NULL,$2),
            ('20000000-0000-4000-8000-000000000003','Gamma','Fixture','Album',2018,'ready','mint-fs:gamma.mp3',$3,NULL),
            ('20000000-0000-4000-8000-000000000004','Unsafe','Fixture','Album',2023,'ready',NULL,NULL,$4)")
            .bind(indexed.join("alpha.mp3").to_string_lossy().to_string())
            .bind(acquired.join("beta.flac").to_string_lossy().to_string())
            .bind(indexed.join("gamma.mp3").to_string_lossy().to_string())
            .bind(dir.0.join("outside.mp3").to_string_lossy().to_string())
            .execute(pool).await?;
        sqlx::query("INSERT INTO music_collections(id,owner_id,title,rules) VALUES
            ('30000000-0000-4000-8000-000000000001','10000000-0000-4000-8000-000000000001','Smart','{\"title\":\"Beta\",\"order\":\"artist\",\"limit\":10}'::jsonb)")
            .execute(pool).await?;

        let [redis_port, media_port, off_port, on_port] = ports()?;
        let mut redis = Process(
            command(&std::env::var("API_TEST_REDIS_SERVER")?, &dir.0)
                .args([
                    "--bind",
                    "127.0.0.1",
                    "--port",
                    &redis_port.to_string(),
                    "--save",
                    "",
                    "--appendonly",
                    "no",
                    "--dir",
                ])
                .arg(&dir.0)
                .spawn()?,
        );
        let mut media = Process(
            command(&std::env::var("API_TEST_MEDIA")?, &dir.0)
                .env("MUSIC_DIR", &indexed)
                .env("MEDIA_ACQUIRED_DIR", &acquired)
                .env("MEDIA_GRPC_LISTEN", format!("127.0.0.1:{media_port}"))
                .spawn()?,
        );
        ready(&mut redis, redis_port).await?;
        ready(&mut media, media_port).await?;
        let start = |port: u16, enabled: bool| -> Result<Process> {
            let mut cmd = command(env!("CARGO_BIN_EXE_mintd-rs"), &dir.0);
            cmd.env("MINTD_ROLES", "api")
                .env("MINT_DATABASE_URL", url.as_str())
                .env("REDIS_URL", format!("redis://127.0.0.1:{redis_port}/"))
                .env("MEDIA_GRPC_URL", format!("http://127.0.0.1:{media_port}"))
                .env("EXISTING_MUSIC_DIR", &indexed)
                .env("MINT_API_ACQUIRED_DIR", &acquired)
                .env("PUBLIC_ORIGIN", "https://allowed.example")
                .env("ALLOWED_ORIGINS", "https://alternate.example/some/path")
                .env("NATIVE_WEB_ORIGINS", "https://native.example")
                .env("API_LISTEN", format!("127.0.0.1:{port}"));
            if enabled {
                cmd.env("MINT_API_BROWSER_QUEUE", "true");
            }
            Ok(Process(cmd.spawn()?))
        };
        let mut off = start(off_port, false)?;
        let mut on = start(on_port, true)?;
        ready(&mut off, off_port).await?;
        ready(&mut on, on_port).await?;

        let path = "/api/player/queue";
        let open = r#"{"collection":{"kind":"library","filters":{"artist":"Fixture","minYear":2020}},"shuffle":false}"#;
        let cookie = "Cookie: mint_session=browser-a\r\n";
        let post = "Cookie: mint_session=browser-a\r\nOrigin: https://allowed.example\r\nContent-Type: application/json\r\n";
        ensure!(request(off_port, "POST", path, post, open).await?.status == 404);
        ensure!(
            request(
                off_port,
                "GET",
                "/api/player/queue/10000000-0000-4000-8000-000000000001",
                cookie,
                ""
            )
            .await?
            .status
                == 404
        );
        for headers in [
            "",
            "Cookie: mint_session=missing\r\n",
            "Cookie: mint_session=expired\r\n",
            "Cookie: mint_session=disabled\r\n",
            "Cookie: mint_session=browser-a; mint_session=browser-b\r\n",
        ] {
            ensure!(request(on_port, "POST", path, headers, open).await?.status == 401);
        }
        for origin in [
            "",
            "Origin: https://evil.example\r\n",
            "Origin: https://native.example\r\n",
            "Origin: https://allowed.example\r\nOrigin: https://evil.example\r\n",
        ] {
            let headers = format!("{cookie}{origin}Content-Type: application/json\r\n");
            ensure!(request(on_port, "POST", path, &headers, open).await?.status == 403);
        }

        let bearer = "Authorization: Bearer retired-client-token\r\n";
        let browser_bearer = format!(
            "{bearer}Origin: https://allowed.example\r\nContent-Type: application/json\r\n"
        );
        ensure!(
            request(on_port, "POST", path, &browser_bearer, open)
                .await?
                .status
                == 401
        );
        let alternate = "Cookie: mint_session=browser-a\r\nOrigin: https://alternate.example\r\nContent-Type: application/json\r\n";
        let opened = request(on_port, "POST", path, alternate, open).await?;
        ensure!(
            opened.status == 200 && opened.headers.contains("cache-control: private, no-store")
        );
        ensure!(json_field(pool, &opened.body, "context.total").await? == "2");
        ensure!(json_field(pool, &opened.body, "context.revision").await? == "1");
        ensure!(json_field(pool, &opened.body, "items.0.id").await? == TRACK_A);
        ensure!(json_field(pool, &opened.body, "items.1.id").await? == TRACK_B);
        let id = json_field(pool, &opened.body, "context.id").await?;
        let current = json_field(pool, &opened.body, "items.0.queueId").await?;
        let queue_path = format!("{path}/{id}");
        let page = request(
            on_port,
            "GET",
            &format!("{queue_path}?position=1"),
            cookie,
            "",
        )
        .await?;
        ensure!(
            page.status == 200 && json_field(pool, &page.body, "context.position").await? == "1"
        );
        ensure!(
            request(
                on_port,
                "GET",
                &queue_path,
                "Cookie: mint_session=browser-b\r\n",
                ""
            )
            .await?
            .status
                == 404
        );
        let edit = format!(
            r#"{{"revision":1,"currentId":"{current}","edit":{{"action":"append","trackIds":["{TRACK_B}"],"next":true}}}}"#
        );
        let other_post = "Cookie: mint_session=browser-b\r\nOrigin: https://allowed.example\r\nContent-Type: application/json\r\n";
        ensure!(
            request(on_port, "POST", &queue_path, other_post, &edit)
                .await?
                .status
                == 404
        );
        let edited = request(on_port, "POST", &queue_path, post, &edit).await?;
        ensure!(
            edited.status == 200
                && json_field(pool, &edited.body, "context.revision").await? == "2"
                && json_field(pool, &edited.body, "context.total").await? == "3"
        );
        ensure!(
            request(on_port, "POST", &queue_path, post, &edit)
                .await?
                .status
                == 409
        );

        let smart =
            format!(r#"{{"collection":{{"kind":"playlist","id":"{SMART}"}},"shuffle":false}}"#);
        let smart_page = request(on_port, "POST", path, post, &smart).await?;
        ensure!(
            smart_page.status == 200
                && json_field(pool, &smart_page.body, "context.total").await? == "1"
                && json_field(pool, &smart_page.body, "items.0.id").await? == TRACK_B
                && json_field(pool, &smart_page.body, "items.0.occurrenceId").await? == TRACK_B
        );
        let unsupported = r#"{"collection":{"kind":"spotify","id":"30000000-0000-4000-8000-000000000001"},"shuffle":false}"#;
        ensure!(
            request(on_port, "POST", path, post, unsupported)
                .await?
                .status
                == 400
        );

        let mut read_lock = pool.begin().await?;
        sqlx::query("LOCK TABLE tracks IN ACCESS EXCLUSIVE MODE")
            .execute(&mut *read_lock)
            .await?;
        let read_path = queue_path.clone();
        let pending = tokio::spawn(async move {
            request(
                on_port,
                "GET",
                &read_path,
                "Cookie: mint_session=browser-read\r\n",
                "",
            )
            .await
        });
        timeout(Duration::from_secs(8), async {
            loop {
                let waiting: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE datname=current_database() AND wait_event_type='Lock' AND query LIKE '%source_occurrence_id%')").fetch_one(pool).await?;
                if waiting { return Ok::<(), sqlx::Error>(()); }
                sleep(Duration::from_millis(25)).await;
            }
        }).await.context("browser page did not wait for track lock")??;
        revoke(pool, "browser-read").await?;
        read_lock.rollback().await?;
        ensure!(
            timeout(Duration::from_secs(8), pending).await???.status == 401,
            "revoked read returned data"
        );

        let mut queue_lock = pool.begin().await?;
        sqlx::query("SELECT id FROM playback_queues WHERE id=$1::text::uuid FOR UPDATE")
            .bind(&id)
            .fetch_one(&mut *queue_lock)
            .await?;
        let race_path = queue_path.clone();
        let clear =
            format!(r#"{{"revision":2,"currentId":"{current}","edit":{{"action":"clear"}}}}"#);
        let race_headers = "Cookie: mint_session=browser-race\r\nOrigin: https://allowed.example\r\nContent-Type: application/json\r\n";
        let race_body = clear.clone();
        let pending = tokio::spawn(async move {
            request(on_port, "POST", &race_path, race_headers, &race_body).await
        });
        timeout(Duration::from_secs(8), async {
            loop {
                let waiting: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE datname=current_database() AND wait_event_type='Lock' AND query LIKE '%FROM playback_queues%FOR UPDATE%')").fetch_one(pool).await?;
                if waiting { return Ok::<(), sqlx::Error>(()); }
                sleep(Duration::from_millis(25)).await;
            }
        }).await.context("browser edit did not wait for queue lock")??;
        let revoke_pool = pool.clone();
        let revoked = tokio::spawn(async move { revoke(&revoke_pool, "browser-race").await });
        sleep(Duration::from_millis(150)).await;
        ensure!(
            !revoked.is_finished(),
            "session revocation bypassed mutation guard"
        );
        queue_lock.rollback().await?;
        ensure!(timeout(Duration::from_secs(8), pending).await???.status == 200);
        timeout(Duration::from_secs(8), revoked).await???;
        ensure!(
            request(
                on_port,
                "GET",
                &queue_path,
                "Cookie: mint_session=browser-race\r\n",
                ""
            )
            .await?
            .status
                == 401
        );
        ensure!(
            request(on_port, "POST", &queue_path, race_headers, &clear)
                .await?
                .status
                == 401
        );
        let state: (i32, i32) =
            sqlx::query_as("SELECT revision,total FROM playback_queues WHERE id=$1::text::uuid")
                .bind(&id)
                .fetch_one(pool)
                .await?;
        ensure!(state == (3, 1));
        Ok(())
    }

    #[tokio::test]
    #[ignore = "requires disposable API_TEST_DATABASE_URL, API_TEST_REDIS_SERVER and API_TEST_MEDIA"]
    async fn supervisor_browser_queue_contract() -> Result<()> {
        let mut url = test_url(&std::env::var("API_TEST_DATABASE_URL")?)?;
        let admin = PgPoolOptions::new()
            .max_connections(1)
            .connect(url.as_str())
            .await
            .map_err(|_| anyhow::anyhow!("cannot connect to disposable test database"))?;
        let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let name = format!("mintd_browser_queue_{}_{nonce}", std::process::id());
        sqlx::query(&format!("CREATE DATABASE \"{name}\" TEMPLATE template0"))
            .execute(&admin)
            .await?;
        url.set_path(&name);
        let result = tokio::task::LocalSet::new()
            .run_until(async move {
                tokio::task::spawn_local(async move {
                    let pool = PgPoolOptions::new()
                        .max_connections(8)
                        .connect(url.as_str())
                        .await
                        .map_err(|_| {
                            anyhow::anyhow!("cannot connect to isolated fixture database")
                        })?;
                    let result = async {
                        migrate(&pool).await?;
                        run(&pool, &url, nonce).await
                    }
                    .await;
                    pool.close().await;
                    result
                })
                .await
            })
            .await;
        let cleanup = sqlx::query(&format!("DROP DATABASE \"{name}\" WITH (FORCE)"))
            .execute(&admin)
            .await;
        admin.close().await;
        cleanup.context("failed to drop isolated fixture database")?;
        result.context("fixture task failed")?
    }

    #[test]
    fn disposable_database_url_is_strictly_local() {
        for bad in [
            "postgres://u:p@localhost/mint_library_test",
            "postgres://u:p@127.1/mint_library_test",
            "postgres://u:p@127.0.0.1/mint_library_test_other",
            "postgres://u:p@127.0.0.1/mint_library_test?host=remote",
        ] {
            assert!(test_url(bad).is_err());
        }
        assert!(test_url("postgres://u:p@127.0.0.1/mint_library_test").is_ok());
    }
}
