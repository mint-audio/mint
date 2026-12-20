use anyhow::{ensure, Context, Result};
use argon2::{password_hash::PasswordHash, Argon2, PasswordVerifier};
use mint_bootstrap::{
    create_initial_admin, initialize, migrate, verify, AdminResult, Error, InitialAdminConfig,
    InitializationAdmin, InitializationResult,
};
use sqlx::{postgres::PgConnectOptions, PgPool};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    net::IpAddr,
    os::unix::fs::{symlink, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

struct PasswordFixture(PathBuf);
impl PasswordFixture {
    fn new() -> Result<Self> {
        let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("admin_password_{}_{}", std::process::id(), nonce));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)?;
        file.write_all(b"test password \n\r\n")?;
        Ok(Self(path))
    }
}
impl Drop for PasswordFixture {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn initial_admin<'a>(email: &'a str, name: &'a str, path: &'a Path) -> InitialAdminConfig<'a> {
    InitialAdminConfig {
        email,
        name,
        password_file: path,
    }
}

async fn user_rows(pool: &PgPool) -> Result<Vec<String>> {
    Ok(
        sqlx::query_scalar("SELECT to_jsonb(u)::text FROM public.users u ORDER BY id")
            .fetch_all(pool)
            .await?,
    )
}

async fn no_bootstrap_schema(pool: &PgPool) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT to_regclass('public.users') IS NULL
            AND to_regclass('public.tracks') IS NULL
            AND to_regnamespace('mint_bootstrap') IS NULL",
    )
    .fetch_one(pool)
    .await?)
}

fn options(input: &str, password: &str) -> Result<PgConnectOptions> {
    let fail = || anyhow::anyhow!("invalid disposable test database URL");
    let url = url::Url::parse(input).map_err(|_| fail())?;
    let (_, rest) = input.split_once("://").ok_or_else(fail)?;
    let (authority, database) = rest.split_once('/').ok_or_else(fail)?;
    let (user, address) = authority.split_once('@').ok_or_else(fail)?;
    let (host, port) = if let Some(ipv6) = address.strip_prefix('[') {
        let (host, port) = ipv6.split_once("]:").ok_or_else(fail)?;
        (host, port)
    } else {
        address.split_once(':').ok_or_else(fail)?
    };
    let host: IpAddr = host.parse().map_err(|_| fail())?;
    let port: u16 = port.parse().map_err(|_| fail())?;
    let suffix = database
        .strip_prefix("mint_bootstrap_test")
        .ok_or_else(fail)?;
    ensure!(
        matches!(url.scheme(), "postgres" | "postgresql")
            && url.query().is_none()
            && url.fragment().is_none()
            && url.password().is_none()
            && host.is_loopback()
            && port != 0
            && !user.is_empty()
            && user
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
            && (suffix.is_empty() || (suffix.starts_with('_') && suffix.len() > 1))
            && database
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
            && database.len() <= 63,
        "invalid disposable test database URL"
    );
    let host = host.to_string();
    let options = PgConnectOptions::new_without_pgpass()
        .host(&host)
        .port(port)
        .username(user)
        .database(database)
        .password(password);
    Ok(options)
}

#[test]
fn url_guard() {
    for bad in [
        "postgres://ubuntu@localhost:55439/mint_bootstrap_test",
        "postgres://ubuntu@127.1:55439/mint_bootstrap_test",
        "postgres://ubuntu@192.0.2.1:55439/mint_bootstrap_test",
        "postgres://ubuntu@127.0.0.1:55439/mint_bootstrap_test?host=elsewhere",
        "postgres://ubuntu@127.0.0.1:55439/mint_library_test",
        "postgres://ubuntu@127.0.0.1:55439/mint_bootstrap_testing",
        "postgres://ubuntu:secret@127.0.0.1:55439/mint_bootstrap_test",
        "postgres://ubuntu@127.0.0.1:55439/mint_bootstrap_test/../mint_bootstrap_test",
        "postgres://ubuntu@127.0.0.1/mint_bootstrap_test",
    ] {
        assert!(options(bad, "").is_err());
    }
    assert!(options("postgres://ubuntu@127.0.0.1:55439/mint_bootstrap_test", "").is_ok());
    assert!(options("postgres://ci@[::1]:5432/mint_bootstrap_test_ci", "").is_ok());
}

#[tokio::test]
async fn admin_rejects_invalid_input_without_connecting() {
    let pool = sqlx::postgres::PgPoolOptions::new()
        .connect_lazy_with(PgConnectOptions::new_without_pgpass());
    for (email, name, password) in [
        ("", "name", "password"),
        (" user@example.test", "name", "password"),
        ("user@example.test", "", "password"),
        ("user@example.test", "name", ""),
        ("user@example.test", "name", "secret\0"),
    ] {
        assert_eq!(
            create_initial_admin(&pool, email, name, password).await,
            Err(Error::InvalidInput)
        );
    }
}

