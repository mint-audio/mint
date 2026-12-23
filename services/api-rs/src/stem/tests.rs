//! The whole way through a made-up Stem that can also lie, over HTTP, a database and a Redis of its own.
use super::*;
use crate::{
    analysis_read::tests::{isolated_database, serve, state as fixture, uuid},
    browser_accounts::tests::redis_fixture,
};
use anyhow::{ensure, Context, Result};
use rsa::{pkcs1v15::SigningKey, signature::{SignatureEncoding, Signer}, traits::PublicKeyParts, RsaPrivateKey};
use std::sync::Mutex;

const ORIGIN: &str = "https://allowed.example";
const SETTINGS: &str = "/app/settings?section=account";

#[test]
fn it_is_all_three_settings_or_none() {
    let read = |given: [&str; 3]| {
        Settings::read(|name| {
            let at = ["MINT_STEM_ISSUER", "MINT_STEM_CLIENT_ID", "MINT_STEM_CLIENT_SECRET"].iter().position(|one| *one == name)?;
            Some(given[at].to_owned())
        })
    };
    assert!(read(["", "", " "]).unwrap().is_none());
    for good in ["https://stem.example", "http://localhost:9", "http://127.0.0.1:9", "http://[::1]:9"] {
        assert_eq!(read([good, "mint", "quiet"]).unwrap().unwrap().issuer, good);
    }
    let error = read(["https://stem.example", "", "quiet"]).unwrap_err().to_string();
    assert!(error.starts_with("MINT_STEM_CLIENT_ID is missing") && !error.contains("quiet"), "{error}");
    for bad in ["http://stem.example", "stem.example", "https://a:b@stem.example", "https://stem.example/?a", "ftp://localhost"] {
        assert!(read([bad, "mint", "quiet"]).is_err(), "{bad}");
    }
}

#[test]
fn it_goes_on_only_to_pages_for_members() {
    for good in ["/app", "/app/search?q=a%20b#c", SETTINGS, "/oauth/authorize?client_id=x"] {
        assert_eq!(local(good), good);
    }
    for bad in ["", "/", "/login", "https://evil.example", "//evil.example", "/\\evil.example", "/\t/evil.example", "javascript:alert(1)", "/app/../oauth/revoke", "/application"] {
        assert_eq!(local(bad), "/app", "{bad}");
    }
}

#[test]
fn a_neighbour_s_cookies_neither_pass_for_ours_nor_hide_them() {
    let value = "a".repeat(43);
    let read = |lines: &[&[u8]]| {
        let mut headers = HeaderMap::new();
        for line in lines {
            headers.append(header::COOKIE, HeaderValue::from_bytes(line).unwrap());
        }
        read_cookie(&headers, "__Host-x")
    };
    let ours = format!("__Host-x={value}");
    assert_eq!(read(&[b"\xff=\xfe; other", ours.as_bytes()]), Some(value.clone()));
    assert_eq!(read(&[format!("\u{a0}{ours}").as_bytes()]), None);
    assert_eq!(read(&[ours.as_bytes(), ours.as_bytes()]), None);
    assert_eq!(read(&[b"__Host-x=short"]), None);
}

/// What the made-up Stem says next.
struct Says {
    /// Changes the claims of the next ID token.
    claims: Value,
    /// By refresh token: the roles now. Unknown ones are over.
    refresh: HashMap<String, Value>,
    /// What came with the last code.
    form: HashMap<String, String>,
    away: bool,
    count: u32,
}

struct Issuer {
    url: String,
    key: SigningKey<Sha256>,
    says: Mutex<Says>,
}

