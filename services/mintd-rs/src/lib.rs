use std::{
    collections::HashSet, future::Future, net::SocketAddr, path::PathBuf, str::FromStr,
    time::Duration,
};

use anyhow::{bail, Context, Result};
use mint_catalog_rs::{
    spotify::{self, SearchAccess, UsageRightsConfirmed},
    worker::{self, ArtistWorker},
};
use mint_plugin::{music::Music, Local};
use sqlx::ConnectOptions;
use tokio::{net::TcpListener, sync::watch, task::JoinSet, time::timeout};
use url::Url;

mod acquisition;
mod analysis;
pub mod plugins;
mod spotify_import;

const START_TIMEOUT: Duration = Duration::from_secs(15);
const DRAIN_TIMEOUT: Duration = Duration::from_secs(50);
const INDEX_DRAIN_TIMEOUT: Duration = Duration::from_secs(120);
const INDEX_INTERVAL: u64 = 6 * 60 * 60;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum Role {
    Api,
    Catalog,
    Realtime,
    Index,
    QueueCleanup,
    CatalogPriority,
    Acquisition,
    SpotifyImport,
}

fn roles(value: &str) -> Result<HashSet<Role>> {
    let mut result = HashSet::new();
    for value in value.split(',') {
        let role = match value.trim() {
            "api" => Role::Api,
            "catalog" => Role::Catalog,
            "realtime" => Role::Realtime,
            // Gone; nothing started it. An older mint.env may still name it.
            "stats" => {
                eprintln!("The role stats is no longer part of Mint, so it is left out.");
                continue;
            }
            "index" => Role::Index,
            "queue-cleanup" => Role::QueueCleanup,
            "catalog-priority" => Role::CatalogPriority,
            // Gone, but an older launcher still names it.
            "lease-recovery" => continue,
            "acquisition" => Role::Acquisition,
            "spotify-import" => Role::SpotifyImport,
            _ => bail!("MINTD_ROLES must be a comma-separated list of api,catalog,realtime,index,queue-cleanup,catalog-priority,acquisition,spotify-import"),
        };
        if !result.insert(role) {
            bail!("duplicate role in MINTD_ROLES");
        }
    }
    Ok(result)
}

fn required(name: &str) -> Result<String> {
    let value = optional(name)?.with_context(|| format!("{name} is required"))?;
    if value.trim().is_empty() {
        bail!("{name} must not be empty");
    }
    Ok(value)
}

fn optional(name: &str) -> Result<Option<String>> {
    match std::env::var(name) {
        Ok(value) => Ok(Some(value)),
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(std::env::VarError::NotUnicode(_)) => bail!("{name} must be Unicode"),
    }
}

fn address(name: &str) -> Result<SocketAddr> {
    required(name)?
        .parse()
        .with_context(|| format!("invalid {name}"))
}

fn origin(value: &str) -> Result<String> {
    let url = Url::parse(value).map_err(|_| anyhow::anyhow!("invalid origin"))?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
    {
        bail!("invalid origin");
    }
    Ok(url.origin().ascii_serialization())
}

fn origins(name: &str) -> Result<Vec<String>> {
    match optional(name)? {
        None => Ok(Vec::new()),
        Some(value) => value.split(',').map(|s| origin(s.trim())).collect(),
    }
}

fn browser_origins(value: Option<&str>) -> Vec<String> {
    value
        .unwrap_or_default()
        .split(',')
        .filter_map(|value| Url::parse(value.trim()).ok())
        .filter(|url| matches!(url.scheme(), "http" | "https") && url.host_str().is_some())
        .map(|url| url.origin().ascii_serialization())
        .collect()
}

fn check_database_separation(mint: &str, catalog: &str) -> Result<()> {
    let mint = sqlx::postgres::PgConnectOptions::from_str(mint)
        .map_err(|_| anyhow::anyhow!("invalid Mint database configuration"))?;
    let catalog = sqlx::postgres::PgConnectOptions::from_str(catalog)
        .map_err(|_| anyhow::anyhow!("invalid catalog database configuration"))?;
    let mint_db = mint
        .get_database()
        .context("Mint database URL must name a database")?;
    let catalog_db = catalog
        .get_database()
        .context("catalog database URL must name a database")?;
    if mint.get_host().eq_ignore_ascii_case(catalog.get_host())
        && mint.get_port() == catalog.get_port()
        && mint_db == catalog_db
    {
        bail!("Mint and catalog must use distinct databases");
    }
    Ok(())
}

fn redis_client(url: &str) -> Result<redis::Client> {
    let client =
        redis::Client::open(url).map_err(|_| anyhow::anyhow!("invalid Redis configuration"))?;
    if matches!(
        client.get_connection_info().addr(),
        redis::ConnectionAddr::TcpTls { insecure: true, .. }
    ) {
        bail!("insecure Redis TLS is not permitted");
    }
    Ok(client)
}

fn reject_unsupported() -> Result<()> {
    for name in [
        "REALTIME_RS_REDIS_CA_FILE",
        "WS_MAX_PER_IP",
        "WS_REVALIDATE_SECONDS",
    ] {
        if optional(name)?.is_some() {
            bail!("{name} is unsupported by mintd-rs");
        }
    }
    Ok(())
}

fn bool_option(name: &str, value: Option<&str>) -> Result<bool> {
    match value {
        None => Ok(false),
        Some(value) if value.eq_ignore_ascii_case("true") => Ok(true),
        Some(value) if value.eq_ignore_ascii_case("false") => Ok(false),
        Some(_) => bail!("{name} must be true or false"),
    }
}

fn browser_audio_enabled(value: Option<&str>, api_on: bool) -> Result<bool> {
    let enabled = match value {
        None | Some("false") => false,
        Some("true") => true,
        Some(_) => bail!("MINT_API_BROWSER_AUDIO must be true or false"),
    };
    if enabled && !api_on {
        bail!("MINT_API_BROWSER_AUDIO requires the api role");
    }
    Ok(enabled)
}

fn browser_queue_enabled(value: Option<&str>, api_on: bool) -> Result<bool> {
    let enabled = match value {
        None | Some("false") => false,
        Some("true") => true,
        Some(_) => bail!("MINT_API_BROWSER_QUEUE must be true or false"),
    };
    if enabled && !api_on {
        bail!("MINT_API_BROWSER_QUEUE requires the api role");
    }
    Ok(enabled)
}

fn browser_endpoint_options(
    auth: Option<&str>,
    insecure_cookie: Option<&str>,
    public_library: Option<&str>,
    trust_proxy: Option<&str>,
    api_on: bool,
) -> Result<(bool, bool, bool, bool)> {
    fn flag(name: &str, value: Option<&str>) -> Result<bool> {
        match value {
            None | Some("false") => Ok(false),
            Some("true") => Ok(true),
            Some(_) => bail!("{name} must be true or false"),
        }
    }
    let auth = flag("MINT_API_BROWSER_AUTH", auth)?;
    let insecure_cookie = flag("MINT_API_BROWSER_AUTH_INSECURE_COOKIE", insecure_cookie)?;
    let public_library = flag("MINT_API_PUBLIC_LIBRARY", public_library)?;
    let trust_proxy = flag("MINT_API_TRUST_PROXY", trust_proxy)?;
    if (auth || public_library) && !api_on {
        bail!("browser endpoints require the api role");
    }
    if !auth && insecure_cookie {
        bail!("insecure cookies require MINT_API_BROWSER_AUTH=true");
    }
    if !auth && !public_library && trust_proxy {
        bail!("trusted proxy requires a browser authentication or public library route");
    }
    Ok((auth, !insecure_cookie, public_library, trust_proxy))
}

fn realtime_ticket_enabled(value: Option<&str>, realtime_on: bool) -> Result<bool> {
    let enabled = match value {
        None | Some("false") => false,
        Some("true") => true,
        Some(_) => bail!("MINTD_REALTIME_TICKET_ENDPOINT must be true or false"),
    };
    if enabled && !realtime_on {
        bail!("MINTD_REALTIME_TICKET_ENDPOINT requires the realtime role");
    }
    Ok(enabled)
}

#[derive(Clone)]
struct IndexOptions {
    database: String,
    redis: String,
    media: String,
    root: PathBuf,
    interval: Duration,
}

