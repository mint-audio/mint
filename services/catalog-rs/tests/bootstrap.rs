use std::{env, time::Duration};

use mint_catalog_rs::bootstrap;
use sqlx::{
    postgres::{PgConnectOptions, PgPoolOptions},
    PgPool,
};
use uuid::Uuid;

struct Database {
    name: String,
    pool: PgPool,
}

impl Database {
    async fn create(admin: &PgPool, options: &PgConnectOptions) -> Self {
        let name = format!("mint_catalog_bootstrap_{}", Uuid::new_v4().simple());
        sqlx::query(&format!("CREATE DATABASE {name} TEMPLATE template0"))
            .execute(admin)
            .await
            .unwrap();
        let pool = PgPoolOptions::new()
            .max_connections(4)
            .acquire_timeout(Duration::from_secs(10))
            .connect_with(options.clone().database(&name))
            .await
            .unwrap();
        Self { name, pool }
    }

    async fn cleanup(self, admin: &PgPool) {
        self.pool.close().await;
        sqlx::query(&format!("DROP DATABASE {} WITH (FORCE)", self.name))
            .execute(admin)
            .await
            .unwrap();
    }
}

fn admin_options() -> PgConnectOptions {
    assert_eq!(
        env::var("MINT_CATALOG_BOOTSTRAP_TEST_ALLOW_CREATE").as_deref(),
        Ok("1")
    );
    let path = env::var_os("MINT_CATALOG_BOOTSTRAP_TEST_PASSWORD_FILE")
        .expect("test password file is required");
    let password = std::fs::read_to_string(path).expect("test password file must be readable");
    let port: u16 = env::var("MINT_CATALOG_BOOTSTRAP_TEST_PORT")
        .expect("test PostgreSQL port is required")
        .parse()
        .expect("invalid test PostgreSQL port");
    let user =
        env::var("MINT_CATALOG_BOOTSTRAP_TEST_USER").expect("test database user is required");
    PgConnectOptions::new()
        .host("127.0.0.1")
        .port(port)
        .username(&user)
        .password(password.trim_end_matches(['\r', '\n']))
        .database("postgres")
}

async fn with_database<F, R>(test: F)
where
    F: FnOnce(PgPool) -> R,
    R: std::future::Future<Output = ()> + Send + 'static,
{
    let options = admin_options();
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .connect_with(options.clone())
        .await
        .unwrap();
    let database = Database::create(&admin, &options).await;
    let outcome = tokio::spawn(test(database.pool.clone())).await;
    database.cleanup(&admin).await;
    admin.close().await;
    outcome.unwrap();
}

