//! Opt-in browser cookie authentication. Forwarded addresses are untrusted by default.
use super::*;
use serde_json::json;

const BODY_LIMIT: usize = 4096;
const PASSWORD_TIMEOUT: Duration = Duration::from_secs(30);

/// Only trust forwarding when the sole ingress proxy overwrites X-Forwarded-For
/// and clients cannot connect directly. Insecure cookies require explicit opt-in.
#[derive(Clone, Copy)]
pub(super) struct BrowserAuthPolicy {
    pub secure_cookie: bool,
    pub trust_forwarded_for: bool,
}

impl Default for BrowserAuthPolicy {
    fn default() -> Self {
        Self {
            secure_cookie: true,
            trust_forwarded_for: false,
        }
    }
}

#[derive(Deserialize)]
struct LoginInput {
    email: String,
    password: String,
}

pub(super) fn reply(status: StatusCode, value: serde_json::Value) -> Response {
    let mut response = (status, Json(value)).into_response();
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    response
}

pub(super) fn fail(status: StatusCode, message: &'static str) -> Response {
    reply(status, json!({"error": message}))
}

fn unavailable_reply() -> Response {
    fail(
        StatusCode::SERVICE_UNAVAILABLE,
        "Sign-in is unavailable. Try again later.",
    )
}

pub(super) fn valid_email(email: &str) -> bool {
    if email.encode_utf16().count() > 200 || !email.is_ascii() {
        return false;
    }
    let Some((local, domain)) = email.split_once('@') else {
        return false;
    };
    let local_char = |c: u8| c.is_ascii_alphanumeric() || b"_'+-".contains(&c);
    if local.is_empty()
        || !local
            .split('.')
            .all(|part| !part.is_empty() && part.bytes().all(local_char))
        || !local
            .as_bytes()
            .last()
            .is_some_and(|c| c.is_ascii_alphanumeric() || b"_+-".contains(c))
    {
        return false;
    }
    let mut labels: Vec<_> = domain.split('.').collect();
    let Some(tld) = labels.pop() else {
        return false;
    };
    !labels.is_empty()
        && tld.len() >= 2
        && tld.bytes().all(|c| c.is_ascii_alphabetic())
        && labels.iter().all(|part| {
            !part.is_empty()
                && part.as_bytes()[0].is_ascii_alphanumeric()
                && part.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
        })
}

pub(super) fn origin_allowed(state: &State, headers: &HeaderMap, required: bool) -> bool {
    let mut values = headers.get_all(header::ORIGIN).iter();
    let Some(origin) = values.next() else {
        return !required;
    };
    if values.next().is_some() {
        return false;
    }
    let Ok(origin) = origin.to_str() else {
        return false;
    };
    state
        .browser_origins
        .iter()
        .any(|allowed| allowed == origin)
}

pub(super) fn json_content_type(headers: &HeaderMap) -> bool {
    let mut values = headers.get_all(header::CONTENT_TYPE).iter();
    let Some(value) = values.next() else {
        return false;
    };
    values.next().is_none()
        && value.to_str().ok().is_some_and(|s| {
            s.split(';')
                .next()
                .is_some_and(|t| t.trim().eq_ignore_ascii_case("application/json"))
        })
}

async fn json_body(request: Request) -> Result<serde_json::Value, Response> {
    if !json_content_type(request.headers()) {
        return Err(fail(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "Send a JSON request.",
        ));
    }
    let bytes = match timeout(IO_TIMEOUT, to_bytes(request.into_body(), BODY_LIMIT)).await {
        Ok(Ok(bytes)) => bytes,
        Ok(Err(_)) => {
            return Err(fail(
                StatusCode::PAYLOAD_TOO_LARGE,
                "Request body is too large.",
            ))
        }
        Err(_) => return Err(fail(StatusCode::REQUEST_TIMEOUT, "Request body timed out.")),
    };
    serde_json::from_slice(&bytes)
        .map_err(|_| fail(StatusCode::BAD_REQUEST, "Send a JSON request."))
}