async fn history(pool: &PgPool) -> Result<Vec<(i32, String, String)>> {
    Ok(sqlx::query_as(
        "SELECT version,name,checksum FROM mint_bootstrap.schema_migrations ORDER BY version",
    )
    .fetch_all(pool)
    .await?)
}

fn migration_count() -> usize {
    fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations"))
        .expect("missing SQL migrations")
        .filter(|entry| {
            entry
                .as_ref()
                .is_ok_and(|entry| entry.path().extension().is_some_and(|ext| ext == "sql"))
        })
        .count()
}

async fn drop_database(admin: &PgPool, name: &str) -> Result<()> {
    ensure!(
        name.starts_with(&format!("mint_bootstrap_test_{}_", std::process::id()))
            && name.len() <= 63
            && name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'),
        "invalid disposable test database name"
    );
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(15);
    loop {
        match sqlx::query(&format!("DROP DATABASE \"{name}\""))
            .execute(admin)
            .await
        {
            Ok(_) => return Ok(()),
            Err(error)
                if error
                    .as_database_error()
                    .and_then(|error| error.code())
                    .as_deref()
                    == Some("55006")
                    && tokio::time::Instant::now() < deadline =>
            {
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
            Err(error) => return Err(error.into()),
        }
    }
}

#[tokio::test]
async fn cleanup_rejects_non_fixture_database_names_without_connecting() {
    let pool = sqlx::postgres::PgPoolOptions::new()
        .connect_lazy_with(PgConnectOptions::new_without_pgpass());
    let injected = format!(
        "mint_bootstrap_test_{}_1_verify\"; DROP DATABASE postgres;--",
        std::process::id()
    );
    for name in ["postgres", "mint_bootstrap_test", injected.as_str()] {
        assert!(drop_database(&pool, name).await.is_err());
    }
}

async fn database(
    admin: &PgPool,
    base: &PgConnectOptions,
    suffix: &str,
) -> Result<(String, PgPool)> {
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let name = format!(
        "mint_bootstrap_test_{}_{}_{}",
        std::process::id(),
        nonce,
        suffix
    );
    ensure!(
        name.len() <= 63
            && name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    );
    sqlx::query(&format!("CREATE DATABASE \"{name}\" TEMPLATE template0"))
        .execute(admin)
        .await?;
    let pool = match PgPool::connect_with(base.clone().database(&name)).await {
        Ok(pool) => pool,
        Err(error) => {
            sqlx::query(&format!("DROP DATABASE \"{name}\""))
                .execute(admin)
                .await?;
            return Err(error.into());
        }
    };
    Ok((name, pool))
}

/// The video game's radio stations go from a new Mint. On one that is in use, they go unless
/// somebody saved one or an administrator changed it. Running it again changes nothing.
async fn assert_game_stations_go(pool: &PgPool) -> Result<()> {
    let fewer_stations = include_str!("../migrations/0045_fewer_stations.sql");
    let left = || async {
        Ok::<_, anyhow::Error>(
            sqlx::query_scalar::<_, String>(
                "SELECT id FROM stations WHERE category='Grand Theft Auto VI' ORDER BY id",
            )
            .fetch_all(pool)
            .await?,
        )
    };
    sqlx::raw_sql(fewer_stations).execute(pool).await?;
    ensure!(left().await?.is_empty(), "a new Mint kept the game's stations");
    let others: i64 = sqlx::query_scalar("SELECT count(*) FROM stations").fetch_one(pool).await?;
    ensure!(others > 0, "the other stations went too");

    sqlx::raw_sql(
        "INSERT INTO users(id,email,name,password_hash) VALUES
           ('50000000-0000-4000-8000-000000000001','stations@example.test','Stations','fixture');
         INSERT INTO stations(id,kind,title,category,cover,created_at,updated_at) VALUES
           ('flash-fm','station','Flash FM','Grand Theft Auto VI','{}','2025-01-01','2025-01-01'),
           ('honey-fm','station','Honey FM','Grand Theft Auto VI','{}','2025-01-01','2025-02-01'),
           ('vice-city-fm','station','Vice City FM','Grand Theft Auto VI','{}','2025-01-01','2025-01-01'),
           ('my-own-fm','station','My own FM','Grand Theft Auto VI','{}','2025-01-01','2025-01-01');
         INSERT INTO saved_stations(user_id,station_id) VALUES
           ('50000000-0000-4000-8000-000000000001','flash-fm');
         INSERT INTO station_songs(title,artist) VALUES ('Kept','Artist'),('Gone','Artist');
         INSERT INTO station_tracks(station_id,position,title,artist) VALUES
           ('flash-fm',0,'Kept','Artist'),('vice-city-fm',0,'Gone','Artist');",
    )
    .execute(pool)
    .await?;
    sqlx::raw_sql(fewer_stations).execute(pool).await?;
    sqlx::raw_sql(fewer_stations).execute(pool).await?;
    ensure!(left().await? == ["flash-fm", "honey-fm", "my-own-fm"], "{:?}", left().await?);
    let songs: Vec<String> = sqlx::query_scalar("SELECT title FROM station_songs WHERE artist='Artist' ORDER BY title")
        .fetch_all(pool)
        .await?;
    ensure!(songs == ["Kept"], "{songs:?}");
    sqlx::raw_sql(
        "DELETE FROM stations WHERE category='Grand Theft Auto VI';
         DELETE FROM station_songs WHERE artist='Artist';
         DELETE FROM users WHERE email='stations@example.test';",
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Versions took the place of Mint's own hunt for best copies: what the administrator chose stays, and a hunt that wasn't
/// over goes on, as every plugin counts as new once.
async fn assert_versions_take_over(pool: &PgPool) -> Result<()> {
    let before = "DROP TABLE better_runs;
        ALTER TABLE better_asks DROP COLUMN source, DROP COLUMN tries;
        CREATE INDEX better_asks_server_idx ON better_asks (asked_at) WHERE server;
        ALTER TABLE source_settings RENAME COLUMN versions_sources TO upgrade_sources;
        ALTER TABLE source_settings DROP COLUMN versions_when_added, ADD COLUMN upgrade_automatically boolean DEFAULT false NOT NULL,
            ADD COLUMN upgrade_started_at timestamptz, ADD COLUMN upgrade_rose_at timestamptz, ADD COLUMN upgrade_more boolean DEFAULT false NOT NULL;
        ALTER TABLE connected_devices DROP COLUMN heard_at;
        DELETE FROM better_asks;";
    sqlx::raw_sql("INSERT INTO tracks(id,title,artist,stage) VALUES ('20000000-0000-4000-8000-000000000047','Hunted','Artist','ready')").execute(pool).await?;
    for (automatic, more, state, when, sources) in [
        (true, false, "done", "auto", "a=4"),
        (true, true, "done", "auto", "none=0"),
        (true, false, "waiting", "auto", "none=0"),
        (false, false, "working", "ask", "none=0"),
        (false, true, "done", "ask", "a=4"),
    ] {
        sqlx::raw_sql(before).execute(pool).await?;
        sqlx::query("UPDATE source_settings SET upgrade_automatically=$1,upgrade_more=$2,upgrade_sources=ARRAY['a=4']").bind(automatic).bind(more).execute(pool).await?;
        sqlx::query("INSERT INTO better_asks(track_id,server,state) VALUES ('20000000-0000-4000-8000-000000000047',true,$1)").bind(state).execute(pool).await?;
        sqlx::raw_sql(include_str!("../migrations/0047_versions.sql")).execute(pool).await?;
        let (now, kept): (String, Vec<String>) = sqlx::query_as("SELECT versions_when_added,versions_sources FROM source_settings").fetch_one(pool).await?;
        ensure!(now == when && kept == [sources], "{automatic} {more} {state}: {now} {kept:?}");
        let ended: String = sqlx::query_scalar("SELECT state FROM better_asks").fetch_one(pool).await?;
        ensure!(ended == if state == "done" { "done" } else { "stopped" }, "{ended}");
    }
    sqlx::raw_sql("DELETE FROM tracks WHERE title='Hunted'; UPDATE source_settings SET versions_when_added=DEFAULT,versions_sources=DEFAULT").execute(pool).await?;
    Ok(())
}

async fn assert_revision_fence(pool: &PgPool) -> Result<()> {
    let index: String = sqlx::query_scalar(
        "SELECT pg_get_indexdef(i.indexrelid)
         FROM pg_index i
         WHERE i.indexrelid=to_regclass('public.search_request_enrichment_work_idx')
           AND i.indrelid='public.search_requests'::regclass
           AND i.indisvalid AND i.indisready AND i.indnkeyatts=2 AND i.indnatts=2",
    )
    .fetch_one(pool)
    .await?;
    for part in [
        "(updated_at, id)",
        "WHERE",
        "'active'",
        "'queued'",
        "'running'",
    ] {
        ensure!(index.contains(part), "revision work index is incorrect");
    }

    let user: String = sqlx::query_scalar(
        "INSERT INTO users(email,name,password_hash) VALUES ('fence@example.test','Fence','fixture') RETURNING id::text",
    )
    .fetch_one(pool)
    .await?;
    let id: String = sqlx::query_scalar(
        "INSERT INTO search_requests(user_id,query,normalized_query)
         VALUES ($1::uuid,'Fence query','Fence query') RETURNING id::text",
    )
    .bind(user)
    .fetch_one(pool)
    .await?;
    let initial: i64 =
        sqlx::query_scalar("SELECT enrichment_revision FROM search_requests WHERE id=$1::uuid")
            .bind(&id)
            .fetch_one(pool)
            .await?;
    ensure!(initial == 0);
    let claimed: i64 = sqlx::query_scalar(
        "UPDATE search_requests SET enrichment_status='running'
         WHERE id=$1::uuid RETURNING enrichment_revision",
    )
    .bind(&id)
    .fetch_one(pool)
    .await?;
    ensure!(claimed == 1);
    let changed: i64 = sqlx::query_scalar(
        "UPDATE search_requests SET query='Changed', enrichment_revision=-100
         WHERE id=$1::uuid RETURNING enrichment_revision",
    )
    .bind(&id)
    .fetch_one(pool)
    .await?;
    ensure!(
        changed == 2,
        "trigger must override an explicitly supplied revision"
    );
    let stale = sqlx::query(
        "UPDATE search_requests SET enrichment_status='complete'
         WHERE id=$1::uuid AND status='active' AND enrichment_status='running' AND enrichment_revision=$2",
    )
    .bind(&id)
    .bind(claimed)
    .execute(pool)
    .await?;
    ensure!(stale.rows_affected() == 0, "stale completion was accepted");
    let state: (String, i64) = sqlx::query_as(
        "SELECT enrichment_status::text,enrichment_revision FROM search_requests WHERE id=$1::uuid",
    )
    .bind(&id)
    .fetch_one(pool)
    .await?;
    ensure!(state == ("running".into(), changed));
    let completed: i64 = sqlx::query_scalar(
        "UPDATE search_requests SET enrichment_status='complete'
         WHERE id=$1::uuid AND status='active' AND enrichment_status='running' AND enrichment_revision=$2
         RETURNING enrichment_revision",
    )
    .bind(&id)
    .bind(changed)
    .fetch_one(pool)
    .await?;
    ensure!(completed == 3, "current completion must advance the fence");
    let no_op: i64 = sqlx::query_scalar(
        "UPDATE search_requests SET query=query WHERE id=$1::uuid RETURNING enrichment_revision",
    )
    .bind(id)
    .fetch_one(pool)
    .await?;
    ensure!(no_op == 4, "every update must advance the fence");
    Ok(())
}

#[tokio::test]
#[ignore = "requires an explicitly configured disposable PostgreSQL cluster"]
async fn isolated_initialize_contract() -> Result<()> {
    ensure!(
        std::env::var("BOOTSTRAP_TEST_ALLOW_CREATE").as_deref() == Ok("1"),
        "database creation not explicitly enabled"
    );
    let password = match (
        std::env::var("BOOTSTRAP_TEST_PASSWORD_FILE").ok(),
        std::env::var("BOOTSTRAP_TEST_PASSWORD").ok(),
    ) {
        (Some(path), None) => fs::read_to_string(path)?
            .trim_end_matches(['\r', '\n'])
            .to_owned(),
        (None, Some(password)) => password,
        _ => anyhow::bail!("specify exactly one test password source"),
    };
    let target = options(&std::env::var("BOOTSTRAP_TEST_URL")?, &password)?;
    let admin = PgPool::connect_with(target.clone().database("postgres")).await?;
    let mut databases = Vec::new();
    let result: Result<()> = async {
        for suffix in ["fresh_init", "conflict", "inactive", "concurrent", "core"] {
            databases.push(database(&admin, &target, suffix).await?);
        }
        let (_, fresh) = &databases[0];
        let (_, conflict) = &databases[1];
        let (_, inactive) = &databases[2];
        let (concurrent_name, concurrent) = &databases[3];
        let (_, missing_core) = &databases[4];
        let valid = PasswordFixture::new()?;
        let insecure = PasswordFixture::new()?;
        fs::set_permissions(&insecure.0, fs::Permissions::from_mode(0o644))?;
        let link_path = valid.0.with_extension("symlink");
        symlink(&valid.0, &link_path)?;
        let link = PasswordFixture(link_path);
        let missing = valid.0.with_extension("missing");

        ensure!(initialize(fresh, None).await == Err(Error::MissingInitialAdminConfig));
        ensure!(no_bootstrap_schema(fresh).await?);
        for path in [&missing, &insecure.0, &link.0] {
            ensure!(
                initialize(
                    fresh,
                    Some(initial_admin("admin@example.test", "Initial", path)),
                )
                .await
                    == Err(Error::UnsafePasswordFile)
            );
            ensure!(no_bootstrap_schema(fresh).await?);
        }
        ensure!(
            initialize(
                fresh,
                Some(initial_admin(" admin@example.test", "Initial", &missing))
            )
            .await
                == Err(Error::InvalidInput)
        );
        ensure!(no_bootstrap_schema(fresh).await?);

        ensure!(
            initialize(
                fresh,
                Some(initial_admin("admin@example.test", "Initial", &valid.0))
            )
            .await?
                == InitializationResult {
                    migrations_applied: migration_count(),
                    admin: InitializationAdmin::Created,
                }
        );
        verify(fresh).await?;
        let encoded: String =
            sqlx::query_scalar("SELECT password_hash FROM public.users WHERE role='admin'")
                .fetch_one(fresh)
                .await?;
        let hash = PasswordHash::new(&encoded).map_err(|_| anyhow::anyhow!("invalid hash"))?;
        ensure!(Argon2::default()
            .verify_password(b"test password \n", &hash)
            .is_ok());
        ensure!(Argon2::default().verify_password(b"wrong", &hash).is_err());
        let before_users = user_rows(fresh).await?;
        let before_history = history(fresh).await?;
        let existing = InitializationResult {
            migrations_applied: 0,
            admin: InitializationAdmin::Existing,
        };
        ensure!(initialize(fresh, None).await? == existing);
        ensure!(
            initialize(
                fresh,
                Some(initial_admin("admin@example.test", "", &missing))
            )
            .await?
                == existing
        );
        ensure!(user_rows(fresh).await? == before_users);
        ensure!(history(fresh).await? == before_history);

        migrate(conflict).await?;
        sqlx::query(
            "INSERT INTO users(email,name,password_hash,role,status)
             VALUES ('existing@example.test','Keep','unchanged','user','disabled')",
        )
        .execute(conflict)
        .await?;
        let conflict_users = user_rows(conflict).await?;
        let conflict_history = history(conflict).await?;
        ensure!(
            initialize(
                conflict,
                Some(initial_admin(
                    "EXISTING@example.test",
                    "Replacement",
                    &missing
                ))
            )
            .await
                == Err(Error::AdminEmailExists)
        );
        ensure!(user_rows(conflict).await? == conflict_users);
        ensure!(history(conflict).await? == conflict_history);
        ensure!(
            initialize(
                conflict,
                Some(initial_admin("new-admin@example.test", "New", &valid.0))
            )
            .await?
                == InitializationResult {
                    migrations_applied: 0,
                    admin: InitializationAdmin::Created,
                }
        );
        let preserved: String = sqlx::query_scalar(
            "SELECT to_jsonb(u)::text FROM users u WHERE email='existing@example.test'",
        )
        .fetch_one(conflict)
        .await?;
        ensure!(conflict_users == vec![preserved]);
        ensure!(user_rows(conflict).await?.len() == 2);

        migrate(inactive).await?;
        sqlx::query(
            "INSERT INTO users(email,name,password_hash,role,status,approved_at)
             VALUES ('inactive@example.test','Keep','unchanged','admin','disabled',now())",
        )
        .execute(inactive)
        .await?;
        let inactive_history = history(inactive).await?;
        for (status, approved) in [
            ("disabled", true),
            ("pending", false),
            ("denied", true),
            ("active", false),
        ] {
            sqlx::query(
                "UPDATE users SET status=$1::user_status,
                 approved_at=CASE WHEN $2 THEN now() ELSE NULL END
                 WHERE email='inactive@example.test'",
            )
            .bind(status)
            .bind(approved)
            .execute(inactive)
            .await?;
            let before = user_rows(inactive).await?;
            ensure!(
                initialize(
                    inactive,
                    Some(initial_admin("different@example.test", "New", &missing))
                )
                .await
                    == Err(Error::InactiveAdminExists)
            );
            ensure!(initialize(inactive, None).await == Err(Error::InactiveAdminExists));
            ensure!(user_rows(inactive).await? == before);
            ensure!(history(inactive).await? == inactive_history);
        }

        let repeatable_read_pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(2)
            .after_connect(|connection, _| {
                Box::pin(async move {
                    sqlx::query("SET default_transaction_isolation = 'repeatable read'")
                        .execute(connection)
                        .await?;
                    Ok(())
                })
            })
            .connect_with(target.clone().database(concurrent_name))
            .await?;
        let (one, two) = tokio::join!(
            initialize(
                &repeatable_read_pool,
                Some(initial_admin("one@example.test", "One", &valid.0)),
            ),
            initialize(
                &repeatable_read_pool,
                Some(initial_admin("two@example.test", "Two", &valid.0)),
            )
        );
        repeatable_read_pool.close().await;
        let (one, two) = (one?, two?);
        ensure!(matches!(
            (one.admin, two.admin),
            (InitializationAdmin::Created, InitializationAdmin::Existing)
                | (InitializationAdmin::Existing, InitializationAdmin::Created)
        ));
        let mut applied = [one.migrations_applied, two.migrations_applied];
        applied.sort();
        ensure!(applied == [0, migration_count()]);
        let users: Vec<(String, String)> =
            sqlx::query_as("SELECT email,name FROM users WHERE role='admin'")
                .fetch_all(concurrent)
                .await?;
        ensure!(
            users == vec![("one@example.test".into(), "One".into())]
                || users == vec![("two@example.test".into(), "Two".into())]
        );
        verify(concurrent).await?;

        migrate(missing_core).await?;
        sqlx::query(
            "INSERT INTO users(email,name,password_hash,role,status,approved_at)
             VALUES ('healthy@example.test','Keep','unchanged','admin','active',now())",
        )
        .execute(missing_core)
        .await?;
        let users = user_rows(missing_core).await?;
        let journal = history(missing_core).await?;
        sqlx::query("DROP TABLE public.tracks CASCADE")
            .execute(missing_core)
            .await?;
        ensure!(initialize(missing_core, None).await == Err(Error::MissingCoreTables));
        ensure!(user_rows(missing_core).await? == users);
        ensure!(history(missing_core).await? == journal);
        Ok(())
    }
    .await;
    let mut cleanup_error = None;
    for (name, pool) in databases {
        pool.close().await;
        if sqlx::query(&format!("DROP DATABASE \"{name}\""))
            .execute(&admin)
            .await
            .is_err()
        {
            cleanup_error = Some(anyhow::anyhow!("could not drop a disposable test database"));
        }
    }
    admin.close().await;
    if let Some(error) = cleanup_error {
        return Err(error);
    }
    result
}

#[tokio::test]
#[ignore = "requires an explicitly configured disposable PostgreSQL cluster"]
async fn isolated_verify_contract() -> Result<()> {
    ensure!(
        std::env::var("BOOTSTRAP_TEST_ALLOW_CREATE").as_deref() == Ok("1"),
        "database creation not explicitly enabled"
    );
    let password = match (
        std::env::var("BOOTSTRAP_TEST_PASSWORD_FILE").ok(),
        std::env::var("BOOTSTRAP_TEST_PASSWORD").ok(),
    ) {
        (Some(path), None) => fs::read_to_string(path)?
            .trim_end_matches(['\r', '\n'])
            .to_owned(),
        (None, Some(password)) => password,
        _ => anyhow::bail!("specify exactly one test password source"),
    };
    let target = options(&std::env::var("BOOTSTRAP_TEST_URL")?, &password)?;
    let admin = PgPool::connect_with(target.clone().database("postgres")).await?;
    let (name, pool) = database(&admin, &target, "verify").await?;
    let result: Result<()> = async {
        ensure!(verify(&pool).await == Err(Error::InconsistentHistory));
        migrate(&pool).await?;
        ensure!(verify(&pool).await == Err(Error::MissingActiveAdmin));
        sqlx::query("INSERT INTO public.users(email,name,password_hash,role,status,approved_at) VALUES ('verify@example.test','Test','unused','admin','active',NULL)")
            .execute(&pool).await?;
        ensure!(verify(&pool).await == Err(Error::MissingActiveAdmin));
        sqlx::query("UPDATE public.users SET approved_at=now(), status='pending'").execute(&pool).await?;
        ensure!(verify(&pool).await == Err(Error::MissingActiveAdmin));
        sqlx::query("UPDATE public.users SET status='active'").execute(&pool).await?;

        let before_history = history(&pool).await?;
        let before_schema: Vec<(String, String, String, String)> = sqlx::query_as(
            "SELECT table_schema::text, table_name::text, column_name::text, data_type::text
             FROM information_schema.columns WHERE table_schema IN ('public','mint_bootstrap')
             ORDER BY 1,2,ordinal_position",
        ).fetch_all(&pool).await?;
        ensure!(verify(&pool).await.is_ok());
        let mut advisory_holder = pool.begin().await?;
        sqlx::query("SELECT pg_advisory_xact_lock(('x4d494e545f425354'::bit(64))::bigint)")
            .execute(&mut *advisory_holder).await?;
        ensure!(verify(&pool).await.is_ok());
        advisory_holder.rollback().await?;
        ensure!(history(&pool).await? == before_history);
        let after_schema: Vec<(String, String, String, String)> = sqlx::query_as(
            "SELECT table_schema::text, table_name::text, column_name::text, data_type::text
             FROM information_schema.columns WHERE table_schema IN ('public','mint_bootstrap')
             ORDER BY 1,2,ordinal_position",
        ).fetch_all(&pool).await?;
        ensure!(before_schema == after_schema);
        let admins: i64 = sqlx::query_scalar("SELECT count(*) FROM public.users").fetch_one(&pool).await?;
        ensure!(admins == 1);

        sqlx::query("UPDATE mint_bootstrap.schema_migrations SET checksum='wrong' WHERE version=0").execute(&pool).await?;
        let mismatch_history = history(&pool).await?;
        ensure!(verify(&pool).await == Err(Error::InconsistentHistory));
        ensure!(history(&pool).await? == mismatch_history);
        sqlx::query("UPDATE mint_bootstrap.schema_migrations SET checksum=$1 WHERE version=0")
            .bind(&before_history.first().context("missing journal")?.2).execute(&pool).await?;
        sqlx::query("INSERT INTO mint_bootstrap.schema_migrations(version,name,checksum) VALUES(999,'extra','extra')").execute(&pool).await?;
        ensure!(verify(&pool).await == Err(Error::InconsistentHistory));
        sqlx::query("DELETE FROM mint_bootstrap.schema_migrations WHERE version=999").execute(&pool).await?;

        sqlx::query("DROP TABLE public.tracks CASCADE").execute(&pool).await?;
        ensure!(verify(&pool).await == Err(Error::MissingCoreTables));
        Ok(())
    }.await;
    pool.close().await;
    let cleanup = drop_database(&admin, &name).await;
    admin.close().await;
    cleanup.context("could not drop disposable test database")?;
    result
}

#[tokio::test]
#[ignore = "requires an explicitly configured disposable PostgreSQL cluster"]
async fn isolated_revision_migration_contract() -> Result<()> {
    ensure!(
        std::env::var("BOOTSTRAP_TEST_ALLOW_CREATE").as_deref() == Ok("1"),
        "database creation not explicitly enabled"
    );
    let password = match (
        std::env::var("BOOTSTRAP_TEST_PASSWORD_FILE").ok(),
        std::env::var("BOOTSTRAP_TEST_PASSWORD").ok(),
    ) {
        (Some(path), None) => fs::read_to_string(path)?
            .trim_end_matches(['\r', '\n'])
            .to_owned(),
        (None, Some(password)) => password,
        _ => anyhow::bail!("specify exactly one test password source"),
    };
    let target = options(&std::env::var("BOOTSTRAP_TEST_URL")?, &password)?;
    let admin = PgPool::connect_with(target.clone().database("postgres")).await?;
    let (name, pool) = database(&admin, &target, "revision").await?;
    let result: Result<()> = async {
        ensure!(migrate(&pool).await?.applied == migration_count());
        assert_game_stations_go(&pool).await?;
        assert_versions_take_over(&pool).await?;
        assert_revision_fence(&pool).await?;
        sqlx::raw_sql(
            "INSERT INTO users(id,email,name,password_hash,status) VALUES
               ('10000000-0000-4000-8000-000000000001','preserved@example.test','Preserved','unchanged','active');
             INSERT INTO tracks(id,title,artist,stage) VALUES
               ('20000000-0000-4000-8000-000000000001','Preserved','Artist','queued');
             INSERT INTO user_tracks(user_id,track_id,origin) VALUES
               ('10000000-0000-4000-8000-000000000001','20000000-0000-4000-8000-000000000001','request');",
        )
        .execute(&pool)
        .await?;
        let before: String = sqlx::query_scalar(
            "SELECT row_to_json(t)::text FROM tracks t WHERE title='Preserved'",
        )
        .fetch_one(&pool)
        .await?;
        ensure!(migrate(&pool).await?.applied == 0);
        let after: String = sqlx::query_scalar(
            "SELECT row_to_json(t)::text FROM tracks t WHERE title='Preserved'",
        )
        .fetch_one(&pool)
        .await?;
        ensure!(before == after);
        ensure!(sqlx::query(
            "INSERT INTO acquisition_jobs(track_id,requested_by,state)
             VALUES ('20000000-0000-4000-8000-000000000001','10000000-0000-4000-8000-000000000001','running')",
        )
        .execute(&pool)
        .await
        .is_err());
        sqlx::query(
            "INSERT INTO acquisition_jobs(track_id,requested_by)
             VALUES ('20000000-0000-4000-8000-000000000001','10000000-0000-4000-8000-000000000001')",
        )
        .execute(&pool)
        .await?;
        let background: bool = sqlx::query_scalar("SELECT background FROM acquisition_jobs")
            .fetch_one(&pool)
            .await?;
        ensure!(!background, "explicit acquisition must default to foreground");
        sqlx::raw_sql(
            "INSERT INTO djx_settings(key,value) VALUES ('growth','{\"enabled\":true}');
             INSERT INTO growth_artists(artist_id,name,tier,user_id)
             VALUES ('artist-id','Artist','full','10000000-0000-4000-8000-000000000001');
             INSERT INTO growth_albums(album_id,title,artist) VALUES ('album-id','Album','Artist');
             INSERT INTO workers(id,user_id,name,token_hash,token_hint,status)
             VALUES ('30000000-0000-4000-8000-000000000001','10000000-0000-4000-8000-000000000001',
                     'Worker','fixture','0001','active');
             INSERT INTO volunteer_tasks(track_id,video_id,title,artist,worker_id,status)
             VALUES ('20000000-0000-4000-8000-000000000001','fixture','Preserved','Artist',
                     '30000000-0000-4000-8000-000000000001','claimed');
             DELETE FROM workers WHERE id='30000000-0000-4000-8000-000000000001';",
        )
        .execute(&pool)
        .await?;
        let worker_unlinked: bool = sqlx::query_scalar("SELECT worker_id IS NULL FROM volunteer_tasks")
            .fetch_one(&pool)
            .await?;
        ensure!(worker_unlinked, "deleting a worker must preserve task state");
        Ok(())
    }.await;
    pool.close().await;
    let cleanup = drop_database(&admin, &name).await;
    admin.close().await;
    cleanup.context("could not drop disposable test database")?;
    result
}

#[tokio::test]
#[ignore = "requires an explicitly configured disposable PostgreSQL cluster"]
async fn isolated_postgres_contract() -> Result<()> {
    ensure!(
        std::env::var("BOOTSTRAP_TEST_ALLOW_CREATE").as_deref() == Ok("1"),
        "database creation not explicitly enabled"
    );
    let password = match (
        std::env::var("BOOTSTRAP_TEST_PASSWORD_FILE").ok(),
        std::env::var("BOOTSTRAP_TEST_PASSWORD").ok(),
    ) {
        (Some(path), None) => std::fs::read_to_string(path)?
            .trim_end_matches(['\r', '\n'])
            .to_owned(),
        (None, Some(password)) => password,
        _ => anyhow::bail!("specify exactly one test password source"),
    };
    let target = options(&std::env::var("BOOTSTRAP_TEST_URL")?, &password)?;
    let admin = PgPool::connect_with(target.clone().database("postgres")).await?;
    let mut databases = Vec::new();
    let result: Result<()> = async {
        for suffix in ["rust", "legacy", "unknown", "func", "journal"] {
            databases.push(database(&admin, &target, suffix).await?);
        }
        let (_, rust) = &databases[0];
        let (a, b) = tokio::join!(migrate(rust), migrate(rust));
        let mut counts = [a?.applied, b?.applied];
        counts.sort();
        ensure!(counts == [0, migration_count()]);
        ensure!(migrate(rust).await?.applied == 0);
        let mut blocker = rust.begin().await?;
        sqlx::query("LOCK TABLE users IN SHARE ROW EXCLUSIVE MODE")
            .execute(&mut *blocker).await?;
        ensure!(create_initial_admin(rust, "blocked@example.test", "Name", "test password").await == Err(Error::Database));
        blocker.rollback().await?;
        let count_before_retry: i64 = sqlx::query_scalar("SELECT count(*) FROM users").fetch_one(rust).await?;
        ensure!(count_before_retry == 0);
        let (a, b) = tokio::join!(
            create_initial_admin(rust, "same@example.test", "One", "test password"),
            create_initial_admin(rust, "SAME@example.test", "Two", "test password")
        );
        ensure!(matches!((&a, &b),
            (Ok(AdminResult::Created), Ok(AdminResult::EmailExists)) |
            (Ok(AdminResult::EmailExists), Ok(AdminResult::Created))));
        let same_count: i64 = sqlx::query_scalar("SELECT count(*) FROM users").fetch_one(rust).await?;
        ensure!(same_count == 1);
        let legacy = &databases[1].1;
        sqlx::raw_sql("CREATE SCHEMA drizzle;
                       CREATE TABLE drizzle.__drizzle_migrations(id serial PRIMARY KEY, hash text, created_at bigint);
                       INSERT INTO drizzle.__drizzle_migrations(hash,created_at) VALUES ('old',1793687038473);
                       CREATE TABLE tracks(title text);
                       INSERT INTO tracks VALUES ('preserve me');")
            .execute(legacy).await?;
        ensure!(migrate(legacy).await == Err(Error::InconsistentHistory));
        ensure!(initialize(legacy, None).await == Err(Error::InconsistentHistory));
        let preserved: (String, String, bool) = sqlx::query_as(
            "SELECT (SELECT title FROM tracks), (SELECT hash FROM drizzle.__drizzle_migrations),
                    to_regnamespace('mint_bootstrap') IS NULL",
        ).fetch_one(legacy).await?;
        ensure!(preserved == ("preserve me".into(), "old".into(), true));
        let unknown = &databases[2].1;
        sqlx::query("CREATE TABLE public.unjournalled(id integer)").execute(unknown).await?;
        ensure!(migrate(unknown).await == Err(Error::InconsistentHistory));
        ensure!(no_bootstrap_schema(unknown).await?);
        let func = &databases[3].1;
        sqlx::query("CREATE FUNCTION public.unjournalled() RETURNS integer LANGUAGE sql AS 'SELECT 1'")
            .execute(func).await?;
        ensure!(migrate(func).await == Err(Error::InconsistentHistory));
        ensure!(no_bootstrap_schema(func).await?);
        let journal = &databases[4].1;
        migrate(journal).await?;
        sqlx::query("DELETE FROM mint_bootstrap.schema_migrations").execute(journal).await?;
        ensure!(migrate(journal).await == Err(Error::InconsistentHistory));
        ensure!(history(journal).await?.is_empty());
        Ok(())
    }.await;
    for (name, pool) in databases {
        pool.close().await;
        drop_database(&admin, &name).await?;
    }
    admin.close().await;
    result
}
