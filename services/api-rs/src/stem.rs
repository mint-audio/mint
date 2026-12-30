//! Signing in to Mint through Stem, a server that speaks OpenID Connect and knows who somebody is in several apps:
//! a code with PKCE, state and nonce, and its back-channel logout. `sub` is the only link between somebody there and
//! an account here, never an email. Not to be confused with "Sign in with Mint" (`mint-mcp`'s `oauth.rs`), where Mint
//! is that server for others. docs/stem.md

mod provider;
#[cfg(test)]
mod tests;

use super::*;
use crate::{
    browser_accounts::{self, browser_request, json_body, session_hash, AdminError},
    browser_auth::{self, fail, reply, BrowserAuthPolicy},
    secrets,
};
use axum::{response::Redirect, routing::post, Extension, Form};
use provider::{Person, Provider, Trouble};
use serde::{de::DeserializeOwned, Serialize};
use serde_json::{json, Value};
use sqlx::PgConnection;
use std::collections::HashMap;

/// For the whole way through Stem, making an account there included.
const WAY: u64 = 30 * 60;
/// For saying who one is here, after coming back.
const WAITS: u64 = 15 * 60;
/// The role at Stem that makes an administrator here.
const ROLE: &str = "admin";
const BACK: &str = "/api/auth/stem/callback";
const COOKIE: &str = "mint_stem";
const WAITING: &str = "mint_stem_waiting";
/// Whether people from Stem may come in without an invite: a row of `djx_settings`.
const SETTING: &str = "stem";
const TOO_LATE: &str = "It took too long since you came from Stem. Continue with Stem again.";
const AWAY: &str = "Mint couldn't finish this. Try again later.";

/// Which Stem, and as whom.
#[derive(Clone, Debug)]
pub(super) struct Settings {
    pub issuer: String,
    pub client_id: String,
    pub secret: String,
}

impl Settings {
    /// All three or none. Not connected is the normal case.
    fn read(value: impl Fn(&str) -> Option<String>) -> anyhow::Result<Option<Self>> {
        let names = ["MINT_STEM_ISSUER", "MINT_STEM_CLIENT_ID", "MINT_STEM_CLIENT_SECRET"];
        let given = names.map(|name| value(name).map(|text| text.trim().to_owned()).filter(|text| !text.is_empty()));
        if given.iter().all(Option::is_none) {
            return Ok(None);
        }
        let missing: Vec<&str> = names.iter().zip(&given).filter(|(_, value)| value.is_none()).map(|(name, _)| *name).collect();
        let [Some(issuer), Some(client_id), Some(secret)] = given else {
            anyhow::bail!("{} is missing. Set all three of {}, or none", missing.join(" and "), names.join(", "));
        };
        let address = url::Url::parse(&issuer).ok().filter(|url| {
            let here = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
            (url.scheme() == "https" || (url.scheme() == "http" && here))
                && url.query().is_none()
                && url.fragment().is_none()
                && url.username().is_empty()
                && url.password().is_none()
        });
        anyhow::ensure!(address.is_some(), "MINT_STEM_ISSUER has to be an address with https:// (http:// only on this computer)");
        Ok(Some(Self { issuer, client_id, secret }))
    }
}

pub(super) struct Stem {
    provider: Provider,
    /// Seals refresh tokens.
    key: [u8; 32],
}

impl Stem {
    pub(super) fn new(settings: Settings, key: [u8; 32]) -> anyhow::Result<Self> {
        Ok(Self { provider: Provider::new(settings)?, key })
    }

    /// Which one it is.
    pub(super) fn issuer(&self) -> &str { &self.provider.settings.issuer }

    pub(super) fn from_env() -> anyhow::Result<Option<Arc<Self>>> {
        let Some(settings) = Settings::read(|name| std::env::var(name).ok())? else { return Ok(None) };
        let key = secrets::encryption_key().map_err(|()| anyhow::anyhow!("signing in with Stem needs a valid ENCRYPTION_KEY"))?;
        Ok(Some(Arc::new(Self::new(settings, key)?)))
    }
}

pub(super) fn routes() -> Router<State> {
    Router::new()
        .route("/api/auth/stem", get(show))
        .route("/api/auth/stem/sign-in", get(start))
        .route("/api/auth/stem/callback", get(callback))
        .route("/api/auth/stem/logout", post(ended))
        .route("/api/auth/stem/link", post(link))
        .route("/api/auth/stem/join", post(join))
        .route("/api/auth/stem/forget", post(forget))
        .route("/api/auth/stem/connect", post(connect))
        .route("/api/auth/stem/disconnect", post(disconnect))
        .route("/api/admin/stem", post(configure))
}

fn now() -> i64 {
    Utc::now().timestamp()
}

