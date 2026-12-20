//! "Sign in with Mint": an OAuth 2.1 and OpenID Connect provider.
//!
//! An app sends a member to `/oauth/authorize`, a page of the web app. The member signs in there as usual and sees
//! what the app asks for; only then does the app get a code it can trade for tokens. A token never carries more than
//! the member agreed to and never an administrator's rights, whoever the member is.

use crate::{
    auth::{random_hex, sha256_hex},
    error, json_response, tokens, Context,
};
use axum::{
    body::Bytes,
    extract::{Path, RawQuery, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::{any, delete, get, post},
    Json, Router,
};
use base64::{engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD}, Engine};
use rsa::{
    pkcs1v15::SigningKey,
    pkcs8::{DecodePrivateKey, EncodePrivateKey},
    signature::{RandomizedSigner, SignatureEncoding},
    traits::PublicKeyParts,
    RsaPrivateKey,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Row};
use std::{collections::HashMap, sync::{Arc, Mutex}, time::{Duration, Instant}};
use url::Url;
use uuid::Uuid;

pub const ACCESS_PREFIX: &str = "mnto_";
const REFRESH_PREFIX: &str = "mntr_";
const ACCESS_SECONDS: i64 = 3600;
const REFRESH_DAYS: i32 = 90;
const CODE_MINUTES: i32 = 5;
/// Two tabs may refresh at the same moment; that isn't a stolen token.
const REFRESH_LEEWAY: i32 = 30;
const MAX_APPS: i64 = 20;
const REGISTRATIONS_PER_HOUR: usize = 60;

/// What an app may ask for, with the words a member reads before agreeing.
const SCOPES: [(&str, &str); 7] = [
    ("openid", "Know which member you are"),
    ("profile", "See your name"),
    ("email", "See your email address"),
    ("groups", "See whether you run this Mint"),
    ("library.read", "See your library, playlists, likes, history and what you play"),
    ("library.write", "Change your playlists and likes, request music and control your devices"),
    ("offline_access", "Stay connected until you disconnect it"),
];
pub const READ: &str = "library.read";
pub const WRITE: &str = "library.write";

pub fn routes() -> Router<Arc<Context>> {
    Router::new()
        .route("/.well-known/openid-configuration", get(discovery))
        .route("/.well-known/oauth-authorization-server", get(discovery))
        .route("/.well-known/oauth-protected-resource", get(resource))
        .route("/.well-known/oauth-protected-resource/mcp", get(resource))
        .route("/oauth/jwks", get(jwks))
        .route("/oauth/token", post(token).options(preflight))
        .route("/oauth/revoke", post(revoke).options(preflight))
        .route("/oauth/userinfo", any(userinfo))
        .route("/oauth/register", post(register).options(preflight))
        .route("/api/oauth/request", get(describe))
        .route("/api/oauth/answer", post(answer))
        .route("/api/oauth/apps", get(apps).post(create_app))
        .route("/api/oauth/apps/{id}", delete(delete_app).put(update_app))
        .route("/api/oauth/apps/{id}/secret", post(new_secret))
        .route("/api/oauth/connections", get(connections))
        .route("/api/oauth/connections/{id}", delete(disconnect))
}

// ---- Shared pieces ----

/// Any website may call these: they take no cookie, so there is nothing to steal across origins.
fn open(mut response: Response) -> Response {
    let headers = response.headers_mut();
    headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
    headers.insert(header::ACCESS_CONTROL_ALLOW_HEADERS, HeaderValue::from_static("authorization, content-type, mcp-protocol-version"));
    headers.insert(header::ACCESS_CONTROL_ALLOW_METHODS, HeaderValue::from_static("GET, POST, OPTIONS"));
    response
}

async fn preflight() -> Response {
    open(StatusCode::NO_CONTENT.into_response())
}

fn refuse(status: StatusCode, code: &str, text: &str) -> Response {
    let mut response = json_response(status, json!({"error": code, "error_description": text}));
    if status == StatusCode::UNAUTHORIZED {
        response.headers_mut().insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Basic realm=\"mint\""));
    }
    open(response)
}

fn down(failure: sqlx::Error) -> Response {
    eprintln!("oauth: {failure}");
    refuse(StatusCode::SERVICE_UNAVAILABLE, "temporarily_unavailable", "Mint could not finish this. Try again.")
}

fn unavailable() -> Response {
    error(StatusCode::SERVICE_UNAVAILABLE, "Mint could not finish this. Try again.")
}

/// Form fields; one that comes twice is refused, as the standard asks.
fn fields(input: &[u8]) -> Option<HashMap<String, String>> {
    let mut found = HashMap::new();
    for (name, value) in url::form_urlencoded::parse(input) {
        if value.len() > 4096 || found.insert(name.into_owned(), value.into_owned()).is_some() {
            return None;
        }
    }
    Some(found)
}

/// Keeps the order above and drops what Mint doesn't know. Changing music includes seeing it.
fn scopes(asked: &str) -> Vec<String> {
    let asked: Vec<&str> = asked.split_whitespace().collect();
    SCOPES
        .iter()
        .map(|(id, _)| *id)
        .filter(|id| asked.contains(id) || (*id == READ && asked.contains(&WRITE)))
        .map(str::to_owned)
        .collect()
}