fn index_interval(value: Option<&str>) -> Result<Duration> {
    let seconds = match value {
        None => INDEX_INTERVAL,
        Some(value) if !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()) => value
            .parse()
            .map_err(|_| anyhow::anyhow!("invalid index interval"))?,
        Some(_) => bail!("invalid index interval"),
    };
    if !(1..=INDEX_INTERVAL).contains(&seconds) {
        bail!("invalid index interval");
    }
    Ok(Duration::from_secs(seconds))
}

struct CatalogOptions {
    worker: bool,
    source: bool,
    demand: bool,
    contact: Option<String>,
    max_entities: Option<String>,
    interval: Option<String>,
    public_sources: Option<String>,
    ytmusic: Option<String>,
    ytmusic_search_enabled: bool,
    /// Who looks up music, when a plugin does.
    music: Option<Music>,
    ytmusic_cache_dir: Option<std::path::PathBuf>,
    demand_token: Option<String>,
    spotify_authorized: bool,
    spotify_client_id: Option<String>,
    spotify_client_secret: Option<String>,
}

impl CatalogOptions {
    fn from_env(catalog_on: bool, plugins: &Local) -> Result<Self> {
        let worker =
            worker::worker_enabled(optional("CATALOG_MUSICBRAINZ_ARTIST_WORKER")?.as_deref())
                .map_err(anyhow::Error::msg)?;
        let source = bool_option(
            "MUSICBRAINZ_ENABLED",
            optional("MUSICBRAINZ_ENABLED")?.as_deref(),
        )?;
        let demand = bool_option(
            "CATALOG_RS_DEMAND_ENABLED",
            optional("CATALOG_RS_DEMAND_ENABLED")?.as_deref(),
        )?;
        let (spotify_authorized, spotify_client_id, spotify_client_secret) = if catalog_on {
            (
                spotify::usage_rights_setting(
                    optional("SPOTIFY_CATALOG_USAGE_AUTHORIZED")?.as_deref(),
                )
                .map_err(anyhow::Error::msg)?
                .is_some(),
                optional("SPOTIFY_CLIENT_ID")?,
                optional("SPOTIFY_CLIENT_SECRET")?,
            )
        } else {
            (false, None, None)
        };
        let options = Self {
            worker,
            source,
            demand,
            contact: optional("MUSICBRAINZ_CONTACT")?,
            max_entities: optional("MAX_ENTITIES")?,
            interval: optional("SOURCE_INTERVAL_OVERRIDES")?,
            public_sources: optional("PUBLIC_SOURCES")?,
            ytmusic: optional("YTMUSIC_ENABLED")?,
            ytmusic_search_enabled: mint_catalog_rs::music::enabled_setting(
                optional("CATALOG_RS_YTMUSIC_SEARCH_ENABLED")?.as_deref(),
            )
            .map_err(anyhow::Error::msg)?,
            music: plugins.music(),
            ytmusic_cache_dir: mint_catalog_rs::music::cache_dir_setting(
                optional("CATALOG_RS_YTMUSIC_CACHE_DIR")?.as_deref(),
                optional("XDG_CACHE_HOME")?.as_deref(),
                optional("HOME")?.as_deref(),
            )
            .map_err(anyhow::Error::msg)?,
            demand_token: optional("CATALOG_DEMAND_TOKEN")?,
            spotify_authorized,
            spotify_client_id,
            spotify_client_secret,
        };
        options.validate(catalog_on)?;
        Ok(options)
    }

    fn validate(&self, catalog_on: bool) -> Result<()> {
        if self
            .ytmusic
            .as_deref()
            .is_some_and(|v| !v.eq_ignore_ascii_case("false"))
        {
            bail!("YTMUSIC_ENABLED must be false");
        }
        if !catalog_on
            && (self.worker
                || self.source
                || self.demand
                || self.demand_token.is_some()
                || self.ytmusic_search_enabled)
        {
            bail!("catalog worker and demand settings require the catalog role");
        }
        if self.worker != self.source {
            bail!("the artist worker requires both CATALOG_MUSICBRAINZ_ARTIST_WORKER=true and MUSICBRAINZ_ENABLED=true");
        }
        if self.demand && (!self.worker || self.demand_token.is_none()) {
            bail!("demand scheduling requires a demand token and enabled MusicBrainz worker");
        }
        if !self.worker
            && (self.contact.is_some()
                || self.max_entities.is_some()
                || self.interval.is_some()
                || self.public_sources.is_some())
        {
            bail!("MusicBrainz worker settings require the enabled artist worker");
        }
        Ok(())
    }

    fn build(
        self,
        db: &str,
        bridge_token: Option<String>,
    ) -> Result<(axum::Router, Option<ArtistWorker>)> {
        self.build_with_spotify(db, bridge_token, SearchAccess::from_operator_credentials)
    }

    fn build_with_spotify(
        self,
        db: &str,
        bridge_token: Option<String>,
        configure: impl FnOnce(
            Option<UsageRightsConfirmed>,
            Option<String>,
            Option<String>,
        ) -> SearchAccess,
    ) -> Result<(axum::Router, Option<ArtistWorker>)> {
        let rights = self
            .spotify_authorized
            .then(UsageRightsConfirmed::after_independent_verification);
        let spotify = configure(rights, self.spotify_client_id, self.spotify_client_secret);
        sqlx::postgres::PgConnectOptions::from_str(db)
            .map_err(|_| anyhow::anyhow!("catalog database initialization failed"))?;
        let state = mint_catalog_rs::AppState::new_with_database_and_bridge(
            self.contact.as_deref(),
            Some(db),
            self.worker,
        )
        .map_err(|_| anyhow::anyhow!("invalid catalog configuration"))?;
        let artist_worker = if self.worker {
            Some(
                ArtistWorker::new(
                    &state,
                    self.contact.as_deref(),
                    worker::max_entities(self.max_entities.as_deref())
                        .map_err(anyhow::Error::msg)?,
                    worker::request_interval(self.interval.as_deref())
                        .map_err(anyhow::Error::msg)?,
                    self.public_sources.as_deref(),
                    self.ytmusic.as_deref(),
                )
                .map_err(|_| anyhow::anyhow!("invalid MusicBrainz artist worker configuration"))?,
            )
        } else {
            None
        };
        let app =
            mint_catalog_rs::app_with_demand(state, bridge_token, self.demand_token, self.demand)
                .map_err(anyhow::Error::msg)?;
        let music = mint_catalog_rs::music::SearchAccess::new(
            self.music.filter(|_| self.ytmusic_search_enabled),
        )
        .with_cache_dir(self.ytmusic_cache_dir);
        let app = mint_catalog_rs::with_ytmusic_search(app, music);
        Ok((
            mint_catalog_rs::with_spotify_search(app, spotify),
            artist_worker,
        ))
    }
}

struct ApiOptions {
    config: mint_native_api::Config,
    browser_queue: bool,
}

struct Config {
    roles: HashSet<Role>,
    api_addr: Option<SocketAddr>,
    catalog_addr: Option<SocketAddr>,
    realtime_addr: Option<SocketAddr>,
    api: Option<ApiOptions>,
    catalog_db: Option<String>,
    bridge_token: Option<String>,
    catalog_options: CatalogOptions,
    realtime: Option<mint_realtime::Config>,
    index: Option<IndexOptions>,
    queue_cleanup: Option<String>,
    catalog_priority: Option<(String, String)>,
    search_request: Option<(String, Option<String>)>,
    analysis: Option<analysis::Options>,
    acquisition: Option<acquisition::Options>,
    plugins: Local,
}

