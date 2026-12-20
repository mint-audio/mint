use std::{fmt, time::Duration};

use sha2::{Digest, Sha256};
use sqlx::{Executor, PgPool, Postgres, Transaction};

struct Migration {
    name: &'static str,
    checksum: &'static str,
    sql: &'static str,
}

const MIGRATIONS: &[Migration] = &[Migration {
    name: "0000_init",
    checksum: "3e94f05acccc863a4b3dd2fa4031a19c9824bc50f7b4bb3a1e1f4de1e124d27d",
    sql: include_str!("../migrations/0000_init.sql"),
}];

#[derive(Debug)]
pub enum Error {
    UnrecognizedSchema,
    TimedOut,
    Database,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::UnrecognizedSchema => "unrecognized catalog schema; no changes were applied",
            Self::TimedOut => "catalog migration timed out; its outcome must be checked",
            Self::Database => "catalog migration failed",
        })
    }
}

impl std::error::Error for Error {}

impl From<sqlx::Error> for Error {
    fn from(_: sqlx::Error) -> Self {
        Self::Database
    }
}

/// Initialize an empty catalog or apply forward migrations to its recognized history.
/// The legacy catalog is never adopted or modified.
pub async fn migrate(pool: &PgPool) -> Result<(), Error> {
    tokio::time::timeout(Duration::from_secs(900), migrate_inner(pool))
        .await
        .map_err(|_| Error::TimedOut)?
}

async fn migrate_inner(pool: &PgPool) -> Result<(), Error> {
    if MIGRATIONS.is_empty()
        || MIGRATIONS.iter().enumerate().any(|(version, m)| {
            !m.name.starts_with(&format!("{version:04}_"))
                || format!("{:x}", Sha256::digest(m.sql.as_bytes())) != m.checksum
        })
    {
        return Err(Error::UnrecognizedSchema);
    }
    let mut tx = pool.begin().await?;
    tx.as_mut()
        .execute(sqlx::raw_sql(
            "SET TRANSACTION ISOLATION LEVEL READ COMMITTED;
             SET LOCAL search_path = pg_catalog;
             SET LOCAL lock_timeout = '10s';
             SET LOCAL statement_timeout = '60s';
             SELECT pg_advisory_xact_lock(71628401);",
        ))
        .await?;
    let applied = match history(&mut tx).await? {
        Some(applied) => {
            require_catalog_tables(&mut tx).await?;
            applied
        }
        None => {
            let fresh: bool = sqlx::query_scalar(
                "SELECT to_regnamespace('public') IS NOT NULL
                 AND NOT EXISTS (SELECT 1 FROM pg_namespace
                                 WHERE nspname NOT IN ('public', 'information_schema')
                                   AND left(nspname, 3) <> 'pg_')
                 AND NOT EXISTS (SELECT 1 FROM pg_depend
                                 WHERE refclassid='pg_namespace'::regclass
                                   AND refobjid=to_regnamespace('public'))
                 AND NOT EXISTS (SELECT 1 FROM pg_extension WHERE extname <> 'plpgsql')
                 AND NOT EXISTS (SELECT 1 FROM pg_event_trigger)
                 AND NOT EXISTS (SELECT 1 FROM pg_publication)",
            )
            .fetch_one(&mut *tx)
            .await?;
            if !fresh {
                return Err(Error::UnrecognizedSchema);
            }
            sqlx::query(
                "CREATE TABLE public.mint_catalog_schema_migrations (
                    version integer PRIMARY KEY,
                    name text NOT NULL,
                    checksum text NOT NULL,
                    applied_at timestamptz NOT NULL DEFAULT now()
                )",
            )
            .execute(&mut *tx)
            .await?;
            0
        }
    };

    if applied < MIGRATIONS.len() {
        sqlx::query("SET LOCAL search_path = public, pg_catalog")
            .execute(&mut *tx)
            .await?;
        for (version, migration) in MIGRATIONS.iter().enumerate().skip(applied) {
            tx.as_mut().execute(sqlx::raw_sql(migration.sql)).await?;
            sqlx::query(
                "INSERT INTO public.mint_catalog_schema_migrations(version,name,checksum)
                 VALUES ($1,$2,$3)",
            )
            .bind(version as i32)
            .bind(migration.name)
            .bind(migration.checksum)
            .execute(&mut *tx)
            .await?;
        }
        require_catalog_tables(&mut tx).await?;
    }
    tx.commit().await?;
    Ok(())
}

