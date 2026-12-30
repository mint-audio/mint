//! Mint browser, playback, and volunteer worker HTTP API.
use std::{future::Future, net::SocketAddr, path::PathBuf, pin::Pin, sync::Arc, time::Duration};

use argon2::{password_hash::PasswordHash, Argon2, PasswordVerifier};
use axum::{
    body::{to_bytes, Body},
    extract::{ConnectInfo, Path, RawQuery, Request, State as AxumState},
    http::{header, HeaderMap, HeaderValue, Method, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{any, get},
    Json, Router,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use chrono::{DateTime, Utc};
use rand::{rngs::OsRng, RngCore};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::{postgres::PgPoolOptions, ConnectOptions, PgPool, Row};
use tokio::{sync::Semaphore, time::timeout};
use tonic::transport::{Channel, ClientTlsConfig, Endpoint};
use uuid::Uuid;

#[allow(clippy::result_large_err)]
mod proto {
    tonic::include_proto!("mint.media.v1");
}

const IO_TIMEOUT: Duration = Duration::from_secs(5);
const READ_TIMEOUT: Duration = Duration::from_secs(15);
const CONVERSION_TIMEOUT: Duration = Duration::from_secs(135);
const MAX_FILE: u64 = 9_007_199_254_740_991;
static MUTATION_SLOTS: Semaphore = Semaphore::const_new(4);
const BUSY_WAIT: Duration = Duration::from_secs(3);

/// Gives a listener's request a moment to get its place on a busy server instead of failing the tap.
/// Waiting requests go first, so work that only tries once (volunteers) can't take a place from them.
async fn soon<T>(place: impl Future<Output = Result<T, tokio::sync::AcquireError>>) -> Option<T> {
    timeout(BUSY_WAIT, place).await.ok()?.ok()
}

#[cfg(test)]
mod tests;

mod account_removal;
mod acquisition_admin;
mod acquisition_requests;
mod analysis_admin;
mod analysis_read;
mod app_auth;
mod artist_follows;
mod browser_accounts;
mod browser_auth;
mod browser_catalog_search;
mod browser_home;
mod browser_library;
mod browser_music;
mod billing;
mod blends;
mod browser_utilities;
mod catalog_pages;
mod cast;
mod catalog;
mod clean_songs;
mod secrets;
mod song_requests;
mod collection_actions;
pub mod collection_store;
mod collections;
pub mod device_commands;
mod device_poll;
mod devices;
mod discovery;
mod discovery_routes;
mod explicit_songs;
mod followed_releases;
mod happened;
mod heard;
mod jams;
mod kept;
mod looks;
mod library_admin;
mod library_growth;
mod library_pins;
mod linked;
mod listenbrainz;
mod local_track;
mod lyrics_provider;
mod lyrics_search;
mod lyrics_translation;
mod music_export;
mod music_state;
mod music_state_routes;
mod music_videos;
mod pace;
mod people;
mod profiles;
mod phone_app;
mod plugins;
mod playback_queue;
mod player_items;
mod player_metadata;
mod public_artwork;
mod recommend;
mod saved_albums;
mod search_requests;
pub mod song_admin;
mod song_credits;
mod song_names;
pub mod song_sort;
mod sources;
mod station_spec;
mod stations;
pub mod telemetry;
mod import_list;
mod spotify_import;
mod spotify_import_upload;
mod starters;
mod static_web;
mod stem;
mod subsonic;
mod subsonic_apps;
mod taste;
#[cfg(test)]
mod assistant_tests;
mod themes;
#[cfg(test)]
mod oauth_tests;
mod volunteers;
mod weekly;
mod wrapped;

#[derive(Clone)]
pub struct Config {
    pub database_url: String,
    pub redis_url: String,
    pub media_url: String,
    pub music_dir: PathBuf,
    pub acquired_dir: Option<PathBuf>,
    pub public_origin: String,
    pub browser_origins: Vec<String>,
    pub browser_audio: bool,
    pub browser_auth: bool,
    pub browser_auth_secure_cookie: bool,
    pub public_library: bool,
    pub trust_proxy: bool,
}

impl Config {
    pub fn from_env() -> anyhow::Result<Self> {
        fn flag(name: &str) -> anyhow::Result<bool> {
            match std::env::var(name).as_deref() {
                Ok("true") => Ok(true),
                Err(std::env::VarError::NotPresent) | Ok("false") => Ok(false),
                _ => anyhow::bail!("{name} must be true or false"),
            }
        }
        let browser_audio = flag("MINT_API_BROWSER_AUDIO")?;
        let browser_auth = flag("MINT_API_BROWSER_AUTH")?;
        let browser_auth_insecure_cookie = flag("MINT_API_BROWSER_AUTH_INSECURE_COOKIE")?;
        let public_library = flag("MINT_API_PUBLIC_LIBRARY")?;
        let trust_proxy = flag("MINT_API_TRUST_PROXY")?;
        anyhow::ensure!(
            browser_auth || !browser_auth_insecure_cookie,
            "insecure cookies require MINT_API_BROWSER_AUTH=true"
        );
        anyhow::ensure!(
            browser_auth || public_library || !trust_proxy,
            "trusted proxy requires a browser authentication or public library route"
        );
        Ok(Self {
            database_url: std::env::var("DATABASE_URL")?,
            redis_url: std::env::var("REDIS_URL")?,
            media_url: std::env::var("MEDIA_GRPC_URL")?,
            music_dir: std::env::var("EXISTING_MUSIC_DIR")?.into(),
            acquired_dir: std::env::var_os("MINT_API_ACQUIRED_DIR").map(PathBuf::from),
            public_origin: std::env::var("PUBLIC_URL")?,
            browser_origins: std::env::var("ALLOWED_ORIGINS")
                .unwrap_or_default()
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect(),
            browser_audio,
            browser_auth,
            browser_auth_secure_cookie: !browser_auth_insecure_cookie,
            public_library,
            trust_proxy,
        })
    }
}

#[derive(Clone)]
pub struct State {
    db: PgPool,
    redis: redis::Client,
    media: Channel,
    music_dir: PathBuf,
    acquired_dir: Option<PathBuf>,
    browser_origins: Arc<Vec<String>>,
    password_slots: Arc<Semaphore>,
    login_slots: Arc<Semaphore>,
    stream_slots: Arc<Semaphore>,
    artwork_slots: Arc<Semaphore>,
    dummy_hash: Arc<String>,
    browser_audio: bool,
    browser_queue: bool,
    browser_auth: bool,
    browser_auth_policy: browser_auth::BrowserAuthPolicy,
    public_library: bool,
    trust_proxy: bool,
    /// The plugins that run next to Mint.
    programs: Arc<mint_plugin::Local>,
    /// The server that people may sign in with, if this Mint is connected with one.
    stem: Option<Arc<stem::Stem>>,
    /// Plugins that connect Mint with other apps.
    links: linked::Links,
}

impl State {
    pub async fn connect(config: Config) -> anyhow::Result<Self> {
        use argon2::password_hash::{rand_core::OsRng as HashRng, PasswordHasher, SaltString};
        anyhow::ensure!(
            config.browser_auth || config.browser_auth_secure_cookie,
            "insecure cookies require browser authentication"
        );
        anyhow::ensure!(
            config.browser_auth || config.public_library || !config.trust_proxy,
            "trusted proxy requires a browser authentication or public library route"
        );
        let public = url::Url::parse(&config.public_origin)?;
        anyhow::ensure!(
            matches!(public.scheme(), "http" | "https") && public.host_str().is_some(),
            "invalid public origin"
        );
        anyhow::ensure!(
            config.music_dir.is_absolute()
                && config.music_dir.components().all(|c| !matches!(
                    c,
                    std::path::Component::ParentDir | std::path::Component::CurDir
                )),
            "music root must be an absolute normalized path"
        );
        if let Some(acquired) = &config.acquired_dir {
            anyhow::ensure!(
                valid_root_pair(&config.music_dir, acquired),
                "acquired root must be absolute, normalized, and disjoint from the indexed root"
            );
        }
        if spotify_import_upload::UploadConfig::from_env()?.is_some() {
            anyhow::ensure!(
                config.acquired_dir.is_some(),
                "Spotify uploads require an acquired root"
            );
        }
        let mut browser_origins: Vec<String> = config
            .browser_origins
            .iter()
            .filter_map(|value| url::Url::parse(value).ok())
            .filter(|value| {
                matches!(value.scheme(), "http" | "https") && value.host_str().is_some()
            })
            .map(|value| value.origin().ascii_serialization())
            .collect();
        browser_origins.push(public.origin().ascii_serialization());
        let db_options = config
            .database_url
            .parse::<sqlx::postgres::PgConnectOptions>()
            .map_err(|_| anyhow::anyhow!("invalid database configuration"))?
            .disable_statement_logging()
            // Compiling these long queries takes far longer than it saves, even for 100,000 songs.
            .options([("jit", "off")]);
        let db = PgPoolOptions::new()
            .max_connections(16)
            .acquire_timeout(IO_TIMEOUT)
            .connect_with(db_options)
            .await?;
        let redis = redis::Client::open(config.redis_url)?;
        timeout(IO_TIMEOUT, redis.get_multiplexed_async_connection()).await??;
        let url = url::Url::parse(&config.media_url)?;
        anyhow::ensure!(
            matches!(url.scheme(), "http" | "https")
                && url.host_str().is_some()
                && url.port().is_some()
                && url.username().is_empty()
                && url.password().is_none()
                && url.path() == "/"
                && url.query().is_none()
                && url.fragment().is_none(),
            "invalid media URL"
        );
        let mut endpoint = Endpoint::from_shared(config.media_url)?.connect_timeout(IO_TIMEOUT);
        if url.scheme() == "https" {
            endpoint = endpoint.tls_config(ClientTlsConfig::new().with_webpki_roots())?;
        }
        let media = endpoint.connect().await?;
        let dummy_hash = Argon2::default()
            .hash_password(
                b"mint-timing-equaliser",
                &SaltString::generate(&mut HashRng),
            )
            .map_err(|_| anyhow::anyhow!("could not prepare password verifier"))?
            .to_string();
        Ok(Self {
            db,
            redis,
            media,
            music_dir: config.music_dir,
            acquired_dir: config.acquired_dir,
            browser_origins: Arc::new(browser_origins),
            password_slots: Arc::new(Semaphore::new(4)),
            login_slots: Arc::new(Semaphore::new(32)),
            stream_slots: Arc::new(Semaphore::new(64)),
            artwork_slots: Arc::new(Semaphore::new(16)),
            dummy_hash: Arc::new(dummy_hash),
            browser_audio: config.browser_audio,
            browser_queue: false,
            browser_auth: config.browser_auth,
            browser_auth_policy: browser_auth::BrowserAuthPolicy {
                secure_cookie: config.browser_auth_secure_cookie,
                trust_forwarded_for: config.trust_proxy,
            },
            public_library: config.public_library,
            trust_proxy: config.trust_proxy,
            programs: Arc::default(),
            stem: match config.browser_auth {
                // Said here: whoever starts this may only learn that it failed. No setting's value is in it.
                true => stem::Stem::from_env().inspect_err(|error| eprintln!("Sign in with Stem: {error:#}"))?,
                false => None,
            },
            links: linked::Links::default(),
        })
    }

    /// Explicitly enable the experimental browser queue routes for this router.
    pub fn with_browser_queue(mut self, enabled: bool) -> Self {
        self.browser_queue = enabled;
        self
    }

    /// The plugins that the launcher runs next to Mint.
    pub fn with_programs(mut self, programs: mint_plugin::Local) -> Self {
        self.programs = Arc::new(programs);
        self
    }

    /// Lets plugins hear what happens in Mint and do things in it, for connecting it with other apps. `file` is where the
    /// launcher writes down which plugins run; what they haven't heard yet is kept beside it.
    pub fn with_links(mut self, file: PathBuf) -> Self {
        self.links = linked::Links::at(file);
        self
    }

    /// The plugins that read other services, for people who sign in there to bring their library over.
    pub fn import_services(&self) -> Arc<dyn mint_pipeline_index::spotify_import::Services> {
        Arc::new(plugins::imports::Readers::new(self.clone()))
    }

    /// Songs from plugins with music of their own, for lists that people bring over.
    pub fn suppliers(&self) -> Arc<dyn mint_pipeline_index::acquisition::suppliers::Suppliers> {
        Arc::new(plugins::songs::Supply::new(self.clone()))
    }
}

/// Call this when the server stops: volunteers' programs hold requests open that would keep it waiting.
pub fn stop_waiting() { volunteers::questions::close(); }

pub fn router(state: State) -> Router {
    library_growth::spawn(state.clone());
    followed_releases::spawn(state.clone());
    telemetry::spawn(state.clone());
    kept::spawn(state.clone());
    plugins::spawn(state.clone());
    sources::spawn(state.clone());
    stations::spawn(state.clone());
    explicit_songs::spawn(state.clone());
    wrapped::spawn(state.clone());
    weekly::spawn(state.clone());
    billing::connection::spawn(state.db.clone());
    lyrics_search::spawn(state.clone());
    listenbrainz::spawn(state.clone());
    stem::spawn(state.clone());
    let browser_audio_enabled = state.browser_audio;
    let browser_queue_enabled = state.browser_queue;
    let browser_auth_enabled = state.browser_auth;
    let browser_auth_policy = state.browser_auth_policy;
    let public_library_enabled = state.public_library;
    let trust_proxy = state.trust_proxy;
    let db = state.db.clone();
    let origins = state.browser_origins.as_ref().clone();
    let plans = state.clone();
    let linking = state.clone();
    let router = Router::new()
        .route(apothecary_link::WELL_KNOWN, get(linked::well_known))
        .route(
            "/ingest/spotify-import/{id}",
            any(spotify_import_upload::handle),
        )
        .route(
            "/api/oauth/{service}/import/callback",
            get(spotify_import::callback),
        )
        .fallback(static_web::fallback)
        .merge(
            Router::new()
                .route("/api/artwork/{id}", get(artwork))
                .route("/api/image", get(picture))
                .layer(middleware::from_fn(looks::covers)),
        );
    let router = router.merge(
        Router::new()
            .route(
                "/api/player/analysis",
                get(analysis_admin::get).post(analysis_admin::post),
            )
            .route(
                "/api/player/analysis/{id}",
                get(analysis_read::browser_read).post(analysis_admin::track_post),
            )
            .route("/api/player/catalog", get(catalog::browser_catalog))
            .route("/api/music/discover", get(discovery_routes::discover))
            .route("/api/player/djx/order", axum::routing::post(discovery_routes::order))
            .route(
                "/api/admin/workers",
                get(volunteers::list).post(volunteers::create),
            )
            .route(
                "/api/admin/workers/settings",
                axum::routing::post(volunteers::update_settings),
            )
            .route(
                "/api/admin/workers/{id}",
                axum::routing::patch(volunteers::patch).delete(volunteers::delete),
            )
            .route("/api/agent/v1/version", get(volunteers::version))
            .route("/api/agent/v1/download/{target}", get(volunteers::download))
            .route(
                "/api/agent/v1/heartbeat",
                axum::routing::post(volunteers::heartbeat),
            )
            .route(
                "/api/agent/v1/wait",
                axum::routing::post(volunteers::questions::wait),
            )
            .route(
                "/api/agent/v1/answers",
                axum::routing::post(volunteers::questions::answers),
            )
            .route(
                "/api/agent/v1/claim",
                axum::routing::post(volunteers::claim),
            )
            .route(
                "/api/agent/v1/jobs/{id}/progress",
                axum::routing::post(volunteers::progress),
            )
            .route(
                "/api/agent/v1/jobs/{id}/audio",
                get(volunteers::analysis_audio).put(volunteers::upload),
            )
            .route(
                "/api/agent/v1/jobs/{id}/result",
                axum::routing::post(volunteers::result),
            )
            .route(
                "/api/agent/v1/jobs/{id}/fail",
                axum::routing::post(volunteers::fail),
            )
            .route("/install.sh", get(volunteers::install_sh))
            .route("/install.ps1", get(volunteers::install_ps1))
            .route(
                "/api/admin/acquisition-overview",
                get(library_admin::acquisition_overview),
            )
            .route(
                "/api/admin/library-growth",
                get(library_growth::get).post(library_growth::post),
            )
            .route(
                "/api/music/catalog/search",
                get(browser_catalog_search::search),
            )
            .route(
                "/api/music/catalog/album",
                axum::routing::post(browser_catalog_search::album),
            )
            .route(
                "/api/music/catalog/ytmusic/artist/{id}",
                get(catalog_pages::artist),
            )
            .route(
                "/api/music/catalog/ytmusic/artist/{id}/songs",
                get(catalog_pages::artist_songs),
            )
            .route(
                "/api/music/catalog/ytmusic/artist/{id}/releases",
                get(catalog_pages::artist_releases),
            )
            .route(
                "/api/music/catalog/ytmusic/chart/{slug}",
                get(catalog_pages::chart),
            )
            .route(
                "/api/music/catalog/ytmusic/album/{id}",
                get(catalog_pages::album),
            )
            .route(
                "/api/music/library/artist-link",
                get(catalog_pages::artist_link),
            )
            .route(
                "/api/music/library/album-link",
                get(catalog_pages::album_link),
            )
            .route(
                "/api/music/acquisition/requests",
                axum::routing::post(acquisition_requests::post),
            )
            .route(
                "/api/music/acquisition/cobalt",
                axum::routing::post(song_requests::post),
            )
            .route(
                "/api/music/acquisition/cobalt/album",
                axum::routing::post(song_requests::album_post),
            )
            .route(
                "/api/music/acquisition/cobalt/{id}",
                get(song_requests::status),
            )
            .route(
                "/api/music/acquisition/cobalt/{id}/prioritize",
                axum::routing::post(song_requests::prioritize),
            )
            .route(
                "/api/music/search/requests",
                get(search_requests::browser_get).post(search_requests::browser_post),
            )
            .layer(middleware::from_fn(private_transport)),
    );
    let router = router.merge(
        Router::new()
            .route(
                "/api/devices",
                get(devices::list)
                    .head(devices::reject_head)
                    .post(devices::register),
            )
            .route("/api/devices/clock", get(devices::clock))
            .route("/api/devices/transfer", any(devices::transfer))
            .route(
                "/api/devices/complete-transfer",
                any(devices::complete_transfer),
            )
            .route("/api/devices/{id}/resume", any(devices::browser_resume))
            .route("/api/devices/{id}/disconnect", any(devices::disconnect))
            .route("/api/devices/{id}/poll", any(devices::poll))
            .route("/api/devices/{id}/ack", any(devices::acknowledge))
            .route("/api/devices/{id}/handoff", any(devices::handoff))
            .route("/api/devices/{id}/position", any(devices::browser_position))
            .route("/api/devices/{id}/queue", get(devices::queue))
            .route("/api/devices/{id}/rename", any(devices::browser_rename))
            .route("/api/devices/{id}/revoke", any(devices::browser_revoke))
            .route("/api/devices/{id}/commands", any(devices::browser_command))
            .route(
                "/api/devices/commands/{id}",
                any(devices::browser_command_status),
            )
            .layer(middleware::from_fn(devices::browser_transport)),
    );
    let router = router.merge(
        Router::new()
            .route(
                "/api/browser-auth/request-access",
                axum::routing::post(browser_accounts::request_access),
            )
            .route("/api/admin/accounts", get(browser_accounts::list))
            .route(
                "/api/admin/invites",
                axum::routing::post(browser_accounts::create_invite),
            )
            .route(
                "/api/admin/invites/cancel",
                axum::routing::post(browser_accounts::cancel_invites),
            )
            .route("/api/admin/acquisition-jobs", get(acquisition_admin::list))
            .route("/api/spotify-import", any(spotify_import::handle))
            .route("/api/spotify-import/{*path}", any(spotify_import::handle))
            .route(
                "/api/admin/acquisition-jobs/retry-failed",
                axum::routing::post(acquisition_admin::retry_failed),
            )
            .route(
                "/api/admin/acquisition-jobs/{id}/retry",
                axum::routing::post(acquisition_admin::retry),
            )
            .route(
                "/api/admin/accounts/{id}/decision",
                axum::routing::post(browser_accounts::decide),
            )
            .route(
                "/api/admin/accounts/{id}/status",
                axum::routing::post(browser_accounts::status),
            )
            .route(
                "/api/admin/accounts/{id}/clean",
                axum::routing::post(browser_accounts::clean),
            )
            .route(
                "/api/admin/accounts/{id}/role",
                axum::routing::post(browser_accounts::role),
            )
            .route(
                "/api/admin/accounts/{id}/reset-password",
                axum::routing::post(browser_accounts::reset_password),
            )
            .route(
                "/api/admin/accounts/{id}/delete",
                axum::routing::post(browser_accounts::delete),
            )
            .layer(axum::Extension(browser_auth_policy))
            .layer(middleware::from_fn(private_transport)),
    );
    let router = if browser_audio_enabled {
        router.merge(
            Router::new()
                .merge(music_videos::routes())
                .merge(plugins::voice())
                .merge(plugins::hosting())
                .merge(plugins::mixes::routes())
                .route("/api/player/audio/{id}", get(browser_audio))
                .route("/api/player/cast/{id}", get(cast::play).post(cast::link))
                .route("/api/player/session", get(browser_player_session))
                .route("/api/player/info/{id}", get(player_metadata::browser_info))
                .route("/api/player/credits/{id}", get(song_credits::show))
                .route("/api/player/lyrics/search", get(lyrics_search::search))
                .route(
                    "/api/player/lyrics/{id}",
                    get(player_metadata::browser_lyrics),
                )
                .route(
                    "/api/player/lyrics/{id}/translation",
                    get(player_metadata::browser_lyrics_translation),
                )
                .route(
                    "/api/player/lyrics/{id}/matches",
                    any(player_metadata::browser_matches),
                )
                .route(
                    "/api/player/items",
                    axum::routing::post(player_items::browser_items),
                )
                .layer(middleware::from_fn(private_transport)),
        )
    } else {
        router
    };
    let router = if browser_queue_enabled {
        router.merge(
            Router::new()
                .route(
                    "/api/player/queue",
                    get(browser_queue_root).post(browser_queue_root),
                )
                .route(
                    "/api/player/queue/",
                    get(browser_queue_root).post(browser_queue_root),
                )
                .route(
                    "/api/player/queue/{*path}",
                    get(browser_queue_path).post(browser_queue_path),
                )
                .layer(middleware::from_fn(private_transport)),
        )
    } else {
        router
    };
    let router = if browser_auth_enabled {
        router.merge(
            Router::new()
                .route(
                    "/api/browser-auth/login",
                    axum::routing::post(browser_auth::login),
                )
                .route(
                    "/api/browser-auth/logout",
                    axum::routing::post(browser_auth::logout),
                )
                .route("/api/browser-auth/session", get(browser_auth::session))
                .route(
                    "/api/browser-auth/password",
                    axum::routing::post(browser_accounts::change_password),
                )
                .route(
                    "/api/browser-auth/delete-account",
                    axum::routing::post(browser_accounts::delete_own),
                )
                .route(
                    "/api/browser-auth/sign-out-others",
                    axum::routing::post(browser_accounts::sign_out_others),
                )
                .route("/api/app-auth/login", axum::routing::post(app_auth::login))
                .route(app_auth::STUDIO, get(app_auth::studio))
                .merge(stem::routes())
                .layer(axum::Extension(browser_auth_policy))
                .layer(middleware::from_fn(private_transport)),
        )
    } else {
        router
    };
    let router = if public_library_enabled {
        router.merge(
            Router::new()
                .route("/api/library", get(browser_library::library))
                .layer(axum::Extension(browser_library::LibraryIpPolicy {
                    trust_forwarded_for: trust_proxy,
                })),
        )
    } else {
        router
    };
    let router = router
        .merge(browser_music::routes())
        .merge(jams::routes(trust_proxy))
        .merge(blends::routes())
        .merge(people::routes())
        .merge(profiles::routes())
        .merge(browser_utilities::routes())
        .merge(song_admin::routes())
        .merge(stations::routes())
        .merge(themes::routes())
        .merge(billing::routes())
        .merge(plugins::routes())
        .merge(sources::routes())
        .merge(telemetry::routes())
        .merge(phone_app::routes())
        .merge(wrapped::routes())
        .route("/api/music/weekly", get(weekly::show))
        .route("/api/music/pace", get(pace::show))
        .merge(subsonic_apps::routes())
        .route("/rest/{name}", get(subsonic::rest).post(subsonic::rest));
    let router = if browser_auth_enabled {
        router
            .layer(middleware::from_fn_with_state(
                state.clone(),
                app_auth::bearer,
            ))
    } else {
        router
    };
    let router = router.layer(middleware::from_fn(telemetry::watch)).with_state(state);
    let router = if browser_auth_enabled {
        let router = mint_mcp::mount(router, db, origins);
        let router = if billing::on() { router.layer(middleware::from_fn_with_state(plans, billing::guard)) } else { router };
        router.layer(middleware::from_fn(app_auth::cors))
    } else {
        router
    };
    linked::start(&linking, &router);
    router
}

fn artwork_error(status: StatusCode) -> Response {
    Response::builder()
        .status(status)
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::empty())
        .expect("static artwork response")
}

fn valid_artwork(bytes: &[u8], mime: &str) -> bool {
    valid_artwork_bytes(bytes, mime, 1024 * 1024)
}

fn valid_artwork_bytes(bytes: &[u8], mime: &str, max: usize) -> bool {
    !bytes.is_empty()
        && bytes.len() <= max
        && match mime {
            "image/png" => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
            "image/jpeg" => bytes.starts_with(b"\xff\xd8\xff"),
            "image/gif" => bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a"),
            "image/webp" => {
                bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP"
            }
            _ => false,
        }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ArtworkKind {
    Album,
    Artist,
}

async fn artwork(
    AxumState(state): AxumState<State>,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
    method: Method,
    headers: HeaderMap,
) -> Response {
    let id = match Uuid::parse_str(&id) {
        Ok(v) if id.len() == 36 => v,
        _ => return artwork_error(StatusCode::BAD_REQUEST),
    };
    let kind = match url::form_urlencoded::parse(query.as_deref().unwrap_or("").as_bytes())
        .find(|(key, _)| key == "variant")
    {
        None => ArtworkKind::Album,
        Some((_, variant)) if variant == "artist" => ArtworkKind::Artist,
        Some(_) => return artwork_error(StatusCode::BAD_REQUEST),
    };
    serve_artwork(state, public_artwork::shared(), id, kind, method, headers).await
}

/// `GET /api/image?url=`: a provider's picture from Mint's own copy. A picture that can't be had here right now
/// is loaded from the provider instead.
async fn picture(
    RawQuery(query): RawQuery,
    method: Method,
    headers: HeaderMap,
) -> Response {
    use public_artwork::Fetch;
    static SLOTS: Semaphore = Semaphore::const_new(64);
    let Some(url) = url::form_urlencoded::parse(query.as_deref().unwrap_or("").as_bytes())
        .find(|(key, _)| key == "url")
        .and_then(|(_, url)| public_artwork::provider_url(&url))
    else {
        return artwork_error(StatusCode::BAD_REQUEST);
    };
    let there = || {
        let mut response = StatusCode::TEMPORARY_REDIRECT.into_response();
        if let Ok(value) = HeaderValue::from_str(url.as_str()) {
            response.headers_mut().insert(header::LOCATION, value);
        }
        response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        response
    };
    let Some(public) = public_artwork::shared() else {
        return there();
    };
    let Ok(Ok(_permit)) = timeout(Duration::from_secs(5), SLOTS.acquire()).await else {
        return there();
    };
    match public.image(&url).await {
        Fetch::Found(image) => artwork_response(
            Body::from(image.bytes.clone()),
            image.bytes.len(),
            image.content_type.to_owned(),
            image.etag.clone(),
            "public, max-age=2592000, stale-while-revalidate=31536000",
            &method,
            &headers,
        ),
        Fetch::Missing => artwork_error(StatusCode::NOT_FOUND),
        Fetch::Unavailable => there(),
    }
}

/// Outcome of the embedded-art attempt, kept so public fallback can preserve its status.
enum Embedded {
    Image(Vec<u8>, String),
    Failed(StatusCode),
}

async fn embedded_artwork(state: &State, row: &sqlx::postgres::PgRow) -> Embedded {
    let (root, id) = match row_media_source(state, row) {
        Ok(source) => source,
        Err(MediaSourceError::Unavailable) => {
            return Embedded::Failed(StatusCode::SERVICE_UNAVAILABLE)
        }
        Err(_) => return Embedded::Failed(StatusCode::NOT_FOUND),
    };
    let mut client = proto::media_client::MediaClient::new(state.media.clone())
        .max_decoding_message_size(1024 * 1024 + 4096);
    let image = match timeout(
        READ_TIMEOUT,
        client.read_artwork(proto::ReadArtworkRequest {
            id,
            root: root.into(),
        }),
    )
    .await
    {
        Ok(Ok(response)) => response.into_inner(),
        Ok(Err(status)) if status.code() == tonic::Code::NotFound => {
            return Embedded::Failed(StatusCode::NOT_FOUND)
        }
        _ => return Embedded::Failed(StatusCode::SERVICE_UNAVAILABLE),
    };
    if image.data.is_empty() && image.content_type.is_empty() {
        return Embedded::Failed(StatusCode::NOT_FOUND);
    }
    if !valid_artwork(&image.data, &image.content_type) {
        return Embedded::Failed(StatusCode::BAD_GATEWAY);
    }
    Embedded::Image(image.data, image.content_type)
}

async fn serve_artwork(
    state: State,
    public: Option<&public_artwork::PublicArtwork>,
    id: Uuid,
    kind: ArtworkKind,
    method: Method,
    headers: HeaderMap,
) -> Response {
    use public_artwork::Fetch;
    // Pages request dozens of covers at once; queue briefly instead of failing the burst.
    let _permit = match timeout(
        Duration::from_secs(15),
        state.artwork_slots.clone().acquire_owned(),
    )
    .await
    {
        Ok(Ok(permit)) => permit,
        _ => return artwork_error(StatusCode::SERVICE_UNAVAILABLE),
    };
    if kind == ArtworkKind::Artist {
        let public_track = timeout(
            IO_TIMEOUT,
            sqlx::query_scalar::<_, bool>(
                "SELECT source IS DISTINCT FROM 'upload' FROM tracks WHERE id=$1",
            )
            .bind(id)
            .fetch_optional(&state.db),
        )
        .await;
        match public_track {
            Ok(Ok(Some(true))) => {}
            Ok(Ok(_)) => return artwork_error(StatusCode::NOT_FOUND),
            _ => return artwork_error(StatusCode::SERVICE_UNAVAILABLE),
        }
        let Some(public) = public else {
            return artwork_error(StatusCode::NOT_FOUND);
        };
        return match timeout(
            public_artwork::CHAIN_TIMEOUT,
            public.artist_image(&state.db, id),
        )
        .await
        {
            Ok(Fetch::Found(image)) => public_artwork_response(&image, &method, &headers),
            // Artists of plugins wear the cover of their music everywhere else too.
            Ok(Fetch::Missing) => plugins::song_picture(&state, id, &method, &headers)
                .await
                .unwrap_or_else(|| artwork_error(StatusCode::NOT_FOUND)),
            _ => artwork_error(StatusCode::SERVICE_UNAVAILABLE),
        };
    }
    let query = format!(
        "SELECT {TRACK_MEDIA_FIELDS},
           CASE WHEN octet_length(artwork_url) <= 2048 THEN artwork_url END AS artwork_url,
           CASE WHEN octet_length(mb_release_group_id) <= 64 THEN mb_release_group_id END AS mb_release_group_id,
           CASE WHEN octet_length(youtube_video_id) <= 64 THEN youtube_video_id END AS youtube_video_id
         FROM tracks WHERE id=$1 AND source IS DISTINCT FROM 'upload'"
    );
    let row = match timeout(
        IO_TIMEOUT,
        sqlx::query(&query).bind(id).fetch_optional(&state.db),
    )
    .await
    {
        Ok(Ok(Some(row))) => row,
        Ok(Ok(None)) => return artwork_error(StatusCode::NOT_FOUND),
        _ => return artwork_error(StatusCode::SERVICE_UNAVAILABLE),
    };
    let embedded_status = match embedded_artwork(&state, &row).await {
        Embedded::Image(data, content_type) => {
            let etag = format!("\"{}\"", hex::encode(Sha256::digest(&data)));
            let length = data.len();
            return artwork_response(
                Body::from(data),
                length,
                content_type,
                etag,
                "public, max-age=300, stale-while-revalidate=86400",
                &method,
                &headers,
            );
        }
        Embedded::Failed(status) => status,
    };
    let candidates = public_artwork::album_candidates(
        row.try_get::<Option<String>, _>("artwork_url")
            .ok()
            .flatten()
            .as_deref(),
        row.try_get::<Option<String>, _>("mb_release_group_id")
            .ok()
            .flatten()
            .as_deref(),
        row.try_get::<Option<String>, _>("youtube_video_id")
            .ok()
            .flatten()
            .as_deref(),
    );
    let Some(public) = public.filter(|_| !candidates.is_empty()) else {
        return plugins::song_picture(&state, id, &method, &headers).await.unwrap_or_else(|| artwork_error(embedded_status));
    };
    match timeout(
        public_artwork::CHAIN_TIMEOUT,
        public.first_image(&candidates),
    )
    .await
    {
        Ok(Fetch::Found(image)) => public_artwork_response(&image, &method, &headers),
        Ok(Fetch::Missing) => artwork_error(embedded_status),
        _ => artwork_error(StatusCode::SERVICE_UNAVAILABLE),
    }
}

fn public_artwork_response(
    image: &public_artwork::PublicImage,
    method: &Method,
    headers: &HeaderMap,
) -> Response {
    artwork_response(
        Body::from(image.bytes.clone()),
        image.bytes.len(),
        image.content_type.to_owned(),
        image.etag.clone(),
        public_artwork::CACHE_CONTROL,
        method,
        headers,
    )
}

fn artwork_response(
    body: Body,
    length: usize,
    content_type: String,
    etag: String,
    cache_control: &'static str,
    method: &Method,
    headers: &HeaderMap,
) -> Response {
    let not_modified = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        == Some(etag.as_str());
    let mut response = Response::builder()
        .status(if not_modified {
            StatusCode::NOT_MODIFIED
        } else {
            StatusCode::OK
        })
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CACHE_CONTROL, cache_control)
        .header(header::ETAG, etag)
        .header("x-content-type-options", "nosniff");
    if !not_modified {
        response = response.header(header::CONTENT_LENGTH, length);
    }
    response
        .body(if not_modified || method == Method::HEAD {
            Body::empty()
        } else {
            body
        })
        .expect("validated artwork response")
}

fn error(status: StatusCode, message: &str) -> Response {
    (status, Json(serde_json::json!({"error":message}))).into_response()
}
fn unavailable() -> Response {
    error(
        StatusCode::SERVICE_UNAVAILABLE,
        "The server could not complete the request. Try again later.",
    )
}

fn hash(value: &str) -> String {
    hex::encode(Sha256::digest(value.as_bytes()))
}

fn web_cookie_hash(headers: &HeaderMap) -> Option<String> {
    let mut token = None;
    let mut total = 0usize;
    for header in headers.get_all(header::COOKIE) {
        total = total.checked_add(header.as_bytes().len())?;
        if total > 8192 {
            return None;
        }
        for pair in header.to_str().ok()?.split(';') {
            let pair = pair.trim_start_matches([' ', '\t']);
            let Some((name, value)) = pair.split_once('=') else {
                if pair.trim() == "mint_session" {
                    return None;
                }
                continue;
            };
            if name != "mint_session" {
                if name.trim() == "mint_session" {
                    return None;
                }
                continue;
            }
            if token.is_some() || value.is_empty() || value.len() > 4096 {
                return None;
            }
            let bytes = value.as_bytes();
            let mut index = 0;
            while index < bytes.len() {
                let byte = bytes[index];
                if byte == b'%' {
                    if index + 2 >= bytes.len()
                        || !bytes[index + 1].is_ascii_hexdigit()
                        || !bytes[index + 2].is_ascii_hexdigit()
                    {
                        return None;
                    }
                    index += 3;
                } else {
                    if !matches!(byte, 0x21 | 0x23..=0x2b | 0x2d..=0x3a | 0x3c..=0x5b | 0x5d..=0x7e)
                    {
                        return None;
                    }
                    index += 1;
                }
            }
            let value = percent_encoding::percent_decode_str(value)
                .decode_utf8()
                .ok()?;
            if value.is_empty() || value.starts_with("mn1.") || value.chars().any(char::is_control)
            {
                return None;
            }
            token = Some(hash(&value));
        }
    }
    token
}

#[derive(Clone)]
struct PlaybackSession {
    user_id: Uuid,
    hash: String,
}

/// Room where downloaded music goes; `None` without such a folder.
async fn storage_space(state: &State) -> Option<mint_pipeline_index::storage::Space> {
    mint_pipeline_index::storage::space(state.acquired_dir.as_deref()?).await
}

async fn playback_active(state: &State, session: &PlaybackSession) -> Result<bool, ()> {
    timeout(IO_TIMEOUT, sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM sessions s JOIN users u ON u.id=s.user_id WHERE s.id=$1 AND s.user_id=$2 AND s.expires_at>now() AND u.status='active')",
    ).bind(&session.hash).bind(session.user_id).fetch_one(&state.db))
        .await.map_err(|_| ())?.map_err(|_| ())
}