impl Config {
    fn from_env(plugins: Local) -> Result<Self> {
        reject_unsupported()?;
        let roles = roles(&required("MINTD_ROLES")?)?;
        let api_on = roles.contains(&Role::Api);
        let catalog_on = roles.contains(&Role::Catalog);
        let realtime_on = roles.contains(&Role::Realtime);
        let index_on = roles.contains(&Role::Index);
        let queue_cleanup_on = roles.contains(&Role::QueueCleanup);
        let catalog_priority_on = roles.contains(&Role::CatalogPriority);
        let acquisition_on = roles.contains(&Role::Acquisition);
        if roles.contains(&Role::SpotifyImport) {
            mint_pipeline_index::spotify_import::validate_encryption_key(&required(
                "ENCRYPTION_KEY",
            )?)?;
            mint_pipeline_index::spotify_import::SpotifyApiMode::parse(
                optional("SPOTIFY_API_MODE")?.as_deref(),
            )?;
        }
        if acquisition_on && !index_on {
            bail!("acquisition requires the index role");
        }
        let catalog_options = CatalogOptions::from_env(catalog_on, &plugins)?;
        let browser_audio =
            browser_audio_enabled(optional("MINT_API_BROWSER_AUDIO")?.as_deref(), api_on)?;
        let browser_queue =
            browser_queue_enabled(optional("MINT_API_BROWSER_QUEUE")?.as_deref(), api_on)?;
        let (browser_auth, browser_auth_secure_cookie, public_library, trust_proxy) =
            browser_endpoint_options(
                optional("MINT_API_BROWSER_AUTH")?.as_deref(),
                optional("MINT_API_BROWSER_AUTH_INSECURE_COOKIE")?.as_deref(),
                optional("MINT_API_PUBLIC_LIBRARY")?.as_deref(),
                optional("MINT_API_TRUST_PROXY")?.as_deref(),
                api_on,
            )?;
        let realtime_ticket = realtime_ticket_enabled(
            optional("MINTD_REALTIME_TICKET_ENDPOINT")?.as_deref(),
            realtime_on,
        )?;
        let mint_db = required("MINT_DATABASE_URL")?;
        let catalog_db = if catalog_on || catalog_priority_on {
            Some(required("CATALOG_DATABASE_URL")?)
        } else {
            None
        };
        if let Some(catalog) = &catalog_db {
            check_database_separation(&mint_db, catalog)?;
        }
        let redis = if api_on
            || realtime_on
            || index_on
            || catalog_priority_on
        {
            Some(required("REDIS_URL")?)
        } else {
            None
        };
        if let Some(redis) = &redis {
            redis_client(redis)?;
        }
        let public = if api_on || realtime_on {
            Some(origin(&required("PUBLIC_ORIGIN")?)?)
        } else {
            None
        };
        let native_origins = if realtime_on {
            origins("NATIVE_WEB_ORIGINS")?
        } else {
            Vec::new()
        };
        let browser_origins = if api_on || realtime_on {
            browser_origins(optional("ALLOWED_ORIGINS")?.as_deref())
        } else {
            Vec::new()
        };
        let api = if api_on {
            Some(ApiOptions {
                config: mint_native_api::Config {
                    database_url: mint_db.clone(),
                    redis_url: redis.clone().unwrap(),
                    media_url: required("MEDIA_GRPC_URL")?,
                    music_dir: PathBuf::from(required("EXISTING_MUSIC_DIR")?),
                    acquired_dir: optional("MINT_API_ACQUIRED_DIR")?.map(PathBuf::from),
                    public_origin: public.clone().unwrap(),
                    browser_origins: browser_origins.clone(),
                    browser_audio,
                    browser_auth,
                    browser_auth_secure_cookie,
                    public_library,
                    trust_proxy,
                },
                browser_queue,
            })
        } else {
            None
        };
        let interval = optional("MINT_PIPELINE_INDEX_INTERVAL_SECONDS")?;
        if !index_on && interval.is_some() {
            bail!("MINT_PIPELINE_INDEX_INTERVAL_SECONDS requires the index role");
        }
        if optional("MINT_PIPELINE_INDEX_LEASE_TOKEN")?.is_some() {
            bail!("mintd-rs cannot inherit an indexing lease");
        }
        let index = if index_on {
            Some(IndexOptions {
                database: mint_db.clone(),
                redis: redis.clone().unwrap(),
                media: required("MEDIA_GRPC_URL")?,
                root: PathBuf::from(required("EXISTING_MUSIC_DIR")?),
                interval: index_interval(interval.as_deref())?,
            })
        } else {
            None
        };
        let realtime = if realtime_on {
            let secret = required("MINT_SIGNING_SECRET")?;
            if secret.encode_utf16().count() < 32 {
                bail!("MINT_SIGNING_SECRET must contain at least 32 UTF-16 code units");
            }
            let mut allowed_origins: HashSet<_> = native_origins.into_iter().collect();
            allowed_origins.extend(browser_origins);
            allowed_origins.insert(public.unwrap());
            Some(mint_realtime::Config {
                database_url: mint_db.clone(),
                redis_url: redis.clone().unwrap(),
                signing_secret: secret,
                allowed_origins,
                max_per_ip: 20,
                max_connections: 4096,
                revalidate_interval: Duration::from_secs(60),
                heartbeat_interval: Duration::from_secs(30),
                redis_ca_pem: None,
                enable_ticket_endpoint: realtime_ticket,
                app_origins: mint_realtime::app_origins(),
            })
        } else {
            None
        };
        let acquisition = if acquisition_on {
            Some(acquisition::Options::from_env(
                mint_db.clone(),
                redis.clone().unwrap(),
                api_on,
                &plugins,
            )?)
        } else {
            None
        };
        Ok(Self {
            api_addr: if api_on {
                Some(address("API_LISTEN")?)
            } else {
                None
            },
            catalog_addr: if catalog_on {
                Some(address("CATALOG_LISTEN")?)
            } else {
                None
            },
            realtime_addr: if realtime_on {
                Some(address("REALTIME_LISTEN")?)
            } else {
                None
            },
            roles,
            api,
            catalog_db,
            bridge_token: if catalog_on {
                optional("CATALOG_BRIDGE_TOKEN")?
            } else {
                None
            },
            catalog_options,
            realtime,
            index,
            queue_cleanup: if queue_cleanup_on {
                Some(mint_db.clone())
            } else {
                None
            },
            catalog_priority: if catalog_priority_on {
                Some((mint_db.clone(), redis.clone().unwrap()))
            } else {
                None
            },
            analysis: Some(analysis::Options::from_env(mint_db.clone())?),
            acquisition,
            search_request: if api_on {
                Some((mint_db, optional("MINT_CATALOG_URL")?))
            } else {
                None
            },
            plugins,
        })
    }
}

async fn bind(addr: Option<SocketAddr>) -> Result<Option<TcpListener>> {
    match addr {
        Some(addr) => Ok(Some(
            TcpListener::bind(addr)
                .await
                .context("listener bind failed")?,
        )),
        None => Ok(None),
    }
}

async fn check_db(url: &str, name: &str) -> Result<()> {
    timeout(
        START_TIMEOUT,
        sqlx::postgres::PgPoolOptions::new()
            .max_connections(1)
            .connect(url),
    )
    .await
    .map_err(|_| anyhow::anyhow!("{name} database initialization timed out"))?
    .map_err(|_| anyhow::anyhow!("{name} database initialization failed"))?
    .close()
    .await;
    Ok(())
}

async fn connect_mint_database(url: &str) -> Result<sqlx::PgPool> {
    let options = sqlx::postgres::PgConnectOptions::from_str(url)
        .map_err(|_| anyhow::anyhow!("invalid Mint database configuration"))?
        .disable_statement_logging();
    timeout(
        START_TIMEOUT,
        sqlx::postgres::PgPoolOptions::new()
            .max_connections(2)
            .connect_with(options),
    )
    .await
    .map_err(|_| anyhow::anyhow!("Mint database initialization timed out"))?
    .map_err(|_| anyhow::anyhow!("Mint database initialization failed"))
}

async fn initialize_mint_database(pool: sqlx::PgPool) -> Result<()> {
    let email = optional("ADMIN_EMAIL")?;
    let name = optional("ADMIN_NAME")?;
    let password_file = optional("ADMIN_PASSWORD_FILE")?;
    let initial_admin = match (&email, &name, &password_file) {
        (Some(email), Some(name), Some(path)) => Some(mint_bootstrap::InitialAdminConfig {
            email,
            name,
            password_file: std::path::Path::new(path),
        }),
        (None, None, None) | (Some(_), Some(_), None) => None,
        _ => {
            pool.close().await;
            bail!("ADMIN_EMAIL, ADMIN_NAME, and ADMIN_PASSWORD_FILE must be configured together");
        }
    };

    let result = mint_bootstrap::initialize(&pool, initial_admin)
        .await
        .map_err(|error| anyhow::anyhow!("{error}"));
    pool.close().await;
    result.map(|_| ())
}

