//! Browser access requests and administrator account management.
use super::*;
use argon2::password_hash::{PasswordHasher, SaltString};
use serde::{de::DeserializeOwned, Deserializer};
use serde_json::{json, Map, Value};
use sqlx::{Postgres, Transaction};

const REGISTRATION_BODY_LIMIT: usize = 8192;
const ADMIN_BODY_LIMIT: usize = 1024;
const PASSWORD_TIMEOUT: Duration = Duration::from_secs(30);
const REQUEST_UNAVAILABLE: &str = "Account requests are unavailable. Try again later.";
const ADMIN_UNAVAILABLE: &str = "Account management is unavailable. Try again later.";
const PASSWORD_UNAVAILABLE: &str = "Your password can't be changed right now. Try again later.";
const DELETE_UNAVAILABLE: &str = "Your account can't be deleted right now. Try again later.";
/// Long listening histories take a while. Phones give up on a request soon after this.
const DELETE_TIMEOUT: Duration = Duration::from_secs(22);
static ADMIN_SLOTS: Semaphore = Semaphore::const_new(16);

fn unavailable(message: &'static str) -> Response {
    browser_auth::fail(StatusCode::SERVICE_UNAVAILABLE, message)
}

fn allowed_origin(state: &State, headers: &HeaderMap, required: bool) -> bool {
    browser_auth::origin_allowed(state, headers, required)
        && headers.get_all("sec-fetch-site").iter().all(|value| {
            value.to_str().is_ok_and(|value| {
                ["same-origin", "same-site", "none"]
                    .iter()
                    .any(|allowed| value.eq_ignore_ascii_case(allowed))
            })
        })
}

pub(super) fn browser_request(
    state: &State,
    headers: &HeaderMap,
    origin_required: bool,
) -> Result<(), Response> {
    if !allowed_origin(state, headers, origin_required) {
        return Err(browser_auth::fail(
            StatusCode::FORBIDDEN,
            "Origin not allowed.",
        ));
    }
    if headers.contains_key(header::AUTHORIZATION) {
        return Err(browser_auth::fail(
            StatusCode::BAD_REQUEST,
            "Browser credentials required.",
        ));
    }
    Ok(())
}

pub(super) async fn json_body<T: DeserializeOwned>(request: Request, limit: usize) -> Result<T, Response> {
    if !browser_auth::json_content_type(request.headers()) {
        return Err(browser_auth::fail(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "Send a JSON request.",
        ));
    }
    let bytes = match timeout(IO_TIMEOUT, to_bytes(request.into_body(), limit)).await {
        Ok(Ok(bytes)) => bytes,
        Ok(Err(_)) => {
            return Err(browser_auth::fail(
                StatusCode::PAYLOAD_TOO_LARGE,
                "Request body is too large.",
            ))
        }
        Err(_) => {
            return Err(browser_auth::fail(
                StatusCode::REQUEST_TIMEOUT,
                "Request body timed out.",
            ))
        }
    };
    serde_json::from_slice(&bytes)
        .map_err(|_| browser_auth::fail(StatusCode::BAD_REQUEST, "Send a valid JSON request."))
}

fn present_string<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    String::deserialize(deserializer).map(Some)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AccessInput {
    #[serde(default, deserialize_with = "present_string")]
    name: Option<String>,
    #[serde(default, deserialize_with = "present_string")]
    email: Option<String>,
    #[serde(default, deserialize_with = "present_string")]
    password: Option<String>,
    #[serde(default, deserialize_with = "present_string")]
    confirm: Option<String>,
    #[serde(default, deserialize_with = "present_string")]
    note: Option<String>,
    #[serde(default, deserialize_with = "present_string")]
    website: Option<String>,
    #[serde(default, deserialize_with = "present_string")]
    invite: Option<String>,
    /// That the terms were read, where this Mint has some.
    #[serde(default)]
    agree: bool,
}

struct ValidAccess {
    agree: bool,
    name: String,
    email: String,
    password: String,
    note: Option<String>,
    invite: Option<String>,
    values: Value,
}

fn echoed(value: Option<&str>) -> String {
    let mut units = 0;
    value
        .unwrap_or_default()
        .chars()
        .take_while(|c| {
            units += c.len_utf16();
            units <= 500
        })
        .collect()
}

fn trimmed(value: &str) -> &str {
    value.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
}

fn check_new_password(errors: &mut Map<String, Value>, password: &str, confirm: Option<&str>) {
    let length = password.encode_utf16().count();
    if length < 10 {
        errors.insert("password".into(), json!("Use at least 10 characters."));
    } else if length > 200 {
        errors.insert("password".into(), json!("Use at most 200 characters."));
    }
    if confirm != Some(password) {
        errors.insert("confirm".into(), json!("Passwords don't match."));
    }
}

fn validate_access(input: AccessInput) -> Result<ValidAccess, Response> {
    let values = json!({
        "name": echoed(input.name.as_deref()),
        "email": echoed(input.email.as_deref()),
        "note": echoed(input.note.as_deref())
    });
    let name = trimmed(input.name.as_deref().unwrap_or_default());
    let email = input.email.as_deref().unwrap_or_default();
    let password = input.password.as_deref().unwrap_or_default();
    let note = trimmed(input.note.as_deref().unwrap_or_default());
    let mut errors = Map::new();
    if name.is_empty() {
        errors.insert("name".into(), json!("Tell us your name."));
    } else if name.encode_utf16().count() > 80 || name.contains('\0') {
        errors.insert(
            "name".into(),
            json!("Enter a name of at most 80 characters."),
        );
    }
    if !browser_auth::valid_email(email) {
        errors.insert("email".into(), json!("Enter a valid email address."));
    }
    check_new_password(&mut errors, password, input.confirm.as_deref());
    if note.encode_utf16().count() > 500 || note.contains('\0') {
        errors.insert("note".into(), json!("Use at most 500 characters."));
    }
    if input
        .website
        .as_deref()
        .is_some_and(|value| !value.is_empty())
    {
        errors.insert("website".into(), json!("Leave this field empty."));
    }
    if !errors.is_empty() {
        return Err(browser_auth::reply(
            StatusCode::BAD_REQUEST,
            json!({"fieldErrors": errors, "values": values}),
        ));
    }
    Ok(ValidAccess {
        agree: input.agree,
        name: name.to_owned(),
        email: email.to_owned(),
        password: password.to_owned(),
        note: (!note.is_empty()).then(|| note.to_owned()),
        invite: input.invite.filter(|invite| !invite.is_empty()),
        values,
    })
}

