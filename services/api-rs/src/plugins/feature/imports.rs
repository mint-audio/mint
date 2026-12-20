//! Plugins that bring people's music over from another service: links they read, and libraries they open for somebody who
//! signs in there. What comes of it, the playlists, likes and songs, is Mint's own work (`spotify_import`, `import_list`).
use super::*;
use futures_util::future::BoxFuture;
use mint_pipeline_index::spotify_import::{Refused, Services};
use mint_plugin::import::{Found, Kind, List, Part, Refusal, SignIn, Song, Why};
use mint_sources::Import;

/// The id of imports that came from no service.
pub(crate) const NO_SERVICE: &str = "list";
const OFF: &str = "The plugin for this isn’t running on this server any more.";

/// One service as it can be used right now.
pub(crate) struct Service { program: mint_plugin::Plugin, pub(crate) name: String, import: Import, kit: Option<Kit> }

/// All of them, in an order that stays the same.
pub(crate) async fn services(state: &State) -> Vec<Service> {
    let mut services = Vec::new();
    for program in state.programs.importers() {
        if let Some(service) = open(state, program).await { services.push(service); }
    }
    services
}

pub(crate) async fn service(state: &State, id: &str) -> Option<Service> {
    open(state, state.programs.importers().find(|program| program.id == id)?).await
}

/// One that administrators can switch off counts only while it is on.
async fn open(state: &State, program: &mint_plugin::Plugin) -> Option<Service> {
    let mut kit = None;
    if program.does(FEATURE) {
        kit = Some(find(state, &program.id).await.ok()?.filter(|kit| kit.enabled && kit.feature.works())?);
    } else if program.does(mint_plugin::CATALOG) {
        let on_now = sqlx::query_scalar::<_, bool>("SELECT enabled FROM plugins WHERE key=$1").bind(program.key()).fetch_optional(&state.db).await.ok()?;
        if !on() || on_now != Some(true) { return None; }
    }
    let about = read_about(program).ok()?;
    let import = about.import().filter(|_| program.id != NO_SERVICE)?;
    Some(Service { program: program.clone(), name: about.name.clone(), import, kit })
}

/// Why it gave nothing, for the person who imports.
fn refused(name: &str, refusal: Refusal) -> Refused {
    match refusal {
        Refusal::Said { error, why } => Refused { why, message: error },
        Refusal::Trouble(_) => Refused { why: Why::Unavailable, message: format!("{name} could not be reached. Start the import again.") },
    }
}

impl Service {
    pub(crate) fn id(&self) -> &str { &self.program.id }

    /// Whether a link is one of its own.
    fn reads(&self, link: &Url) -> bool {
        match link.scheme() {
            "http" | "https" => link.host_str().is_some_and(|host| self.import.hosts.iter().any(|known| known == host)),
            scheme => self.import.schemes.iter().any(|known| known == scheme),
        }
    }

    async fn settings(&self, db: &PgPool) -> Result<Value, sqlx::Error> {
        match &self.kit {
            Some(kit) => settings::for_plugin(db, kit).await,
            None => Ok(json!({})),
        }
    }

    /// Whether people can sign in: it has an account, and this server what that takes.
    pub(crate) async fn signs_in(&self, db: &PgPool) -> bool {
        let Some(account) = &self.import.account else { return false };
        let settings = self.settings(db).await.unwrap_or_default();
        account.needs.iter().all(|id| settings[id].as_str().is_some_and(|value| !value.is_empty()))
    }

    /// What the apps know of it.
    pub(crate) async fn told(&self, db: &PgPool) -> Value {
        json!({"id": self.id(), "name": self.name, "links": self.import.reads_links(), "example": self.import.example, "account": self.signs_in(db).await})
    }

    async fn asked(&self, db: &PgPool) -> Result<Value, Refused> {
        self.settings(db).await.map_err(|_| refused(&self.name, Refusal::Trouble(mint_plugin::Unreachable::Transport)))
    }

    pub(crate) async fn sign_in(&self, db: &PgPool, callback: &str, token: &str) -> Result<SignIn, Refused> {
        let settings = self.asked(db).await?;
        let sign_in = self.program.import_sign_in(callback, token, &settings).await.map_err(|refusal| refused(&self.name, refusal))?;
        // It can't send people anywhere but where it said.
        let host = self.import.account.as_ref().map(|account| account.host.as_str());
        let right = Url::parse(&sign_in.url).is_ok_and(|url| url.scheme() == "https" && url.host_str() == host && url.port().is_none() && url.username().is_empty() && url.password().is_none());
        if !right { return Err(Refused { why: Why::Unavailable, message: format!("{} gave an address that Mint can’t use.", self.name) }); }
        Ok(sign_in)
    }