async fn finish_bootstrap<I, S>(initialization: I, signal: S) -> Result<bool>
where
    I: Future<Output = Result<()>>,
    S: Future<Output = Result<()>>,
{
    tokio::pin!(initialization, signal);
    tokio::select! {
        biased;
        result = &mut initialization => {
            result?;
            Ok(true)
        }
        result = &mut signal => {
            let initialized = initialization.await;
            result?;
            initialized?;
            Ok(false)
        }
    }
}

async fn initialize_catalog(url: &str) -> Result<()> {
    let pool = timeout(
        START_TIMEOUT,
        sqlx::postgres::PgPoolOptions::new()
            .max_connections(1)
            .connect(url),
    )
    .await
    .map_err(|_| anyhow::anyhow!("catalog database initialization timed out"))?
    .map_err(|_| anyhow::anyhow!("catalog database initialization failed"))?;
    let result = mint_catalog_rs::bootstrap::migrate(&pool)
        .await
        .context("catalog initialization failed");
    pool.close().await;
    result
}

async fn check_redis(url: &str) -> Result<()> {
    let client = redis_client(url)?;
    timeout(START_TIMEOUT, client.get_multiplexed_async_connection())
        .await
        .map_err(|_| anyhow::anyhow!("Redis initialization timed out"))?
        .map_err(|_| anyhow::anyhow!("Redis initialization failed"))?;
    Ok(())
}

async fn cancelled(mut stop: watch::Receiver<bool>) {
    while !*stop.borrow_and_update() {
        if stop.changed().await.is_err() {
            break;
        }
    }
}

async fn wait_for_index(
    mut ready: watch::Receiver<bool>,
    mut stop: watch::Receiver<bool>,
) -> Result<bool> {
    loop {
        if *stop.borrow_and_update() {
            return Ok(false);
        }
        if *ready.borrow_and_update() {
            return Ok(true);
        }
        tokio::select! {
            biased;
            changed = stop.changed() => {
                if changed.is_err() {
                    return Ok(false);
                }
            }
            changed = ready.changed() => {
                if changed.is_err() {
                    bail!("index scheduler stopped before completing its initial scan");
                }
            }
        }
    }
}