async fn browser_session(
    state: &State,
    headers: &HeaderMap,
    missing_message: &'static str,
) -> Result<PlaybackSession, Response> {
    let Some(hash) = web_cookie_hash(headers) else {
        return Err(error(StatusCode::UNAUTHORIZED, missing_message));
    };
    let user_id = match timeout(IO_TIMEOUT, sqlx::query_scalar::<_, Uuid>(
        "SELECT s.user_id FROM sessions s JOIN users u ON u.id=s.user_id WHERE s.id=$1 AND s.expires_at>now() AND u.status='active'"
    ).bind(&hash).fetch_optional(&state.db)).await {
        Ok(Ok(Some(user_id))) => user_id,
        Ok(Ok(None)) => return Err(error(StatusCode::UNAUTHORIZED, missing_message)),
        _ => return Err(unavailable()),
    };
    Ok(PlaybackSession { user_id, hash })
}

async fn checked_playback_operation<T, E>(
    state: &State,
    session: &PlaybackSession,
    operation: impl Future<Output = Result<T, E>>,
    map_error: impl FnOnce(E) -> Response,
    missing_message: &'static str,
) -> Result<T, Response> {
    async fn check(
        state: &State,
        session: &PlaybackSession,
        message: &'static str,
    ) -> Result<(), Response> {
        match playback_active(state, session).await {
            Ok(true) => Ok(()),
            Ok(false) => Err(error(StatusCode::UNAUTHORIZED, message)),
            Err(_) => Err(unavailable()),
        }
    }
    check(state, session, missing_message).await?;
    tokio::pin!(operation);
    let mut interval = tokio::time::interval(Duration::from_secs(5));
    interval.tick().await;
    loop {
        tokio::select! {
            result = &mut operation => {
                check(state, session, missing_message).await?;
                return result.map_err(map_error);
            }
            _ = interval.tick() => check(state, session, missing_message).await?,
        }
    }
}