impl Issuer {
    fn sign(&self, kind: &str, claims: &Value) -> String {
        let part = |value: &Value| URL_SAFE_NO_PAD.encode(value.to_string());
        let signed = format!("{}.{}", part(&json!({"alg": "RS256", "typ": kind, "kid": "k1"})), part(claims));
        let signature = self.key.sign(signed.as_bytes()).to_bytes();
        format!("{signed}.{}", URL_SAFE_NO_PAD.encode(signature))
    }
    fn claims(&self, more: &Value) -> Value {
        let mut claims = json!({"iss": self.url, "aud": "mint", "azp": "mint", "iat": now(), "exp": now() + 300});
        for (name, value) in more.as_object().into_iter().flatten() {
            claims[name] = value.clone();
        }
        claims
    }
    fn logout(&self, more: Value) -> String {
        let mut claims = self.claims(&json!({"jti": Uuid::new_v4(), "events": {"http://schemas.openid.net/event/backchannel-logout": {}}}));
        for (name, value) in more.as_object().into_iter().flatten() {
            claims[name] = value.clone();
        }
        self.sign("logout+jwt", &claims)
    }
    fn next(&self, claims: Value) {
        self.says.lock().unwrap().claims = claims;
    }
    async fn start() -> Result<Arc<Self>> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let key = RsaPrivateKey::new(&mut rsa::rand_core::OsRng, 2048)?;
        let says = Says { claims: json!({}), refresh: HashMap::new(), form: HashMap::new(), away: false, count: 0 };
        let this = Arc::new(Self { url: format!("http://{}", listener.local_addr()?), key: SigningKey::new(key), says: Mutex::new(says) });
        let about = |AxumState(this): AxumState<Arc<Issuer>>| async move {
            let at = |path: &str| format!("{}{path}", this.url);
            Json(json!({"issuer": this.url, "authorization_endpoint": at("/oauth/authorize"), "token_endpoint": at("/oauth/token"), "jwks_uri": at("/oauth/jwks"), "authorization_response_iss_parameter_supported": true}))
        };
        let keys = |AxumState(this): AxumState<Arc<Issuer>>| async move {
            let key: &RsaPrivateKey = this.key.as_ref();
            Json(json!({"keys": [{"kty": "RSA", "alg": "RS256", "use": "sig", "kid": "k1", "n": URL_SAFE_NO_PAD.encode(key.n().to_bytes_be()), "e": URL_SAFE_NO_PAD.encode(key.e().to_bytes_be())}]}))
        };
        let app = Router::new().route("/.well-known/openid-configuration", get(about)).route("/oauth/jwks", get(keys)).route("/oauth/token", post(Self::token)).with_state(this.clone());
        tokio::spawn(async move { axum::serve(listener, app).await });
        Ok(this)
    }
    async fn token(AxumState(this): AxumState<Arc<Issuer>>, headers: HeaderMap, Form(form): Form<HashMap<String, String>>) -> (StatusCode, Json<Value>) {
        let mut says = this.says.lock().unwrap();
        if says.away {
            return (StatusCode::BAD_GATEWAY, Json(Value::Null));
        }
        // mint:a/secret, encoded as RFC 6749 wants it.
        if headers.get("authorization").is_none_or(|given| given != "Basic bWludDphJTJGc2VjcmV0") {
            return (StatusCode::UNAUTHORIZED, Json(json!({"error": "invalid_client"})));
        }
        let more = if form["grant_type"] == "refresh_token" {
            match says.refresh.remove(&form["refresh_token"]) {
                Some(groups) => json!({"sub": says.claims["sub"], "groups": groups}),
                None => return (StatusCode::BAD_REQUEST, Json(json!({"error": "invalid_grant"}))),
            }
        } else {
            says.claims.clone()
        };
        says.count += 1;
        let refresh = format!("refresh-{}", says.count);
        let groups = more["groups"].clone();
        says.refresh.insert(refresh.clone(), groups);
        says.form = form;
        (StatusCode::OK, Json(json!({"access_token": "access", "id_token": this.sign("JWT", &this.claims(&more)), "refresh_token": refresh})))
    }
}

struct Browser {
    web: reqwest::Client,
    port: u16,
    cookies: HashMap<String, String>,
}

struct Said {
    status: u16,
    to: String,
    body: Value,
}