fn random() -> Result<String, Why> {
    let mut bytes = [0u8; 32];
    OsRng.try_fill_bytes(&mut bytes).map_err(|_| Why::Failed)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

/// The address people know this Mint by, which Stem has to know too.
fn public(state: &State) -> &str {
    state.browser_origins.last().map_or("", String::as_str)
}

// ---- What is kept while somebody is on their way: in Redis, under the hash of a cookie. ----

async fn redis<T: redis::FromRedisValue>(state: &State, pipe: redis::Pipeline) -> Result<T, ()> {
    let mut connection = timeout(IO_TIMEOUT, state.redis.get_multiplexed_async_connection()).await.map_err(drop)?.map_err(drop)?;
    timeout(IO_TIMEOUT, pipe.query_async(&mut connection)).await.map_err(drop)?.map_err(drop)
}

async fn keep(state: &State, kind: &str, name: &str, what: &impl Serialize, seconds: u64) -> Result<(), ()> {
    let mut pipe = redis::pipe();
    let text = serde_json::to_string(what).map_err(drop)?;
    pipe.cmd("SET").arg(format!("mint:stem:{kind}:{}", hash(name))).arg(text).arg("EX").arg(seconds).ignore();
    redis(state, pipe).await
}

async fn kept<T: DeserializeOwned>(state: &State, kind: &str, name: &str, take: bool) -> Result<Option<T>, ()> {
    let key = format!("mint:stem:{kind}:{}", hash(name));
    let mut pipe = redis::pipe();
    pipe.atomic().cmd("GET").arg(&key);
    if take {
        pipe.cmd("DEL").arg(&key).ignore();
    }
    let (text,): (Option<String>,) = redis(state, pipe).await?;
    Ok(text.and_then(|text| serde_json::from_str(&text).ok()))
}

/// Whether this is the first time, within `seconds`.
async fn first_time(state: &State, name: &str, seconds: u64) -> Result<bool, ()> {
    let mut pipe = redis::pipe();
    pipe.cmd("SET").arg(format!("mint:stem:used:{}", hash(name))).arg(1).arg("NX").arg("EX").arg(seconds);
    let (set,): (Option<String>,) = redis(state, pipe).await?;
    Ok(set.is_some())
}

/// Apps beside Mint on the same domain can set cookies too, but none that starts with `__Host-`.
fn cookie_name(policy: BrowserAuthPolicy, name: &str) -> String {
    format!("{}{name}", if policy.secure_cookie { "__Host-" } else { "" })
}

/// A cookie of ours, unless it came twice. Others may hold anything, also what isn't text.
fn read_cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    let mut found = None;
    for line in headers.get_all(header::COOKIE) {
        for pair in line.as_bytes().split(|byte| *byte == b';') {
            let start = pair.iter().position(|byte| !matches!(byte, b' ' | b'\t')).unwrap_or(pair.len());
            let Some(value) = pair[start..].strip_prefix(name.as_bytes()).and_then(|rest| rest.strip_prefix(b"=")) else { continue };
            if found.replace(value).is_some() {
                return None;
            }
        }
    }
    let value = std::str::from_utf8(found?).ok()?;
    let plain = value.len() == 43 && value.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'));
    plain.then(|| value.to_owned())
}

fn set_cookie(response: &mut Response, policy: BrowserAuthPolicy, name: &str, value: &str, seconds: u64) {
    let secure = if policy.secure_cookie { "; Secure" } else { "" };
    let line = format!("{}={value}; Path=/; HttpOnly; SameSite=Lax{secure}; Max-Age={seconds}", cookie_name(policy, name));
    if let Ok(line) = HeaderValue::from_str(&line) {
        response.headers_mut().append(header::SET_COOKIE, line);
    }
}

/// Each way has a cookie of its own, so that two tabs don't disturb each other.
fn way_cookie(state: &str) -> String {
    let start: String = state.chars().filter(|c| c.is_ascii_alphanumeric()).take(10).collect();
    format!("{COOKIE}_{start}")
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
enum For {
    SignIn,
    /// Connecting the account that is signed in.
    Link,
    /// Somebody without a password proves once more that it's them.
    Confirm,
}

/// What Mint remembers while the browser is at Stem.
#[derive(Deserialize, Serialize)]
struct Way {
    state: String,
    nonce: String,
    verifier: String,
    to: String,
    what: For,
    /// The session that pressed the button, if it isn't about signing in.
    session: Option<String>,
}

/// Somebody whom Stem knows and Mint doesn't, until they said who they are here.
#[derive(Clone, Deserialize, Serialize)]
struct Waiting {
    sub: String,
    sid: Option<String>,
    name: String,
    email: String,
    admin: bool,
    proved: Option<i64>,
    /// Sealed.
    refresh: Option<String>,
    iat: i64,
}

impl Waiting {
    fn new(stem: &Stem, person: Person) -> Self {
        let clean = |text: &str| text.chars().filter(|c| !c.is_control()).collect::<String>().trim().to_owned();
        let email = clean(&person.email);
        let mut name = clean(&person.name);
        if name.is_empty() {
            name = email.split('@').next().unwrap_or_default().to_owned();
        }
        // As long as a name may be here.
        let mut units = 0;
        let name = name.chars().take_while(|c| { units += c.len_utf16(); units <= 80 }).collect();
        Self {
            admin: person.groups.iter().any(|role| role == ROLE),
            refresh: person.refresh.and_then(|token| secrets::encrypt_secret(&stem.key, &token).ok()),
            // Never later than now, whatever the clocks say.
            proved: person.auth_time.map(|at| at.min(now())),
            sub: person.sub,
            sid: person.sid,
            iat: person.iat,
            name,
            email,
        }
    }
}

/// Whoever came back from Stem in this browser and has no account yet.
async fn waiting(state: &State, policy: BrowserAuthPolicy, headers: &HeaderMap) -> Result<Option<(String, Waiting)>, ()> {
    let Some(cookie) = read_cookie(headers, &cookie_name(policy, WAITING)) else { return Ok(None) };
    let Some(who) = kept::<Waiting>(state, "waiting", &cookie, false).await? else { return Ok(None) };
    Ok((!is_over(state, &who).await?).then_some((cookie, who)))
}

/// Signed out at Stem after this sign-in began there.
async fn is_over(state: &State, who: &Waiting) -> Result<bool, ()> {
    if let Some(sid) = &who.sid {
        if kept::<i64>(state, "over", &format!("sid {sid}"), false).await?.is_some() {
            return Ok(true);
        }
    }
    Ok(kept::<i64>(state, "over", &format!("sub {}", who.sub), false).await?.is_some_and(|at| at >= who.iat))
}

/// Why it went wrong: `?stem=` of the page that the browser comes back to.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Why {
    StartAgain,
    Denied,
    Unreachable,
    Failed,
    Off,
    SignIn,
    Taken,
    Linked,
    Other,
    Waits,
    Suspended,
}

impl Why {
    fn word(self) -> &'static str {
        match self {
            Self::StartAgain => "again",
            Self::Denied => "denied",
            Self::Unreachable => "unreachable",
            Self::Failed => "failed",
            Self::Off => "off",
            Self::SignIn => "sign-in",
            Self::Taken => "taken",
            Self::Linked => "linked",
            Self::Other => "other",
            Self::Waits => "waits",
            Self::Suspended => "suspended",
        }
    }
    fn refusal(self) -> Response {
        match self {
            Self::Taken => fail(StatusCode::CONFLICT, "Whoever you are at Stem is connected with another account here. Disconnect it there first."),
            Self::Linked => fail(StatusCode::CONFLICT, "This account is connected with somebody else at Stem. Disconnect that first, in Settings."),
            Self::StartAgain => fail(StatusCode::CONFLICT, TOO_LATE),
            Self::SignIn => fail(StatusCode::UNAUTHORIZED, "Sign in again."),
            _ => fail(StatusCode::SERVICE_UNAVAILABLE, AWAY),
        }
    }
}

