//! Direct, bounded synchronization of Mint-library artist priorities.
use anyhow::{anyhow, Result};
use sha2::{Digest, Sha256};
use sqlx::{
    postgres::{PgConnectOptions, PgPoolOptions},
    PgPool, Postgres, Transaction,
};
use std::{future::Future, str::FromStr, time::Duration};
use tokio::{
    sync::watch,
    time::{timeout, timeout_at, Instant},
};
use url::Url;

const INTERVAL: Duration = Duration::from_secs(30);
const OPERATION_TIMEOUT: Duration = Duration::from_secs(40);
const LEASE_MILLIS: u64 = 60_000;
const PAGE_SIZE: usize = 50;
const IDENTITY: &str = r#"m.musicbrainz_artist_id COLLATE "C" ~ '^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$'
  and exists (select 1 from tracks t where t.artist COLLATE "C" = m.artist_name COLLATE "C" and t.existing_library_key is not null
    and (t.mb_artist_id is null or lower(t.mb_artist_id) COLLATE "C" = m.musicbrainz_artist_id COLLATE "C"))
  and not exists (select 1 from tracks t where t.artist COLLATE "C" = m.artist_name COLLATE "C" and t.existing_library_key is not null
    and t.mb_artist_id is not null and lower(t.mb_artist_id) COLLATE "C" <> m.musicbrainz_artist_id COLLATE "C")"#;

#[derive(Debug, PartialEq, Eq)]
struct DatabaseIdentity {
    host: String,
    port: u16,
    name: String,
    session_options: Vec<(String, String)>,
}

fn database_identity(url: &str) -> Result<DatabaseIdentity> {
    let parsed = Url::parse(url).map_err(|_| anyhow!("Invalid priority database configuration"))?;
    if !matches!(parsed.scheme(), "postgres" | "postgresql")
        || parsed.host_str().is_none()
        || parsed.path().trim_matches('/').is_empty()
        || parsed.fragment().is_some()
    {
        return Err(anyhow!("Invalid priority database configuration"));
    }
    let options = PgConnectOptions::from_str(url)
        .map_err(|_| anyhow!("Invalid priority database configuration"))?;
    let name = options
        .get_database()
        .filter(|name| !name.is_empty())
        .ok_or_else(|| anyhow!("Invalid priority database configuration"))?;
    let mut session_options: Vec<_> = parsed
        .query_pairs()
        .filter(|(key, _)| key == "options" || key.starts_with("options["))
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    session_options.sort_unstable();
    Ok(DatabaseIdentity {
        host: options.get_host().to_ascii_lowercase(),
        port: options.get_port(),
        name: name.to_owned(),
        session_options,
    })
}

fn identity_hash(identity: &DatabaseIdentity) -> String {
    let mut hash = Sha256::new();
    for part in [
        identity.host.as_str(),
        &identity.port.to_string(),
        identity.name.as_str(),
    ]
    .into_iter()
    .chain(
        identity
            .session_options
            .iter()
            .flat_map(|(name, value)| [name.as_str(), value.as_str()]),
    ) {
        hash.update((part.len() as u64).to_be_bytes());
        hash.update(part.as_bytes());
    }
    format!("{:x}", hash.finalize())
}

fn state_identity(library: &str, catalog: &str) -> Result<(String, String)> {
    let library = database_identity(library)?;
    let catalog = database_identity(catalog)?;
    if library.host == catalog.host && library.port == catalog.port && library.name == catalog.name
    {
        return Err(anyhow!("Mint and catalog must use distinct databases"));
    }
    let source = identity_hash(&library);
    let target = identity_hash(&catalog);
    Ok((format!("mint:catalog-priority:direct:{{{target}}}"), source))
}

fn valid_mbid(value: &str) -> bool {
    value.len() == 36
        && value.bytes().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                byte == b'-'
            } else {
                byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)
            }
        })
}

fn valid_page(ids: &[String], after: &str) -> bool {
    ids.len() <= PAGE_SIZE
        && ids.iter().all(|id| valid_mbid(id))
        && ids.first().is_none_or(|id| id.as_str() > after)
        && ids.windows(2).all(|pair| pair[0] < pair[1])
}

/// The callbacks must use the same catalog database named by `catalog_database`.
/// They list only canonical `mint-library` priorities and invoke the catalog's
/// validated, transactional priority entrypoint, respectively.
pub struct Synchronizer<L, U> {
    library: PgPool,
    redis: redis::Client,
    prefix: String,
    source: String,
    list: L,
    update: U,
}