impl Browser {
    fn new(port: u16) -> Self {
        Self { web: reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).build().unwrap(), port, cookies: HashMap::new() }
    }
    fn signed_in(port: u16, who: &str) -> Self {
        let mut browser = Self::new(port);
        browser.cookies.insert("mint_session".into(), who.into());
        browser
    }
    async fn send(&mut self, method: Method, path: &str, body: Option<Value>) -> Result<Said> {
        let cookies: Vec<String> = self.cookies.iter().map(|(name, value)| format!("{name}={value}")).collect();
        let mut request = self.web.request(method, format!("http://127.0.0.1:{}{path}", self.port)).header("host", "allowed.example").header("cookie", cookies.join("; "));
        if let Some(body) = body {
            request = request.header("origin", ORIGIN).header("content-type", "application/json").body(body.to_string());
        }
        let answer = request.send().await?;
        for line in answer.headers().get_all("set-cookie") {
            let line = line.to_str()?;
            ensure!(line.contains("; Path=/; HttpOnly; SameSite=Lax; Secure") && !line.contains("Domain"), "{line}");
            let (name, value) = line.split(';').next().and_then(|pair| pair.split_once('=')).context("a cookie")?;
            ensure!(name == "mint_session" || name.starts_with("__Host-mint_stem"), "{line}");
            match value {
                "" => self.cookies.remove(name),
                value => self.cookies.insert(name.into(), value.into()),
            };
        }
        let to = answer.headers().get("location").map_or("", |to| to.to_str().unwrap_or_default()).to_owned();
        Ok(Said { status: answer.status().as_u16(), to, body: serde_json::from_slice(&answer.bytes().await?).unwrap_or_default() })
    }
    async fn get(&mut self, path: &str) -> Result<Said> {
        self.send(Method::GET, path, None).await
    }
    async fn post(&mut self, path: &str, body: Value) -> Result<Said> {
        self.send(Method::POST, path, Some(body)).await
    }
    /// Comes back from Stem's page with a code, as whoever `next` says. Where that leads.
    async fn back(&mut self, stem: &Issuer, away: &str) -> Result<String> {
        let query: HashMap<String, String> = url::Url::parse(away)?.query_pairs().into_owned().collect();
        ensure!(away.starts_with(&format!("{}/oauth/authorize?", stem.url)) && query["redirect_uri"] == format!("{ORIGIN}{BACK}") && query["code_challenge_method"] == "S256", "{away}");
        {
            let mut says = stem.says.lock().unwrap();
            if says.claims["nonce"].is_null() {
                says.claims["nonce"] = query["nonce"].clone().into();
            }
        }
        let said = self.get(&format!("{BACK}?code=c&state={}&iss={}", query["state"], stem.url)).await?;
        ensure!(said.status == 303, "{}", said.status);
        Ok(said.to)
    }
    async fn through(&mut self, stem: &Issuer, who: Value, to: &str) -> Result<String> {
        stem.next(who);
        let away = self.get(&format!("/api/auth/stem/sign-in?to={}", percent_encoding::utf8_percent_encode(to, percent_encoding::NON_ALPHANUMERIC))).await?.to;
        self.back(stem, &away).await
    }
    async fn me(&mut self) -> Result<Value> {
        Ok(self.get("/api/browser-auth/session").await?.body["user"].clone())
    }
    async fn stem(&mut self) -> Result<Value> {
        Ok(self.get("/api/auth/stem").await?.body)
    }
}

fn person(sub: &str, sid: &str, roles: &[&str]) -> Value {
    json!({"sub": sub, "sid": sid, "name": format!("{sub} Example"), "email": format!("{sub}@example.test"), "groups": roles, "auth_time": now() - 60})
}

struct World {
    db: PgPool,
    state: State,
    stem: Arc<Issuer>,
    port: u16,
    _held: Box<dyn std::any::Any + Send>,
}

const PASSWORD: &str = "correct horse battery";