async fn browser_player_session(
    AxumState(state): AxumState<State>,
    headers: HeaderMap,
) -> Response {
    let message = "Playback access has expired. Sign in again.";
    let session = match browser_session(&state, &headers, message).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    match checked_playback_operation(
        &state,
        &session,
        async { Ok::<_, ()>(serde_json::json!({"memberId":session.user_id})) },
        |_| unavailable(),
        message,
    )
    .await
    {
        Ok(body) => Json(body).into_response(),
        Err(response) => response,
    }
}

async fn limit(state: &State, key: &str, max: i64, window: u64) -> Result<bool, ()> {
    let mut conn = timeout(IO_TIMEOUT, state.redis.get_multiplexed_async_connection())
        .await
        .map_err(|_| ())?
        .map_err(|_| ())?;
    let key = format!("mint:rl:{key}");
    let mut pipe = redis::pipe();
    pipe.atomic()
        .cmd("INCR")
        .arg(&key)
        .cmd("EXPIRE")
        .arg(&key)
        .arg(window)
        .arg("NX");
    let (count, _): (i64, i64) = timeout(IO_TIMEOUT, pipe.query_async(&mut conn))
        .await
        .map_err(|_| ())?
        .map_err(|_| ())?;
    Ok(count <= max)
}

fn operation_error(status: u16, message: &'static str) -> Response {
    let status = StatusCode::from_u16(status).unwrap_or(StatusCode::SERVICE_UNAVAILABLE);
    error(status, message)
}