/// Where an app may have members sent back to: a secure address, this computer, or the app's own address scheme.
fn redirect_allowed(address: &str) -> bool {
    let Ok(url) = Url::parse(address) else { return false };
    if address.len() > 500 || url.fragment().is_some() || !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    match url.scheme() {
        "https" => url.host_str().is_some(),
        "http" => loopback(&url),
        // A reversed domain name, as phones use. Everything a browser itself understands has no dot.
        scheme => scheme.contains('.'),
    }
}

fn loopback(url: &Url) -> bool {
    matches!(url.host_str(), Some("127.0.0.1" | "[::1]" | "localhost"))
}

/// The address has to be one the app registered. Programs on this computer get a new port each time.
fn redirect_known(registered: &[String], given: &str) -> bool {
    let portless = |address: &str| {
        let mut url = Url::parse(address).ok().filter(|url| url.scheme() == "http" && loopback(url))?;
        url.set_port(None).ok()?;
        Some(url)
    };
    let local = portless(given);
    registered.iter().any(|known| known == given || (local.is_some() && portless(known) == local))
}

fn back_to(address: &str, pairs: &[(&str, &str)]) -> String {
    let Ok(mut url) = Url::parse(address) else { return address.to_owned() };
    url.query_pairs_mut().extend_pairs(pairs.iter().filter(|(_, value)| !value.is_empty()));
    url.into()
}

fn homepage(value: Option<&str>) -> Result<Option<String>, ()> {
    let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) else { return Ok(None) };
    match Url::parse(value) {
        Ok(url) if value.len() <= 300 && matches!(url.scheme(), "https" | "http") && url.host_str().is_some() => Ok(Some(url.into())),
        _ => Err(()),
    }
}

// ---- Discovery and keys ----

async fn discovery(State(ctx): State<Arc<Context>>) -> Response {
    let at = |path: &str| format!("{}{path}", ctx.origin);
    open(json_response(StatusCode::OK, json!({
        "issuer": ctx.origin,
        "authorization_endpoint": at("/oauth/authorize"),
        "token_endpoint": at("/oauth/token"),
        "userinfo_endpoint": at("/oauth/userinfo"),
        "revocation_endpoint": at("/oauth/revoke"),
        "registration_endpoint": at("/oauth/register"),
        "jwks_uri": at("/oauth/jwks"),
        "service_documentation": at("/api/v1/docs"),
        "response_types_supported": ["code"],
        "response_modes_supported": ["query"],
        "grant_types_supported": ["authorization_code", "refresh_token"],
        "code_challenge_methods_supported": ["S256"],
        "token_endpoint_auth_methods_supported": ["client_secret_basic", "client_secret_post", "none"],
        "subject_types_supported": ["public"],
        "id_token_signing_alg_values_supported": ["RS256"],
        "authorization_response_iss_parameter_supported": true,
        "scopes_supported": SCOPES.map(|(id, _)| id),
        "claims_supported": ["iss", "sub", "aud", "exp", "iat", "nonce", "name", "preferred_username", "email", "email_verified", "groups"],
    })))
}

/// Lets MCP clients find the sign-in by themselves.
async fn resource(State(ctx): State<Arc<Context>>) -> Response {
    open(json_response(StatusCode::OK, json!({
        "resource": format!("{}/mcp", ctx.origin),
        "authorization_servers": [ctx.origin],
        "scopes_supported": [READ, WRITE],
        "bearer_methods_supported": ["header"],
    })))
}

pub struct Key {
    kid: String,
    key: RsaPrivateKey,
}

async fn key(ctx: &Context) -> Result<&Key, sqlx::Error> {
    ctx.key
        .get_or_try_init(|| async {
            let stored = "SELECT kid,private_key FROM oauth_key";
            let row = match sqlx::query(stored).fetch_optional(&ctx.db).await? {
                Some(row) => row,
                None => {
                    let made = tokio::task::spawn_blocking(|| {
                        let key = RsaPrivateKey::new(&mut rand::rngs::OsRng, 2048).ok()?;
                        Some(key.to_pkcs8_der().ok()?.as_bytes().to_vec())
                    })
                    .await
                    .ok()
                    .flatten()
                    .ok_or(sqlx::Error::WorkerCrashed)?;
                    sqlx::query("INSERT INTO oauth_key(kid,private_key) VALUES ($1,$2) ON CONFLICT DO NOTHING")
                        .bind(random_hex(8)).bind(made).execute(&ctx.db).await?;
                    sqlx::query(stored).fetch_one(&ctx.db).await?
                }
            };
            let key = RsaPrivateKey::from_pkcs8_der(row.try_get::<&[u8], _>("private_key")?).map_err(|failure| sqlx::Error::Decode(Box::new(failure)))?;
            Ok(Key { kid: row.try_get("kid")?, key })
        })
        .await
}

async fn jwks(State(ctx): State<Arc<Context>>) -> Response {
    match key(&ctx).await {
        Ok(Key { kid, key }) => open(json_response(StatusCode::OK, json!({"keys": [{
            "kty": "RSA", "use": "sig", "alg": "RS256", "kid": kid,
            "n": URL_SAFE_NO_PAD.encode(key.n().to_bytes_be()), "e": URL_SAFE_NO_PAD.encode(key.e().to_bytes_be()),
        }]}))),
        Err(failure) => down(failure),
    }
}

async fn signed(ctx: &Context, claims: &Value) -> Result<String, sqlx::Error> {
    let Key { kid, key } = key(ctx).await?;
    let body = format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(json!({"alg": "RS256", "typ": "JWT", "kid": kid}).to_string()),
        URL_SAFE_NO_PAD.encode(claims.to_string())
    );
    let signature = SigningKey::<Sha256>::new(key.clone()).sign_with_rng(&mut rand::rngs::OsRng, body.as_bytes()).to_bytes();
    Ok(format!("{body}.{}", URL_SAFE_NO_PAD.encode(signature)))
}