fn spawn_role<F>(tasks: &mut JoinSet<(&'static str, Result<()>)>, name: &'static str, run: F)
where
    F: Future<Output = Result<()>> + Send + 'static,
{
    tasks.spawn(async move { (name, run.await) });
}

async fn run_index_scheduler<F, Fut>(
    interval: Duration,
    mut stop: watch::Receiver<bool>,
    index_ready: Option<watch::Sender<bool>>,
    mut scan: F,
) -> Result<()>
where
    F: FnMut(watch::Receiver<bool>) -> Fut,
    Fut: Future<Output = Result<mint_pipeline_index::ScanOutcome>>,
{
    loop {
        if *stop.borrow_and_update() {
            return Ok(());
        }
        match scan(stop.clone()).await {
            Ok(mint_pipeline_index::ScanOutcome::Complete(_)) => {
                if let Some(ready) = &index_ready {
                    ready.send_replace(true);
                }
            }
            Ok(mint_pipeline_index::ScanOutcome::Cancelled(_)) if *stop.borrow() => return Ok(()),
            Ok(mint_pipeline_index::ScanOutcome::Cancelled(_)) => {
                bail!("library scan cancelled unexpectedly")
            }
            Err(error) if error.is::<mint_pipeline_index::LeaseContended>() => {
                eprintln!("Library scan skipped: another scanner holds the lease.");
            }
            Err(_) => bail!("library indexing failed; scan may be incomplete"),
        }
        tokio::select! {
            biased;
            _ = cancelled(stop.clone()) => return Ok(()),
            _ = tokio::time::sleep(interval) => {}
        }
    }
}

async fn run_index(
    options: IndexOptions,
    stop: watch::Receiver<bool>,
    index_ready: watch::Sender<bool>,
) -> Result<()> {
    let interval = options.interval;
    run_index_scheduler(interval, stop, Some(index_ready), move |stop| {
        let options = options.clone();
        async move {
            mint_pipeline_index::index_cancellable(
                &options.database,
                &options.redis,
                &options.media,
                &options.root,
                None,
                stop,
            )
            .await
        }
    })
    .await
}

// Own every task until it exits or the drain deadline expires.
async fn supervise<F>(
    mut tasks: JoinSet<(&'static str, Result<()>)>,
    stop: watch::Sender<bool>,
    signal: F,
    drain: Duration,
) -> Result<()>
where
    F: Future<Output = Result<()>>,
{
    tokio::pin!(signal);
    let first = tokio::select! {
        biased;
        task = tasks.join_next() => match task {
            Some(Ok((name, Ok(())))) => Err(anyhow::anyhow!("{name} exited unexpectedly")),
            Some(Ok((name, Err(reason)))) => {
                eprintln!("{name} failed: {reason:#}");
                Err(anyhow::anyhow!("{name} failed"))
            }
            Some(Err(_)) => Err(anyhow::anyhow!("component task panicked or was cancelled")),
            None => Err(anyhow::anyhow!("no components running")),
        },
        signal = &mut signal => signal,
    };
    if let Err(error) = &first {
        mint_native_api::telemetry::record("server", "crash", &format!("Mint stopped: {error}"), "mintd supervise");
    }
    stop.send_replace(true);
    let drain_result = timeout(drain, async {
        let mut failure = false;
        while let Some(task) = tasks.join_next().await {
            if !matches!(task, Ok((_, Ok(())))) {
                failure = true;
            }
        }
        if failure {
            bail!("component failed during shutdown");
        }
        Ok(())
    })
    .await;
    if drain_result.is_err() {
        tasks.abort_all();
        return Err(anyhow::anyhow!("component shutdown timed out"));
    }
    first?;
    drain_result.expect("checked timeout")
}

struct Listeners {
    api: Option<TcpListener>,
    catalog: Option<TcpListener>,
    realtime: Option<TcpListener>,
}

async fn bind_listeners(config: &Config) -> Result<Listeners> {
    Ok(Listeners {
        api: bind(config.api_addr).await?,
        catalog: bind(config.catalog_addr).await?,
        realtime: bind(config.realtime_addr).await?,
    })
}

async fn prepare(
    config: Config,
    listeners: Listeners,
) -> Result<(JoinSet<(&'static str, Result<()>)>, watch::Sender<bool>)> {
    let Listeners {
        api: api_listener,
        catalog: catalog_listener,
        realtime: realtime_listener,
    } = listeners;
    let catalog_app = if config.roles.contains(&Role::Catalog) {
        let db = config
            .catalog_db
            .as_ref()
            .context("catalog database is required")?;
        let app = config.catalog_options.build(db, config.bridge_token)?;
        Some(app)
    } else {
        None
    };
    let api_state = if let Some(api) = config.api {
        Some(
            timeout(START_TIMEOUT, mint_native_api::State::connect(api.config))
                .await
                .map_err(|_| anyhow::anyhow!("API initialization timed out"))?
                .map_err(|_| anyhow::anyhow!("API initialization failed"))?
                .with_browser_queue(api.browser_queue)
                .with_programs(config.plugins.clone()),
        )
    } else {
        None
    };
    if let Some(realtime) = &config.realtime {
        check_db(&realtime.database_url, "Mint").await?;
        check_redis(&realtime.redis_url).await?;
    }
    if let Some(index) = &config.index {
        if config.realtime.is_none() {
            check_db(&index.database, "Mint").await?;
            check_redis(&index.redis).await?;
        }
    }
    if let Some(database) = &config.queue_cleanup {
        if config.realtime.is_none() && config.index.is_none() {
            check_db(database, "Mint").await?;
        }
    }
    if let Some((database, redis)) = &config.catalog_priority {
        let catalog = config
            .catalog_db
            .as_ref()
            .context("catalog database is required")?;
        check_database_separation(database, catalog)?;
        check_db(database, "Mint").await?;
        check_redis(redis).await?;
    }
    if let Some((database, _)) = &config.search_request {
        check_db(database, "Mint").await?;
    }
    let acquisition = match config.acquisition {
        Some(options) => Some(options.connect().await?),
        None => None,
    };
    if let Some(db) = &config.catalog_db {
        initialize_catalog(db).await?;
    }
    let catalog_priority = if let Some((database, redis)) = &config.catalog_priority {
        let catalog = config
            .catalog_db
            .as_ref()
            .context("catalog database is required")?;
        let options = sqlx::postgres::PgConnectOptions::from_str(catalog)
            .map_err(|_| anyhow::anyhow!("catalog database initialization failed"))?;
        let pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(1)
            .acquire_timeout(Duration::from_secs(2))
            .connect_lazy_with(options.options([("default_transaction_read_only", "off")]));
        let list_pool = pool.clone();
        Some(mint_pipeline_index::catalog_priority::Synchronizer::new(
            database,
            catalog,
            redis,
            move |after: String| {
                let pool = list_pool.clone();
                async move {
                    mint_catalog_rs::list_library_priorities(&pool, &after)
                        .await
                        .map_err(anyhow::Error::from)
                }
            },
            move |add: Vec<String>, remove: Vec<String>| {
                let pool = pool.clone();
                async move {
                    mint_catalog_rs::update_priorities(&pool, &add, &remove)
                        .await
                        .map(|_| ())
                        .map_err(anyhow::Error::from)
                }
            },
        )?)
    } else {
        None
    };
    let (stop, _) = watch::channel(false);
    let (index_ready, indexed) = watch::channel(false);
    let mut tasks = JoinSet::new();
    let suppliers = api_state.as_ref().map(mint_native_api::State::suppliers);
    if let (Some(listener), Some(state)) = (api_listener, api_state) {
        let rx = stop.subscribe();
        spawn_role(&mut tasks, "api", async move {
            axum::serve(
                listener,
                mint_native_api::router(state).into_make_service_with_connect_info::<SocketAddr>(),
            )
            .with_graceful_shutdown(async move {
                cancelled(rx).await;
                mint_native_api::stop_waiting();
            })
            .await
            .map_err(anyhow::Error::from)
        });
    }
    if let (Some(listener), Some((app, worker))) = (catalog_listener, catalog_app) {
        let rx = stop.subscribe();
        spawn_role(&mut tasks, "catalog", async move {
            mint_catalog_rs::serve_until(listener, app, worker, cancelled(rx))
                .await
                .map_err(anyhow::Error::from)
        });
    }
    if let (Some(listener), Some(realtime)) = (realtime_listener, config.realtime) {
        let rx = stop.subscribe();
        spawn_role(&mut tasks, "realtime", async move {
            mint_realtime::run(listener, realtime, cancelled(rx)).await
        });
    }
    if let Some(index) = config.index {
        let rx = stop.subscribe();
        spawn_role(&mut tasks, "index", async move {
            run_index(index, rx, index_ready).await
        });
    } else {
        drop(index_ready);
    }
    if let Some(database) = config.queue_cleanup {
        let rx = stop.subscribe();
        spawn_role(&mut tasks, "queue cleanup", async move {
            mint_pipeline_index::playback_cleanup::run_scheduler(&database, rx).await
        });
    }
    if let Some(synchronizer) = catalog_priority {
        let rx = stop.subscribe();
        spawn_role(&mut tasks, "catalog priority", async move {
            synchronizer.run(rx).await
        });
    }
    if let Some(options) = config.analysis {
        let rx = stop.subscribe();
        spawn_role(&mut tasks, "analysis", async move {
            analysis::run(options, rx).await
        });
    }
    for plugin in config.plugins.plugins() {
        tokio::spawn(plugins::watch_troubles(plugin.clone(), stop.subscribe()));
    }
    if let Some((worker, pool)) = acquisition {
        // Other sources may have the same songs, and the API knows them all.
        let worker = match &suppliers {
            Some(suppliers) => worker.with_suppliers(suppliers.clone()),
            None => worker,
        };
        let rx = stop.subscribe();
        spawn_role(&mut tasks, "acquisition", async move {
            let result = match wait_for_index(indexed, rx.clone()).await {
                Ok(true) => worker.run(&pool, rx).await,
                Ok(false) => Ok(()),
                Err(error) => Err(error),
            };
            pool.close().await;
            result
        });
    }
    if let Some((database, origin)) = config.search_request {
        let rx = stop.subscribe();
        spawn_role(&mut tasks, "search request enrichment", async move {
            mint_pipeline_index::search_request::run_scheduler(&database, origin.as_deref(), rx)
                .await
        });
    }
    if config.roles.contains(&Role::SpotifyImport) {
        let options = spotify_import::Options {
            database: required("MINT_DATABASE_URL")?,
            key: required("ENCRYPTION_KEY")?,
            catalog: optional("MINT_CATALOG_URL")?,
            plugins: suppliers,
            api_mode: mint_pipeline_index::spotify_import::SpotifyApiMode::parse(
                optional("SPOTIFY_API_MODE")?.as_deref(),
            )?,
            authorized: config.roles.contains(&Role::Acquisition)
                && matches!(
                    optional("MINT_ACQUISITION_SOURCE")?.as_deref(),
                    Some("native" | "cobalt")
                )
                && optional("MINT_ACQUISITION_AUTHORIZED")?.as_deref() == Some("true"),
        };
        let rx = stop.subscribe();
        spawn_role(&mut tasks, "spotify import", async move {
            spotify_import::run(options, rx).await
        });
    }
    debug_assert!(!config.roles.is_empty());
    Ok((tasks, stop))
}

pub async fn run<F>(plugins: Local, signal: F) -> Result<()>
where
    F: Future<Output = Result<()>>,
{
    if std::env::args_os().len() != 1 {
        bail!("mintd-rs accepts no command-line options");
    }
    tokio::pin!(signal);
    let config = Config::from_env(plugins)?;
    let listeners = tokio::select! {
        result = bind_listeners(&config) => result?,
        result = &mut signal => { result?; return Ok(()); }
    };
    let mint_database = required("MINT_DATABASE_URL")?;
    let pool = tokio::select! {
        result = connect_mint_database(&mint_database) => result?,
        result = &mut signal => { result?; return Ok(()); }
    };
    if !finish_bootstrap(initialize_mint_database(pool), signal.as_mut()).await? {
        return Ok(());
    }
    let drain =
        if config.index.is_some() || config.search_request.is_some() || config.analysis.is_some() {
            INDEX_DRAIN_TIMEOUT
        } else {
            DRAIN_TIMEOUT
        };
    let (tasks, stop) = tokio::select! {
        result = prepare(config, listeners) => result?,
        result = &mut signal => { result?; return Ok(()); }
    };
    supervise(tasks, stop, signal, drain).await
}

#[cfg(test)]
mod spotify_supervisor_tests;
#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        future,
        sync::{
            atomic::{AtomicBool, Ordering},
            Arc,
        },
    };

    async fn prepare(
        config: Config,
    ) -> Result<(JoinSet<(&'static str, Result<()>)>, watch::Sender<bool>)> {
        let listeners = bind_listeners(&config).await?;
        super::prepare(config, listeners).await
    }

    #[tokio::test]
    async fn shutdown_waits_for_inflight_bootstrap_even_if_signal_fails() {
        for signal_failed in [false, true] {
            let (started_tx, started_rx) = tokio::sync::oneshot::channel();
            let (finish_tx, finish_rx) = tokio::sync::oneshot::channel();
            let (signal_tx, signal_rx) = tokio::sync::oneshot::channel();
            let task = tokio::spawn(finish_bootstrap(
                async move {
                    started_tx.send(()).unwrap();
                    finish_rx.await.unwrap();
                    Ok(())
                },
                async move {
                    signal_rx.await.unwrap();
                    if signal_failed {
                        bail!("signal error");
                    }
                    Ok(())
                },
            ));
            started_rx.await.unwrap();
            signal_tx.send(()).unwrap();
            tokio::task::yield_now().await;
            assert!(!task.is_finished());
            finish_tx.send(()).unwrap();
            let result = task.await.unwrap();
            if signal_failed {
                assert!(result.is_err());
            } else {
                assert!(!result.unwrap());
            }
        }
    }

    fn catalog_options() -> CatalogOptions {
        CatalogOptions {
            worker: false,
            source: false,
            demand: false,
            contact: None,
            max_entities: None,
            interval: None,
            public_sources: None,
            ytmusic: None,
            ytmusic_search_enabled: false,
            music: None,
            ytmusic_cache_dir: None,
            demand_token: None,
            spotify_authorized: false,
            spotify_client_id: None,
            spotify_client_secret: None,
        }
    }

    fn opted_in() -> CatalogOptions {
        CatalogOptions {
            worker: true,
            source: true,
            contact: Some("operator@example.org".into()),
            max_entities: Some("1000".into()),
            interval: Some("musicbrainz=1".into()),
            public_sources: Some(String::new()),
            ytmusic: Some("false".into()),
            ..catalog_options()
        }
    }

    #[tokio::test]
    async fn catalog_configuration_is_explicit_and_bounded() {
        let db = "postgres://unused@127.0.0.1:1/catalog";
        let defaults = catalog_options();
        defaults.validate(true).unwrap();
        assert!(defaults.build(db, None).unwrap().1.is_none());
        let options = opted_in();
        options.validate(true).unwrap();
        assert!(options.build(db, None).unwrap().1.is_some());

        for options in [
            CatalogOptions {
                source: false,
                ..opted_in()
            },
            CatalogOptions {
                worker: false,
                ..opted_in()
            },
            CatalogOptions {
                demand: true,
                ..opted_in()
            },
            CatalogOptions {
                contact: Some("operator@example.org".into()),
                ..catalog_options()
            },
            CatalogOptions {
                ytmusic: Some("true".into()),
                ..catalog_options()
            },
        ] {
            assert!(options.validate(true).is_err());
        }
        assert!(opted_in().validate(false).is_err());
        for options in [
            CatalogOptions {
                contact: None,
                ..opted_in()
            },
            CatalogOptions {
                contact: Some("https://user:password@example.org".into()),
                ..opted_in()
            },
            CatalogOptions {
                max_entities: Some("99".into()),
                ..opted_in()
            },
            CatalogOptions {
                interval: Some("musicbrainz=0.5".into()),
                ..opted_in()
            },
            CatalogOptions {
                public_sources: Some("spotify".into()),
                ..opted_in()
            },
            CatalogOptions {
                ytmusic: None,
                ..opted_in()
            },
        ] {
            options.validate(true).unwrap();
            assert!(options.build(db, None).is_err());
        }
        let with_demand = CatalogOptions {
            demand: true,
            demand_token: Some("d".repeat(32)),
            ..opted_in()
        };
        with_demand.validate(true).unwrap();
        assert!(with_demand.build(db, None).is_ok());
        let bad_token = CatalogOptions {
            demand_token: Some("short".into()),
            ..catalog_options()
        };
        assert!(bad_token.build(db, None).is_err());
        assert!(bool_option("TEST", Some("1")).is_err());
    }

    async fn route_status(app: axum::Router, path: &'static str, token: bool) -> u16 {
        use std::io::{Read, Write};
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (stop, rx) = watch::channel(false);
        let server = tokio::spawn(async move {
            mint_catalog_rs::serve_until(listener, app, None, cancelled(rx)).await
        });
        let status = tokio::task::spawn_blocking(move || {
            let mut socket = std::net::TcpStream::connect(addr).unwrap();
            socket.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            let authorization = if token {
                format!("Authorization: Bearer {}\r\n", "d".repeat(32))
            } else {
                String::new()
            };
            write!(socket, "POST {path} HTTP/1.1\r\nHost: localhost\r\n{authorization}Content-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}").unwrap();
            let mut response = String::new();
            socket.read_to_string(&mut response).unwrap();
            response.split_whitespace().nth(1).unwrap().parse().unwrap()
        }).await.unwrap();
        stop.send_replace(true);
        server.await.unwrap().unwrap();
        status
    }

    #[tokio::test]
    async fn demand_token_enables_only_authenticated_snapshot_unless_scheduling_enabled() {
        let db = "postgres://unused@127.0.0.1:1/catalog";
        let make = |enabled| {
            let options = if enabled {
                CatalogOptions {
                    demand: true,
                    demand_token: Some("d".repeat(32)),
                    ..opted_in()
                }
            } else {
                CatalogOptions {
                    demand_token: Some("d".repeat(32)),
                    ..catalog_options()
                }
            };
            options.validate(true).unwrap();
            options.build(db, None).unwrap().0
        };
        assert_eq!(
            route_status(make(false), "/v1/albums/hydrate", false).await,
            401
        );
        assert_eq!(
            route_status(make(false), "/v1/albums/hydrate", true).await,
            422
        );
        assert_eq!(route_status(make(false), "/v1/demand", true).await, 404);
        assert_eq!(route_status(make(true), "/v1/demand", false).await, 401);
        assert_eq!(route_status(make(true), "/v1/demand", true).await, 422);
        let (app, _) = catalog_options().build(db, None).unwrap();
        assert_eq!(route_status(app, "/v1/albums/hydrate", true).await, 404);
    }

    #[tokio::test]
    async fn opted_in_worker_drains_on_shutdown_without_provider_access() {
        let fake_db = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let db = format!(
            "postgres://unused@{}/catalog",
            fake_db.local_addr().unwrap()
        );
        let (app, worker) = opted_in().build(&db, None).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        timeout(
            Duration::from_secs(3),
            mint_catalog_rs::serve_until(listener, app, worker, async {}),
        )
        .await
        .unwrap()
        .unwrap();
    }

    #[test]
    fn parse_roles_requires_explicit_unique_known_roles() {
        assert_eq!(
            roles("api, catalog,realtime,stats,index,queue-cleanup,lease-recovery,acquisition")
                .unwrap()
                .len(),
            6
        );
        assert!(roles("stats").unwrap().is_empty());
        assert_eq!(roles("index").unwrap(), HashSet::from([Role::Index]));
        assert_eq!(
            roles("queue-cleanup").unwrap(),
            HashSet::from([Role::QueueCleanup])
        );
        assert_eq!(
            roles("catalog-priority").unwrap(),
            HashSet::from([Role::CatalogPriority])
        );
        assert!(roles("legacy-recovery").is_err());
        assert_eq!(
            roles("acquisition").unwrap(),
            HashSet::from([Role::Acquisition])
        );
        assert_eq!(
            roles("spotify-import").unwrap(),
            HashSet::from([Role::SpotifyImport])
        );
        for invalid in [
            "",
            "api,",
            "api,api",
            "index,index",
            "queue-cleanup,queue-cleanup",
            "catalog-priority,catalog-priority",
            "acquisition,acquisition",
            "spotify-import,spotify-import",
            "search-request-enrichment",
            "API",
            "worker",
        ] {
            assert!(roles(invalid).is_err());
        }
    }

    #[test]
    fn index_interval_is_bounded() {
        assert_eq!(index_interval(None).unwrap(), Duration::from_secs(21600));
        assert_eq!(index_interval(Some("1")).unwrap(), Duration::from_secs(1));
        assert_eq!(
            index_interval(Some("21600")).unwrap(),
            Duration::from_secs(21600)
        );
        for invalid in [
            "",
            "0",
            "21601",
            "-1",
            "1.5",
            " 1",
            "999999999999999999999999",
        ] {
            assert!(index_interval(Some(invalid)).is_err());
        }
    }

    #[tokio::test]
    async fn index_scheduler_drains_active_scan_and_starts_no_successor() {
        use tokio::sync::mpsc;

        let (stop, _) = watch::channel(false);
        let (started, mut starts) = mpsc::unbounded_channel();
        let drained = Arc::new(AtomicBool::new(false));
        let observed = drained.clone();
        let task = tokio::spawn(run_index_scheduler(
            Duration::from_millis(10),
            stop.subscribe(),
            None,
            move |rx| {
                started.send(()).unwrap();
                let observed = observed.clone();
                async move {
                    cancelled(rx).await;
                    observed.store(true, Ordering::SeqCst);
                    Ok(mint_pipeline_index::ScanOutcome::Cancelled(1))
                }
            },
        ));
        timeout(Duration::from_secs(1), starts.recv())
            .await
            .unwrap()
            .unwrap();
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert!(starts.try_recv().is_err());
        stop.send_replace(true);
        timeout(Duration::from_secs(1), task)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(drained.load(Ordering::SeqCst));
        assert!(starts.try_recv().is_err());

        let (stop, rx) = watch::channel(true);
        run_index_scheduler(Duration::from_secs(1), rx, None, |_| async {
            panic!("a stopped scheduler must not start a scan");
            #[allow(unreachable_code)]
            Ok(mint_pipeline_index::ScanOutcome::Complete(0))
        })
        .await
        .unwrap();
        drop(stop);
    }

    #[tokio::test]
    async fn acquisition_waits_for_a_completed_index() {
        let (stop, _) = watch::channel(false);
        let (indexed, index) = watch::channel(false);
        let (allow_scan, scan) = tokio::sync::oneshot::channel::<()>();
        let mut scan = Some(scan);
        let mut tasks = JoinSet::new();
        let rx = stop.subscribe();
        spawn_role(&mut tasks, "acquisition", async move {
            if wait_for_index(index, rx).await? {
                Ok(())
            } else {
                bail!("unexpected shutdown")
            }
        });
        let scheduler = tokio::spawn(run_index_scheduler(
            Duration::from_secs(60),
            stop.subscribe(),
            Some(indexed),
            move |_| {
                let scan = scan.take().unwrap();
                async move {
                    scan.await.unwrap();
                    Ok(mint_pipeline_index::ScanOutcome::Complete(0))
                }
            },
        ));
        assert!(timeout(Duration::from_millis(50), tasks.join_next())
            .await
            .is_err());
        allow_scan.send(()).unwrap();
        let (_, result) = timeout(Duration::from_secs(1), tasks.join_next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        result.unwrap();
        stop.send_replace(true);
        scheduler.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn index_readiness_honors_shutdown_and_reports_lost_scheduler() {
        let (_ready_tx, ready) = watch::channel(true);
        let (_stop_tx, stop) = watch::channel(true);
        assert!(!wait_for_index(ready, stop).await.unwrap());

        let (ready_tx, ready) = watch::channel(false);
        let (_stop_tx, stop) = watch::channel(false);
        drop(ready_tx);
        assert!(wait_for_index(ready, stop).await.is_err());
    }

    #[tokio::test]
    async fn index_scheduler_retries_contention_and_sanitizes_errors() {
        use std::sync::atomic::AtomicUsize;
        use tokio::sync::mpsc;

        let (stop, _) = watch::channel(false);
        let (started, mut starts) = mpsc::unbounded_channel();
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = calls.clone();
        let task = tokio::spawn(run_index_scheduler(
            Duration::from_millis(25),
            stop.subscribe(),
            None,
            move |_| {
                let count = counter.fetch_add(1, Ordering::SeqCst);
                started.send(()).unwrap();
                async move {
                    if count == 0 {
                        Err(mint_pipeline_index::LeaseContended.into())
                    } else {
                        Ok(mint_pipeline_index::ScanOutcome::Complete(1))
                    }
                }
            },
        ));
        timeout(Duration::from_secs(1), starts.recv())
            .await
            .unwrap()
            .unwrap();
        timeout(Duration::from_secs(1), starts.recv())
            .await
            .unwrap()
            .unwrap();
        stop.send_replace(true);
        timeout(Duration::from_secs(1), task)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 2);

        let (_stop, rx) = watch::channel(false);
        let error = run_index_scheduler(Duration::from_secs(1), rx, None, |_| async {
            Err(anyhow::anyhow!("sensitive fixture detail"))
        })
        .await
        .unwrap_err();
        assert!(!error.to_string().contains("sensitive"));
    }

    #[tokio::test]
    async fn unexpected_exit_cancels_siblings() {
        let (stop, _) = watch::channel(false);
        let sibling = stop.subscribe();
        let drained = Arc::new(AtomicBool::new(false));
        let observed = drained.clone();
        let mut tasks = JoinSet::new();
        tasks.spawn(async move { ("index", Ok(())) });
        tasks.spawn(async move {
            cancelled(sibling).await;
            observed.store(true, Ordering::SeqCst);
            ("sibling", Ok(()))
        });
        assert!(
            supervise(tasks, stop, future::pending(), Duration::from_secs(1))
                .await
                .is_err()
        );
        assert!(drained.load(Ordering::SeqCst));
    }

    #[test]
    fn browser_audio_requires_explicit_api_opt_in() {
        assert!(!browser_audio_enabled(None, true).unwrap());
        assert!(!browser_audio_enabled(Some("false"), false).unwrap());
        assert!(browser_audio_enabled(Some("true"), true).unwrap());
        assert!(browser_audio_enabled(Some("true"), false).is_err());
        for value in ["TRUE", "1", "", "yes"] {
            assert!(browser_audio_enabled(Some(value), true).is_err());
        }
    }

    #[test]
    fn browser_queue_requires_explicit_api_opt_in() {
        assert!(!browser_queue_enabled(None, true).unwrap());
        assert!(!browser_queue_enabled(Some("false"), false).unwrap());
        assert!(browser_queue_enabled(Some("true"), true).unwrap());
        assert!(browser_queue_enabled(Some("true"), false).is_err());
        for value in ["TRUE", "1", "", "yes"] {
            assert!(browser_queue_enabled(Some(value), true).is_err());
        }
    }

    #[test]
    fn browser_origins_are_normalized_and_ignore_invalid_entries() {
        assert_eq!(
            browser_origins(Some(
                " https://example.com/path, ,not-a-url,http://localhost:3000 "
            )),
            ["https://example.com", "http://localhost:3000"]
        );
        assert!(browser_origins(None).is_empty());
    }

    #[test]
    fn browser_auth_is_opt_in_with_safe_defaults() {
        assert_eq!(
            browser_endpoint_options(None, None, None, None, true).unwrap(),
            (false, true, false, false)
        );
        assert_eq!(
            browser_endpoint_options(Some("true"), None, None, None, true).unwrap(),
            (true, true, false, false)
        );
        assert_eq!(
            browser_endpoint_options(Some("true"), Some("true"), Some("true"), Some("true"), true)
                .unwrap(),
            (true, false, true, true)
        );
        assert!(browser_endpoint_options(Some("true"), None, None, None, false).is_err());
        assert!(browser_endpoint_options(None, Some("true"), None, None, true).is_err());
        assert!(browser_endpoint_options(None, None, None, Some("true"), true).is_err());
        assert!(browser_endpoint_options(Some("TRUE"), None, None, None, true).is_err());
    }

    #[test]
    fn realtime_ticket_requires_explicit_realtime_opt_in() {
        assert!(!realtime_ticket_enabled(None, true).unwrap());
        assert!(!realtime_ticket_enabled(Some("false"), false).unwrap());
        assert!(realtime_ticket_enabled(Some("true"), true).unwrap());
        assert!(realtime_ticket_enabled(Some("true"), false).is_err());
        for value in ["TRUE", "1", "", "yes"] {
            assert!(realtime_ticket_enabled(Some(value), true).is_err());
        }
    }

    #[test]
    fn database_separation_ignores_credentials() {
        assert!(check_database_separation(
            "postgres://one:secret@localhost/mint",
            "postgres://two:other@localhost/mint"
        )
        .is_err());
        assert!(check_database_separation(
            "postgres://one@localhost/mint",
            "postgres://two@localhost/catalog"
        )
        .is_ok());
    }

    #[test]
    fn insecure_redis_tls_is_rejected() {
        assert!(redis_client("rediss://localhost:6379/#insecure").is_err());
        assert!(redis_client("rediss://localhost:6379/").is_ok());
    }

    #[tokio::test]
    async fn port_conflict_fails_before_start() {
        let occupied = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let config = Config {
            roles: HashSet::from([Role::Catalog]),
            api_addr: None,
            catalog_addr: Some(occupied.local_addr().unwrap()),
            realtime_addr: None,
            api: None,
            catalog_db: Some("postgres://unused@127.0.0.1:1/catalog".into()),
            bridge_token: None,
            catalog_options: catalog_options(),
            realtime: None,
            index: None,
            queue_cleanup: None,
            catalog_priority: None,
            search_request: None,
            analysis: None,
            acquisition: None,
            plugins: Local::default(),
        };
        assert!(prepare(config).await.is_err());
    }

    #[tokio::test]
    async fn failed_dependency_releases_bound_listener() {
        let probe = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = probe.local_addr().unwrap();
        drop(probe);
        let config = Config {
            roles: HashSet::from([Role::Catalog]),
            api_addr: None,
            catalog_addr: Some(addr),
            realtime_addr: None,
            api: None,
            catalog_db: Some("invalid connection string".into()),
            bridge_token: None,
            catalog_options: catalog_options(),
            realtime: None,
            index: None,
            queue_cleanup: None,
            catalog_priority: None,
            search_request: None,
            analysis: None,
            acquisition: None,
            plugins: Local::default(),
        };
        assert!(prepare(config).await.is_err());
        assert!(TcpListener::bind(addr).await.is_ok());
    }

    #[tokio::test]
    #[ignore = "requires an isolated loopback PostgreSQL cluster"]
    async fn catalog_is_initialized_before_it_serves() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        assert_eq!(
            std::env::var("MINT_CATALOG_BOOTSTRAP_TEST_ALLOW_CREATE").as_deref(),
            Ok("1")
        );
        let password = std::fs::read_to_string(
            std::env::var_os("MINT_CATALOG_BOOTSTRAP_TEST_PASSWORD_FILE").unwrap(),
        )
        .unwrap();
        let user = std::env::var("MINT_CATALOG_BOOTSTRAP_TEST_USER").unwrap();
        let port = std::env::var("MINT_CATALOG_BOOTSTRAP_TEST_PORT")
            .unwrap()
            .parse::<u16>()
            .unwrap();
        let mut database_url =
            Url::parse(&format!("postgres://127.0.0.1:{port}/postgres")).unwrap();
        database_url.set_username(&user).unwrap();
        database_url
            .set_password(Some(password.trim_end_matches(['\r', '\n'])))
            .unwrap();
        let admin = sqlx::postgres::PgPoolOptions::new()
            .max_connections(1)
            .connect(database_url.as_str())
            .await
            .unwrap();
        let name = format!(
            "mintd_catalog_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        sqlx::query(&format!("CREATE DATABASE {name} TEMPLATE template0"))
            .execute(&admin)
            .await
            .unwrap();
        database_url.set_path(&format!("/{name}"));

        let result = async {
            let probe = TcpListener::bind("127.0.0.1:0").await?;
            let addr = probe.local_addr()?;
            drop(probe);
            let config = Config {
                roles: HashSet::from([Role::Catalog]),
                api_addr: None,
                catalog_addr: Some(addr),
                realtime_addr: None,
                api: None,
                catalog_db: Some(database_url.to_string()),
                bridge_token: None,
                catalog_options: catalog_options(),
                realtime: None,
                    index: None,
                queue_cleanup: None,
                catalog_priority: None,
                search_request: None,
                analysis: None,
                acquisition: None,
                plugins: Local::default(),
            };
            let (mut tasks, stop) = prepare(config).await?;
            let checks = async {
                let pool = sqlx::postgres::PgPoolOptions::new()
                    .max_connections(1)
                    .connect(database_url.as_str())
                    .await?;
                let versions: Vec<i32> = sqlx::query_scalar(
                    "SELECT version FROM mint_catalog_schema_migrations ORDER BY version",
                )
                .fetch_all(&pool)
                .await?;
                pool.close().await;
                anyhow::ensure!(versions == [0], "missing catalog baseline");

                let mut stream = tokio::net::TcpStream::connect(addr).await?;
                stream
                    .write_all(
                        b"GET /readyz HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
                    )
                    .await?;
                let mut response = Vec::new();
                timeout(Duration::from_secs(5), stream.read_to_end(&mut response)).await??;
                let response = String::from_utf8(response)?;
                anyhow::ensure!(
                    response.starts_with("HTTP/1.1 200")
                        && response.contains("\"database_search\":\"ready\""),
                    "catalog did not become ready after initialization"
                );
                Ok::<_, anyhow::Error>(())
            }
            .await;
            stop.send_replace(true);
            while let Some(task) = tasks.join_next().await {
                task?.1?;
            }
            checks
        }
        .await;

        sqlx::query(&format!("DROP DATABASE {name} WITH (FORCE)"))
            .execute(&admin)
            .await
            .unwrap();
        admin.close().await;
        result.unwrap();
    }

    #[tokio::test]
    async fn queue_cleanup_alone_requires_a_working_database() {
        let config = Config {
            roles: HashSet::from([Role::QueueCleanup]),
            api_addr: None,
            catalog_addr: None,
            realtime_addr: None,
            api: None,
            catalog_db: None,
            bridge_token: None,
            catalog_options: catalog_options(),
            realtime: None,
            index: None,
            queue_cleanup: Some("invalid connection string".into()),
            catalog_priority: None,
            search_request: None,
            analysis: None,
            acquisition: None,
            plugins: Local::default(),
        };
        assert!(prepare(config).await.is_err());
    }

    #[tokio::test]
    async fn catalog_priority_alone_requires_working_dependencies() {
        let config = Config {
            roles: HashSet::from([Role::CatalogPriority]),
            api_addr: None,
            catalog_addr: None,
            realtime_addr: None,
            api: None,
            catalog_db: None,
            bridge_token: None,
            catalog_options: catalog_options(),
            realtime: None,
            index: None,
            queue_cleanup: None,
            catalog_priority: Some((
                "invalid connection string".into(),
                "redis://127.0.0.1/".into(),
            )),
            search_request: None,
            analysis: None,
            acquisition: None,
            plugins: Local::default(),
        };
        assert!(prepare(config).await.is_err());
    }

    #[tokio::test]
    async fn search_request_requires_working_database() {
        let config = Config {
            roles: HashSet::from([Role::Api]),
            api_addr: None,
            catalog_addr: None,
            realtime_addr: None,
            api: None,
            catalog_db: None,
            bridge_token: None,
            catalog_options: catalog_options(),
            realtime: None,
            index: None,
            queue_cleanup: None,
            catalog_priority: None,
            search_request: Some(("invalid connection string".into(), None)),
            analysis: None,
            acquisition: None,
            plugins: Local::default(),
        };
        assert!(prepare(config).await.is_err());
    }

    #[tokio::test]
    async fn failed_component_cancels_and_joins_sibling() {
        let (stop, _) = watch::channel(false);
        let rx = stop.subscribe();
        let drained = Arc::new(AtomicBool::new(false));
        let sibling_drained = drained.clone();
        let mut tasks = JoinSet::new();
        tasks.spawn(async { ("bad", Err(anyhow::anyhow!("failure"))) });
        tasks.spawn(async move {
            cancelled(rx).await;
            sibling_drained.store(true, Ordering::SeqCst);
            ("sibling", Ok(()))
        });
        assert!(
            supervise(tasks, stop, future::pending(), Duration::from_secs(1))
                .await
                .is_err()
        );
        assert!(drained.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn unexpected_success_is_failure() {
        let (stop, _) = watch::channel(false);
        let mut tasks = JoinSet::new();
        tasks.spawn(async { ("exited", Ok(())) });
        assert!(
            supervise(tasks, stop, future::pending(), Duration::from_secs(1))
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn shutdown_reports_task_failure_and_timeout() {
        let (stop, _) = watch::channel(false);
        let rx = stop.subscribe();
        let mut tasks = JoinSet::new();
        tasks.spawn(async move {
            cancelled(rx).await;
            ("bad", Err(anyhow::anyhow!("failure")))
        });
        assert!(
            supervise(tasks, stop, async { Ok(()) }, Duration::from_secs(1))
                .await
                .is_err()
        );
        let (stop, _) = watch::channel(false);
        let mut tasks = JoinSet::new();
        tasks.spawn(async {
            future::pending::<()>().await;
            ("stuck", Ok(()))
        });
        let result = supervise(tasks, stop, async { Ok(()) }, Duration::from_millis(20)).await;
        assert!(result.unwrap_err().to_string().contains("timed out"));
    }

    #[tokio::test]
    async fn graceful_shutdown_succeeds_after_drain() {
        let (stop, _) = watch::channel(false);
        let rx = stop.subscribe();
        let mut tasks = JoinSet::new();
        tasks.spawn(async move {
            cancelled(rx).await;
            ("server", Ok(()))
        });
        supervise(tasks, stop, async { Ok(()) }, Duration::from_secs(1))
            .await
            .unwrap();
    }
}