    pub(crate) async fn signed_in(&self, db: &PgPool, callback: &str, code: &str, keep: &str) -> Result<String, Refused> {
        self.program.import_signed_in(callback, code, keep, &self.asked(db).await?).await.map_err(|refusal| refused(&self.name, refusal))
    }
}

/// The songs behind a link, and which service has them. The error is for the person who pasted it.
pub(crate) async fn link(state: &State, link: &str) -> Result<(Service, Found), (StatusCode, String)> {
    let mut readers: Vec<Service> = services(state).await.into_iter().filter(|service| service.import.reads_links()).collect();
    let link = link.trim();
    let mine = Url::parse(link).ok().filter(|_| link.len() <= 2_000).and_then(|url| readers.iter().position(|service| service.reads(&url)));
    let Some(mine) = mine else {
        let names: Vec<&str> = readers.iter().map(|service| service.name.as_str()).collect();
        return Err((StatusCode::BAD_REQUEST, match names.split_last() {
            None => "This server can’t read links yet. Paste the songs or choose an exported file instead.".into(),
            Some((last, [])) => format!("Use a link to a {last} playlist."),
            Some((last, others)) => format!("Use a link to a {} or {last} playlist.", others.join(", ")),
        }));
    };
    let service = readers.swap_remove(mine);
    let found = match service.asked(&state.db).await {
        Ok(settings) => service.program.import_link(link, &settings).await.map_err(|refusal| refused(&service.name, refusal)),
        Err(refused) => Err(refused),
    };
    match found {
        Ok(found) => Ok((service, found)),
        Err(refused) => Err((StatusCode::UNPROCESSABLE_ENTITY, refused.message)),
    }
}

/// For the part of Mint that reads what people chose.
pub(crate) struct Readers(State);

impl Readers {
    pub(crate) fn new(state: State) -> Self { Self(state) }

    async fn open(&self, id: &str) -> Result<(Service, Value), Refused> {
        let service = service(&self.0, id).await.ok_or_else(|| Refused { why: Why::Unavailable, message: OFF.into() })?;
        let settings = service.asked(&self.0.db).await?;
        Ok((service, settings))
    }
}

impl Services for Readers {
    fn lists<'a>(&'a self, service: &'a str, token: &'a str, after: Option<&'a str>) -> BoxFuture<'a, Result<Part<List>, Refused>> {
        Box::pin(async move {
            let (service, settings) = self.open(service).await?;
            service.program.import_lists(token, after, &settings).await.map_err(|refusal| refused(&service.name, refusal))
        })
    }

    fn songs<'a>(&'a self, service: &'a str, token: &'a str, kind: Kind, id: &'a str, after: Option<&'a str>) -> BoxFuture<'a, Result<Part<Song>, Refused>> {
        Box::pin(async move {
            let (service, settings) = self.open(service).await?;
            service.program.import_songs(token, kind, id, after, &settings).await.map_err(|refusal| refused(&service.name, refusal))
        })
    }
}

/// Spotify was a part of Mint once. The app somebody set up for it goes to the plugin that says it carries on with that,
/// as long as nobody has set it up there.
pub(super) async fn take_spotify(db: &PgPool, plugin: Uuid, feature: &Feature) -> Result<(), sqlx::Error> {
    let knows = |id: &str| feature.server.iter().any(|field| field.id == id);
    if !feature.may_spotify || !["client_id", "client_secret", "mode"].into_iter().all(knows) { return Ok(()); }
    let saved: Option<(String, String)> = sqlx::query_as("SELECT client_id,client_secret_enc FROM spotify_settings WHERE id='global'").fetch_optional(db).await?;
    let given = |name: &str| std::env::var(name).ok().filter(|value| !value.is_empty());
    let app = saved.or_else(|| {
        let secret = given("SPOTIFY_CLIENT_SECRET")?;
        Some((given("SPOTIFY_CLIENT_ID")?, secrets::encryption_key().and_then(|key| secrets::encrypt_secret(&key, &secret)).ok()?))
    });
    let Some((id, secret)) = app else { return Ok(()) };
    let mode = given("SPOTIFY_API_MODE").filter(|mode| mode == "extended").unwrap_or_else(|| "development".into());
    sqlx::query("UPDATE plugin_features SET settings=$2,secrets=$3 WHERE plugin_id=$1 AND settings='{}' AND secrets='{}'")
        .bind(plugin).bind(json!({"client_id": id, "mode": mode})).bind(json!({"client_secret": secret})).execute(db).await?;
    Ok(())
}