// ---- Asking a member ----

struct Client {
    id: String,
    name: String,
    homepage: Option<String>,
    redirects: Vec<String>,
    secret: Option<String>,
    owner: Option<String>,
}

async fn client(db: &PgPool, id: &str) -> Result<Option<Client>, sqlx::Error> {
    sqlx::query("SELECT c.id,c.name,c.homepage,c.redirect_uris,c.secret_hash,u.name AS owner FROM oauth_clients c LEFT JOIN users u ON u.id=c.owner_id WHERE c.id=$1")
        .bind(id)
        .fetch_optional(db)
        .await?
        .map(|row| Ok(Client {
            id: row.try_get("id")?, name: row.try_get("name")?, homepage: row.try_get("homepage")?,
            redirects: row.try_get("redirect_uris")?, secret: row.try_get("secret_hash")?, owner: row.try_get("owner")?,
        }))
        .transpose()
}

struct Asked {
    client: Client,
    redirect: String,
    state: String,
    scopes: Vec<String>,
    challenge: Option<String>,
    nonce: Option<String>,
}

enum Problem {
    /// Nobody to send the member back to, so Mint explains it itself.
    Here(Response),
    /// The app is told, at the address it registered.
    Back(String),
}

async fn asked(ctx: &Context, query: &str) -> Result<Asked, Problem> {
    let here = |text: &str| Problem::Here(error(StatusCode::BAD_REQUEST, text));
    let mut given = fields(query.as_bytes()).ok_or_else(|| here("This sign-in link is broken. Go back to the app and try again."))?;
    let id = given.remove("client_id").unwrap_or_default();
    let client = client(&ctx.db, &id)
        .await
        .map_err(|_| Problem::Here(unavailable()))?
        .ok_or_else(|| here("Mint doesn’t know this app. It may have been deleted."))?;
    let redirect = match given.remove("redirect_uri") {
        Some(redirect) => redirect,
        None if client.redirects.len() == 1 => client.redirects[0].clone(),
        None => return Err(here("The app didn’t say where to send you back to.")),
    };
    if !redirect_known(&client.redirects, &redirect) {
        return Err(here("This app wants to send you to an address it didn’t register, so Mint stopped here."));
    }
    let state = given.remove("state").unwrap_or_default();
    let back = |code: &str, text: &str| Problem::Back(back_to(&redirect, &[("error", code), ("error_description", text), ("state", &state), ("iss", &ctx.origin)]));
    if given.get("response_type").map(String::as_str) != Some("code") {
        return Err(back("unsupported_response_type", "Use response_type=code."));
    }
    if given.get("prompt").is_some_and(|prompt| prompt.split(' ').any(|word| word == "none")) {
        return Err(back("interaction_required", "Mint always asks the member."));
    }
    let challenge = given.remove("code_challenge");
    match &challenge {
        Some(challenge) if given.get("code_challenge_method").map(String::as_str) != Some("S256") || challenge.len() != 43 => {
            return Err(back("invalid_request", "Use code_challenge_method=S256."));
        }
        None if client.secret.is_none() => return Err(back("invalid_request", "This app needs PKCE: send a code_challenge.")),
        _ => {}
    }
    let mut scopes = scopes(given.get("scope").map(String::as_str).unwrap_or_default());
    if scopes.is_empty() {
        if given.get("scope").is_some_and(|scope| !scope.trim().is_empty()) {
            return Err(back("invalid_scope", "Mint doesn’t know any of these scopes."));
        }
        // MCP clients often ask for nothing in particular.
        scopes = vec![READ.into(), WRITE.into()];
    }
    Ok(Asked { client, redirect, state, scopes, challenge, nonce: given.remove("nonce") })
}

