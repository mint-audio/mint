//! Explicit, bounded bootstrap operations. Nothing runs on library initialization.
use argon2::{
    password_hash::{rand_core::OsRng, PasswordHasher, SaltString},
    Argon2,
};
use sha2::{Digest, Sha256};
use sqlx::{Executor, PgPool, Postgres, Transaction};
use std::{
    ffi::CString,
    fmt,
    fs::File,
    io::Read,
    os::unix::{
        ffi::OsStrExt,
        fs::MetadataExt,
        io::{AsRawFd, FromRawFd},
    },
    path::{Component, Path},
    time::Duration,
};
use zeroize::Zeroizing;

struct Migration {
    version: i32,
    name: &'static str,
    checksum: &'static str,
    sql: &'static str,
}
include!("migrations.rs");

const LOCK_KEY: i64 = 0x4d494e545f425354;
const DEADLINE: Duration = Duration::from_secs(300);
const VERIFY_DEADLINE: Duration = Duration::from_secs(30);

/// Errors deliberately omit database diagnostics, SQL, input values, and credentials.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    InvalidInput,
    InconsistentHistory,
    MissingCoreTables,
    MissingActiveAdmin,
    MissingInitialAdminConfig,
    InactiveAdminExists,
    AdminEmailExists,
    UnsafePasswordFile,
    VerificationTimeout,
    Database,
    /// A timeout or failed COMMIT may have committed; inspect history/state before retrying.
    OutcomeUnknown,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidInput => "invalid bootstrap parameters",
            Self::InconsistentHistory => "inconsistent or unsupported migration history",
            Self::MissingCoreTables => "required bootstrap tables are missing",
            Self::MissingActiveAdmin => "no active approved admin",
            Self::MissingInitialAdminConfig => "initial admin configuration required",
            Self::InactiveAdminExists => "an inactive or unapproved admin already exists",
            Self::AdminEmailExists => "initial admin email already exists",
            Self::UnsafePasswordFile => "unsafe or unreadable password file",
            Self::VerificationTimeout => "bootstrap verification timed out",
            Self::Database => "bootstrap database operation failed",
            Self::OutcomeUnknown => "bootstrap outcome unknown; inspect state before retrying",
        })
    }
}
impl std::error::Error for Error {}

/// The number of migrations applied in this invocation.
#[derive(Debug, PartialEq, Eq)]
pub struct MigrationResult {
    pub applied: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub enum AdminResult {
    Created,
    EmailExists,
    AdminExists,
}

/// Explicit first-admin credentials; ignored when an active approved admin exists.
pub struct InitialAdminConfig<'a> {
    pub email: &'a str,
    pub name: &'a str,
    pub password_file: &'a Path,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InitializationAdmin {
    Existing,
    Created,
}

#[derive(Debug, PartialEq, Eq)]
pub struct InitializationResult {
    pub migrations_applied: usize,
    pub admin: InitializationAdmin,
}

// Walk each component through a directory fd so no symlink can be substituted.
fn open_no_symlinks(path: &Path) -> Result<File, Error> {
    let mut directory = File::open(if path.is_absolute() { "/" } else { "." })
        .map_err(|_| Error::UnsafePasswordFile)?;
    let mut components = path.components().peekable();
    while let Some(component) = components.next() {
        let name = match component {
            Component::RootDir | Component::CurDir => continue,
            Component::Normal(name) => name,
            _ => return Err(Error::UnsafePasswordFile),
        };
        let name = CString::new(name.as_bytes()).map_err(|_| Error::UnsafePasswordFile)?;
        let last = components.peek().is_none();
        let flags = libc::O_RDONLY
            | libc::O_CLOEXEC
            | libc::O_NOFOLLOW
            | libc::O_NONBLOCK
            | if last { 0 } else { libc::O_DIRECTORY };
        // The returned descriptor is owned immediately and all component names are NUL-free.
        let fd = unsafe { libc::openat(directory.as_raw_fd(), name.as_ptr(), flags) };
        if fd < 0 {
            return Err(Error::UnsafePasswordFile);
        }
        let file = unsafe { File::from_raw_fd(fd) };
        if last {
            return Ok(file);
        }
        directory = file;
    }
    Err(Error::UnsafePasswordFile)
}