impl<L, LF, U, UF> Synchronizer<L, U>
where
    L: Fn(String) -> LF + Send + Sync,
    LF: Future<Output = Result<Vec<String>>> + Send,
    U: Fn(Vec<String>, Vec<String>) -> UF + Send + Sync,
    UF: Future<Output = Result<()>> + Send,
{
    pub fn new(
        library_database: &str,
        catalog_database: &str,
        redis_url: &str,
        list: L,
        update: U,
    ) -> Result<Self> {
        let (prefix, source) = state_identity(library_database, catalog_database)?;
        let library = PgPoolOptions::new()
            .max_connections(1)
            .acquire_timeout(Duration::from_secs(10))
            .connect_lazy(library_database)
            .map_err(|_| anyhow!("Invalid priority database configuration"))?;
        let redis = redis::Client::open(redis_url)
            .map_err(|_| anyhow!("Invalid priority Redis configuration"))?;
        if matches!(
            redis.get_connection_info().addr(),
            redis::ConnectionAddr::TcpTls { insecure: true, .. }
        ) {
            return Err(anyhow!("Invalid priority Redis configuration"));
        }
        Ok(Self {
            library,
            redis,
            prefix,
            source,
            list,
            update,
        })
    }

    /// Poll until stopped. In-flight work is drained, and failures are retried.
    pub async fn run(self, mut stop: watch::Receiver<bool>) -> Result<()> {
        loop {
            if *stop.borrow() {
                return Ok(());
            }
            if self.sync_once().await.is_err() {
                eprintln!("catalog artist priorities unavailable; periodic maintenance will retry");
            }
            if *stop.borrow() {
                return Ok(());
            }
            tokio::select! {
                biased;
                _ = crate::stopped(&mut stop) => return Ok(()),
                _ = tokio::time::sleep(INTERVAL) => {}
            }
        }
    }

    /// Run one cycle. Errors never acknowledge a failed catalog update.
    pub async fn sync_once(&self) -> Result<()> {
        let deadline = Instant::now() + OPERATION_TIMEOUT;
        let mut transaction = timeout_at(deadline, self.library.begin())
            .await
            .map_err(|_| anyhow!("Catalog priority operation timed out"))??;
        let (acquired, lease): (bool, String) = timeout_at(
            deadline,
            sqlx::query_as(
                "select pg_try_advisory_xact_lock(hashtextextended('mint:catalog-priority:direct', 0)), \
                 pg_catalog.gen_random_uuid()::text",
            )
            .fetch_one(&mut *transaction),
        )
        .await
        .map_err(|_| anyhow!("Catalog priority operation timed out"))??;
        if !acquired {
            return Err(anyhow!(
                "Catalog priority synchronization is already running"
            ));
        }
        let mut conn = timeout_at(deadline, self.redis.get_multiplexed_async_connection())
            .await
            .map_err(|_| anyhow!("Catalog priority operation timed out"))??;
        let acquired = timeout_at(deadline, self.acquire(&mut conn, &lease))
            .await
            .map_err(|_| anyhow!("Catalog priority operation timed out"))??;
        if !acquired {
            return Err(anyhow!(
                "Catalog priority synchronization is already running"
            ));
        }

        let outcome = match timeout_at(
            deadline,
            self.sync_locked(&mut transaction, &mut conn, &lease),
        )
        .await
        {
            Ok(result) => result,
            Err(_) => Err(anyhow!("Catalog priority operation timed out")),
        };
        let released = timeout(Duration::from_secs(1), self.release(&mut conn, &lease)).await;
        drop(transaction);
        outcome?;
        match released {
            Ok(Ok(())) => Ok(()),
            _ => Err(anyhow!("Catalog priority lease release failed")),
        }
    }

    async fn acquire(
        &self,
        conn: &mut redis::aio::MultiplexedConnection,
        token: &str,
    ) -> Result<bool> {
        let script = r#"
            local ids_type = redis.call('TYPE', KEYS[1]).ok
            local cursor_type = redis.call('TYPE', KEYS[2]).ok
            local lease_type = redis.call('TYPE', KEYS[3]).ok
            if (ids_type ~= 'none' and ids_type ~= 'zset') or
               (cursor_type ~= 'none' and cursor_type ~= 'hash') or
               (lease_type ~= 'none' and lease_type ~= 'string') then
                return redis.error_reply('invalid priority state')
            end
            local owner = redis.call('HGET', KEYS[2], 'source')
            if owner and owner ~= ARGV[1] then
                return redis.error_reply('catalog already bound to another library')
            end
            if not owner and (cursor_type ~= 'none' or ids_type ~= 'none') then
                return redis.error_reply('unowned priority state')
            end
            if redis.call('EXISTS', KEYS[3]) == 1 then return 0 end
            if not owner then
                redis.call('HSET', KEYS[2], 'source', ARGV[1],
                    'seed_after', '', 'seed_complete', '0')
            end
            redis.call('SET', KEYS[3], ARGV[2], 'PX', ARGV[3])
            return 1
        "#;
        let acquired: i64 = redis::cmd("EVAL")
            .arg(script)
            .arg(3)
            .arg(format!("{}:ids", self.prefix))
            .arg(format!("{}:cursor", self.prefix))
            .arg(format!("{}:lease", self.prefix))
            .arg(&self.source)
            .arg(token)
            .arg(LEASE_MILLIS)
            .query_async(conn)
            .await?;
        Ok(acquired == 1)
    }

    async fn release(
        &self,
        conn: &mut redis::aio::MultiplexedConnection,
        token: &str,
    ) -> Result<()> {
        redis::cmd("EVAL")
            .arg(
                "if redis.call('GET',KEYS[1]) == ARGV[1] then return redis.call('DEL',KEYS[1]) else return 0 end",
            )
            .arg(1)
            .arg(format!("{}:lease", self.prefix))
            .arg(token)
            .query_async::<i64>(conn)
            .await?;
        Ok(())
    }

    async fn sync_locked(
        &self,
        transaction: &mut Transaction<'_, Postgres>,
        conn: &mut redis::aio::MultiplexedConnection,
        token: &str,
    ) -> Result<()> {
        let cursor = format!("{}:cursor", self.prefix);
        let ids_key = format!("{}:ids", self.prefix);
        let (add_after, remove_after, seed_after, seed_complete): (
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
        ) = redis::cmd("HMGET")
            .arg(&cursor)
            .arg("add")
            .arg("remove")
            .arg("seed_after")
            .arg("seed_complete")
            .query_async(conn)
            .await?;
        let add_after = add_after.unwrap_or_default();
        let remove_after = remove_after.unwrap_or_default();
        let seed_after = seed_after.ok_or_else(|| anyhow!("Invalid priority state"))?;
        let seed_complete = match seed_complete.as_deref() {
            Some("0") => false,
            Some("1") => true,
            _ => return Err(anyhow!("Invalid priority state")),
        };
        if [&add_after, &remove_after, &seed_after]
            .into_iter()
            .any(|value| !value.is_empty() && !valid_mbid(value))
        {
            return Err(anyhow!("Invalid priority state"));
        }

        let page_after = if seed_complete { "" } else { &seed_after };
        let page = (self.list)(page_after.to_owned()).await?;
        if !valid_page(&page, page_after) {
            return Err(anyhow!("Invalid catalog priority page"));
        }
        let seed = if seed_complete { Vec::new() } else { page };
        let add: Vec<String> = sqlx::query_scalar(&format!(
            r#"select distinct m.musicbrainz_artist_id COLLATE "C" as id
               from artist_metadata m where m.status = 'ready' and {IDENTITY}
               and m.musicbrainz_artist_id COLLATE "C" > $1 COLLATE "C"
               order by id limit 50"#
        ))
        .bind(&add_after)
        .fetch_all(&mut **transaction)
        .await?;
        let known: Vec<String> = redis::cmd("ZRANGEBYLEX")
            .arg(&ids_key)
            .arg(if remove_after.is_empty() {
                "-".to_owned()
            } else {
                format!("({remove_after}")
            })
            .arg("+")
            .arg("LIMIT")
            .arg(0)
            .arg(PAGE_SIZE)
            .query_async(conn)
            .await?;
        if !valid_page(&add, &add_after) || !valid_page(&known, &remove_after) {
            return Err(anyhow!("Invalid priority state"));
        }
        let retained: Vec<String> = if known.is_empty() {
            Vec::new()
        } else {
            sqlx::query_scalar(&format!(
                r#"select distinct m.musicbrainz_artist_id COLLATE "C" as id
                   from artist_metadata m
                   where m.status not in ('ambiguous', 'not_found') and {IDENTITY}
                     and m.musicbrainz_artist_id COLLATE "C" = any($1)"#
            ))
            .bind(&known)
            .fetch_all(&mut **transaction)
            .await?
        };
        let remove: Vec<_> = known
            .iter()
            .filter(|id| !retained.contains(id) && !add.contains(id))
            .cloned()
            .collect();
        if !add.is_empty() || !remove.is_empty() {
            (self.update)(add.clone(), remove.clone()).await?;
        }
        // Detect a lost source connection before acknowledging the catalog write.
        sqlx::query("select 1").execute(&mut **transaction).await?;

        let next_add = if add.len() == PAGE_SIZE {
            add.last().map(String::as_str).unwrap_or("")
        } else {
            ""
        };
        let next_remove = if known.len() == PAGE_SIZE {
            known.last().map(String::as_str).unwrap_or("")
        } else {
            ""
        };
        let next_seed = if !seed_complete && seed.len() == PAGE_SIZE {
            seed.last().map(String::as_str).unwrap_or("")
        } else {
            ""
        };
        let seeded = seed_complete || seed.len() < PAGE_SIZE;
        self.save_state(
            conn,
            token,
            &add,
            &remove,
            &seed,
            next_add,
            next_remove,
            next_seed,
            seeded,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn save_state(
        &self,
        conn: &mut redis::aio::MultiplexedConnection,
        token: &str,
        add: &[String],
        remove: &[String],
        seed: &[String],
        next_add: &str,
        next_remove: &str,
        next_seed: &str,
        seeded: bool,
    ) -> Result<()> {
        let script = r#"
            local ids_type = redis.call('TYPE', KEYS[1]).ok
            local cursor_type = redis.call('TYPE', KEYS[2]).ok
            local lease_type = redis.call('TYPE', KEYS[3]).ok
            if (ids_type ~= 'none' and ids_type ~= 'zset') or cursor_type ~= 'hash' or
               lease_type ~= 'string' or redis.call('GET', KEYS[3]) ~= ARGV[2] or
               redis.call('HGET', KEYS[2], 'source') ~= ARGV[1] then
                return redis.error_reply('priority lease or state lost')
            end
            local adds = tonumber(ARGV[7])
            local removes = tonumber(ARGV[8])
            local seeds = tonumber(ARGV[9])
            for i = 1, seeds do redis.call('ZADD', KEYS[1], 0, ARGV[9 + adds + removes + i]) end
            for i = 1, adds do redis.call('ZADD', KEYS[1], 0, ARGV[9 + i]) end
            for i = 1, removes do redis.call('ZREM', KEYS[1], ARGV[9 + adds + i]) end
            redis.call('HSET', KEYS[2], 'add', ARGV[3], 'remove', ARGV[4],
                'seed_after', ARGV[5], 'seed_complete', ARGV[6])
            return 1
        "#;
        redis::cmd("EVAL")
            .arg(script)
            .arg(3)
            .arg(format!("{}:ids", self.prefix))
            .arg(format!("{}:cursor", self.prefix))
            .arg(format!("{}:lease", self.prefix))
            .arg(&self.source)
            .arg(token)
            .arg(next_add)
            .arg(next_remove)
            .arg(next_seed)
            .arg(if seeded { "1" } else { "0" })
            .arg(add.len())
            .arg(remove.len())
            .arg(seed.len())
            .arg(add)
            .arg(remove)
            .arg(seed)
            .query_async::<i64>(conn)
            .await?;
        Ok(())
    }
}

/// Poll until stopped. In-flight work is drained, and failures are retried.
pub async fn run_scheduler<L, LF, U, UF>(
    library_database: &str,
    catalog_database: &str,
    redis_url: &str,
    list: L,
    update: U,
    stop: watch::Receiver<bool>,
) -> Result<()>
where
    L: Fn(String) -> LF + Send + Sync,
    LF: Future<Output = Result<Vec<String>>> + Send,
    U: Fn(Vec<String>, Vec<String>) -> UF + Send + Sync,
    UF: Future<Output = Result<()>> + Send,
{
    Synchronizer::new(library_database, catalog_database, redis_url, list, update)?
        .run(stop)
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_is_target_scoped_and_credentials_do_not_change_it() {
        let mint = "postgres://mint:password@localhost:5432/library";
        let catalog = "postgres://catalog:password@localhost:5432/catalog";
        let (prefix, owner) = state_identity(mint, catalog).unwrap();
        let (rotated, same_owner) = state_identity(
            "postgres://mint:new-password@localhost:5432/library",
            "postgres://other:new-password@localhost:5432/catalog?sslmode=require",
        )
        .unwrap();
        assert_eq!(
            (prefix.as_str(), owner.as_str()),
            (rotated.as_str(), same_owner.as_str())
        );
        assert!(!prefix.contains("password"));
        let (same_target, different_owner) =
            state_identity("postgres://mint@localhost/another", catalog).unwrap();
        assert_eq!(prefix, same_target);
        assert_ne!(owner, different_owner);
        assert_ne!(
            prefix,
            state_identity(mint, "postgres://catalog@localhost/other")
                .unwrap()
                .0
        );
        assert!(state_identity(mint, "postgres://other@localhost:5432/library").is_err());
    }

    #[test]
    fn seed_pages_must_be_bounded_ordered_canonical_and_advance() {
        let a = "00000000-0000-4000-8000-000000000001".to_owned();
        let b = "00000000-0000-4000-8000-000000000002".to_owned();
        assert!(valid_page(&[a.clone(), b.clone()], ""));
        assert!(!valid_page(&[b.clone(), a.clone()], ""));
        assert!(!valid_page(&[a.clone(), a.clone()], ""));
        assert!(!valid_page(std::slice::from_ref(&a), &a));
        assert!(!valid_page(&["not-an-id".into()], ""));
        assert!(!valid_page(&vec![a; 51], ""));
    }
}