/// `ada` is a member and `root` an administrator; both have a password and a session of their own.
async fn world() -> Result<World> {
    let (scratch, postgres, db) = isolated_database().await?;
    let (redis_process, redis, _) = redis_fixture().await?;
    use argon2::password_hash::{PasswordHasher, SaltString};
    let phc = Argon2::default().hash_password(PASSWORD.as_bytes(), &SaltString::encode_b64(b"stem-test-salt").unwrap()).unwrap().to_string();
    for (n, name, role) in [(1u128, "ada", "user"), (2, "root", "admin")] {
        sqlx::query("INSERT INTO users(id,email,name,password_hash,status,role) VALUES($1,$2,$3,$4,'active',$5::role)")
            .bind(uuid(n)).bind(format!("{name}@example.test")).bind(name).bind(&phc).bind(role).execute(&db).await?;
        sqlx::query("INSERT INTO sessions(id,user_id,expires_at) VALUES($1,$2,now()+interval '1 hour')").bind(hash(name)).bind(uuid(n)).execute(&db).await?;
    }
    let stem = Issuer::start().await?;
    let mut state = fixture(db.clone(), &scratch.0);
    (state.redis, state.browser_auth, state.dummy_hash) = (redis, true, Arc::new(phc));
    state.password_slots = Arc::new(Semaphore::new(4));
    state.stem = Some(Arc::new(Stem::new(Settings { issuer: stem.url.clone(), client_id: "mint".into(), secret: "a/secret".into() }, [7; 32])?));
    let (server, port) = serve(state.clone()).await?;
    Ok(World { db, state, stem, port, _held: Box::new((scratch, postgres, redis_process, server)) })
}

impl World {
    async fn says(&self, token: &str) -> Result<u16> {
        let answer = reqwest::Client::new().post(format!("http://127.0.0.1:{}/api/auth/stem/logout", self.port)).form(&[("logout_token", token)]).send().await?;
        Ok(answer.status().as_u16())
    }
    /// Only so many may ask to join in an hour.
    async fn an_hour_later(&self) -> Result<()> {
        let mut connection = self.state.redis.get_multiplexed_async_connection().await?;
        let keys: Vec<String> = redis::cmd("KEYS").arg("*request:ip:*").query_async(&mut connection).await?;
        ensure!(redis::cmd("DEL").arg(keys).query_async::<i64>(&mut connection).await? == 1);
        Ok(())
    }
    async fn role(&self, n: u128) -> Result<(String, bool)> {
        Ok(sqlx::query_as("SELECT role::text,stem_admin FROM users WHERE id=$1").bind(uuid(n)).fetch_one(&self.db).await?)
    }
}