async fn describe(State(ctx): State<Arc<Context>>, headers: HeaderMap, RawQuery(query): RawQuery) -> Response {
    let user = match tokens::member(&ctx, &headers).await {
        Ok(user) => user,
        Err(response) => return response,
    };
    let asked = match asked(&ctx, query.as_deref().unwrap_or_default()).await {
        Ok(asked) => asked,
        Err(Problem::Here(response)) => return response,
        Err(Problem::Back(redirect)) => return json_response(StatusCode::OK, json!({"redirect": redirect})),
    };
    let known: Result<Option<Vec<String>>, _> = sqlx::query_scalar("SELECT scopes FROM oauth_grants WHERE client_id=$1 AND user_id=$2")
        .bind(&asked.client.id).bind(user).fetch_optional(&ctx.db).await;
    let Ok(known) = known else { return unavailable() };
    let host = Url::parse(&asked.redirect).ok().and_then(|url| match url.scheme() {
        "https" => url.host_str().map(str::to_owned),
        "http" => Some("this computer".into()),
        _ => Some("the app on this device".into()),
    });
    json_response(StatusCode::OK, json!({
        "app": {"name": asked.client.name, "homepage": asked.client.homepage, "by": asked.client.owner},
        "scopes": SCOPES.iter().filter(|(id, _)| asked.scopes.iter().any(|scope| scope == id)).map(|(id, text)| json!({"id": id, "text": text})).collect::<Vec<_>>(),
        "returnsTo": host,
        "known": known.is_some_and(|known| asked.scopes.iter().all(|scope| known.contains(scope))),
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Answer {
    query: String,
    allow: bool,
}

async fn answer(State(ctx): State<Arc<Context>>, headers: HeaderMap, Json(body): Json<Answer>) -> Response {
    if !tokens::same_origin(&ctx, &headers) {
        return error(StatusCode::FORBIDDEN, "Request origin not allowed.");
    }
    let user = match tokens::member(&ctx, &headers).await {
        Ok(user) => user,
        Err(response) => return response,
    };
    // Everything is checked again: what the page showed is not what decides.
    let asked = match asked(&ctx, &body.query).await {
        Ok(asked) => asked,
        Err(Problem::Here(response)) => return response,
        Err(Problem::Back(redirect)) => return json_response(StatusCode::OK, json!({"redirect": redirect})),
    };
    if !body.allow {
        let redirect = back_to(&asked.redirect, &[("error", "access_denied"), ("state", &asked.state), ("iss", &ctx.origin)]);
        return json_response(StatusCode::OK, json!({"redirect": redirect}));
    }
    let code = random_hex(32);
    let saved = sqlx::query(
        "WITH g AS (INSERT INTO oauth_grants(client_id,user_id,scopes) VALUES ($1,$2,$3) \
           ON CONFLICT (client_id,user_id) DO UPDATE SET scopes=ARRAY(SELECT DISTINCT unnest(oauth_grants.scopes || excluded.scopes)) RETURNING id) \
         INSERT INTO oauth_codes(code_hash,grant_id,redirect_uri,scopes,challenge,nonce,expires_at) \
         SELECT $4,id,$5,$3,$6,$7,now()+make_interval(mins=>$8) FROM g",
    )
    .bind(&asked.client.id).bind(user).bind(&asked.scopes).bind(sha256_hex(&code)).bind(&asked.redirect)
    .bind(&asked.challenge).bind(&asked.nonce).bind(CODE_MINUTES)
    .execute(&ctx.db)
    .await;
    if saved.is_err() {
        return unavailable();
    }
    json_response(StatusCode::OK, json!({"redirect": back_to(&asked.redirect, &[("code", &code), ("state", &asked.state), ("iss", &ctx.origin)])}))
}

// ---- Tokens ----

fn same(one: &str, other: &str) -> bool {
    one.len() == other.len() && one.bytes().zip(other.bytes()).fold(0, |differs, (a, b)| differs | (a ^ b)) == 0
}

/// The app that is calling, after it proved who it is.
async fn caller(ctx: &Context, headers: &HeaderMap, form: &mut HashMap<String, String>) -> Result<Client, Response> {
    let wrong = || refuse(StatusCode::UNAUTHORIZED, "invalid_client", "Check the app’s client ID and secret.");
    let basic = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split_once(' '))
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("basic"))
        .and_then(|(_, value)| String::from_utf8(STANDARD.decode(value.trim()).ok()?).ok())
        .and_then(|pair| {
            let (id, secret) = pair.split_once(':')?;
            let plain = |text: &str| percent_encoding::percent_decode_str(text).decode_utf8().ok().map(|text| text.into_owned());
            Some((plain(id)?, plain(secret)?))
        });
    let (id, secret) = match basic {
        Some((id, secret)) => (id, Some(secret)),
        None => (form.remove("client_id").unwrap_or_default(), form.remove("client_secret")),
    };
    let client = client(&ctx.db, &id).await.map_err(down)?.ok_or_else(wrong)?;
    match (&client.secret, secret) {
        (Some(hash), Some(secret)) if same(hash, &sha256_hex(&secret)) => Ok(client),
        (None, _) => Ok(client),
        _ => Err(wrong()),
    }
}

struct Member {
    id: Uuid,
    name: String,
    email: String,
    role: String,
}

fn claims(member: &Member, scopes: &[String]) -> Value {
    let has = |scope: &str| scopes.iter().any(|given| given == scope);
    let mut claims = json!({"sub": member.id});
    if has("profile") {
        claims["name"] = json!(member.name);
        claims["preferred_username"] = json!(member.name);
    }
    if has("email") {
        claims["email"] = json!(member.email);
        // Mint never wrote to this address, so no app should link accounts by it alone.
        claims["email_verified"] = json!(false);
    }
    if has("groups") {
        claims["groups"] = json!([if member.role == "admin" { "admin" } else { "member" }]);
    }
    claims
}

async fn issue(ctx: &Context, client: &Client, grant: Uuid, member: &Member, scopes: &[String], nonce: Option<&str>) -> Result<Response, sqlx::Error> {
    let (access, refresh) = (format!("{ACCESS_PREFIX}{}", random_hex(32)), format!("{REFRESH_PREFIX}{}", random_hex(32)));
    sqlx::query("DELETE FROM oauth_tokens WHERE expires_at<now()").execute(&ctx.db).await?;
    sqlx::query("DELETE FROM oauth_codes WHERE expires_at<now()-interval '1 day'").execute(&ctx.db).await?;
    sqlx::query(
        "INSERT INTO oauth_tokens(token_hash,grant_id,refresh,scopes,expires_at) VALUES \
         ($1,$3,false,$4,now()+make_interval(secs=>$5)),($2,$3,true,$4,now()+make_interval(days=>$6))",
    )
    .bind(sha256_hex(&access)).bind(sha256_hex(&refresh)).bind(grant).bind(scopes).bind(ACCESS_SECONDS as f64).bind(REFRESH_DAYS)
    .execute(&ctx.db)
    .await?;
    let mut answer = json!({"access_token": access, "token_type": "Bearer", "expires_in": ACCESS_SECONDS, "refresh_token": refresh, "scope": scopes.join(" ")});
    if scopes.iter().any(|scope| scope == "openid") {
        let now = chrono::Utc::now().timestamp();
        let mut claims = claims(member, scopes);
        claims["iss"] = json!(ctx.origin);
        claims["aud"] = json!(client.id);
        claims["iat"] = json!(now);
        claims["exp"] = json!(now + ACCESS_SECONDS);
        if let Some(nonce) = nonce {
            claims["nonce"] = json!(nonce);
        }
        answer["id_token"] = json!(signed(ctx, &claims).await?);
    }
    Ok(open(json_response(StatusCode::OK, answer)))
}

async fn token(State(ctx): State<Arc<Context>>, headers: HeaderMap, body: Bytes) -> Response {
    let Some(mut form) = fields(&body) else {
        return refuse(StatusCode::BAD_REQUEST, "invalid_request", "Send each field once, as a form.");
    };
    let client = match caller(&ctx, &headers, &mut form).await {
        Ok(client) => client,
        Err(response) => return response,
    };
    let done = match form.get("grant_type").map(String::as_str) {
        Some("authorization_code") => exchange(&ctx, &client, &form).await,
        Some("refresh_token") => renew(&ctx, &client, &form).await,
        _ => return refuse(StatusCode::BAD_REQUEST, "unsupported_grant_type", "Use authorization_code or refresh_token."),
    };
    done.unwrap_or_else(down)
}

fn invalid_grant() -> Response {
    refuse(StatusCode::BAD_REQUEST, "invalid_grant", "This code or token is no longer valid. Ask the member to sign in again.")
}

/// Somebody used a code or refresh token a second time: whoever holds the others can't be trusted either.
async fn cut_off(db: &PgPool, grant: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM oauth_tokens WHERE grant_id=$1").bind(grant).execute(db).await.map(|_| ())
}

fn member_of(row: &sqlx::postgres::PgRow) -> Result<Member, sqlx::Error> {
    Ok(Member { id: row.try_get("user_id")?, name: row.try_get("name")?, email: row.try_get("email")?, role: row.try_get("role")? })
}

async fn exchange(ctx: &Context, client: &Client, form: &HashMap<String, String>) -> Result<Response, sqlx::Error> {
    let code = sha256_hex(form.get("code").map(String::as_str).unwrap_or_default());
    // Marked as used before anything else, so two requests can't both win.
    let row = sqlx::query(
        "UPDATE oauth_codes c SET used_at=now() FROM oauth_grants g JOIN users u ON u.id=g.user_id \
         WHERE c.code_hash=$1 AND c.used_at IS NULL AND g.id=c.grant_id AND g.client_id=$2 AND u.status='active' \
         RETURNING c.grant_id,c.redirect_uri,c.scopes,c.challenge,c.nonce,c.expires_at>now() AS fresh,g.user_id,u.name,u.email,u.role::text AS role",
    )
    .bind(&code).bind(&client.id).fetch_optional(&ctx.db).await?;
    let Some(row) = row else {
        let used: Option<Uuid> = sqlx::query_scalar("SELECT c.grant_id FROM oauth_codes c JOIN oauth_grants g ON g.id=c.grant_id WHERE c.code_hash=$1 AND g.client_id=$2 AND c.used_at IS NOT NULL")
            .bind(&code).bind(&client.id).fetch_optional(&ctx.db).await?;
        if let Some(grant) = used {
            cut_off(&ctx.db, grant).await?;
        }
        return Ok(invalid_grant());
    };
    let proven = match row.try_get::<Option<String>, _>("challenge")? {
        Some(challenge) => form.get("code_verifier").is_some_and(|verifier| same(&challenge, &URL_SAFE_NO_PAD.encode(Sha256::digest(verifier)))),
        None => true,
    };
    let redirect: String = row.try_get("redirect_uri")?;
    let returned = match form.get("redirect_uri") {
        Some(given) => *given == redirect,
        None => client.redirects.len() == 1,
    };
    if !row.try_get::<bool, _>("fresh")? || !proven || !returned {
        return Ok(invalid_grant());
    }
    let scopes: Vec<String> = row.try_get("scopes")?;
    issue(ctx, client, row.try_get("grant_id")?, &member_of(&row)?, &scopes, row.try_get::<Option<String>, _>("nonce")?.as_deref()).await
}

async fn renew(ctx: &Context, client: &Client, form: &HashMap<String, String>) -> Result<Response, sqlx::Error> {
    let token = sha256_hex(form.get("refresh_token").map(String::as_str).unwrap_or_default());
    let row = sqlx::query(
        "SELECT t.grant_id,t.scopes,t.used_at IS NOT NULL AND t.used_at<now()-make_interval(secs=>$3) AS reused, \
           g.user_id,u.name,u.email,u.role::text AS role \
         FROM oauth_tokens t JOIN oauth_grants g ON g.id=t.grant_id JOIN users u ON u.id=g.user_id \
         WHERE t.token_hash=$1 AND t.refresh AND t.expires_at>now() AND g.client_id=$2 AND u.status='active'",
    )
    .bind(&token).bind(&client.id).bind(f64::from(REFRESH_LEEWAY)).fetch_optional(&ctx.db).await?;
    let Some(row) = row else { return Ok(invalid_grant()) };
    let grant: Uuid = row.try_get("grant_id")?;
    if row.try_get::<bool, _>("reused")? {
        cut_off(&ctx.db, grant).await?;
        return Ok(invalid_grant());
    }
    sqlx::query("UPDATE oauth_tokens SET used_at=coalesce(used_at,now()) WHERE token_hash=$1").bind(&token).execute(&ctx.db).await?;
    let scopes: Vec<String> = row.try_get("scopes")?;
    issue(ctx, client, grant, &member_of(&row)?, &scopes, None).await
}

/// Either kind of token ends both. Unknown ones are answered the same way, as the standard asks.
async fn revoke(State(ctx): State<Arc<Context>>, headers: HeaderMap, body: Bytes) -> Response {
    let Some(mut form) = fields(&body) else {
        return refuse(StatusCode::BAD_REQUEST, "invalid_request", "Send each field once, as a form.");
    };
    let client = match caller(&ctx, &headers, &mut form).await {
        Ok(client) => client,
        Err(response) => return response,
    };
    let done = sqlx::query(
        "DELETE FROM oauth_tokens WHERE grant_id=(SELECT t.grant_id FROM oauth_tokens t JOIN oauth_grants g ON g.id=t.grant_id WHERE t.token_hash=$1 AND g.client_id=$2)",
    )
    .bind(sha256_hex(form.get("token").map(String::as_str).unwrap_or_default())).bind(&client.id).execute(&ctx.db).await;
    match done {
        Ok(_) => open(json_response(StatusCode::OK, json!({}))),
        Err(failure) => down(failure),
    }
}

pub struct Access {
    pub user_id: Uuid,
    pub name: String,
    pub email: String,
    pub role: String,
    pub scopes: Vec<String>,
}

pub async fn access(db: &PgPool, token: &str) -> Result<Option<Access>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT t.grant_id,t.scopes,g.user_id,u.name,u.email,u.role::text AS role \
         FROM oauth_tokens t JOIN oauth_grants g ON g.id=t.grant_id JOIN users u ON u.id=g.user_id \
         WHERE t.token_hash=$1 AND NOT t.refresh AND t.expires_at>now() AND u.status='active'",
    )
    .bind(sha256_hex(token)).fetch_optional(db).await?;
    let Some(row) = row else { return Ok(None) };
    sqlx::query("UPDATE oauth_grants SET last_used_at=now() WHERE id=$1 AND (last_used_at IS NULL OR last_used_at<now()-interval '1 minute')")
        .bind(row.try_get::<Uuid, _>("grant_id")?).execute(db).await?;
    let Member { id, name, email, role } = member_of(&row)?;
    Ok(Some(Access { user_id: id, name, email, role, scopes: row.try_get("scopes")? }))
}

