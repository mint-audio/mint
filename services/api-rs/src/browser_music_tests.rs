use super::*;
use anyhow::{ensure, Context, Result};
use rand::RngCore;
use std::{
    path::Path,
    process::{Child, Command, Stdio},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::sleep,
};

struct Process(Child);
impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Server(tokio::task::JoinHandle<()>);
impl Drop for Server {
    fn drop(&mut self) {
        self.0.abort();
    }
}

struct Reply {
    status: u16,
    headers: String,
    body: Value,
}

async fn request(port: u16, method: &str, path: &str, headers: &str, body: &str) -> Result<Reply> {
    let mut socket = TcpStream::connect(("127.0.0.1", port)).await?;
    let wire = format!(
        "{method} {path} HTTP/1.1\r\nHost: mint.example\r\nConnection: close\r\nContent-Length: {}\r\n{headers}\r\n{body}",
        body.len()
    );
    socket.write_all(wire.as_bytes()).await?;
    let mut data = Vec::new();
    timeout(Duration::from_secs(15), socket.read_to_end(&mut data)).await??;
    let split = data
        .windows(4)
        .position(|part| part == b"\r\n\r\n")
        .context("missing HTTP headers")?;
    let headers = String::from_utf8(data[..split].to_vec())?;
    let status = headers
        .split_whitespace()
        .nth(1)
        .context("missing HTTP status")?
        .parse()?;
    let body = serde_json::from_slice(&data[split + 4..]).context("non-JSON response")?;
    Ok(Reply {
        status,
        headers,
        body,
    })
}

async fn expect(
    port: u16,
    method: &str,
    path: &str,
    headers: &str,
    body: &str,
    status: u16,
) -> Result<Value> {
    let reply = request(port, method, path, headers, body).await?;
    ensure!(
        reply.status == status,
        "{method} {path}: expected {status}, got {}: {}",
        reply.status,
        reply.body
    );
    ensure!(
        reply
            .headers
            .to_ascii_lowercase()
            .contains("cache-control: private, no-store"),
        "{method} {path}: missing private no-store"
    );
    Ok(reply.body)
}

fn id(value: &Value) -> Result<Uuid> {
    Ok(Uuid::parse_str(value.as_str().context("missing UUID")?)?)
}

async fn migrate(pool: &PgPool) -> Result<()> {
    mint_bootstrap::migrate(pool).await?;
    Ok(())
}