#[tokio::test]
#[ignore = "requires an isolated loopback PostgreSQL cluster"]
async fn fresh_concurrent_and_repeat_startup_preserves_catalog() {
    with_database(|pool| async move {
        let (first, second) = tokio::join!(bootstrap::migrate(&pool), bootstrap::migrate(&pool));
        first.unwrap();
        second.unwrap();
        let history: Vec<(i32, String)> = sqlx::query_as(
            "SELECT version,name FROM mint_catalog_schema_migrations ORDER BY version",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(history, [(0, "0000_init".into())]);
        let initialized: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM host_budgets WHERE host='musicbrainz.org')
             AND EXISTS(SELECT 1 FROM catalog_budget WHERE singleton)
             AND EXISTS(SELECT 1 FROM source_controls WHERE source='musicbrainz' AND NOT paused)
             AND to_regclass('public.import_runs') IS NULL
             AND to_regclass('public.catalog_rs_tracklist_occurrences') IS NULL",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(initialized);
        sqlx::raw_sql(
            "CREATE SCHEMA musicbrainz;
             CREATE TABLE musicbrainz.replication_control(id integer PRIMARY KEY);
             INSERT INTO musicbrainz.replication_control VALUES (1);
             UPDATE source_controls SET paused=true WHERE source='musicbrainz';
             INSERT INTO entities(key,source,origin,quality,country,kind,provider_id,title,artist,album,genres,url,document)
             VALUES ('musicbrainz:global:artist:fixture','musicbrainz','musicbrainz',1,'global','artist',
                     'fixture','Artist','','',ARRAY[]::text[],'','Artist');",
        )
        .execute(&pool)
        .await
        .unwrap();
        bootstrap::migrate(&pool).await.unwrap();
        let (entity, paused, mirror, count): (String, bool, i32, i64) = sqlx::query_as(
            "SELECT (SELECT title FROM entities),
                    (SELECT paused FROM source_controls WHERE source='musicbrainz'),
                    (SELECT id FROM musicbrainz.replication_control),
                    (SELECT count(*) FROM mint_catalog_schema_migrations)",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!((entity, paused, mirror, count), ("Artist".into(), true, 1, 1));

        let checksum: String = sqlx::query_scalar("SELECT checksum FROM mint_catalog_schema_migrations")
            .fetch_one(&pool).await.unwrap();
        sqlx::query("UPDATE mint_catalog_schema_migrations SET checksum='invalid'")
            .execute(&pool)
            .await
            .unwrap();
        assert!(matches!(bootstrap::migrate(&pool).await, Err(bootstrap::Error::UnrecognizedSchema)));
        let stored_checksum: String = sqlx::query_scalar("SELECT checksum FROM mint_catalog_schema_migrations")
            .fetch_one(&pool).await.unwrap();
        assert_eq!(stored_checksum, "invalid");
        sqlx::query("UPDATE mint_catalog_schema_migrations SET checksum=$1")
            .bind(checksum)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("DROP TABLE chart_signals")
            .execute(&pool)
            .await
            .unwrap();
        assert!(matches!(bootstrap::migrate(&pool).await, Err(bootstrap::Error::UnrecognizedSchema)));
        assert!(sqlx::query_scalar::<_, bool>("SELECT to_regclass('public.chart_signals') IS NULL")
            .fetch_one(&pool).await.unwrap());
    })
    .await;
    with_database(|pool| async move {
        sqlx::query("CREATE SCHEMA musicbrainz")
            .execute(&pool)
            .await
            .unwrap();
        assert!(matches!(
            bootstrap::migrate(&pool).await,
            Err(bootstrap::Error::UnrecognizedSchema)
        ));
        assert!(sqlx::query_scalar::<_, bool>(
            "SELECT to_regnamespace('musicbrainz') IS NOT NULL
                    AND to_regclass('public.mint_catalog_schema_migrations') IS NULL",
        )
        .fetch_one(&pool)
        .await
        .unwrap());
    })
    .await;
}

#[tokio::test]
#[ignore = "requires an isolated loopback PostgreSQL cluster"]
async fn legacy_and_unrecognized_catalogs_are_untouched() {
    with_database(|pool| async move {
        sqlx::raw_sql(
            "CREATE TABLE catalog_schema(version integer PRIMARY KEY);
             INSERT INTO catalog_schema SELECT generate_series(1,14);
             CREATE TABLE import_runs(id integer PRIMARY KEY);
             INSERT INTO import_runs VALUES (42);",
        )
        .execute(&pool)
        .await
        .unwrap();
        assert!(matches!(
            bootstrap::migrate(&pool).await,
            Err(bootstrap::Error::UnrecognizedSchema)
        ));
        let data: (i32, i64, bool) = sqlx::query_as(
            "SELECT (SELECT id FROM import_runs), (SELECT count(*) FROM catalog_schema),
                    to_regclass('public.mint_catalog_schema_migrations') IS NULL",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(data, (42, 14, true));
    })
    .await;
    with_database(|pool| async move {
        sqlx::query("CREATE FUNCTION public.unrecognized() RETURNS int LANGUAGE sql AS 'SELECT 42'")
            .execute(&pool).await.unwrap();
        assert!(matches!(bootstrap::migrate(&pool).await, Err(bootstrap::Error::UnrecognizedSchema)));
        let data: (i32, bool, bool) = sqlx::query_as(
            "SELECT public.unrecognized(), to_regclass('public.mint_catalog_schema_migrations') IS NULL,
                    to_regclass('public.entities') IS NULL",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(data, (42, true, true));
    })
    .await;
}