async fn userinfo(State(ctx): State<Arc<Context>>, method: axum::http::Method, headers: HeaderMap) -> Response {
    if method == axum::http::Method::OPTIONS {
        return preflight().await;
    }
    let token = crate::bearer(&headers).unwrap_or_default();
    match access(&ctx.db, token).await {
        Ok(Some(found)) if found.scopes.iter().any(|scope| scope == "openid") => {
            let member = Member { id: found.user_id, name: found.name, email: found.email, role: found.role };
            open(json_response(StatusCode::OK, claims(&member, &found.scopes)))
        }
        Ok(_) => {
            let mut response = json_response(StatusCode::UNAUTHORIZED, json!({"error": "invalid_token"}));
            response.headers_mut().insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer error=\"invalid_token\""));
            open(response)
        }
        Err(failure) => down(failure),
    }
}

// ---- Apps ----

fn new_id() -> String {
    format!("mint-app-{}", random_hex(12))
}

fn secret() -> String {
    format!("mnts_{}", random_hex(32))
}

#[derive(Deserialize)]
pub struct Registration {
    #[serde(default)]
    client_name: String,
    #[serde(default)]
    client_uri: Option<String>,
    redirect_uris: Vec<String>,
    #[serde(default)]
    token_endpoint_auth_method: Option<String>,
}