impl From<Trouble> for Why {
    fn from(trouble: Trouble) -> Self {
        eprintln!("stem: a sign-in failed: {trouble}");
        match trouble {
            Trouble::Unreachable(_) => Self::Unreachable,
            Trouble::Wrong(_) => Self::Failed,
            Trouble::Over => Self::StartAgain,
        }
    }
}
impl From<sqlx::Error> for Why {
    fn from(error: sqlx::Error) -> Self {
        eprintln!("stem: a sign-in failed: {error}");
        Self::Failed
    }
}
/// Redis didn't answer.
impl From<()> for Why {
    fn from((): ()) -> Self {
        Self::Failed
    }
}

/// Only a page for members, as `safeMemberDestination` in the browser has it. Addresses come from links that somebody
/// clicked on.
fn local(wanted: &str) -> String {
    let own = url::Url::parse("https://mint.invalid").ok();
    let plain = wanted.starts_with('/') && !wanted.starts_with("//") && wanted.len() <= 4000 && !wanted.chars().any(|c| c == '\\' || c.is_control());
    let url = own.filter(|_| plain).and_then(|own| own.join(wanted).ok().filter(|url| url.origin() == own.origin()));
    match url {
        Some(url) if url.path() == "/app" || url.path().starts_with("/app/") || url.path() == "/oauth/authorize" => {
            url[url::Position::BeforePath..].to_owned()
        }
        _ => "/app".into(),
    }
}

/// People see a page that says what happened, not JSON.
fn trouble(why: Why, what: For, to: &str) -> Response {
    let word = why.word();
    if what == For::SignIn || why == Why::SignIn {
        let query = url::form_urlencoded::Serializer::new(String::new()).append_pair("stem", word).append_pair("next", to).finish();
        return Redirect::to(&format!("/login?{query}")).into_response();
    }
    let (path, rest) = to.split_once('#').map_or((to, String::new()), |(path, rest)| (path, format!("#{rest}")));
    let and = if path.contains('?') { '&' } else { '?' };
    Redirect::to(&format!("{path}{and}stem={word}{rest}")).into_response()
}

fn fields(query: Option<&str>) -> Option<HashMap<String, String>> {
    let mut given = HashMap::new();
    for (name, value) in url::form_urlencoded::parse(query.unwrap_or_default().as_bytes()) {
        if given.insert(name.into_owned(), value.into_owned()).is_some() {
            return None;
        }
    }
    Some(given)
}

/// `?to=` is where to go on. `?confirm=1` asks somebody who is signed in to prove it's them.
async fn start(AxumState(state): AxumState<State>, Extension(policy): Extension<BrowserAuthPolicy>, request: Request) -> Response {
    let given = fields(request.uri().query()).unwrap_or_default();
    let to = local(given.get("to").map_or("", String::as_str));
    let what = if given.contains_key("confirm") { For::Confirm } else { For::SignIn };
    // Stem brings people back to the public address, and only that one can read the cookie then.
    let host = request.headers().get(header::HOST).and_then(|host| host.to_str().ok()).unwrap_or_default();
    let elsewhere = url::Url::parse(public(&state)).is_ok_and(|url| url[url::Position::BeforeHost..url::Position::AfterPort] != *host);
    if elsewhere && !given.contains_key("here") {
        let mut query = url::form_urlencoded::Serializer::new(String::new());
        query.append_pair("to", &to).append_pair("here", "1");
        if what == For::Confirm {
            query.append_pair("confirm", "1");
        }
        return Redirect::to(&format!("{}/api/auth/stem/sign-in?{}", public(&state), query.finish())).into_response();
    }
    let ip = browser_auth::client_ip(&request, policy);
    match limit(&state, &format!("stem:ip:{ip}"), 100, 900).await {
        Ok(true) => {}
        Ok(false) => return trouble(Why::StartAgain, what, &to),
        Err(()) => return trouble(Why::Failed, what, &to),
    }
    let session = match what {
        For::SignIn => None,
        _ => match browser_session(&state, request.headers(), "").await {
            Ok(session) => Some(session.hash),
            Err(_) => return trouble(Why::SignIn, what, &to),
        },
    };
    match leave(&state, to.clone(), what, session).await {
        Ok((address, cookie, value)) => {
            let mut response = Redirect::to(&address).into_response();
            set_cookie(&mut response, policy, &cookie, &value, WAY);
            response
        }
        Err(why) => trouble(why, what, &to),
    }
}

/// The address at Stem, and the cookie to come back with.
async fn leave(state: &State, to: String, what: For, session: Option<String>) -> Result<(String, String, String), Why> {
    let stem = state.stem.as_ref().ok_or(Why::Off)?;
    let mut address = stem.provider.about().await?.authorization_endpoint;
    let way = Way { state: random()?, nonce: random()?, verifier: random()?, to, what, session };
    address
        .query_pairs_mut()
        .append_pair("response_type", "code")
        .append_pair("client_id", &stem.provider.settings.client_id)
        .append_pair("redirect_uri", &format!("{}{BACK}", public(state)))
        .append_pair("scope", "openid profile email groups")
        .append_pair("state", &way.state)
        .append_pair("nonce", &way.nonce)
        .append_pair("code_challenge", &URL_SAFE_NO_PAD.encode(Sha256::digest(&way.verifier)))
        .append_pair("code_challenge_method", "S256");
    if what == For::Confirm {
        address.query_pairs_mut().append_pair("max_age", "300");
    }
    let value = random()?;
    keep(state, "way", &value, &way, WAY).await?;
    Ok((address.into(), way_cookie(&way.state), value))
}