// Hold the permit in the blocking task even if its caller times out.
async fn hash_password(slots: Arc<Semaphore>, password: String) -> Result<String, ()> {
    let permit = slots.try_acquire_owned().map_err(|_| ())?;
    let job = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let mut bytes = [0u8; 16];
        OsRng.try_fill_bytes(&mut bytes).map_err(|_| ())?;
        let salt = SaltString::encode_b64(&bytes).map_err(|_| ())?;
        Argon2::default()
            .hash_password(password.as_bytes(), &salt)
            .map(|hash| hash.to_string())
            .map_err(|_| ())
    });
    timeout(PASSWORD_TIMEOUT, job)
        .await
        .map_err(|_| ())?
        .map_err(|_| ())?
}

/// `requested` marks a new request, which alerts admins; anything else only updates their count.
pub(super) async fn publish_pending(state: &State, requested: bool) -> Result<(), ()> {
    let pending = timeout(
        IO_TIMEOUT,
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM users WHERE status='pending'")
            .fetch_one(&state.db),
    )
    .await
    .map_err(|_| ())?
    .map_err(|_| ())?;
    let mut connection = timeout(IO_TIMEOUT, state.redis.get_multiplexed_async_connection())
        .await
        .map_err(|_| ())?
        .map_err(|_| ())?;
    let mut data = json!({"pending":pending});
    if requested {
        data["requested"] = json!(true);
    }
    let event = json!({"type":"access-request","data":data}).to_string();
    timeout(
        IO_TIMEOUT,
        redis::cmd("PUBLISH")
            .arg("mint:admin")
            .arg(event)
            .query_async::<i64>(&mut connection),
    )
    .await
    .map_err(|_| ())?
    .map_err(|_| ())?;
    Ok(())
}

pub(super) async fn request_access(
    AxumState(state): AxumState<State>,
    request: Request,
) -> Response {
    let Ok(_slot) = state.login_slots.clone().try_acquire_owned() else {
        return unavailable(REQUEST_UNAVAILABLE);
    };
    if let Err(response) = browser_request(&state, request.headers(), true) {
        return response;
    }
    let ip = browser_auth::client_ip(&request, browser_auth::policy(&request));
    let input = match json_body::<AccessInput>(request, REGISTRATION_BODY_LIMIT)
        .await
        .and_then(validate_access)
    {
        Ok(input) => input,
        Err(response) => return response,
    };
    match limit(&state, &format!("request:ip:{ip}"), 5, 3600).await {
        Ok(true) => {}
        Ok(false) => {
            let mut response = browser_auth::reply(
                StatusCode::TOO_MANY_REQUESTS,
                json!({"error":"Too many requests from your network. Try again in an hour.","values":input.values}),
            );
            response
                .headers_mut()
                .insert(header::RETRY_AFTER, HeaderValue::from_static("3600"));
            return response;
        }
        Err(()) => return unavailable(REQUEST_UNAVAILABLE),
    }
    let joining = match timeout(IO_TIMEOUT, billing::joining(&state.db)).await {
        Ok(Ok(joining)) => joining,
        _ => return unavailable(REQUEST_UNAVAILABLE),
    };
    if joining.terms && !input.agree {
        return browser_auth::reply(
            StatusCode::BAD_REQUEST,
            json!({"fieldErrors":{"agree":"Read and accept the terms to go on."},"values":input.values}),
        );
    }
    // Hash even on conflict, so an existing email does not skip the expensive work.
    let password_hash = match hash_password(state.password_slots.clone(), input.password).await {
        Ok(hash) => hash,
        Err(()) => return unavailable(REQUEST_UNAVAILABLE),
    };
    if let Some(invite) = &input.invite {
        return accept_invite(&state, invite, &input.name, &input.email, &password_hash).await;
    }
    let write = async {
        let mut tx = state.db.begin().await?;
        sqlx::query(
            "SELECT set_config('lock_timeout','3s',true),set_config('statement_timeout','4s',true)",
        )
        .execute(&mut *tx)
        .await?;
        let added = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO users(name,email,password_hash,request_note,status,approved_at) VALUES($1,$2,$3,$4,\
             CASE WHEN $5 THEN 'active' ELSE 'pending' END::user_status,CASE WHEN $5 THEN clock_timestamp() END) \
             ON CONFLICT (lower(email)) DO NOTHING RETURNING id",
        )
        .bind(&input.name)
        .bind(&input.email)
        .bind(password_hash)
        .bind(&input.note)
        .bind(joining.open)
        .fetch_optional(&mut *tx)
        .await?;
        // Nobody agrees for an account that was there before.
        if added.is_some() {
            billing::legal::accept_all(&mut tx, &input.email).await?;
        }
        tx.commit().await?;
        Ok::<_, sqlx::Error>(added)
    };
    let Ok(Ok(added)) = timeout(IO_TIMEOUT, write).await else {
        return unavailable(REQUEST_UNAVAILABLE);
    };
    if let Some(user) = added {
        state.links.tell(if joining.open { happened::Happened::Joined { user } } else { happened::Happened::Asked { user } });
    }
    let added = added.is_some();
    if joining.open {
        if !added {
            return browser_auth::fail(
                StatusCode::CONFLICT,
                "That email already has an account here. Sign in instead, or use another email.",
            );
        }
        billing::count(&state.db, "signup").await;
        return browser_auth::reply(StatusCode::OK, json!({"ok":true,"joined":true}));
    }
    // Also publish on a duplicate: this repairs a retry after a publish failure
    // without making the response depend on whether the account already existed.
    if publish_pending(&state, added).await.is_err() {
        return unavailable(REQUEST_UNAVAILABLE);
    }
    browser_auth::reply(StatusCode::OK, json!({"ok":true}))
}