pub(super) fn policy(request: &Request) -> BrowserAuthPolicy {
    request
        .extensions()
        .get::<BrowserAuthPolicy>()
        .copied()
        .unwrap_or_default()
}

pub(super) fn client_ip(request: &Request, policy: BrowserAuthPolicy) -> String {
    if policy.trust_forwarded_for {
        let mut values = request.headers().get_all("x-forwarded-for").iter();
        if let Some(value) = values.next() {
            if values.next().is_none() {
                if let Some(ip) = value
                    .to_str()
                    .ok()
                    .and_then(|s| s.split(',').next())
                    .and_then(|s| s.trim().parse::<std::net::IpAddr>().ok())
                {
                    return ip.to_string();
                }
            }
        }
    }
    request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|info| info.0.ip().to_string())
        .unwrap_or_else(|| "unknown".into())
}

pub(super) fn cookie_token(headers: &HeaderMap) -> Result<Option<&str>, ()> {
    let mut token = None;
    for value in headers.get_all(header::COOKIE) {
        let value = value.to_str().map_err(|_| ())?;
        if value.len() > 8192 {
            return Err(());
        }
        for pair in value.split(';') {
            let Some((key, val)) = pair.trim().split_once('=') else {
                continue;
            };
            if key == "mint_session" {
                if token.is_some() {
                    return Err(());
                }
                token = Some(val);
            }
        }
    }
    Ok(token.filter(|t| {
        !t.is_empty()
            && t.len() <= 256
            && !t.starts_with("mn1.")
            && t.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    }))
}

/// PHC verification for native and browser login. The permit remains held even
/// if the caller times out while the blocking computation is still running.
pub(super) async fn verify_password(
    slots: Arc<Semaphore>,
    phc: String,
    password: String,
) -> Result<bool, ()> {
    let permit = slots.try_acquire_owned().map_err(|_| ())?;
    let job = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        if phc.len() > 1024 {
            return Err(());
        }
        let parsed = PasswordHash::new(&phc).map_err(|_| ())?;
        let memory = parsed.params.get_decimal("m").ok_or(())?;
        let time = parsed.params.get_decimal("t").ok_or(())?;
        let lanes = parsed.params.get_decimal("p").ok_or(())?;
        if memory > 262_144 || time > 10 || lanes > 8 {
            return Err(());
        }
        match Argon2::default().verify_password(password.as_bytes(), &parsed) {
            Ok(()) => Ok(true),
            Err(argon2::password_hash::Error::Password) => Ok(false),
            Err(_) => Err(()),
        }
    });
    timeout(PASSWORD_TIMEOUT, job)
        .await
        .map_err(|_| ())?
        .map_err(|_| ())?
}

pub(super) async fn login(AxumState(state): AxumState<State>, request: Request) -> Response {
    let Ok(_slot) = state.login_slots.clone().try_acquire_owned() else {
        return unavailable_reply();
    };
    if !origin_allowed(&state, request.headers(), true) {
        return fail(StatusCode::FORBIDDEN, "Origin not allowed.");
    }
    if request.headers().contains_key(header::AUTHORIZATION) {
        return fail(StatusCode::BAD_REQUEST, "Browser credentials required.");
    }
    let settings = policy(&request);
    let SignedIn {
        user,
        token,
        expires,
    } = match authenticate(&state, request).await {
        Ok(signed_in) => signed_in,
        Err(response) => return response,
    };
    let mut response = reply(StatusCode::OK, signed_in(&state, user).await);
    set_session_cookie(&mut response, settings, &token, expires);
    response
}

/// Who is signed in, and what this server has for them.
async fn signed_in(state: &State, user: serde_json::Value) -> serde_json::Value {
    let id = user["id"].as_str().and_then(|id| Uuid::parse_str(id).ok());
    let admin = user["role"] == "admin";
    let (sources, (features, voice, host)) =
        tokio::join!(super::plugins::sources(state), super::plugins::features(state, id, admin));
    json!({"user": user, "sources": sources, "features": features, "voice": voice, "host": host})
}