/// Read a private, effective-user-owned regular file without following symlinks.
///
/// The returned password is zeroized on drop. Errors never include the path or contents.
pub fn read_password_file(path: &Path) -> Result<Zeroizing<String>, Error> {
    let file = open_no_symlinks(path)?;
    let metadata = file.metadata().map_err(|_| Error::UnsafePasswordFile)?;
    if !metadata.is_file()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.mode() & 0o077 != 0
        || metadata.len() > 1026
    {
        return Err(Error::UnsafePasswordFile);
    }
    let mut bytes = Zeroizing::new(Vec::new());
    file.take(1027)
        .read_to_end(&mut bytes)
        .map_err(|_| Error::UnsafePasswordFile)?;
    if bytes.len() > 1026 {
        return Err(Error::UnsafePasswordFile);
    }
    if bytes.last() == Some(&b'\n') {
        bytes.pop();
        if bytes.last() == Some(&b'\r') {
            bytes.pop();
        }
    }
    if bytes.is_empty() || bytes.len() > 1024 || bytes.contains(&0) {
        return Err(Error::UnsafePasswordFile);
    }
    let password = std::str::from_utf8(&bytes).map_err(|_| Error::UnsafePasswordFile)?;
    Ok(Zeroizing::new(password.to_owned()))
}

fn hash(migration: &Migration) -> String {
    hex::encode(Sha256::digest(migration.sql.as_bytes()))
}

fn validate_bundle() -> Result<(), Error> {
    if MIGRATIONS.is_empty() {
        return Err(Error::InconsistentHistory);
    }
    for (index, migration) in MIGRATIONS.iter().enumerate() {
        if usize::try_from(migration.version) != Ok(index)
            || !migration.name.starts_with(&format!("{index:04}_"))
            || hash(migration) != migration.checksum
        {
            return Err(Error::InconsistentHistory);
        }
    }
    Ok(())
}

async fn begin(pool: &PgPool) -> Result<Transaction<'_, Postgres>, Error> {
    validate_bundle()?;
    let mut tx = pool.begin().await.map_err(|_| Error::Database)?;
    // A waiter must see the preceding lock holder's committed state.
    tx.as_mut()
        .execute(sqlx::raw_sql(
            "SET TRANSACTION ISOLATION LEVEL READ COMMITTED;
         SET LOCAL search_path = pg_catalog, public;
         SET LOCAL lock_timeout = '10s';
         SET LOCAL statement_timeout = '60s';
         SET LOCAL idle_in_transaction_session_timeout = '60s';",
        ))
        .await
        .map_err(|_| Error::Database)?;
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(LOCK_KEY)
        .execute(&mut *tx)
        .await
        .map_err(|_| Error::Database)?;
    Ok(tx)
}

async fn history(tx: &mut Transaction<'_, Postgres>) -> Result<Option<usize>, Error> {
    let (legacy, own_schema, own_table): (bool, bool, bool) = sqlx::query_as(
        "SELECT to_regnamespace('drizzle') IS NOT NULL,
                to_regnamespace('mint_bootstrap') IS NOT NULL,
                EXISTS (SELECT 1 FROM pg_class
                        WHERE oid = to_regclass('mint_bootstrap.schema_migrations')
                          AND relkind = 'r')",
    )
    .fetch_one(&mut **tx)
    .await
    .map_err(|_| Error::Database)?;
    if legacy || (own_schema && !own_table) {
        return Err(Error::InconsistentHistory);
    }
    if !own_table {
        return Ok(None);
    }

    let rows: Vec<(i32, String, String)> = sqlx::query_as(
        "SELECT version, name, checksum FROM mint_bootstrap.schema_migrations
         ORDER BY version LIMIT $1",
    )
    .bind((MIGRATIONS.len() + 1) as i64)
    .fetch_all(&mut **tx)
    .await
    .map_err(|_| Error::InconsistentHistory)?;
    if rows.is_empty() || rows.len() > MIGRATIONS.len() {
        return Err(Error::InconsistentHistory);
    }
    for ((version, name, checksum), migration) in rows.iter().zip(MIGRATIONS) {
        if *version != migration.version || name != migration.name || checksum != migration.checksum
        {
            return Err(Error::InconsistentHistory);
        }
    }
    Ok(Some(rows.len()))
}