async fn callback(AxumState(state): AxumState<State>, Extension(policy): Extension<BrowserAuthPolicy>, request: Request) -> Response {
    let given = fields(request.uri().query()).unwrap_or_default();
    let (visitor, headers) = (visitor(policy, &request), request.headers().clone());
    let wanted = given.get("state").map_or("", String::as_str);
    let name = way_cookie(wanted);
    // Taken out by whoever has the cookie, so that going back in the browser, or somebody who got hold of the address,
    // ends nowhere.
    let way = match read_cookie(&headers, &cookie_name(policy, &name)) {
        Some(cookie) => kept::<Way>(&state, "way", &cookie, true).await.ok().flatten(),
        None => None,
    };
    let mut response = match way.filter(|way| way.state == wanted) {
        Some(way) => match finish(&state, policy, &way, &given, &headers, &visitor).await {
            Ok(response) => response,
            Err(why) => trouble(why, way.what, &way.to),
        },
        None => trouble(Why::StartAgain, For::SignIn, "/app"),
    };
    set_cookie(&mut response, policy, &name, "", 0);
    response
}

async fn finish(state: &State, policy: BrowserAuthPolicy, way: &Way, given: &HashMap<String, String>, headers: &HeaderMap, visitor: &Visitor) -> Result<Response, Why> {
    let stem = state.stem.as_ref().ok_or(Why::Off)?;
    let provider = &stem.provider;
    // An answer of another server must not take a code to this one (RFC 9207).
    match given.get("iss") {
        Some(iss) if *iss != provider.settings.issuer => return Err(Why::Failed),
        None if provider.about().await?.authorization_response_iss_parameter_supported => return Err(Why::Failed),
        _ => {}
    }
    match given.get("error").map(String::as_str) {
        None => {}
        Some("access_denied") => return Err(Why::Denied),
        Some("temporarily_unavailable" | "server_error") => return Err(Why::Unreachable),
        Some(_) => return Err(Why::Failed),
    }
    let code = given.get("code").ok_or(Why::Failed)?;
    let who = Waiting::new(stem, provider.exchange(code, &format!("{}{BACK}", public(state)), &way.verifier, &way.nonce).await?);
    if way.what != For::SignIn {
        // The same person has to be signed in as when they pressed the button.
        let me = browser_session(state, headers, "").await.ok().filter(|me| way.session.as_ref() == Some(&me.hash)).ok_or(Why::SignIn)?;
        let mut tx = begin(state).await?;
        if way.what == For::Link {
            attach(&mut tx, stem, me.user_id, &who).await?;
        } else {
            if who.proved.is_none_or(|at| at < now() - 330) {
                return Err(Why::Failed);
            }
            let same = sqlx::query(
                "UPDATE sessions s SET stem_proved_at=to_timestamp($4) FROM users u WHERE s.id=$1 AND u.id=s.user_id AND u.stem_issuer=$2 AND u.stem_sub=$3",
            )
            .bind(&me.hash).bind(&provider.settings.issuer).bind(&who.sub).bind(who.proved.map(|at| at as f64))
            .execute(&mut *tx).await?;
            if same.rows_affected() != 1 {
                return Err(Why::Other);
            }
        }
        tx.commit().await?;
        return Ok(Redirect::to(&way.to).into_response());
    }
    let known: Option<(Uuid, String)> = sqlx::query_as("SELECT id,status::text FROM users WHERE stem_issuer=$1 AND stem_sub=$2")
        .bind(&provider.settings.issuer).bind(&who.sub).fetch_optional(&state.db).await?;
    let mut response = match &known {
        Some((user, status)) if status == "active" => {
            let mut tx = begin(state).await?;
            role(&mut tx, *user, who.admin).await?;
            let token = arrive(&mut tx, *user, &who, visitor).await?;
            tx.commit().await?;
            let mut response = Redirect::to(&way.to).into_response();
            stay(state, policy, &who, token, &mut response).await?;
            return Ok(response);
        }
        Some((_, status)) if status == "disabled" => return Err(Why::Suspended),
        // Asked before and waits, or was turned down. An invite still lets them in.
        Some((_, status)) => trouble(if status == "pending" { Why::Waits } else { Why::Suspended }, For::SignIn, &way.to),
        None => {
            let query = url::form_urlencoded::Serializer::new(String::new()).append_pair("next", &way.to).finish();
            Redirect::to(&format!("/login?{query}")).into_response()
        }
    };
    let cookie = random()?;
    keep(state, "waiting", &cookie, &who, WAITS).await?;
    set_cookie(&mut response, policy, WAITING, &cookie, WAITS);
    Ok(response)
}

// ---- Accounts ----

async fn begin(state: &State) -> sqlx::Result<sqlx::Transaction<'static, sqlx::Postgres>> {
    let mut tx = state.db.begin().await?;
    sqlx::query("SELECT set_config('lock_timeout','3s',true),set_config('statement_timeout','4s',true)").execute(&mut *tx).await?;
    Ok(tx)
}

/// What a session remembers of the browser it is for.
struct Visitor {
    ip: String,
    agent: Option<String>,
}
fn visitor(policy: BrowserAuthPolicy, request: &Request) -> Visitor {
    Visitor { ip: browser_auth::client_ip(request, policy), agent: browser_auth::user_agent(request.headers()) }
}

/// Begins a session that came from Stem, for somebody whose row this transaction holds.
async fn arrive(db: &mut PgConnection, user: Uuid, who: &Waiting, visitor: &Visitor) -> Result<String, Why> {
    let token = random()?;
    let open = sqlx::query(
        "INSERT INTO sessions(id,user_id,expires_at,ip,user_agent,stem_sid,stem_proved_at) \
         SELECT $1,id,now()+interval '30 days',$3,$4,$5,to_timestamp($6) FROM users WHERE id=$2 AND status='active'",
    )
    .bind(hash(&token)).bind(user).bind(&visitor.ip).bind(&visitor.agent).bind(&who.sid).bind(who.proved.map(|at| at as f64))
    .execute(&mut *db).await?;
    if open.rows_affected() != 1 {
        return Err(Why::Suspended);
    }
    remember(db, user, who).await?;
    Ok(token)
}

/// Hands the session over, unless Stem ended its own while this was going on.
async fn stay(state: &State, policy: BrowserAuthPolicy, who: &Waiting, token: String, response: &mut Response) -> Result<(), Why> {
    if is_over(state, who).await.unwrap_or(true) {
        sqlx::query("DELETE FROM sessions WHERE id=$1").bind(hash(&token)).execute(&state.db).await?;
        return Err(Why::StartAgain);
    }
    browser_auth::set_session_cookie(response, policy, &token, Utc::now() + chrono::Duration::days(30));
    Ok(())
}