pub(super) fn set_session_cookie(
    response: &mut Response,
    policy: BrowserAuthPolicy,
    token: &str,
    expires: chrono::DateTime<Utc>,
) {
    let secure = if policy.secure_cookie { "; Secure" } else { "" };
    let cookie = format!(
        "mint_session={token}; Path=/; HttpOnly; SameSite=Lax{secure}; Expires={}",
        expires.format("%a, %d %b %Y %H:%M:%S GMT")
    );
    if let Ok(value) = HeaderValue::from_str(&cookie) {
        response.headers_mut().insert(header::SET_COOKIE, value);
    }
}

/// What the browser calls itself, for the list of devices.
pub(super) fn user_agent(headers: &HeaderMap) -> Option<String> {
    let agent = headers.get(header::USER_AGENT)?.to_str().ok()?;
    let mut used = 0;
    let short = agent.chars().take_while(|c| {
        used += c.len_utf16();
        used <= 300
    });
    Some(short.collect())
}

pub(super) struct SignedIn {
    pub user: serde_json::Value,
    pub token: String,
    pub expires: chrono::DateTime<Utc>,
}

/// Checks the password in a JSON login body and creates a 30-day session.
/// Callers own the transport checks and how the token reaches the client.
pub(super) async fn authenticate(state: &State, request: Request) -> Result<SignedIn, Response> {
    let settings = policy(&request);
    let ip = client_ip(&request, settings);
    let agent = user_agent(request.headers());
    let input: LoginInput = match json_body(request).await.and_then(|v| {
        serde_json::from_value(v)
            .map_err(|_| fail(StatusCode::BAD_REQUEST, "Enter your email and password."))
    }) {
        Ok(input) => input,
        Err(response) => return Err(response),
    };
    if !valid_email(&input.email)
        || input.password.is_empty()
        || input.password.encode_utf16().count() > 200
    {
        return Err(fail(
            StatusCode::BAD_REQUEST,
            "Enter your email and password.",
        ));
    }
    let lower = input.email.to_ascii_lowercase();
    for (key, max) in [
        (format!("login:ip:{ip}"), 20),
        (format!("login:email:{lower}"), 8),
    ] {
        match limit(state, &key, max, 900).await {
            Ok(true) => {}
            Ok(false) => {
                let mut response = fail(
                    StatusCode::TOO_MANY_REQUESTS,
                    "Too many attempts. Wait 15 minutes and try again.",
                );
                response
                    .headers_mut()
                    .insert(header::RETRY_AFTER, HeaderValue::from_static("900"));
                return Err(response);
            }
            Err(_) => return Err(unavailable_reply()),
        }
    }
    let row = match timeout(IO_TIMEOUT, sqlx::query("SELECT id, CASE WHEN octet_length(password_hash)<=1024 THEN password_hash END AS password_hash, password_hash IS NULL AS no_password FROM users WHERE lower(email)=$1")
        .bind(&lower).fetch_optional(&state.db)).await {
        // Somebody without a password only comes in through Stem; here they are nobody.
        Ok(Ok(row)) => row.filter(|row| !matches!(row.try_get("no_password"), Ok(true))),
        _ => return Err(unavailable_reply()),
    };
    let phc: String = match &row {
        Some(row) => match row.try_get::<Option<String>, _>("password_hash") {
            Ok(Some(hash)) => hash,
            _ => return Err(unavailable_reply()),
        },
        None => (*state.dummy_hash).clone(),
    };
    let valid =
        match verify_password(state.password_slots.clone(), phc.clone(), input.password).await {
            Ok(valid) => valid,
            Err(()) => return Err(unavailable_reply()),
        };
    let Some(row) = row.filter(|_| valid) else {
        return Err(fail(
            StatusCode::UNAUTHORIZED,
            "That email and password don't match an account.",
        ));
    };
    let id: Uuid = match row.try_get("id") {
        Ok(id) => id,
        Err(_) => return Err(unavailable_reply()),
    };
    let mut secret = [0u8; 32];
    if OsRng.try_fill_bytes(&mut secret).is_err() {
        return Err(unavailable_reply());
    }
    let token = URL_SAFE_NO_PAD.encode(secret);
    let expires = Utc::now() + chrono::Duration::days(30);
    let token_hash = hash(&token);
    let write = async {
        let mut tx = state.db.begin().await?;
        sqlx::query("SET LOCAL lock_timeout = '3s'")
            .execute(&mut *tx)
            .await?;
        sqlx::query("SET LOCAL statement_timeout = '4s'")
            .execute(&mut *tx)
            .await?;
        let user = sqlx::query("SELECT id,name,email,role::text AS role,status::text AS status,CASE WHEN octet_length(password_hash)<=1024 THEN password_hash END AS password_hash FROM users WHERE id=$1 FOR SHARE")
            .bind(id).fetch_optional(&mut *tx).await?;
        let Some(user) = user else {
            return Ok::<_, sqlx::Error>(None);
        };
        let current_hash: Option<String> = user.try_get("password_hash")?;
        if current_hash.as_deref() != Some(phc.as_str()) {
            return Ok(None);
        }
        let status: String = user.try_get("status")?;
        if status != "active" {
            return Ok(Some((status, serde_json::Value::Null)));
        }
        let result = json!({"id": id, "name": user.try_get::<String,_>("name")?, "email": user.try_get::<String,_>("email")?, "role": user.try_get::<String,_>("role")?, "status": status});
        sqlx::query(
            "INSERT INTO sessions(id,user_id,expires_at,ip,user_agent) VALUES($1,$2,$3,$4,$5)",
        )
        .bind(&token_hash)
        .bind(id)
        .bind(expires)
        .bind(&ip)
        .bind(agent)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(Some(("active".to_owned(), result)))
    };
    let user = match timeout(IO_TIMEOUT, write).await {
        Ok(Ok(Some((status, user)))) if status == "active" => user,
        Ok(Ok(Some((status, _)))) if status == "pending" => return Err(fail(StatusCode::FORBIDDEN, "Your request is still waiting for approval. You'll be able to sign in once an admin lets you in.")),
        Ok(Ok(Some(_))) => return Err(fail(StatusCode::FORBIDDEN, "This account can't sign in. Contact the admin.")),
        _ => return Err(unavailable_reply()),
    };
    Ok(SignedIn {
        user,
        token,
        expires,
    })
}