async fn history(tx: &mut Transaction<'_, Postgres>) -> Result<Option<usize>, Error> {
    let (legacy, journal, table): (bool, bool, bool) = sqlx::query_as(
        "SELECT EXISTS(SELECT 1 FROM unnest(ARRAY[
                  'public.catalog_schema', 'public.catalog_rs_mirror_migrations',
                  'public.catalog_rs_mirror_metadata_migration',
                  'public.catalog_rs_mirror_identity_migration',
                  'public.catalog_rs_tracklist_migrations'
                ]) AS legacy(name) WHERE to_regclass(name) IS NOT NULL),
                to_regclass('public.mint_catalog_schema_migrations') IS NOT NULL,
                EXISTS(SELECT 1 FROM pg_class
                       WHERE oid=to_regclass('public.mint_catalog_schema_migrations')
                         AND relkind='r')",
    )
    .fetch_one(&mut **tx)
    .await?;
    if legacy || journal && !table {
        return Err(Error::UnrecognizedSchema);
    }
    if !journal {
        return Ok(None);
    }
    let rows: Vec<(i32, String, String)> = sqlx::query_as(
        "SELECT version,name,checksum FROM public.mint_catalog_schema_migrations
         ORDER BY version LIMIT $1",
    )
    .bind((MIGRATIONS.len() + 1) as i64)
    .fetch_all(&mut **tx)
    .await
    .map_err(|_| Error::UnrecognizedSchema)?;
    if rows.is_empty()
        || rows.len() > MIGRATIONS.len()
        || rows.iter().zip(MIGRATIONS).enumerate().any(
            |(index, ((version, name, checksum), migration))| {
                *version != index as i32 || name != migration.name || checksum != migration.checksum
            },
        )
    {
        return Err(Error::UnrecognizedSchema);
    }
    Ok(Some(rows.len()))
}

async fn require_catalog_tables(tx: &mut Transaction<'_, Postgres>) -> Result<(), Error> {
    let present: bool = sqlx::query_scalar(
        "SELECT NOT EXISTS (
           SELECT 1 FROM unnest(ARRAY[
             'activity','album_tracklists','album_tracks','canonical_artists','canonical_songs',
             'catalog_budget','chart_signals','edges','entities','entity_annotations','entity_links',
             'host_budgets','jobs','priority_artists','source_controls','source_metrics',
             'vector_outbox','workers',
             'catalog_rs_mirror_generations','catalog_rs_mirror_media',
             'catalog_rs_mirror_occurrences','catalog_rs_mirror_current',
             'catalog_rs_tracklist_selection'
           ]) AS required(name)
           WHERE NOT EXISTS (SELECT 1 FROM pg_catalog.pg_class
                             WHERE oid=pg_catalog.to_regclass('public.' || name)
                               AND relkind='r')
         )
         AND EXISTS (SELECT 1 FROM pg_catalog.pg_class
                     WHERE oid=pg_catalog.to_regclass('public.entity_revision') AND relkind='S')
         AND (SELECT count(*) FROM pg_catalog.pg_attribute
              WHERE attrelid=pg_catalog.to_regclass('public.catalog_rs_mirror_generations')
                AND attname IN ('release_title','release_artist_id','release_artist_identity_status')
                AND NOT attisdropped)=3
         AND (SELECT count(*) FROM pg_catalog.pg_attribute
              WHERE attrelid=pg_catalog.to_regclass('public.catalog_rs_mirror_occurrences')
                AND attname IN ('track_artist_id','track_artist_identity_status')
                AND NOT attisdropped)=2",
    )
    .fetch_one(&mut **tx)
    .await?;
    if !present {
        return Err(Error::UnrecognizedSchema);
    }
    Ok(())
}