#[tokio::test]
#[ignore = "requires a task-owned Redis binary"]
async fn an_account_is_found_by_sub_and_connected_by_its_password() -> Result<()> {
    let world = world().await?;
    let stem = &world.stem;
    let mut browser = Browser::new(world.port);

    // Somebody at Stem with Ada's email doesn't get into her account, but is asked.
    ensure!(browser.through(stem, person("ada", "s1", &[]), "/app/search?q=a").await? == "/login?next=%2Fapp%2Fsearch%3Fq%3Da");
    ensure!(browser.me().await?.is_null() && browser.stem().await?["waiting"] == json!({"name": "ada Example", "email": "ada@example.test", "open": false, "asked": false}));
    ensure!(browser.post("/api/auth/stem/join", json!({})).await?.status == 409);
    ensure!(browser.post("/api/auth/stem/link", json!({"email": "ada@example.test", "password": "wrong"})).await?.status == 401);
    ensure!(browser.post("/api/auth/stem/link", json!({"email": "ada@example.test", "password": PASSWORD})).await?.status == 200);
    ensure!(browser.me().await?["id"] == json!(uuid(1)) && browser.stem().await?["waiting"].is_null());
    ensure!(!browser.cookies.keys().any(|name| name.contains("stem")), "nothing is left behind");

    // From now on they come right in, whatever their email is.
    let mut other = Browser::new(world.port);
    let mut changed = person("ada", "s2", &[]);
    changed["email"] = "somebody@else.test".into();
    ensure!(other.through(stem, changed, "https://evil.example").await? == "/app" && other.me().await?["email"] == "ada@example.test");
    ensure!(stem.says.lock().unwrap().form["code_verifier"].len() == 43);

    // An answer that isn't right signs nobody in.
    for (name, value) in [("aud", json!("cherry")), ("iss", json!("https://evil.example")), ("nonce", json!("another")), ("exp", json!(now() - 60)), ("azp", json!("cherry")), ("at_hash", json!("x"))] {
        let mut lie = person("ada", "s3", &[]);
        lie[name] = value;
        let mut victim = Browser::new(world.port);
        ensure!(victim.through(stem, lie, "/app").await? == "/login?stem=failed&next=%2Fapp" && victim.cookies.is_empty(), "{name}");
    }
    // Nor does an address that somebody else has, one that was used, or one that was changed.
    stem.next(person("ada", "s3", &[]));
    let away = browser.get("/api/auth/stem/sign-in").await?.to;
    ensure!(Browser::new(world.port).back(stem, &away).await? == "/login?stem=again&next=%2Fapp");
    let query: HashMap<String, String> = url::Url::parse(&away)?.query_pairs().into_owned().collect();
    let state = &query["state"];
    ensure!(browser.clone_cookies().get(&format!("{BACK}?code=c&state={state}")).await?.to.contains("stem=failed"), "without iss");
    ensure!(browser.back(stem, &away).await?.contains("stem=again"), "the way was used");
    let away = browser.get("/api/auth/stem/sign-in").await?.to;
    let state = url::Url::parse(&away)?.query_pairs().find(|(name, _)| name == "state").context("state")?.1.into_owned();
    ensure!(browser.get(&format!("{BACK}?error=access_denied&state={state}&iss={}", stem.url)).await?.to == "/login?stem=denied&next=%2Fapp");
    // Asked for at another address than the public one, it goes there first, and once.
    let answer = browser.web.get(format!("http://127.0.0.1:{}/api/auth/stem/sign-in?to=/app/x", world.port)).send().await?;
    ensure!(answer.headers()["location"] == "https://allowed.example/api/auth/stem/sign-in?to=%2Fapp%2Fx&here=1");

    // The person at Stem has an account already, so nobody else gets them; and one account has one person.
    let mut root = Browser::signed_in(world.port, "root");
    let start = |password: &str| json!({"current": password});
    ensure!(root.post("/api/auth/stem/connect", start("wrong")).await?.status == 400);
    let away = root.post("/api/auth/stem/connect", start(PASSWORD)).await?.body["to"].as_str().context("to")?.to_owned();
    stem.next(person("ada", "s4", &[]));
    ensure!(root.back(stem, &away).await? == format!("{SETTINGS}&stem=taken"));
    let away = root.post("/api/auth/stem/connect", start(PASSWORD)).await?.body["to"].as_str().context("to")?.to_owned();
    stem.next(person("root", "s5", &[]));
    ensure!(root.back(stem, &away).await? == SETTINGS && root.stem().await?["me"]["linked"] == true);
    let away = root.post("/api/auth/stem/connect", start(PASSWORD)).await?.body["to"].as_str().context("to")?.to_owned();
    stem.next(person("another", "s6", &[]));
    ensure!(root.back(stem, &away).await? == format!("{SETTINGS}&stem=linked"));
    ensure!(world.role(2).await? == ("admin".into(), false), "a role that Stem didn't give stays");

    // Disconnected, they are strangers again, and the password works as before.
    ensure!(root.post("/api/auth/stem/disconnect", json!({})).await?.status == 200 && root.stem().await?["me"]["linked"] == false);
    ensure!(Browser::new(world.port).through(stem, person("root", "s7", &[]), "/app").await? == "/login?next=%2Fapp");
    ensure!(Browser::new(world.port).post("/api/browser-auth/login", json!({"email": "root@example.test", "password": PASSWORD})).await?.status == 200);

    // Another website can't do any of this for them.
    for path in ["link", "join", "forget", "connect", "disconnect"] {
        let answer = root.web.post(format!("http://127.0.0.1:{}/api/auth/stem/{path}", world.port)).header("origin", "https://evil.example").header("cookie", "mint_session=root").header("content-type", "application/json").body("{}").send().await?;
        ensure!(answer.status() == 403, "{path}");
    }
    Ok(())
}

