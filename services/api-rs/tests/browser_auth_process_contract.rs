// Reuse the guarded loopback database, actual migrations, and process helpers.
include!("player_metadata.rs");

#[tokio::test]
#[ignore = "requires task-owned disposable PostgreSQL, Redis and media binaries"]
async fn browser_auth_production_process_contract() -> Result<()> {
    let mut url = database_url(&std::env::var("API_TEST_DATABASE_URL")?)?;
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .connect(url.as_str())
        .await?;
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let db = format!("mint_browser_auth_process_{}_{}", std::process::id(), nonce);
    sqlx::query(&format!("CREATE DATABASE \"{db}\" TEMPLATE template0"))
        .execute(&admin)
        .await?;
    let result: Result<()> = async {
        url.set_path(&db);
        let pool = PgPoolOptions::new().max_connections(4).connect(url.as_str()).await?;
        migrate(&pool).await?;
        let salt = SaltString::encode_b64(b"browser-process-fixture")
            .map_err(|_| anyhow::anyhow!("invalid fixture salt"))?;
        let password = Argon2::default().hash_password(b"correct password", &salt)
            .map_err(|_| anyhow::anyhow!("fixture password hashing failed"))?.to_string();
        sqlx::query("INSERT INTO users(id,email,name,password_hash,status,role) VALUES($1,'user@example.com','Test',$2,'active','user')")
            .bind(uuid::Uuid::from_u128(1)).bind(password).execute(&pool).await?;
        let fixture = Fixture(std::env::current_dir()?.join(format!("browser-auth-process-{}-{nonce}", std::process::id())));
        std::fs::create_dir(&fixture.0)?;

        // Keep all selected ports reserved until their corresponding process starts.
        let mut reserved = Vec::new();
        for _ in 0..5 { reserved.push(Some(std::net::TcpListener::bind("127.0.0.1:0")?)); }
        let ports: Vec<u16> = reserved.iter().map(|s| s.as_ref().unwrap().local_addr().unwrap().port()).collect();
        let (redis_port, media_port, off_port, on_port, policy_port) = (ports[0],ports[1],ports[2],ports[3],ports[4]);
        drop(reserved[0].take());
        let mut redis = Process(Command::new(std::env::var("API_TEST_REDIS_SERVER")?)
            .args(["--bind","127.0.0.1","--port",&redis_port.to_string(),"--save","","--appendonly","no","--daemonize","no"])
            .stdout(Stdio::null()).stderr(Stdio::null()).spawn()?);
        let redis_client = redis::Client::open(format!("redis://127.0.0.1:{redis_port}/"))?;
        timeout(Duration::from_secs(15), async {
            loop {
                if redis.0.try_wait()?.is_some() { anyhow::bail!("private Redis exited"); }
                if let Ok(mut conn) = redis_client.get_multiplexed_async_connection().await {
                    let info: String = redis::cmd("INFO").arg("server").query_async(&mut conn).await?;
                    ensure!(info.lines().any(|line| line.trim() == format!("process_id:{}", redis.0.id())), "Redis port belongs to another process");
                    break Ok::<_, anyhow::Error>(());
                }
                sleep(Duration::from_millis(50)).await;
            }
        }).await??;
        drop(reserved[1].take());
        let mut media = Process(Command::new(std::env::var("API_TEST_MEDIA")?)
            .env("MUSIC_DIR",&fixture.0).env("MEDIA_GRPC_LISTEN",format!("127.0.0.1:{media_port}"))
            .stdout(Stdio::null()).stderr(Stdio::null()).spawn()?);
        ready(media_port).await?;
        ensure!(media.0.try_wait()?.is_none(), "private media exited");

        let start = |port: u16, enabled: bool, policies: bool| -> Result<Process> {
            let mut command = Command::new(env!("CARGO_BIN_EXE_mint-native-api"));
            command.env("DATABASE_URL",url.as_str())
                .env("REDIS_URL",format!("redis://127.0.0.1:{redis_port}/"))
                .env("MEDIA_GRPC_URL",format!("http://127.0.0.1:{media_port}"))
                .env("EXISTING_MUSIC_DIR",&fixture.0)
                .env("PUBLIC_URL","https://allowed.example")
                .env("LISTEN",format!("127.0.0.1:{port}"))
                .env_remove("MINT_API_BROWSER_AUTH")
                .env_remove("MINT_API_BROWSER_AUTH_INSECURE_COOKIE")
                .env_remove("MINT_API_TRUST_PROXY")
                .env_remove("MINT_API_BROWSER_AUDIO")
                .env_remove("MINT_SIGNING_SECRET")
                .env_remove("MINT_API_ACQUIRED_DIR")
                .env_remove("ALLOWED_ORIGINS")
                .env_remove("NATIVE_WEB_ORIGINS")
                .stdout(Stdio::null()).stderr(Stdio::null());
            if enabled { command.env("MINT_API_BROWSER_AUTH","true"); }
            if policies {
                command.env("MINT_API_BROWSER_AUTH_INSECURE_COOKIE","true")
                    .env("MINT_API_TRUST_PROXY","true");
            }
            Ok(Process(command.spawn()?))
        };
        drop(reserved[2].take());
        let mut off = start(off_port,false,false)?;
        ready(off_port).await?;
        ensure!(off.0.try_wait()?.is_none(), "disabled API exited");
        drop(reserved[3].take());
        let mut on = start(on_port,true,false)?;
        ready(on_port).await?;
        ensure!(on.0.try_wait()?.is_none(), "default-policy API exited");
        drop(reserved[4].take());
        let mut policy = start(policy_port,true,true)?;
        ready(policy_port).await?;
        ensure!(policy.0.try_wait()?.is_none(), "explicit-policy API exited");

        let login = "/api/browser-auth/login";
        let logout = "/api/browser-auth/logout";
        let session = "/api/browser-auth/session";
        let body = r#"{"email":"user@example.com","password":"correct password"}"#;
        let headers = "Origin: https://allowed.example\r\nContent-Type: application/json\r\nX-Forwarded-For: 203.0.113.17\r\n";
        for (method,path,body) in [("POST",login,body),("POST",logout,"{}"),("GET",session,"")] {
            let response = request(off_port,method,path,headers,body).await?;
            ensure!(response.0 == 404 && !response.1.to_ascii_lowercase().contains("set-cookie:"));
        }
        ensure!(request(on_port,"POST",login,"Content-Type: application/json\r\n",body).await?.0 == 403);
        for (port, secure, expected_ip) in [(on_port,true,"127.0.0.1"),(policy_port,false,"203.0.113.17")] {
            let response = request(port,"POST",login,headers,body).await?;
            ensure!(response.0 == 200 && response.2["user"]["email"] == "user@example.com");
            let line = response.1.lines().find(|line| line.to_ascii_lowercase().starts_with("set-cookie:")).context("missing login cookie")?;
            ensure!(line.contains("HttpOnly") && line.contains("SameSite=Lax") && line.contains("Path=/") && line.contains("Expires="));
            ensure!(line.contains("; Secure") == secure);
            let token = line.split_once("mint_session=").context("missing token")?.1.split(';').next().context("invalid token")?;
            let cookie = format!("Cookie: mint_session={token}\r\n");
            let (ip, expires): (String, chrono::DateTime<chrono::Utc>) = sqlx::query_as("SELECT ip,expires_at FROM sessions WHERE id=$1")
                .bind(hex::encode(Sha256::digest(token.as_bytes()))).fetch_one(&pool).await?;
            ensure!(ip == expected_ip && (expires - chrono::Utc::now()).num_hours() >= 719);
            ensure!(request(port,"GET",session,&cookie,"").await?.0 == 200);
            let response = request(port,"POST",logout,&format!("{headers}{cookie}"),"{}").await?;
            ensure!(response.0 == 200 && response.2["ok"] == true);
            let line = response.1.lines().find(|line| line.to_ascii_lowercase().starts_with("set-cookie:")).context("missing logout cookie")?;
            ensure!(line.contains("Max-Age=0") && line.contains("; Secure") == secure);
            ensure!(request(port,"GET",session,&cookie,"").await?.0 == 401);
            ensure!(sqlx::query_scalar::<_,i64>("SELECT count(*) FROM sessions WHERE id=$1")
                .bind(hex::encode(Sha256::digest(token.as_bytes()))).fetch_one(&pool).await? == 0);
        }
        pool.close().await;
        Ok(())
    }.await;
    sqlx::query(&format!("DROP DATABASE \"{db}\" WITH (FORCE)"))
        .execute(&admin)
        .await?;
    result
}