/// Keeps the way to ask later whether an administrator by Stem's word still is one.
async fn remember(db: &mut PgConnection, user: Uuid, who: &Waiting) -> sqlx::Result<()> {
    let Some(token) = &who.refresh else { return Ok(()) };
    sqlx::query(
        "INSERT INTO stem_refresh(user_id,sid,token) SELECT id,$2,$3 FROM users WHERE id=$1 AND stem_admin \
         ON CONFLICT (user_id,sid) DO UPDATE SET token=excluded.token,kept_at=now()",
    )
    .bind(user).bind(who.sid.as_deref().unwrap_or_default()).bind(token)
    .execute(&mut *db).await?;
    Ok(())
}

/// Connects an account that is there with a person at Stem.
async fn attach(db: &mut PgConnection, stem: &Stem, user: Uuid, who: &Waiting) -> Result<(), Why> {
    let issuer = &stem.provider.settings.issuer;
    // First, because administrators are locked in the order of their ids everywhere.
    role(db, user, who.admin).await?;
    let now: (Option<String>, Option<String>) = sqlx::query_as("SELECT stem_issuer,stem_sub FROM users WHERE id=$1").bind(user).fetch_one(&mut *db).await?;
    if now.0.as_ref() == Some(issuer) && now.1.as_ref() != Some(&who.sub) {
        return Err(Why::Linked);
    }
    sqlx::query("UPDATE users SET stem_issuer=$2,stem_sub=$3,updated_at=clock_timestamp() WHERE id=$1")
        .bind(user).bind(issuer).bind(&who.sub).execute(&mut *db).await.map_err(taken)?;
    remember(db, user, who).await?;
    Ok(())
}

fn taken(error: sqlx::Error) -> Why {
    match &error {
        sqlx::Error::Database(why) if why.constraint() == Some("users_stem_unique") => Why::Taken,
        _ => error.into(),
    }
}

/// What Stem says about somebody's role. It only takes away what it gave, and never the last administrator.
async fn role(db: &mut PgConnection, user: Uuid, given: bool) -> sqlx::Result<()> {
    // Holding every administrator, so that of two who stop being one at the same moment, one stays.
    let held: Vec<(Uuid, bool, bool)> = sqlx::query_as(
        "SELECT id,role='admin',stem_admin FROM users WHERE id=$1 OR (status='active' AND role='admin') ORDER BY id FOR UPDATE",
    )
    .bind(user).fetch_all(&mut *db).await?;
    let others = held.iter().any(|(id, ..)| *id != user);
    let Some((_, admin, by_stem)) = held.into_iter().find(|(id, ..)| *id == user) else { return Ok(()) };
    let (admin, by_stem) = match (given, admin, by_stem) {
        (true, false, _) => (true, true),
        (false, true, true) if others => (false, false),
        _ => (admin, by_stem),
    };
    sqlx::query("UPDATE users SET role=CASE WHEN $2 THEN 'admin' ELSE 'user' END::role,stem_admin=$3,stem_asked_at=CASE WHEN $3 THEN now() END WHERE id=$1")
        .bind(user).bind(admin).bind(by_stem).execute(&mut *db).await?;
    Ok(())
}

/// Every minute: are those who administer Mint by Stem's word, and weren't asked about for five, still allowed to?
pub(super) fn spawn(state: State) {
    if state.stem.is_none() {
        return;
    }
    tokio::spawn(async move {
        loop {
            if let Err(error) = ask_again(&state).await {
                eprintln!("stem: administrators could not be checked: {error}");
            }
            tokio::time::sleep(Duration::from_secs(60)).await;
        }
    });
}

async fn ask_again(state: &State) -> sqlx::Result<()> {
    let Some(stem) = &state.stem else { return Ok(()) };
    let due: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT id,stem_sub FROM users WHERE stem_admin AND stem_issuer=$1 AND coalesce(stem_asked_at<now()-interval '5 minutes',true)",
    )
    .bind(&stem.provider.settings.issuer).fetch_all(&state.db).await?;
    'people: for (user, sub) in due {
        let ways: Vec<(String, String)> = sqlx::query_as("SELECT sid,token FROM stem_refresh WHERE user_id=$1 ORDER BY kept_at DESC").bind(user).fetch_all(&state.db).await?;
        let mut given = false;
        for (sid, sealed) in ways {
            let person = match secrets::decrypt_secret(&stem.key, &sealed) {
                Ok(token) => stem.provider.refresh(&token, &sub).await,
                Err(()) => Err(Trouble::Over),
            };
            match person {
                Ok(person) => {
                    given = person.groups.iter().any(|role| role == ROLE);
                    // Each token works once.
                    if let Some(next) = person.refresh.and_then(|next| secrets::encrypt_secret(&stem.key, &next).ok()) {
                        sqlx::query("UPDATE stem_refresh SET token=$3 WHERE user_id=$1 AND sid=$2").bind(user).bind(&sid).bind(next).execute(&state.db).await?;
                    }
                    break;
                }
                // That sign-in is over and says nothing any more; another may.
                Err(Trouble::Over) => {
                    sqlx::query("DELETE FROM stem_refresh WHERE user_id=$1 AND sid=$2 AND token=$3").bind(user).bind(&sid).bind(&sealed).execute(&state.db).await?;
                }
                // A Stem that doesn't answer changes nothing.
                Err(trouble) => {
                    eprintln!("stem: {trouble}");
                    continue 'people;
                }
            }
        }
        let mut tx = begin(state).await?;
        role(&mut tx, user, given).await?;
        sqlx::query("DELETE FROM stem_refresh r USING users u WHERE r.user_id=$1 AND u.id=$1 AND NOT u.stem_admin").bind(user).execute(&mut *tx).await?;
        tx.commit().await?;
    }
    Ok(())
}

// ---- What the pages ask ----