struct MutationGuard {
    tx: sqlx::Transaction<'static, sqlx::Postgres>,
    _permit: tokio::sync::SemaphorePermit<'static>,
}

impl MutationGuard {
    fn tx(&mut self) -> &mut sqlx::Transaction<'static, sqlx::Postgres> {
        &mut self.tx
    }

    async fn commit(self) -> Result<(), Response> {
        let Self {
            tx,
            _permit: permit,
        } = self;
        let result = timeout(IO_TIMEOUT, tx.commit()).await;
        drop(permit);
        result
            .map_err(|_| unavailable())?
            .map_err(|_| unavailable())
    }

    async fn rollback(self) -> Result<(), Response> {
        let Self {
            tx,
            _permit: permit,
        } = self;
        let result = timeout(IO_TIMEOUT, tx.rollback()).await;
        drop(permit);
        result
            .map_err(|_| unavailable())?
            .map_err(|_| unavailable())
    }
}

async fn begin_mutation_guard(
    state: &State,
    session: &PlaybackSession,
) -> Result<MutationGuard, Response> {
    let permit = soon(MUTATION_SLOTS.acquire()).await.ok_or_else(unavailable)?;
    let mut tx = timeout(IO_TIMEOUT, state.db.begin())
        .await
        .map_err(|_| unavailable())?
        .map_err(|_| unavailable())?;
    timeout(IO_TIMEOUT, sqlx::query("SELECT set_config('lock_timeout','3s',true),set_config('statement_timeout','25s',true)").execute(&mut *tx))
        .await.map_err(|_| unavailable())?.map_err(|_| unavailable())?;
    let user = timeout(
        IO_TIMEOUT,
        sqlx::query_scalar::<_, Uuid>(
            "SELECT id FROM users WHERE id=$1 AND status='active' FOR SHARE",
        )
        .bind(session.user_id)
        .fetch_optional(&mut *tx),
    )
    .await
    .map_err(|_| unavailable())?
    .map_err(|_| unavailable())?;
    if user.is_none() {
        return Err(error(
            StatusCode::UNAUTHORIZED,
            "Approved membership required.",
        ));
    }
    let active = timeout(IO_TIMEOUT, sqlx::query_scalar::<_, String>(
        "SELECT id FROM sessions WHERE id=$1 AND user_id=$2 AND expires_at>clock_timestamp() FOR SHARE",
    ).bind(&session.hash).bind(session.user_id).fetch_optional(&mut *tx))
        .await.map_err(|_| unavailable())?.map_err(|_| unavailable())?;
    if active.is_none() {
        return Err(error(
            StatusCode::UNAUTHORIZED,
            "Approved membership required.",
        ));
    }
    let valid = timeout(IO_TIMEOUT, sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM sessions WHERE id=$1 AND user_id=$2 AND expires_at>clock_timestamp())",
    ).bind(&session.hash).bind(session.user_id).fetch_one(&mut *tx))
        .await.map_err(|_| unavailable())?.map_err(|_| unavailable())?;
    if !valid {
        return Err(error(
            StatusCode::UNAUTHORIZED,
            "Approved membership required.",
        ));
    }
    Ok(MutationGuard {
        tx,
        _permit: permit,
    })
}