pub(super) async fn logout(AxumState(state): AxumState<State>, request: Request) -> Response {
    if !origin_allowed(&state, request.headers(), true) {
        return fail(StatusCode::FORBIDDEN, "Origin not allowed.");
    }
    if request.headers().contains_key(header::AUTHORIZATION) {
        return fail(StatusCode::BAD_REQUEST, "Browser credentials required.");
    }
    let settings = policy(&request);
    let token = match cookie_token(request.headers()) {
        Ok(token) => token.map(str::to_owned),
        Err(()) => return fail(StatusCode::BAD_REQUEST, "Invalid cookie."),
    };
    if let Err(response) = json_body(request).await {
        return response;
    }
    if let Some(token) = token {
        if !matches!(
            timeout(
                IO_TIMEOUT,
                sqlx::query("DELETE FROM sessions WHERE id=$1")
                    .bind(hash(&token))
                    .execute(&state.db)
            )
            .await,
            Ok(Ok(_))
        ) {
            return unavailable_reply();
        }
    }
    let secure = if settings.secure_cookie {
        "; Secure"
    } else {
        ""
    };
    let cookie = format!("mint_session=; Path=/; HttpOnly; SameSite=Lax{secure}; Max-Age=0; Expires=Thu, 01 Jan 1970 00:00:00 GMT");
    let mut response = reply(StatusCode::OK, json!({"ok":true}));
    if let Ok(value) = HeaderValue::from_str(&cookie) {
        response.headers_mut().insert(header::SET_COOKIE, value);
    }
    response
}

