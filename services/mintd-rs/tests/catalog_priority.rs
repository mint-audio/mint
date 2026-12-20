use anyhow::{anyhow, ensure, Result};
use mint_pipeline_index::{
    catalog_priority::Synchronizer,
    proto::{
        analysis_media_client::AnalysisMediaClient,
        analysis_media_server::{AnalysisMedia, AnalysisMediaServer},
        AnalysisOriginalFingerprint, AnalysisOriginalRequest, AnalysisOriginalResponse,
    },
};
use sqlx::{
    postgres::{PgConnectOptions, PgPoolOptions},
    PgPool,
};
use std::{
    io::{BufRead, BufReader},
    net::TcpListener,
    os::unix::fs::DirBuilderExt,
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{sync::Notify, time::timeout};
use tonic::{Request, Response, Status};
use url::Url;

struct TestDirectory(PathBuf);

impl TestDirectory {
    fn new() -> Result<Self> {
        let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let path = std::env::current_dir()?
            .join(format!(".priority-fixture-{}-{nonce}", std::process::id()));
        std::fs::DirBuilder::new().mode(0o700).create(&path)?;
        Ok(Self(path))
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct TestMedia;

#[tonic::async_trait]
impl AnalysisMedia for TestMedia {
    type StreamOriginalStream =
        tonic::codegen::tokio_stream::Empty<std::result::Result<AnalysisOriginalResponse, Status>>;

    async fn inspect_original(
        &self,
        _: Request<AnalysisOriginalRequest>,
    ) -> std::result::Result<Response<AnalysisOriginalFingerprint>, Status> {
        Err(Status::unimplemented("no media in priority fixture"))
    }

    async fn stream_original(
        &self,
        _: Request<AnalysisOriginalRequest>,
    ) -> std::result::Result<Response<Self::StreamOriginalStream>, Status> {
        Err(Status::unimplemented("no media in priority fixture"))
    }
}

struct MediaServer(tokio::task::JoinHandle<()>);

impl Drop for MediaServer {
    fn drop(&mut self) {
        self.0.abort();
    }
}

async fn media_server() -> Result<(MediaServer, String)> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let url = format!("http://{address}");
    let incoming = tonic::codegen::tokio_stream::wrappers::TcpListenerStream::new(listener);
    let task = tokio::spawn(async move {
        let _ = tonic::transport::Server::builder()
            .add_service(AnalysisMediaServer::new(TestMedia))
            .serve_with_incoming(incoming)
            .await;
    });
    let server = MediaServer(task);
    let mut client = timeout(
        Duration::from_secs(5),
        AnalysisMediaClient::connect(url.clone()),
    )
    .await??;
    let status = timeout(
        Duration::from_secs(5),
        client.inspect_original(AnalysisOriginalRequest {
            id: String::new(),
            root: 0,
        }),
    )
    .await?
    .expect_err("fixture media unexpectedly returned an original");
    ensure!(
        status.code() == tonic::Code::Unimplemented,
        "fixture media did not respond"
    );
    Ok((server, url))
}

struct OwnedChild(Child);

impl Drop for OwnedChild {
    fn drop(&mut self) {
        if matches!(self.0.try_wait(), Ok(None) | Err(_)) {
            let _ = self.0.kill();
        }
        let _ = self.0.wait();
    }
}

async fn redis_server() -> Result<(OwnedChild, String)> {
    let executable = std::env::var("PRIORITY_TEST_REDIS_SERVER")?;
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    drop(listener);
    let mut child = OwnedChild(
        Command::new(executable)
            .args([
                "--bind",
                "127.0.0.1",
                "--port",
                &port.to_string(),
                "--protected-mode",
                "yes",
                "--save",
                "",
                "--appendonly",
                "no",
                "--dir",
                ".",
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?,
    );
    let output = child
        .0
        .stdout
        .take()
        .ok_or_else(|| anyhow!("Redis output"))?;
    let (ready, receiver) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let mut ready = Some(ready);
        for line in BufReader::new(output).lines().map_while(Result::ok) {
            if line.contains("Ready to accept connections") {
                if let Some(ready) = ready.take() {
                    let _ = ready.send(());
                }
            }
        }
    });
    timeout(Duration::from_secs(5), receiver).await??;
    ensure!(child.0.try_wait()?.is_none(), "test Redis stopped");
    let url = format!("redis://127.0.0.1:{port}/");
    let client = redis::Client::open(url.as_str())?;
    let mut conn = client.get_multiplexed_async_connection().await?;
    let reply: String = redis::cmd("PING").query_async(&mut conn).await?;
    ensure!(reply == "PONG", "test Redis did not respond");
    Ok((child, url))
}

fn id(number: u32) -> String {
    format!("00000000-0000-4000-8000-{number:012}")
}

fn database_options() -> Result<(PgConnectOptions, Url)> {
    ensure!(
        std::env::var("PRIORITY_TEST_ALLOW_CREATE").as_deref() == Ok("1"),
        "explicit isolated database creation permission is required"
    );
    let port = std::env::var("PRIORITY_TEST_PG_PORT")?.parse::<u16>()?;
    let user = std::env::var("PRIORITY_TEST_PG_USER")?;
    let password = std::fs::read_to_string(
        std::env::var_os("PRIORITY_TEST_PG_PASSWORD_FILE")
            .ok_or_else(|| anyhow!("test password file is required"))?,
    )?;
    let password = password.trim_end_matches(['\r', '\n']);
    let options = PgConnectOptions::new()
        .host("127.0.0.1")
        .port(port)
        .username(&user)
        .password(password)
        .database("postgres");
    let mut url = Url::parse(&format!("postgres://127.0.0.1:{port}/postgres"))?;
    url.set_username(&user)
        .map_err(|_| anyhow!("invalid test user"))?;
    url.set_password(Some(password))
        .map_err(|_| anyhow!("invalid test password"))?;
    Ok((options, url))
}

async fn cursor(
    conn: &mut redis::aio::MultiplexedConnection,
    key: &str,
) -> Result<(
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
)> {
    Ok(redis::cmd("HMGET")
        .arg(key)
        .arg("add")
        .arg("remove")
        .arg("seed_after")
        .arg("seed_complete")
        .query_async(conn)
        .await?)
}

async fn count_priority(pool: &PgPool, id: &str, provenance: &str) -> Result<i64> {
    Ok(sqlx::query_scalar(
        "SELECT count(*) FROM priority_artists WHERE entity_key=$1 AND provenance=$2",
    )
    .bind(format!("musicbrainz:global:artist:{id}"))
    .bind(provenance)
    .fetch_one(pool)
    .await?)
}

async fn exercise(library_url: String, catalog_url: String, redis_url: String) -> Result<()> {
    let library = PgPoolOptions::new()
        .max_connections(4)
        .connect(&library_url)
        .await?;
    let catalog = PgPoolOptions::new()
        .max_connections(4)
        .connect(&catalog_url)
        .await?;
    mint_bootstrap::migrate(&library).await?;
    sqlx::query(
        "INSERT INTO users (email,name,password_hash,role,status,approved_at) \
         VALUES ('fixture@example.invalid','Fixture','not-a-login','admin','active',now())",
    )
    .execute(&library)
    .await?;
    mint_catalog_rs::bootstrap::migrate(&catalog).await?;
    sqlx::raw_sql(
        "INSERT INTO artist_metadata (artist_name,musicbrainz_artist_id,status)
         SELECT 'artist-' || n, '00000000-0000-4000-8000-' || lpad(n::text,12,'0'), 'ready'
         FROM generate_series(1,125) n;
         INSERT INTO tracks (title,artist,existing_library_key)
         SELECT 'song','artist-' || n,'key-' || n FROM generate_series(1,125) n;
         INSERT INTO artist_metadata (artist_name,musicbrainz_artist_id,status) VALUES
         ('no-library','00000000-0000-4000-8000-000000000126','ready'),
         ('conflict','00000000-0000-4000-8000-000000000127','ready'),
         ('upper','00000000-0000-4000-8000-00000000012a','ready'),
         ('queued','00000000-0000-4000-8000-000000000129','queued'),
         ('invalid','NOT-AN-MBID','ready');
         INSERT INTO tracks (title,artist,existing_library_key,mb_artist_id) VALUES
         ('s','conflict','conflict-a',NULL),
         ('s','conflict','conflict-b','00000000-0000-4000-8000-000000000128'),
         ('s','upper','upper',upper('00000000-0000-4000-8000-00000000012a')),
         ('s','queued','queued',NULL),('s','invalid','invalid',NULL);",
    )
    .execute(&library)
    .await?;
    sqlx::raw_sql(
        "INSERT INTO priority_artists (entity_key,provenance)
         SELECT 'musicbrainz:global:artist:00000000-0000-4000-8000-' || lpad(n::text,12,'0'),
                'mint-library' FROM generate_series(200,254) n;
         INSERT INTO priority_artists (entity_key,provenance) VALUES
         ('musicbrainz:global:artist:00000000-0000-4000-8000-000000000001','mint-library'),
         ('musicbrainz:global:artist:00000000-0000-4000-8000-000000000129','mint-library'),
         ('musicbrainz:global:artist:00000000-0000-4000-8000-000000000200','manual'),
         ('musicbrainz:global:artist:00000000-0000-4000-8000-000000000001','curated'),
         ('apple:us:artist:legacy','mint-library');",
    )
    .execute(&catalog)
    .await?;

    let lost_ack = Arc::new(AtomicBool::new(true));
    let make_sync = |source: &str| {
        let list_pool = catalog.clone();
        let update_pool = catalog.clone();
        let lost_ack = lost_ack.clone();
        Synchronizer::new(
            source,
            &catalog_url,
            &redis_url,
            move |after: String| {
                let pool = list_pool.clone();
                async move {
                    mint_catalog_rs::list_library_priorities(&pool, &after)
                        .await
                        .map_err(anyhow::Error::from)
                }
            },
            move |add: Vec<String>, remove: Vec<String>| {
                let pool = update_pool.clone();
                let lost_ack = lost_ack.clone();
                async move {
                    mint_catalog_rs::update_priorities(&pool, &add, &remove).await?;
                    if lost_ack.swap(false, Ordering::SeqCst) {
                        return Err(anyhow!("synthetic lost acknowledgement"));
                    }
                    Ok(())
                }
            },
        )
    };
    let sync = make_sync(&library_url)?;
    let redis = redis::Client::open(redis_url.as_str())?;
    let mut conn = redis.get_multiplexed_async_connection().await?;

    // The catalog read succeeds, but a real transaction failure must not seed or advance.
    sqlx::query("ALTER TABLE jobs RENAME TO priority_fixture_jobs_unavailable")
        .execute(&catalog)
        .await?;
    ensure!(
        sync.sync_once().await.is_err(),
        "catalog failure was acknowledged"
    );
    sqlx::query("ALTER TABLE priority_fixture_jobs_unavailable RENAME TO jobs")
        .execute(&catalog)
        .await?;
    let cursors: Vec<String> = redis::cmd("KEYS")
        .arg("mint:catalog-priority:direct:*:cursor")
        .query_async(&mut conn)
        .await?;
    ensure!(cursors.len() == 1, "expected one owned priority state");
    let cursor_key = &cursors[0];
    let prefix = cursor_key.strip_suffix(":cursor").unwrap();
    let ids_key = format!("{prefix}:ids");
    let initial = cursor(&mut conn, cursor_key).await?;
    ensure!(
        initial == (None, None, Some("".into()), Some("0".into())),
        "failed transaction advanced a cursor"
    );
    let count: i64 = redis::cmd("ZCARD")
        .arg(&ids_key)
        .query_async(&mut conn)
        .await?;
    ensure!(count == 0, "failed transaction acknowledged IDs");
    ensure!(count_priority(&catalog, &id(2), "mint-library").await? == 0);

    // A committed catalog write with a lost acknowledgement is retried idempotently.
    ensure!(
        sync.sync_once().await.is_err(),
        "lost acknowledgement was accepted"
    );
    ensure!(count_priority(&catalog, &id(2), "mint-library").await? == 1);
    ensure!(cursor(&mut conn, cursor_key).await? == initial);
    sync.sync_once().await?;
    let after_first = cursor(&mut conn, cursor_key).await?;
    ensure!(after_first.0.as_deref() == Some(id(50).as_str()));
    ensure!(after_first
        .2
        .as_deref()
        .is_some_and(|value| !value.is_empty()));
    ensure!(after_first.3.as_deref() == Some("0"), "seed was not paged");

    // A new scheduler instance resumes both cursors, including the seed cursor.
    drop(sync);
    let restarted = make_sync(&library_url)?;
    restarted.sync_once().await?;
    let after_restart = cursor(&mut conn, cursor_key).await?;
    ensure!(after_restart.0.as_deref() == Some(id(100).as_str()));
    ensure!(
        after_restart.2 > after_first.2 && after_restart.3.as_deref() == Some("0"),
        "restart did not resume the seed page"
    );
    restarted.sync_once().await?;
    ensure!(
        cursor(&mut conn, cursor_key).await?.3.as_deref() == Some("1"),
        "seed did not finish"
    );
    for _ in 0..8 {
        restarted.sync_once().await?;
    }
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM priority_artists WHERE provenance='mint-library' \
         AND entity_key LIKE 'musicbrainz:global:artist:%'",
    )
    .fetch_one(&catalog)
    .await?;
    ensure!(
        total == 127,
        "preexisting stale priorities were not reconciled"
    );
    ensure!(count_priority(&catalog, &id(200), "mint-library").await? == 0);
    ensure!(count_priority(&catalog, &id(200), "manual").await? == 1);
    ensure!(count_priority(&catalog, &id(129), "mint-library").await? == 1);
    ensure!(count_priority(&catalog, &id(126), "mint-library").await? == 0);
    ensure!(count_priority(&catalog, &id(127), "mint-library").await? == 0);
    ensure!(
        count_priority(
            &catalog,
            "00000000-0000-4000-8000-00000000012a",
            "mint-library"
        )
        .await?
            == 1
    );
    let other_source: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM priority_artists WHERE entity_key='apple:us:artist:legacy' \
         AND provenance='mint-library'",
    )
    .fetch_one(&catalog)
    .await?;
    ensure!(other_source == 1, "unrelated source was changed");

    // Even an otherwise idle cycle must not report success while catalog reads fail.
    redis::cmd("HSET")
        .arg(cursor_key)
        .arg("add")
        .arg(id(999))
        .arg("remove")
        .arg(id(999))
        .query_async::<i64>(&mut conn)
        .await?;
    let before = cursor(&mut conn, cursor_key).await?;
    sqlx::query("ALTER TABLE priority_artists RENAME TO priority_fixture_unavailable")
        .execute(&catalog)
        .await?;
    ensure!(
        restarted.sync_once().await.is_err(),
        "unavailable catalog was reported as success"
    );
    ensure!(cursor(&mut conn, cursor_key).await? == before);
    sqlx::query("ALTER TABLE priority_fixture_unavailable RENAME TO priority_artists")
        .execute(&catalog)
        .await?;
    redis::cmd("HSET")
        .arg(cursor_key)
        .arg("add")
        .arg("")
        .arg("remove")
        .arg("")
        .query_async::<i64>(&mut conn)
        .await?;

    sqlx::raw_sql(
        "UPDATE artist_metadata SET status='ambiguous' WHERE artist_name='artist-1';
         UPDATE artist_metadata SET status='not_found' WHERE artist_name='artist-80';
         UPDATE artist_metadata SET status='queued' WHERE artist_name='artist-2';
         UPDATE tracks SET existing_library_key=NULL WHERE artist='artist-120';",
    )
    .execute(&library)
    .await?;
    for _ in 0..8 {
        restarted.sync_once().await?;
    }
    for number in [1, 80, 120] {
        ensure!(count_priority(&catalog, &id(number), "mint-library").await? == 0);
    }
    ensure!(count_priority(&catalog, &id(1), "curated").await? == 1);
    ensure!(count_priority(&catalog, &id(2), "mint-library").await? == 1);

    // A poisoned catalog identity rolls back the batch and leaves all cursors unchanged.
    let bad_id = id(300);
    sqlx::query(
        "INSERT INTO artist_metadata (artist_name,musicbrainz_artist_id,status) \
         VALUES ('bad-root',$1,'ready')",
    )
    .bind(&bad_id)
    .execute(&library)
    .await?;
    sqlx::query(
        "INSERT INTO tracks (title,artist,existing_library_key) VALUES ('s','bad-root','bad-root')",
    )
    .execute(&library)
    .await?;
    sqlx::query(
        "INSERT INTO entities(key,source,origin,quality,country,kind,provider_id,title,artist,album,genres,url,document) \
         VALUES ($1,'apple','apple',1,'global','artist',$2,'Wrong source','','',ARRAY[]::text[],'','Wrong source')",
    )
    .bind(format!("musicbrainz:global:artist:{bad_id}"))
    .bind(&bad_id)
    .execute(&catalog)
    .await?;
    redis::cmd("HSET")
        .arg(cursor_key)
        .arg("add")
        .arg(id(299))
        .query_async::<i64>(&mut conn)
        .await?;
    let before = cursor(&mut conn, cursor_key).await?;
    ensure!(
        restarted.sync_once().await.is_err(),
        "conflicting identity was accepted"
    );
    ensure!(cursor(&mut conn, cursor_key).await? == before);
    ensure!(count_priority(&catalog, &bad_id, "mint-library").await? == 0);
    sqlx::query("DELETE FROM entities WHERE key=$1")
        .bind(format!("musicbrainz:global:artist:{bad_id}"))
        .execute(&catalog)
        .await?;
    restarted.sync_once().await?;
    ensure!(count_priority(&catalog, &bad_id, "mint-library").await? == 1);

    // A different source cannot adopt this catalog's acknowledged IDs.
    let mut different_source = Url::parse(&library_url)?;
    different_source
        .query_pairs_mut()
        .append_pair("options[search_path]", "public");
    let other = make_sync(different_source.as_str())?;
    let before = cursor(&mut conn, cursor_key).await?;
    ensure!(
        other.sync_once().await.is_err(),
        "another source adopted the catalog"
    );
    ensure!(cursor(&mut conn, cursor_key).await? == before);
    ensure!(
        make_sync(&catalog_url).is_err(),
        "same database was accepted"
    );

    // A competing scheduler cannot pass the source lock, and shutdown drains a cycle.
    redis::cmd("HSET")
        .arg(cursor_key)
        .arg("add")
        .arg("")
        .query_async::<i64>(&mut conn)
        .await?;
    let entered = Arc::new(Notify::new());
    let resume = Arc::new(Notify::new());
    let list_pool = catalog.clone();
    let update_pool = catalog.clone();
    let slow = Synchronizer::new(
        &library_url,
        &catalog_url,
        &redis_url,
        move |after: String| {
            let pool = list_pool.clone();
            async move {
                mint_catalog_rs::list_library_priorities(&pool, &after)
                    .await
                    .map_err(anyhow::Error::from)
            }
        },
        {
            let entered = entered.clone();
            let resume = resume.clone();
            move |add: Vec<String>, remove: Vec<String>| {
                let pool = update_pool.clone();
                let entered = entered.clone();
                let resume = resume.clone();
                async move {
                    entered.notify_one();
                    resume.notified().await;
                    mint_catalog_rs::update_priorities(&pool, &add, &remove).await?;
                    Ok(())
                }
            }
        },
    )?;
    let (stop, receiver) = tokio::sync::watch::channel(false);
    let running = tokio::spawn(slow.run(receiver));
    timeout(Duration::from_secs(5), entered.notified()).await?;
    stop.send(true)?;
    ensure!(
        !running.is_finished(),
        "shutdown did not drain the active operation"
    );
    ensure!(
        timeout(Duration::from_secs(5), restarted.sync_once())
            .await?
            .is_err(),
        "concurrent scheduler was not fenced"
    );
    let before_fence = cursor(&mut conn, cursor_key).await?;
    let before_ids: i64 = redis::cmd("ZCARD")
        .arg(&ids_key)
        .query_async(&mut conn)
        .await?;
    let lease_key = format!("{prefix}:lease");
    redis::cmd("SET")
        .arg(&lease_key)
        .arg("replacement-owner")
        .arg("PX")
        .arg(10_000)
        .query_async::<()>(&mut conn)
        .await?;
    resume.notify_one();
    timeout(Duration::from_secs(5), running).await???;
    ensure!(
        cursor(&mut conn, cursor_key).await? == before_fence,
        "a stale owner advanced the cursor"
    );
    let after_ids: i64 = redis::cmd("ZCARD")
        .arg(&ids_key)
        .query_async(&mut conn)
        .await?;
    ensure!(
        after_ids == before_ids,
        "a stale owner changed acknowledgements"
    );
    let replacement: Option<String> = redis::cmd("GET")
        .arg(&lease_key)
        .query_async(&mut conn)
        .await?;
    ensure!(replacement.as_deref() == Some("replacement-owner"));
    redis::cmd("DEL")
        .arg(&lease_key)
        .query_async::<i64>(&mut conn)
        .await?;
    restarted.sync_once().await?;

    // Exercise the real supervisor without any catalog bridge URL or token.
    let new_id = id(301);
    sqlx::query(
        "INSERT INTO artist_metadata (artist_name,musicbrainz_artist_id,status) \
         VALUES ('supervised',$1,'ready')",
    )
    .bind(&new_id)
    .execute(&library)
    .await?;
    sqlx::query(
        "INSERT INTO tracks (title,artist,existing_library_key) VALUES ('s','supervised','supervised')",
    )
    .execute(&library)
    .await?;
    redis::cmd("HSET")
        .arg(cursor_key)
        .arg("add")
        .arg(id(300))
        .query_async::<i64>(&mut conn)
        .await?;
    let scratch = TestDirectory::new()?;
    let (_media, media_url) = media_server().await?;
    let mut process = OwnedChild(
        Command::new(env!("CARGO_BIN_EXE_mintd-rs"))
            .env_clear()
            .env("MINTD_ROLES", "catalog-priority")
            .env("MINT_DATABASE_URL", &library_url)
            .env("CATALOG_DATABASE_URL", &catalog_url)
            .env("REDIS_URL", &redis_url)
            .env("MEDIA_GRPC_URL", media_url)
            .env("EXISTING_MUSIC_DIR", "/fictional-priority-library")
            .env("ANALYSIS_CACHE_DIR", &scratch.0)
            .env("FFMPEG_PATH", "/bin/true")
            .env("FFPROBE_PATH", "/bin/true")
            .env("ANALYSIS_REMOTE_ONLY", "true")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?,
    );
    timeout(Duration::from_secs(15), async {
        loop {
            ensure!(
                process.0.try_wait()?.is_none(),
                "priority supervisor exited"
            );
            if count_priority(&catalog, &new_id, "mint-library").await? == 1 {
                break Ok::<_, anyhow::Error>(());
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    })
    .await??;
    unsafe extern "C" {
        fn kill(pid: i32, signal: i32) -> i32;
    }
    ensure!(unsafe { kill(process.0.id() as i32, 15) } == 0);
    timeout(Duration::from_secs(5), async {
        loop {
            if let Some(status) = process.0.try_wait()? {
                ensure!(status.success(), "priority supervisor did not drain");
                break Ok::<_, anyhow::Error>(());
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await??;
    library.close().await;
    catalog.close().await;
    Ok(())
}

#[tokio::test]
#[ignore = "requires an isolated loopback PostgreSQL cluster and an owned Redis executable"]
async fn direct_priority_reconciles_real_databases_and_redis() -> Result<()> {
    let (options, mut url) = database_options()?;
    let admin = PgPoolOptions::new()
        .max_connections(2)
        .connect_with(options.clone())
        .await?;
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let library_name = format!("mint_priority_library_{}_{}", std::process::id(), nonce);
    let catalog_name = format!("mint_priority_catalog_{}_{}", std::process::id(), nonce);
    sqlx::query(&format!(
        "CREATE DATABASE {library_name} TEMPLATE template0"
    ))
    .execute(&admin)
    .await?;
    if let Err(error) = sqlx::query(&format!(
        "CREATE DATABASE {catalog_name} TEMPLATE template0"
    ))
    .execute(&admin)
    .await
    {
        sqlx::query(&format!("DROP DATABASE {library_name} WITH (FORCE)"))
            .execute(&admin)
            .await?;
        return Err(error.into());
    }
    url.set_path(&format!("/{library_name}"));
    let library_url = url.to_string();
    url.set_path(&format!("/{catalog_name}"));
    let catalog_url = url.to_string();
    let result = tokio::task::LocalSet::new()
        .run_until(async move {
            tokio::task::spawn_local(async move {
                let (_redis, redis_url) = redis_server().await?;
                exercise(library_url, catalog_url, redis_url).await
            })
            .await
            .map_err(|_| anyhow!("priority fixture task failed"))
            .and_then(|result| result)
        })
        .await;
    sqlx::query(&format!("DROP DATABASE {library_name} WITH (FORCE)"))
        .execute(&admin)
        .await?;
    sqlx::query(&format!("DROP DATABASE {catalog_name} WITH (FORCE)"))
        .execute(&admin)
        .await?;
    admin.close().await;
    result
}