type MutationFuture<'a, T, E> = Pin<Box<dyn Future<Output = Result<T, E>> + Send + 'a>>;

// The worker owns the transaction, so client disconnect cannot release its
// locks or permit while an in-flight write is still being resolved.
async fn guarded_playback_mutation<T, E, F, M>(
    state: &State,
    session: &PlaybackSession,
    deadline: Duration,
    statement_timeout: Option<&'static str>,
    operation: F,
    map_error: M,
) -> Result<T, Response>
where
    T: Send + 'static,
    E: Send + 'static,
    F: for<'a> FnOnce(
            &'a mut sqlx::Transaction<'static, sqlx::Postgres>,
        ) -> MutationFuture<'a, T, E>
        + Send
        + 'static,
    M: FnOnce(E) -> Response + Send + 'static,
{
    let state = state.clone();
    let session = session.clone();
    let (links, cause) = (state.links.clone(), linked::cause());
    let worker = tokio::spawn(linked::watch(links, cause, async move {
        let deadline = tokio::time::Instant::now() + deadline;
        let mut guard = tokio::time::timeout_at(deadline, begin_mutation_guard(&state, &session))
            .await
            .map_err(|_| unavailable())??;
        let operation = async {
            if let Some(value) = statement_timeout {
                sqlx::query("SELECT set_config('statement_timeout',$1,true)")
                    .bind(value)
                    .execute(&mut **guard.tx())
                    .await
                    .map_err(|_| unavailable())?;
            }
            operation(guard.tx()).await.map_err(map_error)
        };
        match tokio::time::timeout_at(deadline, operation).await {
            Ok(Ok(result)) => {
                guard.commit().await?;
                Ok(result)
            }
            Ok(Err(response)) => {
                guard.rollback().await?;
                Err(response)
            }
            Err(_) => {
                guard.rollback().await?;
                Err(unavailable())
            }
        }
    }));
    worker.await.map_err(|_| unavailable())?
}

async fn browser_queue_root(AxumState(state): AxumState<State>, request: Request) -> Response {
    browser_queue_result(browser_queue(state, None, request).await)
}

async fn browser_queue_path(
    AxumState(state): AxumState<State>,
    Path(path): Path<String>,
    request: Request,
) -> Response {
    browser_queue_result(browser_queue(state, Some(path), request).await)
}