/// Returns the signed-in member. A session in use is also extended to 30 days
/// from now, about once a day; one that already expired stays expired.
pub(super) async fn session(AxumState(state): AxumState<State>, request: Request) -> Response {
    if !origin_allowed(&state, request.headers(), false) {
        return fail(StatusCode::FORBIDDEN, "Origin not allowed.");
    }
    if request.headers().contains_key(header::AUTHORIZATION) {
        return fail(StatusCode::BAD_REQUEST, "Browser credentials required.");
    }
    let token = match cookie_token(request.headers()) {
        Ok(Some(token)) => token,
        Ok(None) => return fail(StatusCode::UNAUTHORIZED, "Sign in again."),
        Err(()) => return fail(StatusCode::BAD_REQUEST, "Invalid cookie."),
    };
    let result = timeout(IO_TIMEOUT, sqlx::query("SELECT u.id,u.name,u.email,u.role::text AS role,u.status::text AS status FROM sessions s JOIN users u ON u.id=s.user_id WHERE s.id=$1 AND s.expires_at>now() AND u.status='active'")
        .bind(hash(token)).fetch_optional(&state.db)).await;
    let row = match result {
        Ok(Ok(Some(row))) => row,
        Ok(Ok(None)) => return fail(StatusCode::UNAUTHORIZED, "Sign in again."),
        _ => return unavailable_reply(),
    };
    let user = (|| -> Result<serde_json::Value, sqlx::Error> {
        Ok(
            json!({"id":row.try_get::<Uuid,_>("id")?, "name":row.try_get::<String,_>("name")?,
            "email":row.try_get::<String,_>("email")?, "role":row.try_get::<String,_>("role")?,
            "status":row.try_get::<String,_>("status")?}),
        )
    })();
    let Ok(user) = user else {
        return unavailable_reply();
    };
    let mut response = reply(StatusCode::OK, signed_in(&state, user).await);
    // Best effort: the session is still valid if this fails, and the next check tries again.
    let renewed = timeout(Duration::from_secs(1), sqlx::query_scalar("UPDATE sessions SET expires_at=now()+interval '30 days' WHERE id=$1 AND expires_at>now() AND expires_at<now()+interval '29 days' RETURNING expires_at")
        .bind(hash(token)).fetch_optional(&state.db)).await;
    if let Ok(Ok(Some(expires))) = renewed {
        set_session_cookie(&mut response, policy(&request), token, expires);
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use argon2::password_hash::{PasswordHasher, SaltString};

    #[test]
    fn zod_email_syntax() {
        for value in [
            "a@example.com",
            "a'.b+tag@example-domain.com",
            "x@a-.example",
        ] {
            assert!(valid_email(value), "{value}");
        }
        for value in [
            "a'@example.com",
            ".a@example.com",
            "a..b@example.com",
            "a@example.c",
            "a@-example.com",
            "a@é.com",
        ] {
            assert!(!valid_email(value), "{value}");
        }
    }

    #[tokio::test]
    async fn password_verification_and_limits() {
        let salt = SaltString::encode_b64(b"browser-test-salt").unwrap();
        let phc = Argon2::default()
            .hash_password(b"correct", &salt)
            .unwrap()
            .to_string();
        let slots = Arc::new(Semaphore::new(1));
        assert_eq!(
            verify_password(slots.clone(), phc.clone(), "correct".into()).await,
            Ok(true)
        );
        assert_eq!(
            verify_password(slots.clone(), phc, "wrong".into()).await,
            Ok(false)
        );
        assert!(verify_password(slots.clone(), "$argon2id$v=19$m=262145,t=2,p=1$c2FsdC1zYWx0$AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".into(), "x".into()).await.is_err());
        let _held = slots.clone().acquire_owned().await.unwrap();
        assert!(verify_password(slots, "invalid".into(), "x".into())
            .await
            .is_err());
    }
}