pub(super) const INVITE_OVER: &str = "This invite was already used or has run out. Ask for a new one.";

/// An invite stands in for an admin's approval, so it only counts while the person who made it is
/// still an active admin. Using it up and opening the account happen together, in this transaction.
pub(super) async fn use_invite(tx: &mut Transaction<'_, Postgres>, invite: &str) -> sqlx::Result<Option<Uuid>> {
    sqlx::query_scalar(
        "DELETE FROM invites i USING users u WHERE i.token_hash=$1 AND i.expires_at>clock_timestamp() \
         AND u.id=i.created_by AND u.role='admin' AND u.status='active' RETURNING u.id",
    )
    .bind(hash(invite))
    .fetch_optional(&mut **tx)
    .await
}

async fn accept_invite(
    state: &State,
    invite: &str,
    name: &str,
    email: &str,
    password_hash: &str,
) -> Response {
    let write = async {
        let mut tx = state.db.begin().await?;
        sqlx::query(
            "SELECT set_config('lock_timeout','3s',true),set_config('statement_timeout','4s',true)",
        )
        .execute(&mut *tx)
        .await?;
        let Some(admin) = use_invite(&mut tx, invite).await? else {
            return Ok(Err((StatusCode::GONE, INVITE_OVER)));
        };
        // Someone waiting for approval, or turned down, may use an invite instead. Any other account stays as it is.
        // An equal email doesn't prove that it's the same person, so whoever asked through Stem has no way in here. Nor does
        // anybody look at what they asked with, so nobody counts as having approved that.
        let joined = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO users(name,email,password_hash,status,approved_at,approved_by) \
             VALUES($1,$2,$3,'active',clock_timestamp(),$4) \
             ON CONFLICT (lower(email)) DO UPDATE SET name=excluded.name,role='user',password_hash=excluded.password_hash,\
             status=excluded.status,approved_at=excluded.approved_at,approved_by=NULL,\
             stem_issuer=NULL,stem_sub=NULL,updated_at=clock_timestamp() WHERE users.status IN ('pending','denied') RETURNING id",
        )
        .bind(name)
        .bind(email)
        .bind(password_hash)
        .bind(admin)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(joined) = joined else {
            // Dropping the transaction keeps the invite usable with another email.
            return Ok(Err((
                StatusCode::CONFLICT,
                "That email already has an account here. Sign in instead, or use another email.",
            )));
        };
        billing::legal::accept_all(&mut tx, email).await?;
        tx.commit().await?;
        Ok::<_, sqlx::Error>(Ok(joined))
    };
    match timeout(IO_TIMEOUT, write).await {
        Ok(Ok(Ok(user))) => {
            state.links.tell(happened::Happened::Joined { user });
            // The account exists now, so a missed badge update must not look like a failure.
            let _ = publish_pending(state, false).await;
            browser_auth::reply(StatusCode::OK, json!({"ok":true}))
        }
        Ok(Ok(Err((status, message)))) => browser_auth::fail(status, message),
        _ => unavailable(REQUEST_UNAVAILABLE),
    }
}

#[derive(Debug)]
pub(super) enum AdminError {
    Unauthenticated,
    Forbidden,
    Missing,
    Conflict,
    OwnStatus,
    OwnRole,
    OwnPassword,
    OwnAccount,
    LastAdmin,
    Storage,
}

impl From<sqlx::Error> for AdminError {
    fn from(_: sqlx::Error) -> Self {
        Self::Storage
    }
}

impl AdminError {
    pub(super) fn response(self) -> Response {
        let (status, message) = match self {
            Self::Unauthenticated => (StatusCode::UNAUTHORIZED, "Sign in again."),
            Self::Forbidden => (StatusCode::FORBIDDEN, "Admin access required."),
            Self::Missing => (StatusCode::NOT_FOUND, "Account not found."),
            Self::Conflict => (
                StatusCode::CONFLICT,
                "That account is not in the required state.",
            ),
            Self::OwnStatus => (
                StatusCode::BAD_REQUEST,
                "You can't disable your own account.",
            ),
            Self::OwnRole => (StatusCode::BAD_REQUEST, "You can't change your own role."),
            Self::OwnPassword => (
                StatusCode::BAD_REQUEST,
                "Change your own password in Settings.",
            ),
            Self::OwnAccount => (
                StatusCode::BAD_REQUEST,
                "Delete your own account in Settings.",
            ),
            Self::LastAdmin => (
                StatusCode::CONFLICT,
                "You're the only admin. Make someone else an admin first.",
            ),
            Self::Storage => return unavailable(ADMIN_UNAVAILABLE),
        };
        browser_auth::fail(status, message)
    }
}

pub(super) fn session_hash(headers: &HeaderMap) -> Result<String, Response> {
    match browser_auth::cookie_token(headers) {
        Ok(Some(token)) => Ok(hash(token)),
        Ok(None) => Err(AdminError::Unauthenticated.response()),
        Err(()) => Err(browser_auth::fail(
            StatusCode::BAD_REQUEST,
            "Invalid cookie.",
        )),
    }
}