fn browser_queue_result(response: Response) -> Response {
    if response.status() == StatusCode::SERVICE_UNAVAILABLE {
        error(
            StatusCode::SERVICE_UNAVAILABLE,
            "The listening queue could not load. Check the server and try again.",
        )
    } else {
        response
    }
}

async fn browser_queue(state: State, path: Option<String>, request: Request) -> Response {
    let session =
        match browser_session(&state, request.headers(), "Approved membership required.").await {
            Ok(session) => session,
            Err(response) => return response,
        };
    let single = path
        .as_deref()
        .filter(|path| !path.is_empty() && !path.contains('/'));
    if matches!(*request.method(), Method::GET | Method::HEAD) {
        if let Some(id) = single {
            return queue_page_for(
                state,
                session,
                id.to_owned(),
                request.uri().query().map(str::to_owned),
            )
            .await;
        }
    }
    let mut origins = request.headers().get_all(header::ORIGIN).iter();
    let origin = origins.next().and_then(|value| value.to_str().ok());
    if request.method() != Method::POST
        || origins.next().is_some()
        || !origin.is_some_and(|origin| {
            state
                .browser_origins
                .iter()
                .any(|allowed| allowed == origin)
        })
    {
        return error(StatusCode::FORBIDDEN, "Request origin not allowed.");
    }
    if path.is_none() {
        return open_queue_for(state, session, request).await;
    }
    if let Some(id) = single {
        return queue_edit_for(state, session, id.to_owned(), request).await;
    }
    if !request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.contains("application/json"))
    {
        return error(StatusCode::BAD_REQUEST, "Send a JSON request.");
    }
    let body = match timeout(IO_TIMEOUT, to_bytes(request.into_body(), 300_000)).await {
        Ok(Ok(body)) => body,
        Ok(Err(_)) => {
            return error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "Request exceeds the 300000-byte limit.",
            )
        }
        Err(_) => return error(StatusCode::REQUEST_TIMEOUT, "Request body timed out."),
    };
    if serde_json::from_slice::<serde_json::Value>(&body).is_err() {
        return error(StatusCode::BAD_REQUEST, "Invalid listening queue request.");
    }
    error(StatusCode::NOT_FOUND, "Queue route not found.")
}

fn queue_response(page: playback_queue::QueuePage) -> Response {
    let Ok(mut value) = serde_json::to_value(&page) else {
        return unavailable();
    };
    if let Some(items) = value
        .get_mut("items")
        .and_then(serde_json::Value::as_array_mut)
    {
        for (item, source) in items.iter_mut().zip(&page.items) {
            if !source.browser_has_artwork {
                if let Some(item) = item.as_object_mut() {
                    item.remove("thumb");
                }
            }
        }
    }
    Json(value).into_response()
}

async fn open_queue_for(state: State, session: PlaybackSession, request: Request) -> Response {
    if !request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.contains("application/json"))
    {
        return error(StatusCode::BAD_REQUEST, "Send a JSON request.");
    }
    let body = match timeout(IO_TIMEOUT, to_bytes(request.into_body(), 300_000)).await {
        Ok(Ok(body)) => body,
        Ok(Err(_)) => {
            return error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "Request exceeds the 300000-byte limit.",
            )
        }
        Err(_) => return error(StatusCode::REQUEST_TIMEOUT, "Request body timed out."),
    };
    let parsed = serde_json::from_slice::<serde_json::Value>(&body);
    if parsed.is_err() {
        return error(StatusCode::BAD_REQUEST, "Invalid listening queue request.");
    }
    match limit(
        &state,
        &format!("listening-queue:{}", session.user_id),
        30,
        60,
    )
    .await
    {
        Ok(true) => {}
        Ok(false) => {
            return error(
                StatusCode::TOO_MANY_REQUESTS,
                "Too many new queues. Wait a minute before choosing another collection.",
            )
        }
        Err(_) => return unavailable(),
    }
    let value = match parsed {
        Ok(input) => input,
        Err(_) => return error(StatusCode::BAD_REQUEST, "Invalid listening queue request."),
    };
    for key in ["trackId", "occurrenceId"] {
        if value.get(key).is_some_and(|id| !queue_value_id(id)) {
            return error(StatusCode::BAD_REQUEST, "Invalid listening queue request.");
        }
    }
    if !browser_collection_id(value.get("collection")) {
        return error(StatusCode::BAD_REQUEST, "Invalid listening queue request.");
    }
    let input: playback_queue::QueueOpen = match serde_json::from_value(value) {
        Ok(input) => input,
        Err(_) => return error(StatusCode::BAD_REQUEST, "Invalid listening queue request."),
    };
    let user = session.user_id;
    let root = state.music_dir.clone();
    let acquired_root = state.acquired_dir.clone();
    match guarded_playback_mutation(
        &state,
        &session,
        Duration::from_secs(30),
        None,
        move |tx| {
            Box::pin(async move {
                playback_queue::open_queue_in(tx, user, &root, acquired_root.as_deref(), input)
                    .await
            })
        },
        |e| operation_error(e.status, e.message),
    )
    .await
    {
        Ok(page) => queue_response(page),
        Err(response) => response,
    }
}

fn queue_id(id: &str) -> Option<Uuid> {
    let parsed = Uuid::parse_str(id).ok()?;
    parsed
        .hyphenated()
        .to_string()
        .eq_ignore_ascii_case(id)
        .then_some(parsed)
}

fn queue_value_id(value: &serde_json::Value) -> bool {
    value.as_str().and_then(music_state_routes::uuid).is_some()
}

fn browser_collection_id(collection: Option<&serde_json::Value>) -> bool {
    let Some(collection) = collection else {
        return true;
    };
    match (
        collection.get("kind").and_then(serde_json::Value::as_str),
        collection.get("id"),
    ) {
        (Some("playlist"), Some(id)) => queue_value_id(id),
        (Some("native-liked"), Some(id)) if !id.is_null() && id.as_str() != Some("") => {
            queue_value_id(id)
        }
        _ => true,
    }
}

fn browser_queue_position(value: &str) -> Option<i64> {
    let value = value.trim();
    let number = if value.is_empty() {
        0.0
    } else if let Some((digits, radix)) = value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))
        .map(|s| (s, 16))
        .or_else(|| {
            value
                .strip_prefix("0b")
                .or_else(|| value.strip_prefix("0B"))
                .map(|s| (s, 2))
        })
        .or_else(|| {
            value
                .strip_prefix("0o")
                .or_else(|| value.strip_prefix("0O"))
                .map(|s| (s, 8))
        })
    {
        u64::from_str_radix(digits, radix).ok()? as f64
    } else {
        value.parse::<f64>().ok()?
    };
    (number.is_finite() && (0.0..=2_000_000_000.0).contains(&number) && number.fract() == 0.0)
        .then_some(number as i64)
}

async fn queue_page_for(
    state: State,
    session: PlaybackSession,
    id: String,
    query: Option<String>,
) -> Response {
    let Some(id) = music_state_routes::uuid(&id) else {
        return error(StatusCode::BAD_REQUEST, "Invalid listening queue request.");
    };
    let position = url::form_urlencoded::parse(query.as_deref().unwrap_or("").as_bytes())
        .find(|(key, _)| key == "position")
        .map(|(_, value)| value.into_owned())
        .unwrap_or_else(|| "0".into());
    let position = match browser_queue_position(&position) {
        Some(value) => value,
        _ => return error(StatusCode::BAD_REQUEST, "Invalid listening queue request."),
    };
    match checked_playback_operation(
        &state,
        &session,
        playback_queue::queue_page(
            &state.db,
            session.user_id,
            &state.music_dir,
            state.acquired_dir.as_deref(),
            id,
            position,
        ),
        |e| operation_error(e.status, e.message),
        "Approved membership required.",
    )
    .await
    {
        Ok(page) => queue_response(page),
        Err(response) => response,
    }
}

async fn queue_edit_for(
    state: State,
    session: PlaybackSession,
    id: String,
    request: Request,
) -> Response {
    if !request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.contains("application/json"))
    {
        return error(StatusCode::BAD_REQUEST, "Send a JSON request.");
    }
    let body = match timeout(IO_TIMEOUT, to_bytes(request.into_body(), 300_000)).await {
        Ok(Ok(body)) => body,
        Ok(Err(_)) => {
            return error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "Request exceeds the 300000-byte limit.",
            )
        }
        Err(_) => return error(StatusCode::REQUEST_TIMEOUT, "Request body timed out."),
    };
    let value: serde_json::Value = match serde_json::from_slice(&body) {
        Ok(value) => value,
        Err(_) => return error(StatusCode::BAD_REQUEST, "Invalid listening queue request."),
    };
    let valid_id = |value: &serde_json::Value| queue_value_id(value);
    let edit = value.get("edit");
    if value.get("currentId").is_some_and(|id| !valid_id(id))
        || !browser_collection_id(edit.and_then(|edit| edit.get("collection")))
        || ["entryId", "before"].iter().any(|key| {
            edit.and_then(|edit| edit.get(key))
                .is_some_and(|id| !valid_id(id))
        })
        || edit
            .and_then(|edit| edit.get("trackIds"))
            .and_then(serde_json::Value::as_array)
            .is_some_and(|ids| ids.iter().any(|id| !valid_id(id)))
    {
        return error(StatusCode::BAD_REQUEST, "Invalid listening queue request.");
    }
    let input: playback_queue::QueueEditRequest = match serde_json::from_value(value) {
        Ok(input) => input,
        Err(_) => return error(StatusCode::BAD_REQUEST, "Invalid listening queue request."),
    };
    let Some(id) = music_state_routes::uuid(&id) else {
        return error(StatusCode::BAD_REQUEST, "Invalid listening queue request.");
    };
    let user = session.user_id;
    let root = state.music_dir.clone();
    let acquired_root = state.acquired_dir.clone();
    match guarded_playback_mutation(
        &state,
        &session,
        Duration::from_secs(30),
        None,
        move |tx| {
            Box::pin(async move {
                playback_queue::edit_queue_in(tx, user, &root, acquired_root.as_deref(), id, input)
                    .await
            })
        },
        |error| operation_error(error.status, error.message),
    )
    .await
    {
        Ok(page) => queue_response(page),
        Err(response) => response,
    }
}