impl Browser {
    fn clone_cookies(&self) -> Self {
        Self { web: self.web.clone(), port: self.port, cookies: self.cookies.clone() }
    }
}

#[tokio::test]
#[ignore = "requires a task-owned Redis binary"]
async fn somebody_new_comes_in_as_the_server_s_rule_says() -> Result<()> {
    let world = world().await?;
    let stem = &world.stem;
    let status = |sub: &'static str| {
        let db = world.db.clone();
        async move { sqlx::query_scalar::<_, String>("SELECT status::text FROM users WHERE stem_sub=$1").bind(sub).fetch_optional(&db).await }
    };

    // Off at first: they ask, and an administrator decides. Stem's role alone doesn't let them in.
    let mut ben = Browser::new(world.port);
    ben.through(stem, person("ben", "b1", &["admin"]), "/app").await?;
    ensure!(ben.post("/api/auth/stem/join", json!({"note": "Hello"})).await?.body["joined"] == false && ben.me().await?.is_null());
    ensure!(status("ben").await?.as_deref() == Some("pending"));
    ensure!(ben.through(stem, person("ben", "b1", &["admin"]), "/app").await? == "/login?stem=waits&next=%2Fapp" && ben.stem().await?["waiting"]["asked"] == true);
    // Let in meanwhile, they aren't somebody unknown any more.
    sqlx::query("UPDATE users SET status='active' WHERE stem_sub='ben'").execute(&world.db).await?;
    ensure!(ben.stem().await?["waiting"].is_null());
    sqlx::query("UPDATE users SET status='pending' WHERE stem_sub='ben'").execute(&world.db).await?;

    // An invite lets them in after all, once.
    let mut root = Browser::signed_in(world.port, "root");
    let invite = root.post("/api/admin/invites", json!({})).await?.body["invite"].as_str().context("invite")?.to_owned();
    ensure!(ben.post("/api/auth/stem/join", json!({"invite": "x"})).await?.status == 410);
    let said = ben.post("/api/auth/stem/join", json!({"invite": invite})).await?;
    ensure!(said.body["joined"] == true, "{}", said.body);
    ensure!(ben.me().await?["role"] == "admin" && status("ben").await?.as_deref() == Some("active"));
    let mut cleo = Browser::new(world.port);
    cleo.through(stem, person("cleo", "c1", &[]), "/app").await?;
    ensure!(cleo.post("/api/auth/stem/join", json!({"invite": invite})).await?.status == 410);
    // Asking under a taken address changes nothing about that account.
    let mut thief = person("thief", "t1", &[]);
    thief["email"] = "Ada@example.test".into();
    let mut other = Browser::new(world.port);
    other.through(stem, thief, "/app").await?;
    ensure!(other.post("/api/auth/stem/join", json!({})).await?.status == 409 && status("thief").await?.is_none());
    ensure!(other.post("/api/auth/stem/forget", json!({})).await?.status == 200 && other.stem().await?["waiting"].is_null());

    world.an_hour_later().await?;

    // Once an administrator says so, they come right in.
    ensure!(Browser::signed_in(world.port, "ada").post("/api/admin/stem", json!({"join": true})).await?.status == 403);
    ensure!(root.stem().await?["join"] == false && root.post("/api/admin/stem", json!({"join": true})).await?.status == 200 && root.stem().await?["join"] == true);
    ensure!(cleo.stem().await?["waiting"]["open"] == true && cleo.post("/api/auth/stem/join", json!({})).await?.body["joined"] == true);

    // Without a password nobody signs in with one, and nobody locks themselves out.
    let mut guess = Browser::new(world.port);
    ensure!(guess.post("/api/browser-auth/login", json!({"email": "cleo@example.test", "password": PASSWORD})).await?.status == 401);
    ensure!(cleo.stem().await?["me"]["password"] == false && cleo.post("/api/auth/stem/disconnect", json!({})).await?.status == 409);
    // They choose one after Stem said just now that it's them.
    let choose = json!({"current": "", "password": "a new password", "confirm": "a new password"});
    sqlx::query("UPDATE sessions SET stem_proved_at=now()-interval '1 hour'").execute(&world.db).await?;
    let said = cleo.post("/api/browser-auth/password", choose.clone()).await?;
    ensure!(said.status == 403 && said.body["confirm"] == true);
    ensure!(cleo.post("/api/browser-auth/delete-account", json!({"current": ""})).await?.status == 403);
    let confirm = "/api/auth/stem/sign-in?confirm=1&to=%2Fapp%2Fsettings%3Fsection%3Daccount";
    for (who, old, ends) in [("ben", 60, "other"), ("cleo", 3600, "failed")] {
        let mut proof = person(who, "c1", &[]);
        proof["auth_time"] = (now() - old).into();
        stem.next(proof);
        let away = cleo.get(confirm).await?.to;
        ensure!(away.contains("max_age=300") && cleo.back(stem, &away).await? == format!("{SETTINGS}&stem={ends}"), "{who}");
    }
    stem.next(person("cleo", "c1", &[]));
    let away = cleo.get(confirm).await?.to;
    ensure!(cleo.back(stem, &away).await? == SETTINGS);
    ensure!(cleo.post("/api/browser-auth/password", choose).await?.status == 200);
    ensure!(guess.post("/api/browser-auth/login", json!({"email": "cleo@example.test", "password": "a new password"})).await?.status == 200);
    ensure!(cleo.post("/api/auth/stem/disconnect", json!({})).await?.status == 200);

    // An invite for a password account that takes over a request forgets who asked through Stem.
    root.post("/api/admin/stem", json!({"join": false})).await?;
    let mut dan = Browser::new(world.port);
    dan.through(stem, person("dan", "d1", &[]), "/app").await?;
    world.an_hour_later().await?;
    ensure!(dan.post("/api/auth/stem/join", json!({})).await?.body["joined"] == false);
    let invite = root.post("/api/admin/invites", json!({})).await?.body["invite"].clone();
    let said = guess.post("/api/browser-auth/request-access", json!({"name": "Dan", "email": "dan@example.test", "password": PASSWORD, "confirm": PASSWORD, "note": "", "website": "", "invite": invite})).await?;
    ensure!(said.status == 200 && status("dan").await?.is_none(), "{}", said.body);
    Ok(())
}