async fn joins_at_once(state: &State) -> sqlx::Result<bool> {
    let raw: Option<String> = sqlx::query_scalar("SELECT value FROM djx_settings WHERE key=$1").bind(SETTING).fetch_optional(&state.db).await?;
    Ok(raw.and_then(|raw| serde_json::from_str::<Value>(&raw).ok()).is_some_and(|value| value["join"] == true))
}

/// What the sign-in page and the settings show. Nothing at all when Mint isn't connected.
async fn show(AxumState(state): AxumState<State>, Extension(policy): Extension<BrowserAuthPolicy>, headers: HeaderMap) -> Response {
    let Some(stem) = &state.stem else { return reply(StatusCode::OK, json!({"connected": false})) };
    if let Err(response) = browser_request(&state, &headers, false) {
        return response;
    }
    let read = async {
        let waits = waiting(&state, policy, &headers).await.map_err(|()| sqlx::Error::WorkerCrashed)?;
        // They may have an account by now, or have asked for one.
        let status: Option<String> = match &waits {
            Some((_, who)) => sqlx::query_scalar("SELECT status::text FROM users WHERE stem_issuer=$1 AND stem_sub=$2")
                .bind(&stem.provider.settings.issuer).bind(&who.sub).fetch_optional(&state.db).await?,
            None => None,
        };
        let waits = waits.filter(|_| !matches!(status.as_deref(), Some("active" | "disabled")));
        let open = joins_at_once(&state).await?;
        let me: Option<(bool, bool, bool)> = match browser_session(&state, &headers, "").await {
            Ok(session) => sqlx::query_as("SELECT coalesce(stem_issuer=$2,false),password_hash IS NOT NULL,role='admin' FROM users WHERE id=$1")
                .bind(session.user_id).bind(&stem.provider.settings.issuer).fetch_optional(&state.db).await?,
            Err(_) => None,
        };
        let sells = billing::joining(&state.db).await?.open;
        Ok::<_, sqlx::Error>(json!({
            "connected": true,
            "waiting": waits.map(|(_, who)| json!({"name": who.name, "email": who.email, "open": open || sells, "asked": status.is_some()})),
            "me": me.map(|(linked, password, _)| json!({"linked": linked, "password": password, "address": stem.provider.settings.issuer})),
            "join": me.filter(|(.., admin)| *admin).map(|_| open),
        }))
    };
    match timeout(IO_TIMEOUT, read).await {
        Ok(Ok(body)) => reply(StatusCode::OK, body),
        _ => fail(StatusCode::SERVICE_UNAVAILABLE, AWAY),
    }
}