async fn require_core_tables(tx: &mut Transaction<'_, Postgres>) -> Result<(), Error> {
    let tables_present: bool = sqlx::query_scalar(
        "SELECT NOT EXISTS (
           SELECT 1 FROM (VALUES ('public', 'users'), ('public', 'tracks')) AS required(schema_name, table_name)
           WHERE NOT EXISTS (
             SELECT 1 FROM pg_catalog.pg_class c
             JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
             WHERE n.nspname = required.schema_name AND c.relname = required.table_name
               AND c.relkind IN ('r', 'p')
           )
         )",
    )
    .fetch_one(&mut **tx)
    .await
    .map_err(|_| Error::Database)?;
    if !tables_present {
        return Err(Error::MissingCoreTables);
    }
    Ok(())
}

async fn has_active_admin(tx: &mut Transaction<'_, Postgres>) -> Result<bool, Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM public.users WHERE role='admin' AND status='active' AND approved_at IS NOT NULL)",
    )
    .fetch_one(&mut **tx)
    .await
    .map_err(|_| Error::Database)
}

async fn verify_inner(pool: &PgPool) -> Result<(), Error> {
    validate_bundle()?;
    let mut tx = pool.begin().await.map_err(|_| Error::Database)?;
    tx.as_mut()
        .execute(sqlx::raw_sql(
            "SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY;
         SET LOCAL search_path = pg_catalog;
         SET LOCAL lock_timeout = '3s';
         SET LOCAL statement_timeout = '10s';
         SET LOCAL idle_in_transaction_session_timeout = '10s';",
        ))
        .await
        .map_err(|_| Error::Database)?;
    if history(&mut tx).await? != Some(MIGRATIONS.len()) {
        return Err(Error::InconsistentHistory);
    }
    require_core_tables(&mut tx).await?;
    if !has_active_admin(&mut tx).await? {
        return Err(Error::MissingActiveAdmin);
    }
    tx.rollback().await.map_err(|_| Error::Database)
}

/// Verify the complete pinned journal and an active approved admin in one read-only snapshot.
/// This checks only the core tables needed by bootstrap, not full physical schema parity.
pub async fn verify(pool: &PgPool) -> Result<(), Error> {
    tokio::time::timeout(VERIFY_DEADLINE, verify_inner(pool))
        .await
        .map_err(|_| Error::VerificationTimeout)?
}

/// Checksum of the original `0000_init`, before tables were later appended to it in place.
const ORIGINAL_BASELINE: &str = "412f75bb744204abeadcefea6a2b1dbbd33ba961f5dd69ded06512d057218f11";
const BASELINE_UPGRADE: &str = include_str!("../migrations/upgrades/0000_init_from_412f75bb.sql");

/// Bring a database built from the original baseline up to the current one, in the caller's
/// locked transaction, and record the current checksum. Anything else is left for `history`.
async fn upgrade_original_baseline(tx: &mut Transaction<'_, Postgres>) -> Result<(), Error> {
    let has_table: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM pg_class
                        WHERE oid = to_regclass('mint_bootstrap.schema_migrations') AND relkind = 'r')",
    )
    .fetch_one(&mut **tx)
    .await
    .map_err(|_| Error::Database)?;
    if !has_table {
        return Ok(());
    }
    let original: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM mint_bootstrap.schema_migrations
                        WHERE version = 0 AND name = '0000_init' AND checksum = $1)",
    )
    .bind(ORIGINAL_BASELINE)
    .fetch_one(&mut **tx)
    .await
    .map_err(|_| Error::Database)?;
    if !original {
        return Ok(());
    }
    tx.as_mut()
        .execute(sqlx::raw_sql(BASELINE_UPGRADE))
        .await
        .map_err(|_| Error::Database)?;
    sqlx::query("UPDATE mint_bootstrap.schema_migrations SET checksum = $1 WHERE version = 0")
        .bind(MIGRATIONS[0].checksum)
        .execute(&mut **tx)
        .await
        .map_err(|_| Error::Database)?;
    Ok(())
}