fn media_id(
    root: &std::path::Path,
    key: Option<String>,
    existing: Option<String>,
    file: Option<String>,
) -> Option<String> {
    let id = key?.strip_prefix("mint-fs:")?.to_owned();
    if !valid_media_id(&id) {
        return None;
    }
    let existing = existing?;
    if file.as_deref().is_some_and(|v| v != existing)
        || root.join(&id) != std::path::Path::new(&existing)
    {
        return None;
    }
    Some(id)
}

const TRACK_MEDIA_FIELDS: &str = r#"
    CASE WHEN octet_length(existing_library_key) <= 4104 THEN existing_library_key END AS existing_library_key,
    CASE WHEN octet_length(existing_file_path) <= 4097 THEN existing_file_path END AS existing_file_path,
    CASE WHEN octet_length(file_path) <= 4097 THEN file_path END AS file_path,
    coalesce(octet_length(file_path) > 4097, false)
      OR (file_path IS NULL AND coalesce(octet_length(existing_file_path) > 4097, false)) AS selected_path_too_long
"#;

fn row_media_source(
    state: &State,
    row: &sqlx::postgres::PgRow,
) -> Result<(proto::MediaRoot, String), MediaSourceError> {
    if row.get("selected_path_too_long") {
        return Err(MediaSourceError::Unavailable);
    }
    media_source(
        &state.music_dir,
        state.acquired_dir.as_deref(),
        row.get("existing_library_key"),
        row.get("existing_file_path"),
        row.get("file_path"),
    )
}

fn valid_media_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 4096
        && !id.contains('\\')
        && !id.chars().any(char::is_control)
        && id
            .split('/')
            .all(|p| !p.is_empty() && p != "." && p != ".." && p.len() <= 255)
}

fn valid_root(root: &std::path::Path) -> bool {
    let Some(value) = root.to_str() else {
        return false;
    };
    value == "/" || value.strip_prefix('/').is_some_and(valid_media_id)
}

fn valid_root_pair(indexed: &std::path::Path, acquired: &std::path::Path) -> bool {
    valid_root(indexed)
        && valid_root(acquired)
        && !acquired.starts_with(indexed)
        && !indexed.starts_with(acquired)
}

#[derive(Debug, PartialEq, Eq)]
enum MediaSourceError {
    Missing,
    InvalidIndexed,
    Unavailable,
}

fn media_source(
    indexed_root: &std::path::Path,
    acquired_root: Option<&std::path::Path>,
    key: Option<String>,
    existing: Option<String>,
    file: Option<String>,
) -> Result<(proto::MediaRoot, String), MediaSourceError> {
    let selected = file
        .as_deref()
        .or(existing.as_deref())
        .ok_or(MediaSourceError::Missing)?;
    if selected.is_empty() {
        return Err(MediaSourceError::Missing);
    }
    let path = std::path::Path::new(selected);
    if !path.is_absolute() || !valid_root(path) {
        return Err(MediaSourceError::Unavailable);
    }
    if let Some(root) = acquired_root {
        if let Ok(relative) = path.strip_prefix(root) {
            let id = relative
                .to_str()
                .filter(|id| valid_media_id(id))
                .ok_or(MediaSourceError::Unavailable)?;
            return Ok((proto::MediaRoot::Acquired, id.to_owned()));
        }
    }
    if path.starts_with(indexed_root) {
        return media_id(indexed_root, key, existing, file)
            .map(|id| (proto::MediaRoot::Indexed, id))
            .ok_or(MediaSourceError::InvalidIndexed);
    }
    Err(MediaSourceError::Unavailable)
}

fn media_type(id: &str) -> Option<&'static str> {
    match id.rsplit_once('.')?.1.to_ascii_lowercase().as_str() {
        "mp3" => Some("audio/mpeg"),
        "flac" => Some("audio/flac"),
        "m4a" | "mp4" => Some("audio/mp4"),
        "aac" => Some("audio/aac"),
        "ogg" | "oga" | "opus" => Some("audio/ogg"),
        "wav" | "wave" => Some("audio/wav"),
        "aif" | "aiff" => Some("audio/aiff"),
        _ => None,
    }
}

fn range(header: Option<&str>, size: u64) -> Option<(u64, u64, bool)> {
    if size == 0 {
        return None;
    }
    let Some(header) = header else {
        return Some((0, size - 1, false));
    };
    let (a, b) = header.strip_prefix("bytes=")?.split_once('-')?;
    if a.is_empty() && b.is_empty() {
        return None;
    }
    if !a.bytes().all(|c| c.is_ascii_digit()) || !b.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let number = |s: &str| {
        s.bytes().fold(0u64, |n, d| {
            n.saturating_mul(10).saturating_add(u64::from(d - b'0'))
        })
    };
    let start = if a.is_empty() {
        size.saturating_sub(number(b))
    } else {
        number(a)
    };
    let end = if !a.is_empty() && !b.is_empty() {
        number(b).min(size - 1)
    } else {
        size - 1
    };
    if start > MAX_FILE || end > MAX_FILE || start >= size || end < start {
        return None;
    }
    Some((start, end, true))
}

async fn browser_audio(
    AxumState(state): AxumState<State>,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
    method: Method,
    headers: HeaderMap,
) -> Response {
    let session = match browser_session(&state, &headers, "Approved membership required").await {
        Ok(session) => session,
        Err(response) => return response,
    };
    let id = match Uuid::parse_str(&id) {
        Ok(id_value) if id.len() == 36 => id_value,
        _ => return error(StatusCode::BAD_REQUEST, "Invalid track"),
    };
    let requested = query.as_deref().and_then(|query| {
        url::form_urlencoded::parse(query.as_bytes())
            .find_map(|(key, value)| (key == "format").then(|| value.into_owned()))
    });
    let format = match requested.as_deref() {
        None | Some("") => None,
        Some("mp3") => Some(proto::ConvertedFormat::Mp3),
        // Small copies, for phones on mobile data.
        Some("opus") => Some(proto::ConvertedFormat::OpusSmall),
        Some("mp3-small") => Some(proto::ConvertedFormat::Mp3Small),
        Some("opus-standard") => Some(proto::ConvertedFormat::OpusStandard),
        _ => return error(StatusCode::BAD_REQUEST, "Unsupported compatibility format"),
    };
    serve_audio(state, id, method, headers, session, format).await
}

async fn private_transport(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    response
}

fn conversion_error(status: tonic::Status) -> Response {
    match status.code() {
        tonic::Code::FailedPrecondition
            if status.message() == "acquired media root is not configured" =>
        {
            unavailable()
        }
        tonic::Code::ResourceExhausted => error(
            StatusCode::SERVICE_UNAVAILABLE,
            "MP3 compatibility service is busy or output exceeds limits.",
        ),
        tonic::Code::Unavailable | tonic::Code::Unimplemented => error(
            StatusCode::SERVICE_UNAVAILABLE,
            "MP3 compatibility service is unavailable or disabled.",
        ),
        tonic::Code::DeadlineExceeded => error(
            StatusCode::GATEWAY_TIMEOUT,
            "MP3 compatibility conversion timed out.",
        ),
        tonic::Code::NotFound => error(StatusCode::NOT_FOUND, "Audio file is unavailable"),
        tonic::Code::FailedPrecondition | tonic::Code::InvalidArgument => error(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Audio could not be converted.",
        ),
        _ => unavailable(),
    }
}

async fn media_before_header<T>(
    operation: impl Future<Output = Result<T, tonic::Status>>,
    state: &State,
    session: &PlaybackSession,
    deadline: tokio::time::Instant,
    checks: &mut tokio::time::Interval,
    mp3: bool,
) -> Result<T, Response> {
    tokio::pin!(operation);
    loop {
        tokio::select! {
            result = &mut operation => return result.map_err(|status| if mp3 { conversion_error(status) } else { unavailable() }),
            _ = tokio::time::sleep_until(deadline) => return Err(if mp3 {
                error(StatusCode::GATEWAY_TIMEOUT, "MP3 compatibility conversion timed out.")
            } else { unavailable() }),
            _ = checks.tick() => match playback_active(state, session).await {
                Ok(true) => {},
                Ok(false) => return Err(error(StatusCode::UNAUTHORIZED, "Playback membership revoked")),
                Err(_) => return Err(unavailable()),
            },
        }
    }
}

async fn serve_audio(
    state: State,
    id: Uuid,
    method: Method,
    headers: HeaderMap,
    session: PlaybackSession,
    format: Option<proto::ConvertedFormat>,
) -> Response {
    let format = match billing::allowed(&state, session.user_id, format, &headers).await {
        Ok(format) => format,
        Err(response) => return response,
    };
    match playable_media(&state, id, session.user_id).await {
        Ok((root, file)) => serve_file(state, root, file, method, headers, session, format).await,
        Err(response) => response,
    }
}