/// Apps can introduce themselves, which MCP clients do. A member still has to agree to each one.
async fn register(State(ctx): State<Arc<Context>>, body: Bytes) -> Response {
    static RECENT: Mutex<Vec<Instant>> = Mutex::new(Vec::new());
    let Ok(body) = serde_json::from_slice::<Registration>(&body) else {
        return refuse(StatusCode::BAD_REQUEST, "invalid_client_metadata", "Send JSON with redirect_uris.");
    };
    if body.redirect_uris.is_empty() || body.redirect_uris.len() > 10 || !body.redirect_uris.iter().all(|address| redirect_allowed(address)) {
        return refuse(StatusCode::BAD_REQUEST, "invalid_redirect_uri", "Use https addresses, http on this computer, or the app’s own scheme.");
    }
    let Ok(homepage) = homepage(body.client_uri.as_deref()) else {
        return refuse(StatusCode::BAD_REQUEST, "invalid_client_metadata", "client_uri must be a web address.");
    };
    {
        let mut recent = RECENT.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        recent.retain(|at| at.elapsed() < Duration::from_secs(3600));
        if recent.len() >= REGISTRATIONS_PER_HOUR {
            return refuse(StatusCode::TOO_MANY_REQUESTS, "temporarily_unavailable", "Too many new apps. Try again later.");
        }
        recent.push(Instant::now());
    }
    let name: String = body.client_name.trim().chars().filter(|letter| !letter.is_control()).take(60).collect();
    let name = if name.is_empty() { "Unnamed app".to_owned() } else { name };
    let method = body.token_endpoint_auth_method.unwrap_or_else(|| "client_secret_basic".into());
    let (id, secret) = (new_id(), (method != "none").then(secret));
    // Apps nobody ever let in don't pile up.
    let tidy = sqlx::query("DELETE FROM oauth_clients c WHERE owner_id IS NULL AND created_at<now()-interval '1 day' AND NOT EXISTS (SELECT 1 FROM oauth_grants g WHERE g.client_id=c.id)");
    if let Err(failure) = tidy.execute(&ctx.db).await {
        return down(failure);
    }
    let saved = sqlx::query("INSERT INTO oauth_clients(id,name,homepage,redirect_uris,secret_hash) VALUES ($1,$2,$3,$4,$5)")
        .bind(&id).bind(&name).bind(&homepage).bind(&body.redirect_uris).bind(secret.as_deref().map(sha256_hex)).execute(&ctx.db).await;
    if let Err(failure) = saved {
        return down(failure);
    }
    let mut answer = json!({
        "client_id": id, "client_name": name, "redirect_uris": body.redirect_uris, "token_endpoint_auth_method": method,
        "grant_types": ["authorization_code", "refresh_token"], "response_types": ["code"], "client_id_issued_at": chrono::Utc::now().timestamp(),
    });
    if let Some(secret) = secret {
        answer["client_secret"] = json!(secret);
        answer["client_secret_expires_at"] = json!(0);
    }
    open(json_response(StatusCode::CREATED, answer))
}