async fn apply_pending(tx: &mut Transaction<'_, Postgres>) -> Result<usize, Error> {
    upgrade_original_baseline(tx).await?;
    let applied = match history(tx).await? {
        Some(applied) => {
            require_core_tables(tx).await?;
            applied
        }
        None => {
            // Refuse unjournalled application objects, including standalone functions and types.
            let fresh: bool = sqlx::query_scalar(
                "SELECT to_regnamespace('public') IS NOT NULL
                 AND NOT EXISTS (SELECT 1 FROM pg_namespace
                                 WHERE nspname NOT IN ('public', 'information_schema')
                                   AND left(nspname, 3) <> 'pg_')
                 AND NOT EXISTS (SELECT 1 FROM pg_depend
                                 WHERE refclassid = 'pg_namespace'::regclass
                                   AND refobjid = to_regnamespace('public'))
                 AND NOT EXISTS (SELECT 1 FROM pg_extension WHERE extname <> 'plpgsql')
                 AND NOT EXISTS (SELECT 1 FROM pg_event_trigger)
                 AND NOT EXISTS (SELECT 1 FROM pg_publication)",
            )
            .fetch_one(&mut **tx)
            .await
            .map_err(|_| Error::Database)?;
            if !fresh {
                return Err(Error::InconsistentHistory);
            }
            tx.as_mut()
                .execute(sqlx::raw_sql(
                    "CREATE SCHEMA mint_bootstrap;
                 CREATE TABLE mint_bootstrap.schema_migrations (
                     version integer PRIMARY KEY,
                     name text NOT NULL,
                     checksum text NOT NULL,
                     applied_at timestamptz NOT NULL DEFAULT now()
                 )",
                ))
                .await
                .map_err(|_| Error::Database)?;
            0
        }
    };

    for migration in MIGRATIONS.iter().skip(applied) {
        tx.as_mut()
            .execute(sqlx::raw_sql(migration.sql))
            .await
            .map_err(|_| Error::Database)?;
        sqlx::query(
            "INSERT INTO mint_bootstrap.schema_migrations(version,name,checksum) VALUES($1,$2,$3)",
        )
        .bind(migration.version)
        .bind(migration.name)
        .bind(migration.checksum)
        .execute(&mut **tx)
        .await
        .map_err(|_| Error::Database)?;
    }
    Ok(MIGRATIONS.len() - applied)
}

async fn migrate_inner(pool: &PgPool) -> Result<MigrationResult, Error> {
    let mut tx = begin(pool).await?;
    let applied = apply_pending(&mut tx).await?;
    tx.commit().await.map_err(|_| Error::OutcomeUnknown)?;
    Ok(MigrationResult { applied })
}

/// Initialize an empty database or apply forward migrations to a matching Rust-owned history.
pub async fn migrate(pool: &PgPool) -> Result<MigrationResult, Error> {
    tokio::time::timeout(DEADLINE, migrate_inner(pool))
        .await
        .map_err(|_| Error::OutcomeUnknown)?
}

async fn lock_users(tx: &mut Transaction<'_, Postgres>) -> Result<(), Error> {
    // Blocks ordinary writers across the admin check and possible insertion.
    sqlx::query("LOCK TABLE public.users IN SHARE ROW EXCLUSIVE MODE")
        .execute(&mut **tx)
        .await
        .map_err(|_| Error::Database)?;
    Ok(())
}

async fn email_exists(tx: &mut Transaction<'_, Postgres>, email: &str) -> Result<bool, Error> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM public.users WHERE lower(email)=lower($1))")
        .bind(email)
        .fetch_one(&mut **tx)
        .await
        .map_err(|_| Error::Database)
}

async fn any_admin_exists(tx: &mut Transaction<'_, Postgres>) -> Result<bool, Error> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM public.users WHERE role='admin')")
        .fetch_one(&mut **tx)
        .await
        .map_err(|_| Error::Database)
}

async fn insert_admin(
    tx: &mut Transaction<'_, Postgres>,
    email: &str,
    name: &str,
    hash: &str,
) -> Result<(), Error> {
    let inserted = sqlx::query("INSERT INTO public.users(email,name,password_hash,role,status,approved_at) VALUES ($1,$2,$3,'admin','active',now()) ON CONFLICT (lower(email)) DO NOTHING")
        .bind(email).bind(name).bind(hash).execute(&mut **tx).await.map_err(|_| Error::Database)?;
    if inserted.rows_affected() != 1 {
        return Err(Error::InconsistentHistory);
    }
    Ok(())
}

fn validate_admin_identity(email: &str, name: &str) -> Result<(), Error> {
    if email.trim().is_empty()
        || email != email.trim()
        || email.len() > 320
        || name.trim().is_empty()
        || name.len() > 200
        || email.contains('\0')
        || name.contains('\0')
    {
        return Err(Error::InvalidInput);
    }
    Ok(())
}