async fn wait_for_session_guard(pool: &PgPool, session_hash: &str) -> Result<()> {
    timeout(Duration::from_secs(2), async {
        loop {
            let mut tx = pool.begin().await?;
            let result = sqlx::query("SELECT id FROM sessions WHERE id=$1 FOR UPDATE NOWAIT")
                .bind(session_hash)
                .fetch_optional(&mut *tx)
                .await;
            let held = match result {
                Err(sqlx::Error::Database(ref error))
                    if error.code().as_deref() == Some("55P03") =>
                {
                    true
                }
                Ok(Some(_)) => false,
                other => anyhow::bail!("unexpected session lock result: {other:?}"),
            };
            tx.rollback().await?;
            if held {
                return Ok(());
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .context("write did not acquire the session guard")?
}

async fn wait_for_session_waiter(pool: &PgPool) -> Result<()> {
    timeout(Duration::from_secs(2), async {
        loop {
            let waiting: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE datname=current_database() \
                 AND wait_event_type='Lock' AND query LIKE 'SELECT id FROM sessions WHERE id=$1%')",
            )
            .fetch_one(pool)
            .await?;
            if waiting {
                return Ok::<_, sqlx::Error>(());
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .context("write did not wait for session revocation")??;
    Ok(())
}

#[tokio::test]
#[ignore = "requires API_TEST_DATABASE_URL and API_TEST_REDIS_SERVER; creates a unique disposable database and private Redis"]
async fn browser_music_real_router_contract() -> Result<()> {
    let raw = std::env::var("API_TEST_DATABASE_URL")?;
    let mut url = url::Url::parse(&raw)?;
    let authority = raw
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or("")
        .split('/')
        .next()
        .unwrap_or("")
        .rsplit('@')
        .next()
        .unwrap_or("");
    let (host, port) = authority.split_once(':').unwrap_or((authority, ""));
    ensure!(
        matches!(url.scheme(), "postgres" | "postgresql")
            && host == "127.0.0.1"
            && (port.is_empty() || port.bytes().all(|byte| byte.is_ascii_digit()))
            && url.host_str() == Some("127.0.0.1")
            && matches!(url.path(), "/ubuntu" | "/mint_library_test")
            && url.query().is_none()
            && url.fragment().is_none(),
        "test database URL must use a literal loopback maintenance database"
    );
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .connect(url.as_str())
        .await?;
    let mut random = [0u8; 16];
    OsRng.fill_bytes(&mut random);
    let dbname = format!("mint_browser_music_{}", hex::encode(random));
    sqlx::query(&format!("CREATE DATABASE \"{dbname}\" TEMPLATE template0"))
        .execute(&admin)
        .await?;
    let result: Result<()> = async {
        url.set_path(&dbname);
        let pool = PgPoolOptions::new().max_connections(12).connect(url.as_str()).await?;
        migrate(&pool).await?;
        let redis_listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        let redis_port = redis_listener.local_addr()?.port();
        drop(redis_listener);
        let mut redis = Process(Command::new(std::env::var("API_TEST_REDIS_SERVER")?)
            .args(["--bind", "127.0.0.1", "--port", &redis_port.to_string(), "--save", "",
                "--appendonly", "no", "--daemonize", "no"])
            .stdout(Stdio::null()).stderr(Stdio::null()).spawn()?);
        let redis_client = redis::Client::open(format!("redis://127.0.0.1:{redis_port}/"))?;
        let mut redis_conn = timeout(Duration::from_secs(10), async {
            loop {
                if redis.0.try_wait()?.is_some() { anyhow::bail!("owned Redis exited"); }
                if let Ok(mut conn) = redis_client.get_multiplexed_async_connection().await {
                    let info: String = redis::cmd("INFO").arg("server").query_async(&mut conn).await?;
                    ensure!(info.lines().any(|line| line.trim() == format!("process_id:{}", redis.0.id())), "Redis port belongs to another process");
                    break Ok::<_, anyhow::Error>(conn);
                }
                sleep(Duration::from_millis(25)).await;
            }
        }).await??;
        let pong: String = redis::cmd("PING").query_async(&mut redis_conn).await?;
        ensure!(pong == "PONG", "owned Redis did not respond");
        drop(redis_conn);

        let owner = Uuid::parse_str("00000000-0000-4000-8000-000000000001")?;
        let editor = Uuid::parse_str("00000000-0000-4000-8000-000000000002")?;
        let other = Uuid::parse_str("00000000-0000-4000-8000-000000000003")?;
        for (user, email, name) in [
            (owner, "owner@example.com", "Owner"),
            (editor, "editor@example.com", "Editor"),
            (other, "other@example.com", "Other"),
        ] {
            sqlx::query("INSERT INTO users(id,email,name,password_hash,status) VALUES($1,$2,$3,'x','active')")
                .bind(user).bind(email).bind(name).execute(&pool).await?;
        }
        for (token, user, agent) in [
            ("web_owner".to_owned(), owner, "browser".to_owned()),
            ("web_editor".to_owned(), editor, "browser".to_owned()),
            ("web_other".to_owned(), other, "browser".to_owned()),
        ] {
            sqlx::query("INSERT INTO sessions(id,user_id,expires_at,user_agent) VALUES($1,$2,now()+interval '1 hour',$3)")
                .bind(hash(&token)).bind(user).bind(agent).execute(&pool).await?;
        }
        let first: Uuid = sqlx::query_scalar("INSERT INTO tracks(title,artist,stage,file_path,duration_sec,artwork_url) VALUES('First','Artist','ready','/music/a.mp3',10,'https://example.invalid/art') RETURNING id").fetch_one(&pool).await?;
        let second: Uuid = sqlx::query_scalar("INSERT INTO tracks(title,artist,stage,file_path,duration_sec) VALUES('Second','Artist','ready','/music/b.mp3',20) RETURNING id").fetch_one(&pool).await?;
        let pending: Uuid = sqlx::query_scalar("INSERT INTO tracks(title,artist,stage) VALUES('Pending','Artist','queued') RETURNING id").fetch_one(&pool).await?;
        let state = State {
            db: pool.clone(), redis: redis_client,
            media: Endpoint::from_static("http://127.0.0.1:1").connect_lazy(),
            music_dir: "/music".into(), acquired_dir: None,
            browser_origins: Arc::new(vec!["https://mint.example".into()]),
            password_slots: Arc::new(Semaphore::new(1)),
            login_slots: Arc::new(Semaphore::new(1)),
            stream_slots: Arc::new(Semaphore::new(1)),
            artwork_slots: Arc::new(Semaphore::new(1)),
            dummy_hash: Arc::new(String::new()),
            browser_audio: false, browser_queue: false,
            browser_auth: false, browser_auth_policy: browser_auth::BrowserAuthPolicy::default(),
            public_library: false, trust_proxy: false,
            programs: Default::default(),
            stem: None,
            links: Default::default(),
        };
        let app = router(state);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let api_port = listener.local_addr()?.port();
        let _server = Server(tokio::spawn(async move { let _ = axum::serve(listener, app).await; }));
        exercise(&pool, api_port, owner, editor, other, first, second, pending).await?;
        pool.close().await;
        Ok(())
    }.await;
    sqlx::query(&format!("DROP DATABASE \"{dbname}\" WITH (FORCE)"))
        .execute(&admin)
        .await?;
    admin.close().await;
    result
}

/// Only what is in someone's library can be pinned, only they see it, and it goes when they remove the item.
/// A share link: listening only, then editing, then stopped; and a playlist made from a whole queue.
async fn sharing(pool: &PgPool, port: u16, owner: Uuid, song: Uuid, write: [&str; 2], cookie: [&str; 2]) -> Result<()> {
    let list = "/api/music/collections";
    let body = json!({"title":"Shared","trackIds":[song]}).to_string();
    let made = expect(port, "POST", list, write[0], &body, 201).await?;
    let path = format!("{list}/{}", id(&made["id"])?);
    let share = |revision: i64, access: &str| json!({"action":"share","revision":revision,"access":access}).to_string();
    expect(port, "PATCH", &path, write[0], &share(1, "everyone"), 400).await?;
    expect(port, "PATCH", &path, write[1], &share(1, "edit"), 404).await?;
    ensure!(expect(port, "GET", &path, cookie[0], "", 200).await?["share"].is_null(), "shared by itself");
    expect(port, "PATCH", &path, write[0], &share(1, "listen"), 200).await?;
    let shared = expect(port, "GET", &path, cookie[0], "", 200).await?["share"].clone();
    ensure!(shared["canEdit"] == false, "bad share: {shared}");
    let link = format!("/api/music/shared-playlists/{}", shared["code"].as_str().context("no code")?);
    let bodyless = write[1].replace("Content-Type: application/json\r\n", "");
    let preview = expect(port, "GET", &link, cookie[1], "", 200).await?;
    ensure!(
        preview["title"] == "Shared" && preview["ownerName"] == "Owner" && preview["songs"] == 1 && preview["role"].is_null(),
        "bad preview: {preview}"
    );
    expect(port, "GET", &path, cookie[1], "", 404).await?;
    expect(port, "POST", &link, cookie[1], "", 403).await?;
    ensure!(expect(port, "POST", &link, &bodyless, "", 200).await?["id"] == made["id"], "joined another playlist");
    let detail = expect(port, "GET", &path, cookie[1], "", 200).await?;
    ensure!(detail["role"] == "viewer" && detail.get("share").is_none(), "bad viewer: {detail}");
    let all = expect(port, "GET", list, cookie[1], "", 200).await?;
    ensure!(
        all["collections"].as_array().into_iter().flatten().any(|c| c["id"] == made["id"] && c["role"] == "viewer"),
        "not in the listener's library"
    );
    for change in [json!({"action":"append","revision":2,"trackIds":[song]}), json!({"action":"update","revision":2,"title":"Mine"}),
        json!({"action":"delete","revision":2}), json!({"action":"share","revision":2,"access":"edit"})] {
        expect(port, "PATCH", &path, write[1], &change.to_string(), 403).await?;
    }
    // The same link now lets people edit; opening it again is enough.
    expect(port, "PATCH", &path, write[0], &share(2, "edit"), 200).await?;
    expect(port, "POST", &link, &bodyless, "", 200).await?;
    let detail = expect(port, "GET", &path, cookie[0], "", 200).await?;
    ensure!(detail["share"]["code"] == shared["code"] && detail["collaborators"][0]["canEdit"] == true, "bad editor: {detail}");
    let person = detail["collaborators"][0]["userId"].clone();
    let append = json!({"action":"append","revision":3,"trackIds":[Uuid::nil(),song],"skipMissing":true});
    expect(port, "PATCH", &path, write[1], &append.to_string(), 200).await?;
    ensure!(expect(port, "GET", &path, cookie[0], "", 200).await?["entries"].as_array().map(Vec::len) == Some(2), "missing song not skipped");
    let role = json!({"action":"role","revision":4,"userId":person,"access":"listen"});
    expect(port, "PATCH", &path, write[0], &role.to_string(), 200).await?;
    ensure!(expect(port, "GET", &path, cookie[1], "", 200).await?["role"] == "viewer", "role did not change");
    // The old link can't undo that, nor bring back someone who was removed.
    expect(port, "POST", &link, &bodyless, "", 404).await?;
    let current = || async {
        let detail = expect(port, "GET", &path, cookie[0], "", 200).await?;
        anyhow::Ok(format!("/api/music/shared-playlists/{}", detail["share"]["code"].as_str().context("no code")?))
    };
    let link = current().await?;
    let revoke = json!({"action":"revoke","revision":5,"userId":person});
    expect(port, "PATCH", &path, write[0], &revoke.to_string(), 200).await?;
    expect(port, "POST", &link, &bodyless, "", 404).await?;
    let link = current().await?;
    expect(port, "POST", &link, &bodyless, "", 200).await?;
    expect(port, "PATCH", &path, write[0], &share(6, "off"), 200).await?;
    expect(port, "GET", &link, cookie[1], "", 404).await?;
    expect(port, "POST", &link, &bodyless, "", 404).await?;
    expect(port, "PATCH", &path, write[1], r#"{"action":"leave"}"#, 200).await?;
    expect(port, "GET", &path, cookie[1], "", 404).await?;

    let queue: Uuid = sqlx::query_scalar("INSERT INTO playback_queues(user_id,total) VALUES($1,2) RETURNING id").bind(owner).fetch_one(pool).await?;
    sqlx::query("INSERT INTO playback_queue_entries(queue_id,track_id,position,original_position) VALUES($1,$2,0,0),($1,$2,1,1)")
        .bind(queue).bind(song).execute(pool).await?;
    let body = json!({"title":"Kept","sourceQueueId":queue}).to_string();
    expect(port, "POST", list, write[1], &body, 404).await?;
    let kept = expect(port, "POST", list, write[0], &body, 201).await?;
    let kept = format!("{list}/{}", id(&kept["id"])?);
    ensure!(expect(port, "GET", &kept, cookie[0], "", 200).await?["entries"].as_array().map(Vec::len) == Some(2), "queue not kept");
    for (path, revision) in [(path, 7), (kept, 1)] {
        expect(port, "PATCH", &path, write[0], &json!({"action":"delete","revision":revision}).to_string(), 200).await?;
    }
    Ok(())
}

async fn pins(port: u16, write: &str, cookie: &str, other: &str) -> Result<()> {
    let list = "/api/music/collections";
    let (album, artist) = ("/api/music/albums/MPREb_album1", "UCartist0001");
    let pin = "/api/music/pins/album/MPREb_album1";
    let bodyless = write.replace("Content-Type: application/json\r\n", "");
    expect(port, "PUT", pin, &bodyless, "", 404).await?;
    expect(port, "PUT", "/api/music/pins/song/x", &bodyless, "", 400).await?;
    expect(
        port,
        "PUT",
        album,
        write,
        r#"{"title":"Album","artist":"Artist"}"#,
        200,
    )
    .await?;
    let follow = format!("/api/music/artist-follows/{artist}");
    expect(port, "PUT", &follow, write, r#"{"name":"Artist"}"#, 200).await?;
    expect(port, "PUT", pin, cookie, "", 403).await?;
    expect(port, "PUT", pin, &bodyless, "", 200).await?;
    let artist_pin = format!("/api/music/pins/artist/{artist}");
    expect(port, "PUT", &artist_pin, &bodyless, "", 200).await?;
    let pinned = expect(port, "GET", list, cookie, "", 200).await?;
    ensure!(
        pinned["pins"]
            == json!([{"kind":"album","id":"MPREb_album1"},{"kind":"artist","id":artist}]),
        "bad pins: {}",
        pinned["pins"]
    );
    ensure!(
        expect(port, "GET", list, other, "", 200).await?["pins"] == json!([]),
        "pins leaked"
    );
    expect(port, "DELETE", &artist_pin, &bodyless, "", 200).await?;
    expect(port, "DELETE", album, &bodyless, "", 200).await?;
    let left = expect(port, "GET", list, cookie, "", 200).await?;
    ensure!(left["pins"] == json!([]), "pins outlived their items");
    for path in ["station/nope", "blend/nope"] {
        let path = format!("/api/music/pins/{path}");
        expect(port, "PUT", &path, &bodyless, "", 404).await?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn exercise(
    pool: &PgPool,
    port: u16,
    owner: Uuid,
    editor: Uuid,
    other: Uuid,
    first: Uuid,
    second: Uuid,
    pending: Uuid,
) -> Result<()> {
    let owner_cookie = "Cookie: mint_session=web_owner\r\n";
    let editor_cookie = "Cookie: mint_session=web_editor\r\n";
    let other_cookie = "Cookie: mint_session=web_other\r\n";
    let origin = "Origin: https://mint.example\r\n";
    let json_type = "Content-Type: application/json\r\n";
    let owner_write = format!("{owner_cookie}{origin}{json_type}");
    let editor_write = format!("{editor_cookie}{origin}{json_type}");
    let other_write = format!("{other_cookie}{origin}{json_type}");
    let bearer = "Authorization: Bearer retired-client-token\r\n";
    let browser_path = "/api/music/collections";
    expect(port, "GET", browser_path, "", "", 401).await?;
    expect(port, "GET", browser_path, bearer, "", 400).await?;
    expect(
        port,
        "GET",
        browser_path,
        &format!("{owner_cookie}{bearer}"),
        "",
        400,
    )
    .await?;
    expect(
        port,
        "GET",
        browser_path,
        "Cookie: mint_session=invalid-token\r\n",
        "",
        401,
    )
    .await?;
    expect(
        port,
        "POST",
        browser_path,
        &format!("{owner_cookie}{json_type}"),
        r#"{"title":"CSRF"}"#,
        403,
    )
    .await?;
    expect(
        port,
        "POST",
        browser_path,
        &format!("{owner_cookie}Origin: https://evil.example\r\n{json_type}"),
        r#"{"title":"CSRF"}"#,
        403,
    )
    .await?;
    expect(
        port,
        "POST",
        browser_path,
        &format!("{owner_write}Origin: https://mint.example\r\n"),
        r#"{"title":"CSRF"}"#,
        403,
    )
    .await?;
    expect(
        port,
        "POST",
        browser_path,
        &format!("{owner_write}Sec-Fetch-Site: same-site\r\n"),
        r#"{"title":"CSRF"}"#,
        403,
    )
    .await?;
    expect(
        port,
        "POST",
        browser_path,
        &owner_write,
        &" ".repeat(200_001),
        413,
    )
    .await?;
    let initial = expect(port, "GET", browser_path, owner_cookie, "", 200).await?;
    ensure!(
        initial["collections"] == json!([])
            && initial["folders"] == json!([])
            && initial["invitations"] == json!([])
            && initial["pins"] == json!([]),
        "bad initial collection DTO"
    );

    let created = expect(port, "POST", browser_path, &owner_write,
        &json!({"title":"  Mix  ","description":"Description","trackIds":[first,first,second],"rules":null}).to_string(), 201).await?;
    let collection = id(&created["id"])?;
    ensure!(
        created["title"] == "Mix" && created["revision"] == 1 && created["rules"].is_null(),
        "bad create DTO: {created}"
    );
    let detail_path = format!("{browser_path}/{collection}");
    let detail = expect(port, "GET", &detail_path, owner_cookie, "", 200).await?;
    let entries = detail["entries"].as_array().context("missing entries")?;
    ensure!(
        detail["role"] == "owner" && detail["collaborators"] == json!([]) && entries.len() == 3,
        "bad owner detail: {detail}"
    );
    ensure!(
        entries[0]["track"]["id"] == first.to_string()
            && entries[1]["track"]["id"] == first.to_string()
            && entries[0]["entryId"] != entries[1]["entryId"]
            && entries[2]["track"]["id"] == second.to_string(),
        "duplicate occurrences or ordering lost"
    );
    ensure!(
        entries[0]["track"]["artworkUrl"] == format!("/api/artwork/{first}")
            && entries[0]["track"].get("filePath").is_none(),
        "bad track DTO"
    );
    expect(port, "GET", &detail_path, other_cookie, "", 404).await?;
    expect(
        port,
        "POST",
        browser_path,
        &other_write,
        &json!({"title":"Forbidden copy","sourceCollectionId":collection}).to_string(),
        404,
    )
    .await?;
    let invited = expect(
        port,
        "PATCH",
        &detail_path,
        &owner_write,
        &json!({"action":"invite","revision":1,"email":"editor@example.com"}).to_string(),
        200,
    )
    .await?;
    ensure!(
        invited["revision"] == 2,
        "invite did not increment revision"
    );
    let owner_detail = expect(port, "GET", &detail_path, owner_cookie, "", 200).await?;
    ensure!(
        owner_detail["collaborators"][0]["email"] == "editor@example.com"
            && owner_detail["collaborators"][0]["accepted"] == false,
        "pending member missing"
    );
    let editor_list = expect(port, "GET", browser_path, editor_cookie, "", 200).await?;
    ensure!(
        editor_list["invitations"][0]["id"] == collection.to_string()
            && editor_list["invitations"][0]["owner"] == "Owner",
        "bad invitation DTO"
    );
    expect(port, "GET", &detail_path, editor_cookie, "", 404).await?;
    expect(
        port,
        "POST",
        &format!("{detail_path}/invitation"),
        &editor_write,
        r#"{"accept":true}"#,
        200,
    )
    .await?;
    let editor_detail = expect(port, "GET", &detail_path, editor_cookie, "", 200).await?;
    ensure!(
        editor_detail["role"] == "editor" && editor_detail["collaborators"] == json!([]),
        "bad editor access"
    );
    expect(
        port,
        "PATCH",
        &detail_path,
        &editor_write,
        &json!({"action":"revoke","revision":2,"userId":editor}).to_string(),
        403,
    )
    .await?;
    expect(
        port,
        "PATCH",
        &detail_path,
        &editor_write,
        &json!({"action":"delete","revision":2}).to_string(),
        403,
    )
    .await?;
    let appended = expect(
        port,
        "PATCH",
        &detail_path,
        &editor_write,
        &json!({"action":"append","revision":2,"trackIds":[second]}).to_string(),
        200,
    )
    .await?;
    ensure!(
        appended["revision"] == 3,
        "editor append did not update revision"
    );
    expect(
        port,
        "PATCH",
        &detail_path,
        &owner_write,
        &json!({"action":"update","revision":2,"title":"stale"}).to_string(),
        409,
    )
    .await?;
    let current = expect(port, "GET", &detail_path, owner_cookie, "", 200).await?;
    let ordered = current["entries"]
        .as_array()
        .context("missing ordered entries")?;
    let ids: Vec<_> = ordered
        .iter()
        .rev()
        .map(|entry| entry["entryId"].clone())
        .collect();
    let reordered = expect(
        port,
        "PATCH",
        &detail_path,
        &owner_write,
        &json!({"action":"reorder","revision":3,"entryIds":ids}).to_string(),
        200,
    )
    .await?;
    ensure!(
        reordered["revision"] == 4,
        "reorder did not update revision"
    );

    let folder = expect(
        port,
        "POST",
        "/api/music/folders",
        &owner_write,
        r#"{"title":"  Favorites  "}"#,
        201,
    )
    .await?;
    let folder_id = id(&folder["id"])?;
    ensure!(
        folder["userId"] == owner.to_string() && folder["title"] == "Favorites",
        "bad folder DTO"
    );
    let folder_path = format!("/api/music/folders/{folder_id}");
    expect(
        port,
        "PATCH",
        &folder_path,
        &editor_write,
        r#"{"title":"stolen"}"#,
        404,
    )
    .await?;
    expect(
        port,
        "PATCH",
        &folder_path,
        &owner_write,
        r#"{"title":"New name"}"#,
        200,
    )
    .await?;
    let org_path = format!("{detail_path}/organization");
    expect(
        port,
        "PATCH",
        &org_path,
        &editor_write,
        &json!({"pinned":true,"folderId":folder_id}).to_string(),
        404,
    )
    .await?;
    expect(
        port,
        "PATCH",
        &org_path,
        &owner_write,
        &json!({"pinned":true,"folderId":folder_id}).to_string(),
        200,
    )
    .await?;
    let owner_list = expect(port, "GET", browser_path, owner_cookie, "", 200).await?;
    ensure!(
        owner_list["collections"][0]["pinned"] == true
            && owner_list["collections"][0]["folderId"] == folder_id.to_string()
            && owner_list["collections"][0]["revision"] == 4
            && owner_list["folders"][0]["title"] == "New name",
        "bad organization DTO"
    );
    expect(
        port,
        "DELETE",
        &folder_path,
        &format!("{owner_cookie}{origin}"),
        "",
        200,
    )
    .await?;
    let owner_list = expect(port, "GET", browser_path, owner_cookie, "", 200).await?;
    ensure!(
        owner_list["collections"][0]["folderId"].is_null(),
        "folder deletion did not clear organization"
    );
    pins(port, &owner_write, owner_cookie, other_cookie).await?;
    sharing(pool, port, owner, first, [&owner_write, &other_write], [owner_cookie, other_cookie]).await?;

    let copied = expect(
        port,
        "POST",
        browser_path,
        &owner_write,
        &json!({"title":"Copy","sourceCollectionId":collection}).to_string(),
        201,
    )
    .await?;
    let copy_id = id(&copied["id"])?;
    let copy = expect(
        port,
        "GET",
        &format!("{browser_path}/{copy_id}"),
        owner_cookie,
        "",
        200,
    )
    .await?;
    ensure!(
        copy["entries"]
            .as_array()
            .context("missing copied entries")?
            .len()
            == 4
            && copy["collaborators"] == json!([])
            && copy["entries"][0]["track"]["id"] == second.to_string(),
        "copy did not preserve ordered occurrences as a private playlist"
    );
    let imported: Uuid = sqlx::query_scalar(
        "INSERT INTO playlists(user_id,title) VALUES($1,'Imported') RETURNING id",
    )
    .bind(owner)
    .fetch_one(pool)
    .await?;
    sqlx::query(
        "INSERT INTO playlist_tracks(playlist_id,track_id,position) VALUES($1,$2,0),($1,$3,1)",
    )
    .bind(imported)
    .bind(first)
    .bind(second)
    .execute(pool)
    .await?;
    let copied_import = expect(
        port,
        "POST",
        browser_path,
        &owner_write,
        &json!({"title":"Imported copy","sourcePlaylistId":imported}).to_string(),
        201,
    )
    .await?;
    let copied_import = id(&copied_import["id"])?;
    let imported_detail = expect(
        port,
        "GET",
        &format!("{browser_path}/{copied_import}"),
        owner_cookie,
        "",
        200,
    )
    .await?;
    ensure!(
        imported_detail["entries"]
            .as_array()
            .context("missing imported entries")?
            .len()
            == 2,
        "source copy omitted songs"
    );
    expect(
        port,
        "POST",
        browser_path,
        &other_write,
        &json!({"title":"Forbidden","sourcePlaylistId":imported}).to_string(),
        404,
    )
    .await?;

    expect(
        port,
        "PATCH",
        &detail_path,
        &owner_write,
        &json!({"action":"invite","revision":4,"email":"other@example.com"}).to_string(),
        200,
    )
    .await?;
    expect(
        port,
        "POST",
        &format!("{detail_path}/invitation"),
        &other_write,
        r#"{"accept":false}"#,
        200,
    )
    .await?;
    ensure!(
        expect(port, "GET", browser_path, other_cookie, "", 200).await?["invitations"] == json!([]),
        "declined invite still listed"
    );
    expect(
        port,
        "PATCH",
        &detail_path,
        &owner_write,
        &json!({"action":"revoke","revision":5,"userId":editor}).to_string(),
        200,
    )
    .await?;
    expect(port, "GET", &detail_path, editor_cookie, "", 404).await?;
    expect(
        port,
        "PATCH",
        &detail_path,
        &editor_write,
        &json!({"action":"append","revision":6,"trackIds":[first]}).to_string(),
        404,
    )
    .await?;

    let search = "/api/music/users/search";
    expect(port, "GET", &format!("{search}?q=ed"), "", "", 401).await?;
    expect(port, "GET", &format!("{search}?q=e"), owner_cookie, "", 400).await?;
    expect(
        port,
        "GET",
        &format!("{search}?q=ed&x=1"),
        owner_cookie,
        "",
        400,
    )
    .await?;
    let found = expect(
        port,
        "GET",
        &format!("{search}?q=EDI"),
        owner_cookie,
        "",
        200,
    )
    .await?;
    ensure!(
        found == json!({"users":[{"id":editor,"name":"Editor"}]}),
        "bad user search DTO: {found}"
    );
    let found = expect(
        port,
        "GET",
        &format!("{search}?q=Owner"),
        owner_cookie,
        "",
        200,
    )
    .await?;
    ensure!(found["users"] == json!([]), "user search included self");
    let found = expect(
        port,
        "GET",
        &format!("{search}?q=%25%25"),
        owner_cookie,
        "",
        200,
    )
    .await?;
    ensure!(
        found["users"] == json!([]),
        "user search treated wildcards literally"
    );
    let found = expect(
        port,
        "GET",
        &format!("{search}?q=OTHER%40example.com"),
        owner_cookie,
        "",
        200,
    )
    .await?;
    ensure!(
        found["users"] == json!([{"id":other,"name":"Other"}]),
        "exact email lookup failed: {found}"
    );
    expect(
        port,
        "PATCH",
        &detail_path,
        &owner_write,
        &json!({"action":"invite","revision":6,"userId":owner}).to_string(),
        400,
    )
    .await?;
    expect(
        port,
        "PATCH",
        &detail_path,
        &owner_write,
        &json!({"action":"invite","revision":6,"userId":other,"email":"other@example.com"})
            .to_string(),
        400,
    )
    .await?;
    expect(
        port,
        "PATCH",
        &detail_path,
        &owner_write,
        &json!({"action":"invite","revision":6,"userId":other}).to_string(),
        200,
    )
    .await?;
    expect(
        port,
        "POST",
        &format!("{detail_path}/invitation"),
        &other_write,
        r#"{"accept":true}"#,
        200,
    )
    .await?;
    let shared = expect(port, "GET", &detail_path, other_cookie, "", 200).await?;
    ensure!(
        shared["ownerName"] == "Owner"
            && shared["members"] == json!([{"userId":other,"name":"Other","canEdit":true}])
            && shared["collaborators"] == json!([]),
        "bad shared detail people: {shared}"
    );
    expect(
        port,
        "PATCH",
        &detail_path,
        &owner_write,
        r#"{"action":"leave"}"#,
        400,
    )
    .await?;
    expect(
        port,
        "PATCH",
        &detail_path,
        &other_write,
        r#"{"action":"leave","revision":7}"#,
        400,
    )
    .await?;
    let left = expect(
        port,
        "PATCH",
        &detail_path,
        &other_write,
        r#"{"action":"leave"}"#,
        200,
    )
    .await?;
    ensure!(left["left"] == true, "bad leave DTO");
    expect(port, "GET", &detail_path, other_cookie, "", 404).await?;
    expect(
        port,
        "PATCH",
        &detail_path,
        &other_write,
        r#"{"action":"leave"}"#,
        404,
    )
    .await?;

    let rules = json!({"order":"artist","limit":10,"title":"First","liked":true});
    sqlx::query("INSERT INTO music_likes(user_id,track_id) VALUES($1,$2)")
        .bind(owner)
        .bind(first)
        .execute(pool)
        .await?;
    let created_smart = expect(
        port,
        "POST",
        browser_path,
        &owner_write,
        &json!({"title":"Filtered","rules":rules}).to_string(),
        201,
    )
    .await?;
    let valid_smart = id(&created_smart["id"])?;
    ensure!(created_smart["rules"] == rules, "created rules differ");
    let valid_path = format!("{browser_path}/{valid_smart}");
    sqlx::query("INSERT INTO music_members(collection_id,user_id,accepted) VALUES($1,$2,true),($1,$3,false)")
        .bind(valid_smart).bind(editor).bind(other).execute(pool).await?;
    let detail = expect(port, "GET", &valid_path, editor_cookie, "", 200).await?;
    ensure!(
        detail["rules"] == rules
            && detail["role"] == "editor"
            && detail["entries"]
                .as_array()
                .context("missing entries")?
                .len()
                == 1
            && detail["entries"][0]["track"]["id"] == first.to_string(),
        "bad smart detail: {detail}"
    );
    expect(port, "GET", &valid_path, other_cookie, "", 404).await?;
    let open = || {
        serde_json::from_value(
            json!({"collection":{"kind":"playlist","id":valid_smart},"shuffle":false}),
        )
        .unwrap()
    };
    let queue = super::playback_queue::open_queue(
        pool,
        editor,
        Path::new("/indexed"),
        Some(Path::new("/music")),
        open(),
    )
    .await?;
    ensure!(
        queue.items.len() == 1 && queue.items[0].id == first,
        "smart queue mismatch"
    );
    ensure!(
        super::playback_queue::open_queue(
            pool,
            other,
            Path::new("/indexed"),
            Some(Path::new("/music")),
            open()
        )
        .await
        .is_err(),
        "unaccepted editor played smart list"
    );
    expect(port, "PATCH", &valid_path, &editor_write,
        &json!({"action":"update","revision":1,"rules":{"order":"newest","limit":10,"title":"Second"}}).to_string(), 200).await?;
    let edited = expect(port, "GET", &valid_path, owner_cookie, "", 200).await?;
    ensure!(
        edited["entries"][0]["track"]["id"] == second.to_string(),
        "smart edit did not change results"
    );
    let updated_queue = super::playback_queue::open_queue(
        pool,
        editor,
        Path::new("/indexed"),
        Some(Path::new("/music")),
        open(),
    )
    .await?;
    ensure!(
        updated_queue.items.len() == 1 && updated_queue.items[0].id == second,
        "updated smart queue mismatch"
    );
    expect(
        port,
        "PATCH",
        &valid_path,
        &owner_write,
        &json!({"action":"update","revision":1,"rules":rules}).to_string(),
        409,
    )
    .await?;
    expect(
        port,
        "PATCH",
        &valid_path,
        &editor_write,
        &json!({"action":"append","revision":2,"trackIds":[first]}).to_string(),
        400,
    )
    .await?;
    expect(
        port,
        "PATCH",
        &valid_path,
        &editor_write,
        &json!({"action":"delete","revision":2}).to_string(),
        403,
    )
    .await?;
    expect(port, "PATCH", &valid_path, &editor_write,
        &json!({"action":"update","revision":2,"rules":{"order":"artist","limit":10,"unknown":true}}).to_string(), 400).await?;
    expect(port, "PATCH", &valid_path, &editor_write,
        &json!({"action":"update","revision":2,"rules":{"order":"artist","limit":10,"minYear":2020,"maxYear":1990}}).to_string(), 400).await?;
    expect(
        port,
        "PATCH",
        &valid_path,
        &editor_write,
        &json!({"action":"update","revision":2,"rules":null}).to_string(),
        400,
    )
    .await?;
    expect(
        port,
        "PATCH",
        &valid_path,
        &editor_write,
        &json!({"action":"update","revision":2,"rules":{"order":"artist","limit":1001}})
            .to_string(),
        400,
    )
    .await?;
    let unchanged = expect(port, "GET", &valid_path, owner_cookie, "", 200).await?;
    ensure!(
        unchanged["revision"] == 2 && unchanged["rules"]["title"] == "Second",
        "invalid edit changed rules"
    );
    expect(port, "PATCH", &valid_path, &editor_write,
        &json!({"action":"update","revision":2,"rules":{"order":"least-played","limit":10,"title":"%"}}).to_string(), 200).await?;
    let literal = expect(port, "GET", &valid_path, owner_cookie, "", 200).await?;
    ensure!(
        literal["entries"] == json!([]),
        "smart title wildcard was not literal"
    );
    sqlx::query(
        "INSERT INTO music_history(user_id,track_id,listened_ms) VALUES($1,$2,1000),($3,$4,1000)",
    )
    .bind(owner)
    .bind(first)
    .bind(editor)
    .bind(second)
    .execute(pool)
    .await?;
    expect(port, "PATCH", &valid_path, &editor_write,
        &json!({"action":"update","revision":3,"rules":{"order":"least-played","limit":10,"neverPlayed":true}}).to_string(), 200).await?;
    let history_filtered = expect(port, "GET", &valid_path, editor_cookie, "", 200).await?;
    ensure!(
        history_filtered["entries"]
            .as_array()
            .context("missing entries")?
            .len()
            == 1
            && history_filtered["entries"][0]["track"]["id"] == second.to_string(),
        "smart history did not use owner"
    );
    sqlx::query("DELETE FROM music_history WHERE user_id = ANY($1)")
        .bind(&[owner, editor][..])
        .execute(pool)
        .await?;
    expect(
        port,
        "POST",
        browser_path,
        &owner_write,
        &json!({"title":"bad","rules":{"order":"artist","limit":10},"trackIds":[first]})
            .to_string(),
        400,
    )
    .await?;
    expect(
        port,
        "PATCH",
        &detail_path,
        &owner_write,
        &json!({"action":"update","revision":7,"rules":{"order":"artist","limit":10}}).to_string(),
        400,
    )
    .await?;

    let smart_rules = json!({"order":"newest","limit":10,"unsupportedRule":"preserved"});
    // Recents sorts follows and new Blends by these dates.
    expect(
        port,
        "PUT",
        "/api/music/artist-follows/UCfictional-artist",
        &owner_write,
        &json!({"name":"Artist"}).to_string(),
        200,
    )
    .await?;
    expect(port, "POST", "/api/blends", &owner_write, "{}", 201).await?;
    let follows = expect(port, "GET", "/api/music/artist-follows", owner_cookie, "", 200).await?;
    let blends = expect(port, "GET", "/api/blends", owner_cookie, "", 200).await?;
    for date in [
        &follows["artists"][0]["followedAt"],
        &blends["blends"][0]["updatedAt"],
    ] {
        let date = date.as_str().context("missing library date")?;
        ensure!(
            date.len() == 24 && DateTime::parse_from_rfc3339(date).is_ok(),
            "bad library date {date}"
        );
    }
    let smart: Uuid = sqlx::query_scalar("INSERT INTO music_collections(owner_id,title,rules) VALUES($1,'Smart',$2::jsonb) RETURNING id")
        .bind(owner).bind(smart_rules.to_string()).fetch_one(pool).await?;
    sqlx::query("INSERT INTO music_members(collection_id,user_id,accepted) VALUES($1,$2,true)")
        .bind(smart)
        .bind(editor)
        .execute(pool)
        .await?;
    let list = expect(port, "GET", browser_path, owner_cookie, "", 200).await?;
    let smart_in_list = list["collections"]
        .as_array()
        .context("missing collections")?
        .iter()
        .find(|collection| collection["id"] == smart.to_string())
        .context("smart list missing")?;
    ensure!(
        smart_in_list["rules"] == smart_rules,
        "smart rules were silently altered"
    );
    let editor_smart = expect(port, "GET", browser_path, editor_cookie, "", 200).await?;
    ensure!(
        editor_smart["collections"]
            .as_array()
            .context("missing editor collections")?
            .iter()
            .any(|collection| collection["id"] == smart.to_string()
                && collection["role"] == "editor"),
        "smart collaborator was dropped"
    );
    let smart_path = format!("{browser_path}/{smart}");
    expect(port, "GET", &smart_path, owner_cookie, "", 400).await?;
    expect(
        port,
        "POST",
        browser_path,
        &owner_write,
        &json!({"title":"Smart creation","rules":{"limit":5}}).to_string(),
        400,
    )
    .await?;
    expect(
        port,
        "PATCH",
        &smart_path,
        &owner_write,
        &json!({"action":"update","revision":1,"rules":{"limit":5}}).to_string(),
        400,
    )
    .await?;
    expect(
        port,
        "PATCH",
        &smart_path,
        &owner_write,
        &json!({"action":"update","revision":1,"rules":{"order":"artist","limit":5}}).to_string(),
        400,
    )
    .await?;
    expect(
        port,
        "PATCH",
        &smart_path,
        &owner_write,
        &json!({"action":"update","revision":1,"title":"Smart renamed"}).to_string(),
        200,
    )
    .await?;
    let retained: String =
        sqlx::query_scalar("SELECT rules::text FROM music_collections WHERE id=$1")
            .bind(smart)
            .fetch_one(pool)
            .await?;
    ensure!(
        serde_json::from_str::<Value>(&retained)? == smart_rules,
        "unsupported smart rules changed"
    );

    let like_path = format!("/api/music/likes/{first}");
    expect(
        port,
        "PUT",
        &like_path,
        &format!("{owner_cookie}{origin}"),
        "",
        200,
    )
    .await?;
    expect(
        port,
        "PUT",
        &like_path,
        &format!("{owner_cookie}{origin}"),
        "",
        200,
    )
    .await?;
    expect(
        port,
        "PUT",
        &format!("/api/music/likes/{pending}"),
        &format!("{other_cookie}{origin}"),
        "",
        200,
    )
    .await?;
    let likes = expect(port, "GET", "/api/music/likes", owner_cookie, "", 200).await?;
    ensure!(
        likes["tracks"][0]["track"]["id"] == first.to_string()
            && likes["tracks"].as_array().context("missing likes")?.len() == 1,
        "bad likes DTO or cross-user leak"
    );
    let exclusion = format!("/api/music/exclusions/{second}");
    expect(
        port,
        "PUT",
        &exclusion,
        &format!("{owner_cookie}{origin}"),
        "",
        200,
    )
    .await?;
    let profile = expect(port, "GET", "/api/music/preferences", owner_cookie, "", 200).await?;
    ensure!(
        profile["privateSession"] == false
            && profile["likes"] == json!([first])
            && profile["exclusions"] == json!([second]),
        "bad preference DTO"
    );
    // Keeping a playlist out takes its songs along, for this listener alone.
    let playlist: Uuid = sqlx::query_scalar(
        "INSERT INTO music_collections(owner_id,title) SELECT user_id,'Lullabies' FROM music_exclusions WHERE track_id=$1 RETURNING id",
    )
    .bind(second)
    .fetch_one(pool)
    .await?;
    sqlx::query("INSERT INTO music_entries(collection_id,track_id,position) VALUES($1,$2,0),($1,$2,1),($1,$3,2)")
        .bind(playlist)
        .bind(first)
        .bind(second)
        .execute(pool)
        .await?;
    let path = format!("/api/music/collections/{playlist}/exclusions");
    expect(port, "PUT", &path, &format!("{other_cookie}{origin}"), "", 404).await?;
    for (method, songs) in [("PUT", 2), ("DELETE", 0), ("PUT", 2)] {
        expect(port, method, &path, &format!("{owner_cookie}{origin}"), "", 200).await?;
        let profile = expect(port, "GET", "/api/music/preferences", owner_cookie, "", 200).await?;
        ensure!(profile["exclusions"].as_array().context("blocked songs")?.len() == songs, "{method}: {profile}");
    }
    sqlx::query("DELETE FROM music_collections WHERE id=$1").bind(playlist).execute(pool).await?;
    sqlx::query("DELETE FROM music_exclusions WHERE track_id=$1").bind(first).execute(pool).await?;
    for (method, artists) in [("PUT", 1), ("DELETE", 0)] {
        let path = format!("{exclusion}/artist");
        expect(port, method, &path, &format!("{owner_cookie}{origin}"), "", 200).await?;
        let profile = expect(port, "GET", "/api/music/preferences", owner_cookie, "", 200).await?;
        ensure!(
            profile["excludedArtists"].as_array().context("blocked artists")?.len() == artists,
            "artist exclusion did not stick"
        );
    }
    ensure!(
        expect(port, "GET", "/api/music/taste", owner_cookie, "", 200).await?["tracks"].is_array(),
        "bad taste DTO"
    );
    expect(port, "GET", "/api/music/taste", "", "", 401).await?;
    ensure!(
        expect(
            port,
            "GET",
            "/api/music/preferences",
            editor_cookie,
            "",
            200
        )
        .await?["likes"]
            == json!([]),
        "cross-user profile leak"
    );
    expect(
        port,
        "DELETE",
        &exclusion,
        &format!("{owner_cookie}{origin}"),
        "",
        200,
    )
    .await?;
    sqlx::query("INSERT INTO user_tracks(user_id,track_id) VALUES($1,$2)")
        .bind(owner)
        .bind(second)
        .execute(pool)
        .await?;
    let imported_likes = expect(
        port,
        "GET",
        "/api/music/likes/imported",
        owner_cookie,
        "",
        200,
    )
    .await?;
    ensure!(
        imported_likes["tracks"][0]["id"] == second.to_string()
            && imported_likes["nextCursor"].is_null(),
        "bad imported likes DTO"
    );

    let event: Uuid = sqlx::query_scalar("SELECT gen_random_uuid()")
        .fetch_one(pool)
        .await?;
    let history_body =
        json!({"eventId":event,"trackId":first,"listenedMs":9000,"completed":true}).to_string();
    ensure!(
        expect(
            port,
            "POST",
            "/api/music/history",
            &owner_write,
            &history_body,
            200
        )
        .await?["recorded"]
            == true,
        "history was not recorded"
    );
    let history = expect(
        port,
        "GET",
        "/api/music/history?page=0",
        owner_cookie,
        "",
        200,
    )
    .await?;
    ensure!(
        history["entries"][0]["event"]["id"] == event.to_string()
            && history["entries"][0]["track"]["id"] == first.to_string(),
        "bad history DTO"
    );
    ensure!(
        expect(port, "GET", "/api/music/history", editor_cookie, "", 200).await?["entries"]
            == json!([]),
        "cross-user history leak"
    );
    expect(
        port,
        "DELETE",
        &format!("/api/music/history/{event}"),
        &format!("{owner_cookie}{origin}"),
        "",
        200,
    )
    .await?;
    let stale: Uuid = sqlx::query_scalar("SELECT gen_random_uuid()")
        .fetch_one(pool)
        .await?;
    let stale = json!({"eventId":stale,"trackId":first,"listenedMs":9000,"startedAt":"2000-01-01T00:00:00Z"}).to_string();
    ensure!(
        expect(
            port,
            "POST",
            "/api/music/history",
            &owner_write,
            &stale,
            200
        )
        .await?["recorded"]
            == false,
        "deleted history restored by stale episode"
    );
    ensure!(
        expect(
            port,
            "PATCH",
            "/api/music/preferences",
            &owner_write,
            r#"{"privateSession":true}"#,
            200
        )
        .await?["privateSession"]
            == true,
        "private mode did not enable"
    );
    ensure!(
        expect(
            port,
            "POST",
            "/api/music/history",
            &owner_write,
            &history_body,
            200
        )
        .await?["recorded"]
            == false,
        "private session recorded history"
    );
    expect(
        port,
        "PATCH",
        "/api/music/preferences",
        &owner_write,
        r#"{"privateSession":false}"#,
        200,
    )
    .await?;
    expect(
        port,
        "DELETE",
        "/api/music/history",
        &format!("{owner_cookie}{origin}"),
        "",
        200,
    )
    .await?;

    sqlx::query("INSERT INTO tracks(title,artist,stage,file_path) VALUES('100% Match','Artist','ready','/music/p.mp3'),('100X Match','Artist','ready','/music/x.mp3')")
        .execute(pool).await?;
    sqlx::query("INSERT INTO tracks(title,artist,stage,file_path) SELECT 'Page song '||n,'Artist','ready','/music/test.mp3' FROM generate_series(1,101) n")
        .execute(pool).await?;
    let library = expect(
        port,
        "GET",
        "/api/music/library?q=%25&page=0",
        owner_cookie,
        "",
        200,
    )
    .await?;
    ensure!(
        library["tracks"]
            .as_array()
            .context("missing search tracks")?
            .len()
            == 1
            && library["tracks"][0]["title"] == "100% Match"
            && library["nextPage"].is_null(),
        "literal search escaping failed"
    );
    let library = expect(
        port,
        "GET",
        "/api/music/library?q=Page&page=0",
        owner_cookie,
        "",
        200,
    )
    .await?;
    ensure!(
        library["tracks"]
            .as_array()
            .context("missing search tracks")?
            .len()
            == 100
            && library["nextPage"] == 1,
        "library pagination failed"
    );
    let library = expect(
        port,
        "GET",
        "/api/music/library?q=Page&page=1",
        owner_cookie,
        "",
        200,
    )
    .await?;
    ensure!(
        library["tracks"]
            .as_array()
            .context("missing next search tracks")?
            .len()
            == 1
            && library["nextPage"].is_null(),
        "next library page failed"
    );

    session_races(pool, port, owner, first, origin).await?;
    // Unknown or oversized persisted rules must never be reported as a fixed playlist.
    sqlx::query("UPDATE music_collections SET rules=$2::jsonb WHERE id=$1")
        .bind(smart)
        .bind(json!({"unknown":"x".repeat(17_000)}).to_string())
        .execute(pool)
        .await?;
    expect(port, "GET", browser_path, editor_cookie, "", 503).await?;
    expect(port, "GET", &smart_path, editor_cookie, "", 503).await?;
    expect(
        port,
        "PATCH",
        &smart_path,
        &editor_write,
        &json!({"action":"update","revision":2,"rules":{"order":"artist","limit":10}}).to_string(),
        400,
    )
    .await?;
    let _: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM users WHERE id=$1)")
        .bind(other)
        .fetch_one(pool)
        .await?;
    playlist_covers(pool, port, other, other_cookie, &other_write).await
}

async fn playlist_covers(
    pool: &PgPool,
    port: u16,
    user: Uuid,
    cookie: &str,
    write: &str,
) -> Result<()> {
    let mut tracks = Vec::new();
    for (title, album, art) in [
        ("1", Some("No art"), None),
        ("2", Some("Alpha"), Some("a")),
        ("3", Some(" alpha"), Some("a")),
        ("4", Some("Beta"), Some("b")),
        ("5", None, Some("c")),
        ("6", None, Some("d")),
        ("7", Some("Gamma"), Some("e")),
    ] {
        tracks.push(sqlx::query_scalar::<_, Uuid>("INSERT INTO tracks(title,artist,album,artwork_url,stage,file_path) VALUES($1,'Cover Artist',$2,$3,'ready','/music/cover.mp3') RETURNING id")
            .bind(title).bind(album).bind(art).fetch_one(pool).await?);
    }
    let path = "/api/music/collections";
    let fixed = expect(port, "POST", path, write, &json!({"title":"Fixed","trackIds":tracks}).to_string(), 201).await?;
    let smart = expect(port, "POST", path, write, &json!({"title":"Smart","rules":{"order":"artist","limit":100,"artist":"Cover Artist"}}).to_string(), 201).await?;
    expect(port, "POST", path, write, &json!({"title":"Empty"}).to_string(), 201).await?;
    let expected = json!([1, 3, 4, 5].map(|index: usize| format!("/api/artwork/{}", tracks[index])));
    let covers = |list: &Value, id: &Value| -> Value {
        let lists = list["collections"].as_array().cloned().unwrap_or_default();
        lists.iter().find(|item| item["id"] == *id).map(|item| item["artworkUrls"].clone()).unwrap_or_default()
    };
    let list = expect(port, "GET", path, cookie, "", 200).await?;
    for playlist in [&fixed, &smart] {
        ensure!(covers(&list, &playlist["id"]) == expected, "one tile per album, in order: {list}");
        let detail = format!("{path}/{}", playlist["id"].as_str().context("missing id")?);
        let detail = expect(port, "GET", &format!("{detail}?page=0"), cookie, "", 200).await?;
        ensure!(detail["artworkUrls"] == expected, "the playlist page shows another cover");
    }
    ensure!(
        list["collections"].as_array().is_some_and(|all| all.iter().any(|item| item["title"] == "Empty" && item["artworkUrls"] == json!([]))),
        "an empty playlist needs an empty cover"
    );

    sqlx::query("INSERT INTO music_history(user_id,track_id,listened_ms) VALUES($1,$2,30000)")
        .bind(user).bind(tracks[1]).execute(pool).await?;
    let home = expect(port, "GET", "/api/music/home", cookie, "", 200).await?;
    let tile = |home: &Value| home["quickPicks"].as_array().into_iter().flatten()
        .find(|tile| tile["id"] == fixed["id"]).cloned().unwrap_or_default();
    ensure!(tile(&home)["artworkUrls"] == expected && tile(&home)["imageUrl"] == expected[0], "{home}");

    let own = "https://example.invalid/cover.jpg";
    let fixed_path = format!("{path}/{}", fixed["id"].as_str().context("missing id")?);
    expect(port, "PATCH", &fixed_path, write, &json!({"action":"update","revision":1,"artworkUrl":own}).to_string(), 200).await?;
    let detail = expect(port, "GET", &fixed_path, cookie, "", 200).await?;
    ensure!(detail["artworkUrl"] == own && detail["artworkUrls"] == json!([]), "a chosen cover wins");
    expect(port, "PATCH", &fixed_path, write, &json!({"action":"update","revision":2,"artworkUrl":null}).to_string(), 200).await?;
    let detail = expect(port, "GET", &fixed_path, cookie, "", 200).await?;
    ensure!(detail["artworkUrls"] == expected, "the album cover did not come back");
    Ok(())
}

async fn session_races(
    pool: &PgPool,
    port: u16,
    owner: Uuid,
    track: Uuid,
    origin: &str,
) -> Result<()> {
    let cookie = "Cookie: mint_session=web_revoked_first\r\n";
    let revoked_hash = hash("web_revoked_first");
    sqlx::query("INSERT INTO sessions(id,user_id,expires_at,user_agent) VALUES($1,$2,now()+interval '1 hour','browser')")
        .bind(&revoked_hash).bind(owner).execute(pool).await?;
    let mut deleting = pool.begin().await?;
    sqlx::query("DELETE FROM sessions WHERE id=$1")
        .bind(&revoked_hash)
        .execute(&mut *deleting)
        .await?;
    let path = format!("/api/music/likes/{track}");
    let headers = format!("{cookie}{origin}");
    let write = tokio::spawn(async move { request(port, "DELETE", &path, &headers, "").await });
    wait_for_session_waiter(pool).await?;
    deleting.commit().await?;
    let rejected = write.await??;
    ensure!(
        rejected.status == 401,
        "write authorized after revocation: {}",
        rejected.status
    );
    let still_liked: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM music_likes WHERE user_id=$1 AND track_id=$2)",
    )
    .bind(owner)
    .bind(track)
    .fetch_one(pool)
    .await?;
    ensure!(still_liked, "revoked session changed likes");

    let winning_hash = hash("web_write_first");
    sqlx::query("INSERT INTO sessions(id,user_id,expires_at,user_agent) VALUES($1,$2,now()+interval '1 hour','browser')")
        .bind(&winning_hash).bind(owner).execute(pool).await?;
    let mut locked = pool.begin().await?;
    sqlx::query("SELECT track_id FROM music_likes WHERE user_id=$1 AND track_id=$2 FOR UPDATE")
        .bind(owner)
        .bind(track)
        .fetch_one(&mut *locked)
        .await?;
    let path = format!("/api/music/likes/{track}");
    let headers = format!("Cookie: mint_session=web_write_first\r\n{origin}");
    let write = tokio::spawn(async move { request(port, "DELETE", &path, &headers, "").await });
    wait_for_session_guard(pool, &winning_hash).await?;
    let revoke_pool = pool.clone();
    let hash_for_revoke = winning_hash.clone();
    let mut revoke = tokio::spawn(async move {
        sqlx::query("DELETE FROM sessions WHERE id=$1")
            .bind(hash_for_revoke)
            .execute(&revoke_pool)
            .await
    });
    ensure!(
        timeout(Duration::from_millis(100), &mut revoke)
            .await
            .is_err(),
        "session revocation bypassed the write guard"
    );
    locked.commit().await?;
    let written = write.await??;
    ensure!(
        written.status == 200,
        "authorized write did not finish: {}",
        written.status
    );
    ensure!(
        revoke.await??.rows_affected() == 1,
        "session was not revoked after the write"
    );
    let liked: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM music_likes WHERE user_id=$1 AND track_id=$2)",
    )
    .bind(owner)
    .bind(track)
    .fetch_one(pool)
    .await?;
    ensure!(!liked, "authorized write did not commit");
    Ok(())
}