#[tokio::test]
#[ignore = "requires a task-owned Redis binary"]
async fn stem_ends_sessions_and_gives_and_takes_the_role() -> Result<()> {
    let world = world().await?;
    let stem = &world.stem;
    sqlx::query("UPDATE users SET stem_issuer=$1,stem_sub=name").bind(&stem.url).execute(&world.db).await?;
    let (mut here, mut there) = (Browser::new(world.port), Browser::new(world.port));
    here.through(stem, person("ada", "s1", &["admin", "listener"]), "/app").await?;
    ensure!(here.me().await?["role"] == "admin" && world.role(1).await? == ("admin".into(), true));
    there.through(stem, person("ada", "s2", &["admin"]), "/app").await?;
    let kept: Vec<String> = sqlx::query_scalar("SELECT token FROM stem_refresh").fetch_all(&world.db).await?;
    ensure!(kept.len() == 2 && !kept.iter().any(|token| token.contains("refresh")), "sealed");

    // Tokens that aren't for this end nothing.
    for (more, kind) in [(json!({"sid": "s1", "aud": "cherry"}), "logout+jwt"), (json!({"sid": "s1", "nonce": "n"}), "logout+jwt"), (json!({"sid": "s1", "events": {}}), "logout+jwt"), (json!({}), "logout+jwt"), (json!({"sid": "s1", "iat": now() - 900}), "logout+jwt"), (json!({"sid": "s1"}), "JWT")] {
        let token = match kind {
            "JWT" => stem.sign(kind, &stem.claims(&more)),
            _ => stem.logout(more.clone()),
        };
        ensure!(world.says(&token).await? == 400, "{more}");
    }
    ensure!(!here.me().await?.is_null());
    // One session there ends one here, and a token works once.
    let token = stem.logout(json!({"sid": "s1", "sub": "ada"}));
    ensure!(world.says(&token).await? == 200 && here.me().await?.is_null() && !there.me().await?.is_null() && world.says(&token).await? == 400);
    // Somebody who was on their way with that session doesn't arrive.
    ensure!(here.through(stem, person("ada", "s1", &[]), "/app").await?.contains("stem=again") && here.me().await?.is_null());

    // Roles are asked for again after a while. A Stem that is away changes nothing.
    let due = || sqlx::query("UPDATE users SET stem_asked_at=now()-interval '6 minutes'").execute(&world.db);
    there.through(stem, person("ada", "s2", &["admin"]), "/app").await?;
    due().await?;
    stem.says.lock().unwrap().away = true;
    ask_again(&world.state).await?;
    ensure!(world.role(1).await? == ("admin".into(), true) && !there.me().await?.is_null());
    stem.says.lock().unwrap().away = false;
    ask_again(&world.state).await?;
    ensure!(world.role(1).await? == ("admin".into(), true));
    for groups in stem.says.lock().unwrap().refresh.values_mut() {
        *groups = json!(["listener"]);
    }
    ask_again(&world.state).await?;
    ensure!(world.role(1).await? == ("admin".into(), true), "asked a moment ago");
    due().await?;
    ask_again(&world.state).await?;
    ensure!(world.role(1).await? == ("user".into(), false) && there.me().await?["role"] == "user");
    // The last administrator stays one, and one by Mint's own word too.
    there.through(stem, person("ada", "s2", &["admin"]), "/app").await?;
    sqlx::query("UPDATE users SET role='user' WHERE id=$1").bind(uuid(2)).execute(&world.db).await?;
    there.through(stem, person("ada", "s2", &[]), "/app").await?;
    ensure!(world.role(1).await? == ("admin".into(), true));

    // Suspended at Stem: everything of theirs ends, also what began with a password; nothing of others.
    let mut password = Browser::signed_in(world.port, "ada");
    ensure!(!password.me().await?.is_null());
    ensure!(world.says(&stem.logout(json!({"sub": "ada"}))).await? == 200);
    ensure!(password.me().await?.is_null() && there.me().await?.is_null() && !Browser::signed_in(world.port, "root").me().await?.is_null());
    // Suspended here: Stem doesn't help.
    sqlx::query("UPDATE users SET status='disabled' WHERE id=$1").bind(uuid(1)).execute(&world.db).await?;
    let mut later = person("ada", "s9", &[]);
    later["iat"] = (now() + 5).into();
    ensure!(there.through(stem, later, "/app").await? == "/login?stem=suspended&next=%2Fapp");
    Ok(())
}

#[tokio::test]
async fn without_stem_there_is_nothing_of_it() -> Result<()> {
    let (scratch, _postgres, db) = isolated_database().await?;
    let mut state = fixture(db, &scratch.0);
    state.browser_auth = true;
    let (_server, port) = serve(state).await?;
    ensure!(Browser::new(port).stem().await? == json!({"connected": false}));
    let answer = reqwest::Client::new().post(format!("http://127.0.0.1:{port}/api/auth/stem/logout")).form(&[("logout_token", "x")]).send().await?;
    ensure!(answer.status() == 404);
    Ok(())
}