/// The file behind a song this member may play.
async fn playable_media(state: &State, id: Uuid, user: Uuid) -> Result<(proto::MediaRoot, String), Response> {
    let access = local_track::upload_access("$2");
    let query = format!("SELECT {TRACK_MEDIA_FIELDS} FROM tracks t WHERE t.id=$1 AND ({access}) AND t.stage IN ('ready','analyzing') AND (t.file_path IS NOT NULL OR t.existing_file_path IS NOT NULL)");
    let row = match timeout(
        IO_TIMEOUT,
        sqlx::query(&query)
            .bind(id)
            .bind(user)
            .fetch_optional(&state.db),
    )
    .await
    {
        Ok(Ok(Some(v))) => v,
        Ok(Ok(None)) => return Err(error(StatusCode::NOT_FOUND, "Track is not available")),
        _ => return Err(unavailable()),
    };
    row_media_source(state, &row).map_err(|failure| match failure {
        MediaSourceError::Missing => error(StatusCode::NOT_FOUND, "Track is not available"),
        MediaSourceError::Unavailable => unavailable(),
        MediaSourceError::InvalidIndexed => error(
            StatusCode::NOT_IMPLEMENTED,
            "Indexed audio requires a matching library key and path.",
        ),
    })
}

async fn serve_file(
    state: State,
    root: proto::MediaRoot,
    id: String,
    method: Method,
    headers: HeaderMap,
    session: PlaybackSession,
    format: Option<proto::ConvertedFormat>,
) -> Response {
    let mp3 = format.is_some();
    let content_type = if let Some(format) = format {
        match format {
            proto::ConvertedFormat::OpusSmall | proto::ConvertedFormat::OpusStandard => "audio/ogg",
            _ => "audio/mpeg",
        }
    } else {
        let Some(content_type) = media_type(&id) else {
            return error(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "This format is not supported.",
            );
        };
        content_type
    };
    let mut ranges = headers.get_all(header::RANGE).iter();
    let range_header = match ranges.next() {
        Some(v) => match v.to_str() {
            Ok("") => None,
            Ok(v) if v.len() <= 128 => Some(v.to_owned()),
            _ => return error(StatusCode::BAD_REQUEST, "Invalid range"),
        },
        None => None,
    };
    if ranges.next().is_some() {
        return error(StatusCode::BAD_REQUEST, "Invalid range");
    }
    let Some(permit) = soon(state.stream_slots.clone().acquire_owned()).await else {
        return unavailable();
    };
    let mut client = proto::media_client::MediaClient::new(state.media.clone())
        .max_decoding_message_size(1024 * 1024 + 4096);
    let start = tokio::time::Instant::now();
    let mut deadline = start
        + if mp3 {
            CONVERSION_TIMEOUT
        } else {
            READ_TIMEOUT
        };
    let mut checks =
        tokio::time::interval_at(start + Duration::from_secs(5), Duration::from_secs(5));
    let http = Some(proto::HttpReadOptions {
        range: range_header.clone(),
        head_only: method == Method::HEAD,
    });
    let response = if let Some(format) = format {
        media_before_header(
            client.read_mp3(proto::ReadMp3Request {
                id,
                http,
                root: root.into(),
                format: format.into(),
            }),
            &state,
            &session,
            deadline,
            &mut checks,
            true,
        )
        .await
    } else {
        media_before_header(
            client.read_file(proto::ReadFileRequest {
                id,
                offset: 0,
                length: None,
                http,
                root: root.into(),
            }),
            &state,
            &session,
            deadline,
            &mut checks,
            false,
        )
        .await
    };
    let mut stream = match response {
        Ok(v) => v.into_inner(),
        Err(response) => return response,
    };
    if !mp3 {
        deadline = tokio::time::Instant::now() + READ_TIMEOUT;
    }
    let first = match media_before_header(
        stream.message(),
        &state,
        &session,
        deadline,
        &mut checks,
        mp3,
    )
    .await
    {
        Ok(Some(v)) => v,
        Ok(None) => return unavailable(),
        Err(response) => return response,
    };
    let header = match first.part {
        Some(proto::read_file_response::Part::Header(v)) => v,
        _ => return unavailable(),
    };
    if header.size_bytes > MAX_FILE
        || header.content_type != content_type
        || header.offset > header.size_bytes
        || header.length > header.size_bytes - header.offset
    {
        return unavailable();
    }
    if !matches!(playback_active(&state, &session).await, Ok(true)) {
        return error(StatusCode::UNAUTHORIZED, "Playback membership revoked");
    }
    if header.size_bytes == 0 {
        let expected = if range_header.is_some() { 416 } else { 200 };
        if header.http_status != expected || header.offset != 0 || header.length != 0 {
            return unavailable();
        }
        match media_before_header(
            stream.message(),
            &state,
            &session,
            tokio::time::Instant::now() + READ_TIMEOUT,
            &mut checks,
            mp3,
        )
        .await
        {
            Ok(None) => {}
            Ok(Some(_)) => return unavailable(),
            Err(response) => return response,
        }
        return error(StatusCode::NOT_FOUND, "Audio file is unavailable");
    }
    let selection = range(range_header.as_deref(), header.size_bytes);
    let status = if selection.is_none() {
        416
    } else if range_header.is_some() {
        206
    } else {
        200
    };
    if header.http_status != status
        || match selection {
            Some((a, b, _)) => header.offset != a || header.length != b - a + 1,
            None => header.offset != 0 || header.length != 0,
        }
    {
        return unavailable();
    }
    if selection.is_none() || method == Method::HEAD {
        match media_before_header(
            stream.message(),
            &state,
            &session,
            tokio::time::Instant::now() + READ_TIMEOUT,
            &mut checks,
            mp3,
        )
        .await
        {
            Ok(None) => {}
            Ok(Some(_)) => return unavailable(),
            Err(response) => return response,
        }
        if !matches!(playback_active(&state, &session).await, Ok(true)) {
            return error(StatusCode::UNAUTHORIZED, "Playback membership revoked");
        }
    }
    let Some((start, end, partial)) = selection else {
        return Response::builder()
            .status(StatusCode::RANGE_NOT_SATISFIABLE)
            .header(
                header::CONTENT_RANGE,
                format!("bytes */{}", header.size_bytes),
            )
            .body(Body::empty())
            .unwrap();
    };
    let mut builder = Response::builder()
        .status(if partial {
            StatusCode::PARTIAL_CONTENT
        } else {
            StatusCode::OK
        })
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CONTENT_LENGTH, (end - start + 1).to_string())
        .header("x-content-type-options", "nosniff");
    if partial {
        builder = builder.header(
            header::CONTENT_RANGE,
            format!("bytes {start}-{end}/{}", header.size_bytes),
        );
    }
    if method == Method::HEAD {
        return builder.body(Body::empty()).unwrap();
    }
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<axum::body::Bytes, std::io::Error>>(1);
    let expected = header.length;
    tokio::spawn(async move {
        let _permit = permit;
        let mut total = 0u64;
        let mut interval = tokio::time::interval(Duration::from_secs(5));
        interval.tick().await;
        let mut pending = None;
        let mut read_deadline = tokio::time::Instant::now() + READ_TIMEOUT;
        loop {
            tokio::select! {
                _ = tx.closed() => break,
                _ = interval.tick() => if !matches!(playback_active(&state, &session).await, Ok(true)) { let _ = tx.try_send(Err(std::io::Error::other("session validation failed"))); break; },
                _ = tokio::time::sleep_until(read_deadline) => { let _ = tx.try_send(Err(std::io::Error::other("media stream timed out"))); break; },
                next = stream.message() => {
                    match next {
                        Ok(Some(proto::ReadFileResponse { part: Some(proto::read_file_response::Part::Data(data)) })) if !data.is_empty() && data.len() <= 65536 && total.saturating_add(data.len() as u64) <= expected => {
                            total += data.len() as u64;
                            if total == expected { pending = Some(data); continue; }
                            if !send_chunk(&tx, data.into(), &state, &session, &mut interval).await { break; }
                            read_deadline = tokio::time::Instant::now() + READ_TIMEOUT;
                        },
                        Ok(None) if total == expected => {
                            if let Some(data) = pending { let _ = send_chunk(&tx, data.into(), &state, &session, &mut interval).await; }
                            break;
                        },
                        _ => { let _ = tx.try_send(Err(std::io::Error::other("invalid media stream"))); break; }
                    }
                }
            }
        }
    });
    builder
        .body(Body::from_stream(
            tokio_stream::wrappers::ReceiverStream::new(rx),
        ))
        .unwrap()
}
async fn send_chunk(
    tx: &tokio::sync::mpsc::Sender<Result<axum::body::Bytes, std::io::Error>>,
    data: axum::body::Bytes,
    state: &State,
    session: &PlaybackSession,
    interval: &mut tokio::time::Interval,
) -> bool {
    let deadline = tokio::time::sleep(READ_TIMEOUT);
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            permit = tx.reserve() => return match permit { Ok(p) => { p.send(Ok(data)); true }, Err(_) => false },
            _ = interval.tick() => if !matches!(playback_active(state, session).await, Ok(true)) { let _ = tx.try_send(Err(std::io::Error::other("session validation failed"))); return false; },
            _ = &mut deadline => return false,
        }
    }
}