async fn transaction_limits(tx: &mut Transaction<'_, Postgres>) -> Result<(), AdminError> {
    sqlx::query(
        "SELECT set_config('lock_timeout','3s',true),set_config('statement_timeout','4s',true)",
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub(super) struct LockedAdmin {
    actor: Uuid,
    target_status: Option<String>,
}

pub(super) async fn locked_admin(
    tx: &mut Transaction<'_, Postgres>,
    token_hash: &str,
    target: Option<Uuid>,
) -> Result<LockedAdmin, AdminError> {
    // Discover the owner without locking the session: all writers lock user
    // rows before session rows, including login and account disable.
    let actor = sqlx::query_scalar::<_, Uuid>(
        "SELECT user_id FROM sessions WHERE id=$1 AND expires_at>clock_timestamp()",
    )
    .bind(token_hash)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(AdminError::Unauthenticated)?;
    let rows = if let Some(target) = target {
        sqlx::query("SELECT id,role::text AS role,status::text AS status FROM users WHERE id=$1 OR id=$2 ORDER BY id FOR UPDATE")
            .bind(actor).bind(target).fetch_all(&mut **tx).await?
    } else {
        sqlx::query(
            "SELECT id,role::text AS role,status::text AS status FROM users WHERE id=$1 FOR SHARE",
        )
        .bind(actor)
        .fetch_all(&mut **tx)
        .await?
    };
    let mut actor_role = None;
    let mut target_status = None;
    for row in rows {
        let id: Uuid = row.try_get("id")?;
        let status: String = row.try_get("status")?;
        if id == actor {
            if status != "active" {
                return Err(AdminError::Unauthenticated);
            }
            actor_role = Some(row.try_get::<String, _>("role")?);
        }
        if Some(id) == target {
            target_status = Some(status);
        }
    }
    let role = actor_role.ok_or(AdminError::Unauthenticated)?;
    let session = sqlx::query_scalar::<_, String>(
        "SELECT id FROM sessions WHERE id=$1 AND user_id=$2 AND expires_at>clock_timestamp() FOR SHARE",
    )
    .bind(token_hash)
    .bind(actor)
    .fetch_optional(&mut **tx)
    .await?;
    if session.is_none() {
        return Err(AdminError::Unauthenticated);
    }
    if role != "admin" {
        return Err(AdminError::Forbidden);
    }
    Ok(LockedAdmin {
        actor,
        target_status,
    })
}

async fn still_authorized(
    tx: &mut Transaction<'_, Postgres>,
    token_hash: &str,
    actor: Uuid,
) -> Result<(), AdminError> {
    let active = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM sessions WHERE id=$1 AND user_id=$2 AND expires_at>clock_timestamp())",
    )
    .bind(token_hash)
    .bind(actor)
    .fetch_one(&mut **tx)
    .await?;
    if active {
        Ok(())
    } else {
        Err(AdminError::Unauthenticated)
    }
}

fn canonical_uuid(value: &str) -> Option<Uuid> {
    let id = Uuid::parse_str(value).ok()?;
    id.hyphenated()
        .to_string()
        .eq_ignore_ascii_case(value)
        .then_some(id)
}

struct Page {
    limit: i64,
    cursor: Option<Uuid>,
    status: Option<String>,
}

fn page(query: Option<&str>) -> Option<Page> {
    let query = query.unwrap_or_default();
    if query.len() > 1024 {
        return None;
    }
    let mut limit = None;
    let mut cursor = None;
    let mut status = None;
    for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
        match key.as_ref() {
            "limit"
                if limit.is_none()
                    && !value.is_empty()
                    && value.bytes().all(|b| b.is_ascii_digit()) =>
            {
                let parsed = value.parse::<i64>().ok()?;
                if !(1..=100).contains(&parsed) {
                    return None;
                }
                limit = Some(parsed);
            }
            "cursor" if cursor.is_none() => cursor = Some(canonical_uuid(&value)?),
            "status"
                if status.is_none()
                    && matches!(value.as_ref(), "pending" | "active" | "denied" | "disabled") =>
            {
                status = Some(value.into_owned());
            }
            _ => return None,
        }
    }
    Some(Page {
        limit: limit.unwrap_or(50),
        cursor,
        status,
    })
}