fn hash_password(password: Zeroizing<String>) -> Result<String, Error> {
    Argon2::default()
        .hash_password(password.as_bytes(), &SaltString::generate(&mut OsRng))
        .map(|s| s.to_string())
        .map_err(|_| Error::Database)
}

async fn initialize_inner(
    pool: &PgPool,
    initial_admin: Option<InitialAdminConfig<'_>>,
) -> Result<InitializationResult, Error> {
    let mut tx = begin(pool).await?;
    let migrations_applied = apply_pending(&mut tx).await?;
    require_core_tables(&mut tx).await?;
    if history(&mut tx).await? != Some(MIGRATIONS.len()) {
        return Err(Error::InconsistentHistory);
    }
    lock_users(&mut tx).await?;
    let admin = if has_active_admin(&mut tx).await? {
        InitializationAdmin::Existing
    } else {
        if any_admin_exists(&mut tx).await? {
            return Err(Error::InactiveAdminExists);
        }
        let config = initial_admin.ok_or(Error::MissingInitialAdminConfig)?;
        validate_admin_identity(config.email, config.name)?;
        if email_exists(&mut tx, config.email).await? {
            return Err(Error::AdminEmailExists);
        }
        let password_file = config.password_file.to_path_buf();
        let password_hash = tokio::task::spawn_blocking(move || {
            let password = read_password_file(&password_file)?;
            hash_password(password)
        })
        .await
        .map_err(|_| Error::Database)??;
        insert_admin(&mut tx, config.email, config.name, &password_hash).await?;
        if !has_active_admin(&mut tx).await? {
            return Err(Error::MissingActiveAdmin);
        }
        InitializationAdmin::Created
    };
    tx.commit().await.map_err(|_| Error::OutcomeUnknown)?;
    Ok(InitializationResult {
        migrations_applied,
        admin,
    })
}

/// Initialize the pinned journal and an active approved admin in one locked transaction.
///
/// Existing active admins are never changed and need no first-admin configuration.
/// A pre-existing inactive/unapproved admin or an existing email prevents creation.
/// This trusted startup operation must never be exposed to untrusted requests.
/// On [`Error::OutcomeUnknown`], inspect the journal and users before retrying.
pub async fn initialize(
    pool: &PgPool,
    initial_admin: Option<InitialAdminConfig<'_>>,
) -> Result<InitializationResult, Error> {
    tokio::time::timeout(DEADLINE, initialize_inner(pool, initial_admin))
        .await
        .map_err(|_| Error::OutcomeUnknown)?
}

async fn admin_inner(
    pool: &PgPool,
    email: &str,
    name: &str,
    hash: &str,
) -> Result<AdminResult, Error> {
    let mut tx = begin(pool).await?;
    if history(&mut tx).await? != Some(MIGRATIONS.len()) {
        return Err(Error::InconsistentHistory);
    }
    lock_users(&mut tx).await?;
    if email_exists(&mut tx, email).await? {
        return Ok(AdminResult::EmailExists);
    }
    if any_admin_exists(&mut tx).await? {
        return Ok(AdminResult::AdminExists);
    }
    insert_admin(&mut tx, email, name, hash).await?;
    tx.commit().await.map_err(|_| Error::OutcomeUnknown)?;
    Ok(AdminResult::Created)
}

/// Create the initial active admin only if neither the email nor any admin already exists.
/// Call only from trusted administrative code; never expose this as a public endpoint.
pub async fn create_initial_admin(
    pool: &PgPool,
    email: &str,
    name: &str,
    password: &str,
) -> Result<AdminResult, Error> {
    validate_admin_identity(email, name)?;
    if password.is_empty() || password.len() > 1024 || password.contains('\0') {
        return Err(Error::InvalidInput);
    }
    let password = Zeroizing::new(password.to_owned());
    tokio::time::timeout(DEADLINE, async {
        let hashed = tokio::task::spawn_blocking(move || hash_password(password))
            .await
            .map_err(|_| Error::Database)??;
        admin_inner(pool, email, name, &hashed).await
    })
    .await
    .map_err(|_| Error::OutcomeUnknown)?
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_migration_in_the_folder_is_applied() {
        let files = std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/migrations")).unwrap();
        let files = files.filter(|file| file.as_ref().unwrap().file_name().to_string_lossy().ends_with(".sql")).count();
        assert_eq!(files, MIGRATIONS.len());
    }

    #[test]
    fn migration_order_and_hash_are_stable() {
        assert_eq!(validate_bundle(), Ok(()));
    }
}