/// Signs in with a password and connects that account with whoever waits in this browser. The page says so before.
async fn link(AxumState(state): AxumState<State>, Extension(policy): Extension<BrowserAuthPolicy>, request: Request) -> Response {
    let Ok(_slot) = state.login_slots.clone().try_acquire_owned() else {
        return fail(StatusCode::SERVICE_UNAVAILABLE, AWAY);
    };
    if let Err(response) = browser_request(&state, request.headers(), true) {
        return response;
    }
    let Some(stem) = state.stem.clone() else { return Why::StartAgain.refusal() };
    let (cookie, who) = match waiting(&state, policy, request.headers()).await {
        Ok(Some(found)) => found,
        Ok(None) => return Why::StartAgain.refusal(),
        Err(()) => return Why::Failed.refusal(),
    };
    let signed_in = match browser_auth::authenticate(&state, request).await {
        Ok(signed_in) => signed_in,
        Err(response) => return response,
    };
    let session = hash(&signed_in.token);
    let user = signed_in.user["id"].as_str().and_then(|id| Uuid::parse_str(id).ok()).unwrap_or_default();
    let write = async {
        let mut tx = begin(&state).await?;
        attach(&mut tx, &stem, user, &who).await?;
        sqlx::query("UPDATE sessions SET stem_sid=$2,stem_proved_at=to_timestamp($3) WHERE id=$1")
            .bind(&session).bind(&who.sid).bind(who.proved.map(|at| at as f64)).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok::<_, Why>(())
    };
    let mut response = reply(StatusCode::OK, json!({"ok": true}));
    let done = match write.await {
        Ok(()) => stay(&state, policy, &who, signed_in.token, &mut response).await,
        Err(why) => Err(why),
    };
    if let Err(why) = done {
        let _ = sqlx::query("DELETE FROM sessions WHERE id=$1").bind(&session).execute(&state.db).await;
        return why.refusal();
    }
    let _ = kept::<Waiting>(&state, "waiting", &cookie, true).await;
    set_cookie(&mut response, policy, WAITING, "", 0);
    response
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Join {
    #[serde(default)]
    invite: String,
    #[serde(default)]
    note: String,
    #[serde(default)]
    agree: bool,
}

/// Makes an account for whoever waits in this browser, by the same rules as for anybody else: with an invite, with an
/// administrator's approval, or at once where everybody may come in.
async fn join(AxumState(state): AxumState<State>, Extension(policy): Extension<BrowserAuthPolicy>, request: Request) -> Response {
    if let Err(response) = browser_request(&state, request.headers(), true) {
        return response;
    }
    let Some(stem) = state.stem.clone() else { return Why::StartAgain.refusal() };
    let (cookie, who) = match waiting(&state, policy, request.headers()).await {
        Ok(Some(found)) => found,
        Ok(None) => return Why::StartAgain.refusal(),
        Err(()) => return Why::Failed.refusal(),
    };
    let visitor = visitor(policy, &request);
    let input: Join = match json_body(request, 8192).await {
        Ok(input) => input,
        Err(response) => return response,
    };
    let note = input.note.trim();
    if note.encode_utf16().count() > 500 || note.contains('\0') {
        return fail(StatusCode::BAD_REQUEST, "Use at most 500 characters for the note.");
    }
    if !browser_auth::valid_email(&who.email) {
        return fail(StatusCode::BAD_REQUEST, "Mint can't use the email address that Stem has for you. Change it there, then come back.");
    }
    match limit(&state, &format!("request:ip:{}", visitor.ip), 5, 3600).await {
        Ok(true) => {}
        Ok(false) => return fail(StatusCode::TOO_MANY_REQUESTS, "Too many requests from your network. Try again in an hour."),
        Err(()) => return Why::Failed.refusal(),
    }
    let (joining, open) = match timeout(IO_TIMEOUT, async { tokio::try_join!(billing::joining(&state.db), joins_at_once(&state)) }).await {
        Ok(Ok(found)) => found,
        _ => return Why::Failed.refusal(),
    };
    if joining.terms && !input.agree {
        return fail(StatusCode::BAD_REQUEST, "Read and accept the terms to go on.");
    }
    let open = open || joining.open || !input.invite.is_empty();
    let write = async {
        let mut tx = begin(&state).await?;
        let issuer = &stem.provider.settings.issuer;
        let user = if input.invite.is_empty() {
            sqlx::query_scalar::<_, Uuid>(
                "INSERT INTO users(name,email,request_note,stem_issuer,stem_sub,status,approved_at) VALUES($1,$2,$3,$4,$5,\
                 CASE WHEN $6 THEN 'active' ELSE 'pending' END::user_status,CASE WHEN $6 THEN clock_timestamp() END) \
                 ON CONFLICT (lower(email)) DO NOTHING RETURNING id",
            )
            .bind(&who.name).bind(&who.email).bind(Some(note).filter(|note| !note.is_empty())).bind(issuer).bind(&who.sub).bind(open)
            .fetch_optional(&mut *tx).await.map_err(taken)?
        } else {
            let Some(admin) = browser_accounts::use_invite(&mut tx, &input.invite).await? else {
                return Ok(Err(fail(StatusCode::GONE, browser_accounts::INVITE_OVER)));
            };
            // Somebody who asked before, perhaps with another email.
            let asked = sqlx::query_scalar::<_, Uuid>(
                "UPDATE users SET role='user',status='active',approved_at=clock_timestamp(),approved_by=NULL,updated_at=clock_timestamp() \
                 WHERE stem_issuer=$1 AND stem_sub=$2 AND status IN ('pending','denied') RETURNING id",
            )
            .bind(issuer).bind(&who.sub).fetch_optional(&mut *tx).await?;
            match asked {
                Some(user) => Some(user),
                None => sqlx::query_scalar::<_, Uuid>(
                    "INSERT INTO users(name,email,stem_issuer,stem_sub,status,approved_at,approved_by) \
                     VALUES($1,$2,$3,$4,'active',clock_timestamp(),$5) \
                     ON CONFLICT (lower(email)) DO UPDATE SET name=excluded.name,role='user',password_hash=NULL,\
                     stem_issuer=excluded.stem_issuer,stem_sub=excluded.stem_sub,status=excluded.status,approved_at=excluded.approved_at,\
                     approved_by=NULL,updated_at=clock_timestamp() WHERE users.status IN ('pending','denied') RETURNING id",
                )
                .bind(&who.name).bind(&who.email).bind(issuer).bind(&who.sub).bind(admin)
                .fetch_optional(&mut *tx).await.map_err(taken)?,
            }
        };
        let Some(user) = user else {
            // Dropping the transaction keeps the invite usable.
            return Ok(Err(fail(StatusCode::CONFLICT, "Your email already has an account here. Go back and sign in to it, and the two are connected.")));
        };
        billing::legal::accept_all(&mut tx, &who.email).await?;
        let token = if open {
            role(&mut tx, user, who.admin).await?;
            Some(arrive(&mut tx, user, &who, &visitor).await?)
        } else {
            None
        };
        tx.commit().await?;
        Ok::<_, Why>(Ok((user, token)))
    };
    let (user, token) = match timeout(IO_TIMEOUT, write).await {
        Ok(Ok(Ok(made))) => made,
        Ok(Ok(Err(response))) => return response,
        Ok(Err(why)) => return why.refusal(),
        Err(_) => return Why::Failed.refusal(),
    };
    state.links.tell(if token.is_some() { happened::Happened::Joined { user } } else { happened::Happened::Asked { user } });
    let mut response = reply(StatusCode::OK, json!({"ok": true, "joined": token.is_some()}));
    let asks = token.is_none();
    if let Some(token) = token {
        if joining.open {
            billing::count(&state.db, "signup").await;
        }
        if let Err(why) = stay(&state, policy, &who, token, &mut response).await {
            return why.refusal();
        }
    }
    // The account exists now, so a missed alert must not look like a failure.
    let _ = browser_accounts::publish_pending(&state, asks).await;
    let _ = kept::<Waiting>(&state, "waiting", &cookie, true).await;
    set_cookie(&mut response, policy, WAITING, "", 0);
    response
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Nothing {}

/// "That's not me."
async fn forget(AxumState(state): AxumState<State>, Extension(policy): Extension<BrowserAuthPolicy>, request: Request) -> Response {
    if let Err(response) = browser_request(&state, request.headers(), true) {
        return response;
    }
    if let Some(cookie) = read_cookie(request.headers(), &cookie_name(policy, WAITING)) {
        let _ = kept::<Waiting>(&state, "waiting", &cookie, true).await;
    }
    let mut response = reply(StatusCode::OK, json!({"ok": true}));
    set_cookie(&mut response, policy, WAITING, "", 0);
    response
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Connect {
    current: String,
}

/// The first step of connecting the account that is signed in. It asks for the password, because whoever is connected
/// can come in from then on. The answer says where the browser goes next.
async fn connect(AxumState(state): AxumState<State>, Extension(policy): Extension<BrowserAuthPolicy>, request: Request) -> Response {
    if let Err(response) = browser_request(&state, request.headers(), true) {
        return response;
    }
    let from = request.headers().get(header::ORIGIN).and_then(|origin| origin.to_str().ok());
    if from.is_some_and(|from| from != public(&state)) {
        return reply(StatusCode::CONFLICT, json!({"error": format!("Stem only knows this Mint at {}. Open it there to connect.", public(&state))}));
    }
    let session = match session_hash(request.headers()) {
        Ok(session) => session,
        Err(response) => return response,
    };
    let input: Connect = match json_body(request, 4096).await {
        Ok(input) => input,
        Err(response) => return response,
    };
    let (user, phc) = match browser_accounts::caller(&state, &session, AWAY).await {
        Ok(caller) => caller,
        Err(response) => return response,
    };
    if let Err(response) = browser_accounts::check_current(&state, &session, user, phc.as_deref(), input.current, AWAY).await {
        return response;
    }
    match leave(&state, "/app/settings?section=account".into(), For::Link, Some(session)).await {
        Ok((to, cookie, value)) => {
            let mut response = reply(StatusCode::OK, json!({"to": to}));
            set_cookie(&mut response, policy, &cookie, &value, WAY);
            response
        }
        Err(Why::Unreachable) => fail(StatusCode::SERVICE_UNAVAILABLE, "Stem doesn't answer. Try again later."),
        Err(why) => why.refusal(),
    }
}

async fn disconnect(AxumState(state): AxumState<State>, request: Request) -> Response {
    if let Err(response) = browser_request(&state, request.headers(), true) {
        return response;
    }
    let session = match session_hash(request.headers()) {
        Ok(session) => session,
        Err(response) => return response,
    };
    if let Err(response) = json_body::<Nothing>(request, 1024).await {
        return response;
    }
    let (user, phc) = match browser_accounts::caller(&state, &session, AWAY).await {
        Ok(caller) => caller,
        Err(response) => return response,
    };
    if phc.is_none() {
        return fail(StatusCode::CONFLICT, "Choose a password first, or you couldn't sign in any more.");
    }
    let write = async {
        let mut tx = begin(&state).await?;
        role(&mut tx, user, false).await?;
        sqlx::query("UPDATE users SET stem_issuer=NULL,stem_sub=NULL,stem_admin=false,stem_asked_at=NULL,updated_at=clock_timestamp() WHERE id=$1").bind(user).execute(&mut *tx).await?;
        sqlx::query("DELETE FROM stem_refresh WHERE user_id=$1").bind(user).execute(&mut *tx).await?;
        // Stem has no say any more in when these end.
        sqlx::query("UPDATE sessions SET stem_sid=NULL,stem_proved_at=NULL WHERE user_id=$1").bind(user).execute(&mut *tx).await?;
        tx.commit().await
    };
    match timeout(IO_TIMEOUT, write).await {
        Ok(Ok(())) => reply(StatusCode::OK, json!({"ok": true})),
        _ => fail(StatusCode::SERVICE_UNAVAILABLE, AWAY),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Configure {
    join: bool,
}

async fn configure(AxumState(state): AxumState<State>, request: Request) -> Response {
    if let Err(response) = browser_request(&state, request.headers(), true) {
        return response;
    }
    let session = match session_hash(request.headers()) {
        Ok(session) => session,
        Err(response) => return response,
    };
    let input: Configure = match json_body(request, 1024).await {
        Ok(input) => input,
        Err(response) => return response,
    };
    let write = async {
        let mut tx = begin(&state).await?;
        browser_accounts::locked_admin(&mut tx, &session, None).await?;
        sqlx::query("INSERT INTO djx_settings(key,value,updated_at) VALUES($1,$2,now()) ON CONFLICT (key) DO UPDATE SET value=excluded.value,updated_at=now()")
            .bind(SETTING).bind(json!({"join": input.join}).to_string()).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok::<_, AdminError>(())
    };
    match timeout(IO_TIMEOUT, write).await {
        Ok(Ok(())) => reply(StatusCode::OK, json!({"ok": true})),
        Ok(Err(error)) => error.response(),
        Err(_) => fail(StatusCode::SERVICE_UNAVAILABLE, AWAY),
    }
}

// ---- What Stem's server says ----

#[derive(Deserialize)]
struct Logout {
    logout_token: String,
}

/// A session there is over, or somebody's account. Asked by Stem's server, so without a cookie or an origin.
async fn ended(AxumState(state): AxumState<State>, Form(said): Form<Logout>) -> Response {
    let Some(stem) = &state.stem else { return fail(StatusCode::NOT_FOUND, "This Mint isn't connected with Stem.") };
    let who = match stem.provider.ended(&said.logout_token).await {
        Ok(who) => who,
        Err(trouble) => {
            eprintln!("stem: a logout token was refused: {trouble}");
            return match trouble {
                Trouble::Unreachable(_) => fail(StatusCode::SERVICE_UNAVAILABLE, "Mint can't ask Stem for its keys right now."),
                _ => fail(StatusCode::BAD_REQUEST, "This isn't a logout token of Stem for this Mint."),
            };
        }
    };
    let name = match &who.sid {
        Some(sid) => format!("sid {sid}"),
        None => format!("sub {}", who.sub.as_deref().unwrap_or_default()),
    };
    let write = async {
        // First, for sign-ins that are still on their way.
        keep(&state, "over", &name, &who.iat, WAY + WAITS).await?;
        let mut tx = begin(&state).await?;
        let people: Vec<Uuid> = sqlx::query_scalar(
            "SELECT id FROM users WHERE stem_issuer=$1 AND ($2::text IS NULL OR stem_sub=$2) \
             AND ($3::text IS NULL OR id IN (SELECT user_id FROM sessions WHERE stem_sid=$3 UNION SELECT user_id FROM stem_refresh WHERE sid=$3)) ORDER BY id FOR UPDATE",
        )
        .bind(&stem.provider.settings.issuer).bind(&who.sub).bind(&who.sid).fetch_all(&mut *tx).await?;
        sqlx::query("DELETE FROM sessions WHERE user_id=ANY($1) AND ($2::text IS NULL OR stem_sid=$2)").bind(&people).bind(&who.sid).execute(&mut *tx).await?;
        sqlx::query("DELETE FROM stem_refresh WHERE user_id=ANY($1) AND ($2::text IS NULL OR sid=$2)").bind(&people).bind(&who.sid).execute(&mut *tx).await?;
        tx.commit().await?;
        // After the work, so that Stem's next try counts if something was away.
        Ok::<_, Why>(first_time(&state, &format!("jti {}", who.jti), 600).await?)
    };
    match timeout(IO_TIMEOUT * 2, write).await {
        Ok(Ok(true)) => reply(StatusCode::OK, json!({"ok": true})),
        Ok(Ok(false)) => fail(StatusCode::BAD_REQUEST, "This logout token was used already."),
        _ => fail(StatusCode::SERVICE_UNAVAILABLE, AWAY),
    }
}