pub(super) async fn list(AxumState(state): AxumState<State>, request: Request) -> Response {
    let Ok(_slot) = ADMIN_SLOTS.try_acquire() else {
        return unavailable(ADMIN_UNAVAILABLE);
    };
    if let Err(response) = browser_request(&state, request.headers(), false) {
        return response;
    }
    let token_hash = match session_hash(request.headers()) {
        Ok(token) => token,
        Err(response) => return response,
    };
    let Some(page) = page(request.uri().query()) else {
        return browser_auth::fail(StatusCode::BAD_REQUEST, "Invalid account pagination.");
    };
    let read = async {
        let mut tx = state.db.begin().await?;
        transaction_limits(&mut tx).await?;
        let admin = locked_admin(&mut tx, &token_hash, None).await?;
        let rows = sqlx::query(
            "SELECT id,name,email,role::text AS role,status::text AS status,request_note,created_at,approved_at,approved_by,clean_only \
             FROM users WHERE ($1::text IS NULL OR status::text=$1) AND ($2::uuid IS NULL OR id>$2) \
             ORDER BY id LIMIT $3",
        )
        .bind(page.status.as_deref())
        .bind(page.cursor)
        .bind(page.limit + 1)
        .fetch_all(&mut *tx)
        .await?;
        let has_more = rows.len() > page.limit as usize;
        let mut users = Vec::with_capacity(rows.len().min(page.limit as usize));
        let mut last_id = None;
        for row in rows.into_iter().take(page.limit as usize) {
            let id: Uuid = row.try_get("id")?;
            last_id = Some(id);
            users.push(json!({
                "id":id,
                "name":row.try_get::<String,_>("name")?,
                "email":row.try_get::<String,_>("email")?,
                "role":row.try_get::<String,_>("role")?,
                "status":row.try_get::<String,_>("status")?,
                "requestNote":row.try_get::<Option<String>,_>("request_note")?,
                "createdAt":row.try_get::<DateTime<Utc>,_>("created_at")?,
                "approvedAt":row.try_get::<Option<DateTime<Utc>>,_>("approved_at")?,
                "approvedBy":row.try_get::<Option<Uuid>,_>("approved_by")?,
                "cleanOnly":row.try_get::<bool,_>("clean_only")?
            }));
        }
        let pending: i64 = sqlx::query_scalar("SELECT count(*) FROM users WHERE status='pending'")
            .fetch_one(&mut *tx)
            .await?;
        still_authorized(&mut tx, &token_hash, admin.actor).await?;
        tx.commit().await?;
        Ok::<_, AdminError>(json!({
            "users":users,
            "nextCursor":if has_more { last_id } else { None },
            "pending":pending
        }))
    };
    match timeout(IO_TIMEOUT, read).await {
        Ok(Ok(result)) => browser_auth::reply(StatusCode::OK, result),
        Ok(Err(error)) => error.response(),
        Err(_) => unavailable(ADMIN_UNAVAILABLE),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DecisionInput {
    approve: bool,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum MemberStatus {
    Active,
    Disabled,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StatusInput {
    status: MemberStatus,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum MemberRole {
    User,
    Admin,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RoleInput {
    role: MemberRole,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CleanInput {
    only: bool,
}

enum Change {
    Decision(bool),
    Status(MemberStatus),
    Role(MemberRole),
    Clean(bool),
}

#[derive(Clone, Copy)]
enum ChangeType {
    Decision,
    Status,
    Role,
    Clean,
}

async fn change(state: State, id: String, request: Request, change_type: ChangeType) -> Response {
    let Ok(_slot) = ADMIN_SLOTS.try_acquire() else {
        return unavailable(ADMIN_UNAVAILABLE);
    };
    if let Err(response) = browser_request(&state, request.headers(), true) {
        return response;
    }
    let token_hash = match session_hash(request.headers()) {
        Ok(token) => token,
        Err(response) => return response,
    };
    let Some(target) = canonical_uuid(&id) else {
        return browser_auth::fail(StatusCode::BAD_REQUEST, "Invalid account ID.");
    };
    let change = match change_type {
        ChangeType::Decision => json_body::<DecisionInput>(request, ADMIN_BODY_LIMIT)
            .await
            .map(|input| Change::Decision(input.approve)),
        ChangeType::Status => json_body::<StatusInput>(request, ADMIN_BODY_LIMIT)
            .await
            .map(|input| Change::Status(input.status)),
        ChangeType::Role => json_body::<RoleInput>(request, ADMIN_BODY_LIMIT)
            .await
            .map(|input| Change::Role(input.role)),
        ChangeType::Clean => json_body::<CleanInput>(request, ADMIN_BODY_LIMIT)
            .await
            .map(|input| Change::Clean(input.only)),
    };
    let change = match change {
        Ok(change) => change,
        Err(response) => return response,
    };
    let shut = matches!(change, Change::Status(MemberStatus::Disabled));
    let write = async {
        let mut tx = state.db.begin().await?;
        transaction_limits(&mut tx).await?;
        let admin = locked_admin(&mut tx, &token_hash, Some(target)).await?;
        if target == admin.actor {
            match change {
                Change::Status(_) => return Err(AdminError::OwnStatus),
                Change::Role(_) => return Err(AdminError::OwnRole),
                Change::Decision(_) | Change::Clean(_) => {}
            }
        }
        let target_status = admin.target_status.ok_or(AdminError::Missing)?;
        let (mut conflict, mut joined) = (false, false);
        match change {
            Change::Decision(approve) if target_status == "pending" => {
                joined = approve;
                if approve {
                    sqlx::query("UPDATE users SET status='active',approved_at=clock_timestamp(),approved_by=$2,updated_at=clock_timestamp() WHERE id=$1")
                        .bind(target).bind(admin.actor).execute(&mut *tx).await?;
                } else {
                    sqlx::query(
                        "UPDATE users SET status='denied',updated_at=clock_timestamp() WHERE id=$1",
                    )
                    .bind(target)
                    .execute(&mut *tx)
                    .await?;
                }
            }
            Change::Decision(_) => conflict = true,
            Change::Status(_) if target_status == "pending" => conflict = true,
            Change::Status(status) => {
                joined = target_status == "denied" && matches!(status, MemberStatus::Active);
                let status_value = match status {
                    MemberStatus::Active => "active",
                    MemberStatus::Disabled => "disabled",
                };
                // Letting in someone who was declined is their approval.
                sqlx::query("UPDATE users SET status=$2::user_status,updated_at=clock_timestamp(),\
                     approved_at=CASE WHEN status='denied' AND $2='active' THEN clock_timestamp() ELSE approved_at END,\
                     approved_by=CASE WHEN status='denied' AND $2='active' THEN $3 ELSE approved_by END WHERE id=$1")
                    .bind(target).bind(status_value).bind(admin.actor).execute(&mut *tx).await?;
                if matches!(status, MemberStatus::Disabled) {
                    sqlx::query("DELETE FROM sessions WHERE user_id=$1")
                        .bind(target)
                        .execute(&mut *tx)
                        .await?;
                }
            }
            Change::Role(role) => {
                let role = match role {
                    MemberRole::User => "user",
                    MemberRole::Admin => "admin",
                };
                sqlx::query(
                    "UPDATE users SET role=$2::role,stem_admin=false,stem_asked_at=NULL,updated_at=clock_timestamp() WHERE id=$1",
                )
                .bind(target)
                .bind(role)
                .execute(&mut *tx)
                .await?;
            }
            Change::Clean(only) => {
                sqlx::query("UPDATE users SET clean_only=$2,updated_at=clock_timestamp() WHERE id=$1")
                    .bind(target)
                    .bind(only)
                    .execute(&mut *tx)
                    .await?;
                if only {
                    // It was picked without this in mind; a new one follows.
                    sqlx::query("DELETE FROM music_weekly_mixes WHERE user_id=$1")
                        .bind(target)
                        .execute(&mut *tx)
                        .await?;
                }
            }
        }
        still_authorized(&mut tx, &token_hash, admin.actor).await?;
        tx.commit().await?;
        Ok::<_, AdminError>((conflict, joined))
    };
    let (conflict, joined) = match timeout(IO_TIMEOUT, write).await {
        Ok(Ok(done)) => done,
        Ok(Err(error)) => return error.response(),
        Err(_) => return unavailable(ADMIN_UNAVAILABLE),
    };
    if joined {
        state.links.tell(happened::Happened::Joined { user: target });
    }
    if matches!(change_type, ChangeType::Decision) && publish_pending(&state, false).await.is_err()
    {
        return unavailable(ADMIN_UNAVAILABLE);
    }
    if conflict {
        return AdminError::Conflict.response();
    }
    if shut {
        if let Err(response) = billing::stop_paying(&state.db, target).await {
            return response;
        }
    }
    browser_auth::reply(StatusCode::OK, json!({"ok":true}))
}

pub(super) async fn decide(
    AxumState(state): AxumState<State>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    change(state, id, request, ChangeType::Decision).await
}

pub(super) async fn status(
    AxumState(state): AxumState<State>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    change(state, id, request, ChangeType::Status).await
}

pub(super) async fn role(
    AxumState(state): AxumState<State>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    change(state, id, request, ChangeType::Role).await
}

pub(super) async fn clean(
    AxumState(state): AxumState<State>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    change(state, id, request, ChangeType::Clean).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NoInput {}

/// Creates a one-use invite, returned only here.
pub(super) async fn create_invite(
    AxumState(state): AxumState<State>,
    request: Request,
) -> Response {
    invites(state, request, true).await
}

/// Cancels every unused invite, whoever made it.
pub(super) async fn cancel_invites(
    AxumState(state): AxumState<State>,
    request: Request,
) -> Response {
    invites(state, request, false).await
}

async fn invites(state: State, request: Request, create: bool) -> Response {
    let Ok(_slot) = ADMIN_SLOTS.try_acquire() else {
        return unavailable(ADMIN_UNAVAILABLE);
    };
    if let Err(response) = browser_request(&state, request.headers(), true) {
        return response;
    }
    let token_hash = match session_hash(request.headers()) {
        Ok(token) => token,
        Err(response) => return response,
    };
    if let Err(response) = json_body::<NoInput>(request, ADMIN_BODY_LIMIT).await {
        return response;
    }
    let write = async {
        let mut tx = state.db.begin().await?;
        transaction_limits(&mut tx).await?;
        let admin = locked_admin(&mut tx, &token_hash, None).await?;
        let reply = if create {
            let mut secret = [0u8; 32];
            OsRng
                .try_fill_bytes(&mut secret)
                .map_err(|_| AdminError::Storage)?;
            let invite = URL_SAFE_NO_PAD.encode(secret);
            sqlx::query("DELETE FROM invites WHERE expires_at<=clock_timestamp()")
                .execute(&mut *tx)
                .await?;
            sqlx::query("INSERT INTO invites(token_hash,created_by,expires_at) VALUES($1,$2,clock_timestamp()+interval '7 days')")
                .bind(hash(&invite)).bind(admin.actor).execute(&mut *tx).await?;
            json!({"invite":invite})
        } else {
            sqlx::query("DELETE FROM invites").execute(&mut *tx).await?;
            json!({"ok":true})
        };
        still_authorized(&mut tx, &token_hash, admin.actor).await?;
        tx.commit().await?;
        Ok::<_, AdminError>(reply)
    };
    match timeout(IO_TIMEOUT, write).await {
        Ok(Ok(reply)) => browser_auth::reply(StatusCode::OK, reply),
        Ok(Err(error)) => error.response(),
        Err(_) => unavailable(ADMIN_UNAVAILABLE),
    }
}

// No look-alike characters: people read this password out or type it on a phone.
pub(super) fn temporary_password() -> Result<String, ()> {
    const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789";
    let mut bytes = [0u8; 16];
    OsRng
        .try_fill_bytes(&mut bytes)
        .map_err(|_| ())?;
    Ok(bytes
        .iter()
        .map(|b| ALPHABET[*b as usize % ALPHABET.len()] as char)
        .collect())
}

// Someone who forgot their password has often used up their sign-in attempts too.
// Best effort: the new password must reach the admin even without Redis.
async fn forget_attempts(state: &State, email: &str, user: Uuid) {
    let clear = async {
        let mut connection = state.redis.get_multiplexed_async_connection().await?;
        redis::cmd("DEL")
            .arg(format!(
                "mint:rl:login:email:{}",
                email.to_ascii_lowercase()
            ))
            .arg(format!("mint:rl:password:user:{user}"))
            .query_async::<i64>(&mut connection)
            .await
    };
    let _ = timeout(IO_TIMEOUT, clear).await;
}

/// Replaces a member's forgotten password with a random one, returned only here,
/// and ends all their sessions.
pub(super) async fn reset_password(
    AxumState(state): AxumState<State>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    let Ok(_slot) = ADMIN_SLOTS.try_acquire() else {
        return unavailable(ADMIN_UNAVAILABLE);
    };
    if let Err(response) = browser_request(&state, request.headers(), true) {
        return response;
    }
    let token_hash = match session_hash(request.headers()) {
        Ok(token) => token,
        Err(response) => return response,
    };
    let Some(target) = canonical_uuid(&id) else {
        return browser_auth::fail(StatusCode::BAD_REQUEST, "Invalid account ID.");
    };
    if let Err(response) = json_body::<NoInput>(request, ADMIN_BODY_LIMIT).await {
        return response;
    }
    let write = async {
        let mut tx = state.db.begin().await?;
        transaction_limits(&mut tx).await?;
        let admin = locked_admin(&mut tx, &token_hash, Some(target)).await?;
        if target == admin.actor {
            return Err(AdminError::OwnPassword);
        }
        match admin.target_status.as_deref() {
            None => return Err(AdminError::Missing),
            Some("active") => {}
            Some(_) => return Err(AdminError::Conflict),
        }
        let password = temporary_password().map_err(|()| AdminError::Storage)?;
        let password_hash = hash_password(state.password_slots.clone(), password.clone())
            .await
            .map_err(|()| AdminError::Storage)?;
        let email = sqlx::query_scalar::<_, String>(
            "UPDATE users SET password_hash=$2,updated_at=clock_timestamp() WHERE id=$1 RETURNING email",
        )
        .bind(target)
        .bind(password_hash)
        .fetch_one(&mut *tx)
        .await?;
        sqlx::query("DELETE FROM sessions WHERE user_id=$1")
            .bind(target)
            .execute(&mut *tx)
            .await?;
        still_authorized(&mut tx, &token_hash, admin.actor).await?;
        tx.commit().await?;
        Ok::<_, AdminError>((password, email))
    };
    match timeout(IO_TIMEOUT, write).await {
        Ok(Ok((password, email))) => {
            forget_attempts(&state, &email, target).await;
            browser_auth::reply(StatusCode::OK, json!({"password":password}))
        }
        Ok(Err(error)) => error.response(),
        Err(_) => unavailable(ADMIN_UNAVAILABLE),
    }
}

// Callers hold the user row, which every session writer locks first.
async fn end_other_sessions(
    tx: &mut Transaction<'_, Postgres>,
    token_hash: &str,
    user: Uuid,
) -> Result<(), AdminError> {
    still_authorized(tx, token_hash, user).await?;
    sqlx::query("DELETE FROM sessions WHERE user_id=$1 AND id<>$2")
        .bind(user)
        .bind(token_hash)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PasswordInput {
    current: String,
    password: String,
    confirm: String,
}

fn field_errors(errors: Map<String, Value>) -> Response {
    browser_auth::reply(StatusCode::BAD_REQUEST, json!({"fieldErrors": errors}))
}

/// The signed-in member and their password hash, if they ever chose a password.
pub(super) async fn caller(
    state: &State,
    token_hash: &str,
    trouble: &'static str,
) -> Result<(Uuid, Option<String>), Response> {
    let row = timeout(
        IO_TIMEOUT,
        sqlx::query_as::<_, (Uuid, Option<String>)>(
            "SELECT u.id,u.password_hash FROM sessions s JOIN users u ON u.id=s.user_id \
             WHERE s.id=$1 AND s.expires_at>clock_timestamp() AND u.status='active'",
        )
        .bind(token_hash)
        .fetch_optional(&state.db),
    )
    .await;
    match row {
        Ok(Ok(Some(row))) => Ok(row),
        Ok(Ok(None)) => Err(AdminError::Unauthenticated.response()),
        _ => Err(unavailable(trouble)),
    }
}

/// Asks for the password again before something big. Guesses are limited. Whoever has none has to have
/// proved at Stem just now that it's them.
pub(super) async fn check_current(
    state: &State,
    token_hash: &str,
    user: Uuid,
    phc: Option<&str>,
    password: String,
    trouble: &'static str,
) -> Result<(), Response> {
    let Some(phc) = phc else {
        let proved = sqlx::query_scalar::<_, bool>(
            "SELECT coalesce(stem_proved_at>now()-interval '10 minutes',false) FROM sessions WHERE id=$1 AND user_id=$2",
        )
        .bind(token_hash)
        .bind(user)
        .fetch_optional(&state.db);
        return match timeout(IO_TIMEOUT, proved).await {
            Ok(Ok(Some(true))) => Ok(()),
            Ok(Ok(_)) => Err(browser_auth::reply(
                StatusCode::FORBIDDEN,
                json!({"error":"Confirm with Stem that it's you, then try again.","confirm":true}),
            )),
            _ => Err(unavailable(trouble)),
        };
    };
    match limit(state, &format!("password:user:{user}"), 8, 900).await {
        Ok(true) => {}
        Ok(false) => {
            let mut response = browser_auth::fail(
                StatusCode::TOO_MANY_REQUESTS,
                "Too many attempts. Wait 15 minutes and try again.",
            );
            response
                .headers_mut()
                .insert(header::RETRY_AFTER, HeaderValue::from_static("900"));
            return Err(response);
        }
        Err(()) => return Err(unavailable(trouble)),
    }
    match browser_auth::verify_password(state.password_slots.clone(), phc.to_owned(), password).await {
        Ok(true) => Ok(()),
        Ok(false) => Err(field_errors(Map::from_iter([(
            "current".into(),
            json!("That isn't your current password."),
        )]))),
        Err(()) => Err(unavailable(trouble)),
    }
}

/// Changes the signed-in member's own password and ends their other sessions.
/// A wrong current password is a field error, so clients do not take it for an
/// expired session.
pub(super) async fn change_password(
    AxumState(state): AxumState<State>,
    request: Request,
) -> Response {
    let Ok(_slot) = state.login_slots.clone().try_acquire_owned() else {
        return unavailable(PASSWORD_UNAVAILABLE);
    };
    if let Err(response) = browser_request(&state, request.headers(), true) {
        return response;
    }
    let token_hash = match session_hash(request.headers()) {
        Ok(token) => token,
        Err(response) => return response,
    };
    let input = match json_body::<PasswordInput>(request, REGISTRATION_BODY_LIMIT).await {
        Ok(input) => input,
        Err(response) => return response,
    };
    let (user, old_hash) = match caller(&state, &token_hash, PASSWORD_UNAVAILABLE).await {
        Ok(caller) => caller,
        Err(response) => return response,
    };
    let mut errors = Map::new();
    check_new_password(&mut errors, &input.password, Some(&input.confirm));
    if !errors.is_empty() {
        return field_errors(errors);
    }
    if let Err(response) =
        check_current(&state, &token_hash, user, old_hash.as_deref(), input.current, PASSWORD_UNAVAILABLE).await
    {
        return response;
    }
    let Ok(new_hash) = hash_password(state.password_slots.clone(), input.password).await else {
        return unavailable(PASSWORD_UNAVAILABLE);
    };
    let write = async {
        let mut tx = state.db.begin().await?;
        transaction_limits(&mut tx).await?;
        // Nothing to update means the password was changed or the account was
        // suspended after the check above, so the old session no longer counts.
        let changed = sqlx::query(
            "UPDATE users SET password_hash=$3,updated_at=clock_timestamp() \
             WHERE id=$1 AND password_hash IS NOT DISTINCT FROM $2 AND status='active'",
        )
        .bind(user)
        .bind(&old_hash)
        .bind(new_hash)
        .execute(&mut *tx)
        .await?;
        if changed.rows_affected() != 1 {
            return Err(AdminError::Unauthenticated);
        }
        end_other_sessions(&mut tx, &token_hash, user).await?;
        tx.commit().await?;
        Ok::<_, AdminError>(())
    };
    match timeout(IO_TIMEOUT, write).await {
        Ok(Ok(())) => browser_auth::reply(StatusCode::OK, json!({"ok":true})),
        Ok(Err(AdminError::Unauthenticated)) => AdminError::Unauthenticated.response(),
        _ => unavailable(PASSWORD_UNAVAILABLE),
    }
}

async fn deletion_limits(tx: &mut Transaction<'_, Postgres>) -> Result<(), AdminError> {
    sqlx::query(
        "SELECT set_config('lock_timeout','3s',true),set_config('statement_timeout','20s',true)",
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Deletes the account of someone who already can't sign in, and everything that is only theirs.
pub(super) async fn delete(
    AxumState(state): AxumState<State>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    let Ok(_slot) = ADMIN_SLOTS.try_acquire() else {
        return unavailable(ADMIN_UNAVAILABLE);
    };
    if let Err(response) = browser_request(&state, request.headers(), true) {
        return response;
    }
    let token_hash = match session_hash(request.headers()) {
        Ok(token) => token,
        Err(response) => return response,
    };
    let Some(target) = canonical_uuid(&id) else {
        return browser_auth::fail(StatusCode::BAD_REQUEST, "Invalid account ID.");
    };
    if let Err(response) = json_body::<NoInput>(request, ADMIN_BODY_LIMIT).await {
        return response;
    }
    let write = async {
        let mut tx = state.db.begin().await?;
        deletion_limits(&mut tx).await?;
        let admin = locked_admin(&mut tx, &token_hash, Some(target)).await?;
        if target == admin.actor {
            return Err(AdminError::OwnAccount);
        }
        match admin.target_status.as_deref() {
            None => return Err(AdminError::Missing),
            Some("disabled" | "denied") => {}
            Some(_) => return Err(AdminError::Conflict),
        }
        let removed = account_removal::remove(&mut tx, target, Some(admin.actor)).await?;
        still_authorized(&mut tx, &token_hash, admin.actor).await?;
        tx.commit().await?;
        Ok::<_, AdminError>(removed)
    };
    match timeout(DELETE_TIMEOUT, write).await {
        Ok(Ok(removed)) => {
            removed.finish(&state).await;
            browser_auth::reply(StatusCode::OK, json!({"ok":true}))
        }
        Ok(Err(error)) => error.response(),
        Err(_) => unavailable(ADMIN_UNAVAILABLE),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeleteInput {
    current: String,
}

/// Deletes the signed-in member's own account, after asking for their password.
pub(super) async fn delete_own(
    AxumState(state): AxumState<State>,
    request: Request,
) -> Response {
    let Ok(_slot) = state.login_slots.clone().try_acquire_owned() else {
        return unavailable(DELETE_UNAVAILABLE);
    };
    if let Err(response) = browser_request(&state, request.headers(), true) {
        return response;
    }
    let token_hash = match session_hash(request.headers()) {
        Ok(token) => token,
        Err(response) => return response,
    };
    let input = match json_body::<DeleteInput>(request, REGISTRATION_BODY_LIMIT).await {
        Ok(input) => input,
        Err(response) => return response,
    };
    let (user, phc) = match caller(&state, &token_hash, DELETE_UNAVAILABLE).await {
        Ok(caller) => caller,
        Err(response) => return response,
    };
    if let Err(response) =
        check_current(&state, &token_hash, user, phc.as_deref(), input.current, DELETE_UNAVAILABLE).await
    {
        return response;
    }
    // Nobody goes on paying for an account that is gone.
    if let Err(response) = billing::stop_paying(&state.db, user).await {
        return response;
    }
    let write = async {
        let mut tx = state.db.begin().await?;
        deletion_limits(&mut tx).await?;
        // Holding every admin too means two of them can't both leave thinking the other stays.
        let held: Vec<(Uuid, bool)> = sqlx::query_as(
            "SELECT id,role='admin' FROM users WHERE status='active' AND (id=$1 OR role='admin') \
             AND (id<>$1 OR password_hash IS NOT DISTINCT FROM $2) ORDER BY id FOR UPDATE",
        )
        .bind(user)
        .bind(&phc)
        .fetch_all(&mut *tx)
        .await?;
        let Some((_, admin)) = held.iter().find(|(id, _)| *id == user) else {
            return Err(AdminError::Unauthenticated);
        };
        let heir = held.iter().map(|(id, _)| *id).find(|id| *id != user);
        if *admin && heir.is_none() {
            return Err(AdminError::LastAdmin);
        }
        still_authorized(&mut tx, &token_hash, user).await?;
        let removed = account_removal::remove(&mut tx, user, heir).await?;
        tx.commit().await?;
        Ok::<_, AdminError>(removed)
    };
    match timeout(DELETE_TIMEOUT, write).await {
        Ok(Ok(removed)) => {
            removed.finish(&state).await;
            browser_auth::reply(StatusCode::OK, json!({"ok":true}))
        }
        Ok(Err(AdminError::Storage)) | Err(_) => unavailable(DELETE_UNAVAILABLE),
        Ok(Err(error)) => error.response(),
    }
}

/// Ends every session of the signed-in member except the calling one.
pub(super) async fn sign_out_others(
    AxumState(state): AxumState<State>,
    request: Request,
) -> Response {
    if let Err(response) = browser_request(&state, request.headers(), true) {
        return response;
    }
    let token_hash = match session_hash(request.headers()) {
        Ok(token) => token,
        Err(response) => return response,
    };
    if let Err(response) = json_body::<NoInput>(request, ADMIN_BODY_LIMIT).await {
        return response;
    }
    let write = async {
        let mut tx = state.db.begin().await?;
        transaction_limits(&mut tx).await?;
        // Holding the user row keeps a sign-in or device write from racing this.
        let user = sqlx::query_scalar::<_, Uuid>(
            "SELECT id FROM users WHERE status='active' AND id=(SELECT user_id FROM sessions WHERE id=$1) FOR UPDATE",
        )
        .bind(&token_hash)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(AdminError::Unauthenticated)?;
        end_other_sessions(&mut tx, &token_hash, user).await?;
        tx.commit().await?;
        Ok::<_, AdminError>(())
    };
    match timeout(IO_TIMEOUT, write).await {
        Ok(Ok(())) => browser_auth::reply(StatusCode::OK, json!({"ok":true})),
        Ok(Err(AdminError::Unauthenticated)) => AdminError::Unauthenticated.response(),
        _ => unavailable("Your other devices can't be signed out right now. Try again later."),
    }
}

#[cfg(test)]
#[path = "browser_accounts_tests.rs"]
pub(crate) mod tests;