async fn apps(State(ctx): State<Arc<Context>>, headers: HeaderMap) -> Response {
    let user = match tokens::member(&ctx, &headers).await {
        Ok(user) => user,
        Err(response) => return response,
    };
    let rows = sqlx::query(
        "SELECT c.id,c.name,c.homepage,c.redirect_uris,c.secret_hash IS NOT NULL AS secret,c.created_at, \
           (SELECT count(*) FROM oauth_grants g WHERE g.client_id=c.id) AS members FROM oauth_clients c WHERE c.owner_id=$1 ORDER BY c.created_at DESC",
    )
    .bind(user).fetch_all(&ctx.db).await;
    let Ok(rows) = rows else { return unavailable() };
    let apps: Vec<Value> = rows.iter().map(|row| json!({
        "id": row.get::<String, _>("id"), "name": row.get::<String, _>("name"), "homepage": row.get::<Option<String>, _>("homepage"),
        "redirectUris": row.get::<Vec<String>, _>("redirect_uris"), "secret": row.get::<bool, _>("secret"),
        "members": row.get::<i64, _>("members"), "createdAt": row.get::<chrono::DateTime<chrono::Utc>, _>("created_at"),
    })).collect();
    json_response(StatusCode::OK, json!({"apps": apps, "issuer": ctx.origin}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct AppForm {
    name: String,
    #[serde(default)]
    homepage: Option<String>,
    redirect_uris: Vec<String>,
    /// Whether it runs on a server, where a secret stays secret.
    #[serde(default)]
    secret: bool,
}

fn checked(form: &AppForm) -> Result<(String, Option<String>, Vec<String>), &'static str> {
    let name = form.name.trim();
    if name.is_empty() || name.chars().count() > 60 || name.chars().any(char::is_control) {
        return Err("Give the app a name of up to 60 characters.");
    }
    let homepage = homepage(form.homepage.as_deref()).map_err(|()| "The website has to start with https://.")?;
    let redirects: Vec<String> = form.redirect_uris.iter().map(|address| address.trim().to_owned()).filter(|address| !address.is_empty()).collect();
    if redirects.is_empty() || redirects.len() > 10 {
        return Err("Add between one and ten return addresses.");
    }
    if !redirects.iter().all(|address| redirect_allowed(address)) {
        return Err("Return addresses start with https://, with http://localhost for testing, or with your app’s own scheme such as com.example.app:/.");
    }
    Ok((name.to_owned(), homepage, redirects))
}

async fn change(ctx: &Context, headers: &HeaderMap) -> Result<Uuid, Response> {
    if !tokens::same_origin(ctx, headers) {
        return Err(error(StatusCode::FORBIDDEN, "Request origin not allowed."));
    }
    tokens::member(ctx, headers).await
}

async fn create_app(State(ctx): State<Arc<Context>>, headers: HeaderMap, Json(form): Json<AppForm>) -> Response {
    let user = match change(&ctx, &headers).await {
        Ok(user) => user,
        Err(response) => return response,
    };
    let (name, homepage, redirects) = match checked(&form) {
        Ok(ready) => ready,
        Err(text) => return error(StatusCode::BAD_REQUEST, text),
    };
    let (id, secret) = (new_id(), form.secret.then(secret));
    let saved = sqlx::query(
        "INSERT INTO oauth_clients(id,owner_id,name,homepage,redirect_uris,secret_hash) SELECT $1,$2,$3,$4,$5,$6 \
         WHERE (SELECT count(*) FROM oauth_clients WHERE owner_id=$2)<$7",
    )
    .bind(&id).bind(user).bind(&name).bind(&homepage).bind(&redirects).bind(secret.as_deref().map(sha256_hex)).bind(MAX_APPS)
    .execute(&ctx.db)
    .await;
    match saved {
        Ok(done) if done.rows_affected() == 1 => json_response(StatusCode::CREATED, json!({"id": id, "secret": secret})),
        Ok(_) => error(StatusCode::CONFLICT, "You have 20 apps. Delete one to make room."),
        Err(_) => unavailable(),
    }
}

async fn update_app(State(ctx): State<Arc<Context>>, headers: HeaderMap, Path(id): Path<String>, Json(form): Json<AppForm>) -> Response {
    let user = match change(&ctx, &headers).await {
        Ok(user) => user,
        Err(response) => return response,
    };
    let (name, homepage, redirects) = match checked(&form) {
        Ok(ready) => ready,
        Err(text) => return error(StatusCode::BAD_REQUEST, text),
    };
    settled(
        sqlx::query("UPDATE oauth_clients SET name=$3,homepage=$4,redirect_uris=$5 WHERE id=$1 AND owner_id=$2")
            .bind(id).bind(user).bind(name).bind(homepage).bind(redirects).execute(&ctx.db).await,
    )
}

fn settled(result: Result<sqlx::postgres::PgQueryResult, sqlx::Error>) -> Response {
    match result {
        Ok(done) if done.rows_affected() > 0 => json_response(StatusCode::OK, json!({"ok": true})),
        Ok(_) => error(StatusCode::NOT_FOUND, "That app is gone."),
        Err(_) => unavailable(),
    }
}

async fn delete_app(State(ctx): State<Arc<Context>>, headers: HeaderMap, Path(id): Path<String>) -> Response {
    match change(&ctx, &headers).await {
        Ok(user) => settled(sqlx::query("DELETE FROM oauth_clients WHERE id=$1 AND owner_id=$2").bind(id).bind(user).execute(&ctx.db).await),
        Err(response) => response,
    }
}

async fn new_secret(State(ctx): State<Arc<Context>>, headers: HeaderMap, Path(id): Path<String>) -> Response {
    let user = match change(&ctx, &headers).await {
        Ok(user) => user,
        Err(response) => return response,
    };
    let secret = secret();
    let done = sqlx::query("UPDATE oauth_clients SET secret_hash=$3 WHERE id=$1 AND owner_id=$2 AND secret_hash IS NOT NULL")
        .bind(id).bind(user).bind(sha256_hex(&secret)).execute(&ctx.db).await;
    match done {
        Ok(done) if done.rows_affected() == 1 => json_response(StatusCode::OK, json!({"secret": secret})),
        Ok(_) => error(StatusCode::NOT_FOUND, "That app has no secret."),
        Err(_) => unavailable(),
    }
}

async fn connections(State(ctx): State<Arc<Context>>, headers: HeaderMap) -> Response {
    let user = match tokens::member(&ctx, &headers).await {
        Ok(user) => user,
        Err(response) => return response,
    };
    let rows = sqlx::query(
        "SELECT g.id,c.name,c.homepage,g.scopes,g.created_at,g.last_used_at FROM oauth_grants g JOIN oauth_clients c ON c.id=g.client_id \
         WHERE g.user_id=$1 ORDER BY g.created_at DESC",
    )
    .bind(user).fetch_all(&ctx.db).await;
    let Ok(rows) = rows else { return unavailable() };
    let list: Vec<Value> = rows.iter().map(|row| {
        let given: Vec<String> = row.get("scopes");
        json!({
            "id": row.get::<Uuid, _>("id"), "name": row.get::<String, _>("name"), "homepage": row.get::<Option<String>, _>("homepage"),
            "can": SCOPES.iter().filter(|(id, _)| given.iter().any(|scope| scope == id)).map(|(_, text)| *text).collect::<Vec<_>>(),
            "createdAt": row.get::<chrono::DateTime<chrono::Utc>, _>("created_at"),
            "lastUsedAt": row.get::<Option<chrono::DateTime<chrono::Utc>>, _>("last_used_at"),
        })
    }).collect();
    json_response(StatusCode::OK, json!({"connections": list}))
}

async fn disconnect(State(ctx): State<Arc<Context>>, headers: HeaderMap, Path(id): Path<Uuid>) -> Response {
    match change(&ctx, &headers).await {
        Ok(user) => settled(sqlx::query("DELETE FROM oauth_grants WHERE id=$1 AND user_id=$2").bind(id).bind(user).execute(&ctx.db).await),
        Err(response) => response,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn return_addresses_are_safe_and_exact() {
        for fine in ["https://app.example/back", "http://localhost:3000/cb", "http://127.0.0.1/cb", "com.example.app:/done"] {
            assert!(redirect_allowed(fine), "{fine}");
        }
        for bad in ["javascript:alert(1)", "data:text/html,x", "http://app.example/back", "https://app.example/#x", "https://me@app.example/", "file:///etc/passwd", "app.example", ""] {
            assert!(!redirect_allowed(bad), "{bad}");
        }
        let known = vec!["https://app.example/back".to_owned(), "http://127.0.0.1/cb".to_owned()];
        assert!(redirect_known(&known, "https://app.example/back"));
        assert!(redirect_known(&known, "http://127.0.0.1:51234/cb"));
        for other in ["https://app.example/back/", "https://app.example/back?x=1", "https://app.example:444/back", "https://evil.example/back", "http://127.0.0.1:1/other", "http://evil.example/cb"] {
            assert!(!redirect_known(&known, other), "{other}");
        }
    }

    #[test]
    fn scopes_are_only_the_known_ones() {
        assert_eq!(scopes("admin openid  library.write openid"), ["openid", "library.read", "library.write"]);
        assert!(scopes("admin *").is_empty());
        assert!(fields(b"a=1&a=2").is_none());
        assert_eq!(back_to("https://a.example/b?c=d", &[("code", "x&y"), ("state", "")]), "https://a.example/b?c=d&code=x%26y");
    }
}
