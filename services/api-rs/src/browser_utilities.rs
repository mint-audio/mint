//! Browser issue reports.
use super::*;
use chrono::SecondsFormat;
use serde_json::{json, Value};
use sqlx::{postgres::PgRow, Postgres, Transaction};
use unicode_normalization::UnicodeNormalization;

const REPORT_BODY_LIMIT: usize = 8 * 1024;
const REPORT_FAILURE: &str = "Your report couldn't be sent. Try again in a moment.";
static UTILITY_SLOTS: Semaphore = Semaphore::const_new(32);

pub(super) fn routes() -> Router<State> {
    Router::new()
        .route("/api/issue-reports", axum::routing::post(report))
        .route("/api/admin/issue-reports", get(admin_reports))
        .route("/api/admin/issue-reports/search", get(search_reports))
        .route("/api/admin/issue-reports/{id}", get(report_detail))
        .route(
            "/api/admin/issue-reports/{id}/notes",
            axum::routing::post(add_note),
        )
        .route(
            "/api/admin/issue-reports/{id}/resolve",
            axum::routing::post(resolve_report),
        )
        .route(
            "/api/admin/issue-reports/{id}/reopen",
            axum::routing::post(reopen_report),
        )
        .layer(middleware::from_fn(browser_transport))
}

pub(super) async fn browser_transport(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    response
        .headers_mut()
        .insert(header::VARY, HeaderValue::from_static("Cookie"));
    response
}

fn fail(status: StatusCode, message: &'static str) -> Response {
    browser_auth::fail(status, message)
}

fn fetch_site_allowed(headers: &HeaderMap, same_origin_only: bool) -> bool {
    let mut values = headers.get_all("sec-fetch-site").iter();
    let Some(value) = values.next() else {
        return true;
    };
    if values.next().is_some() {
        return false;
    }
    value.to_str().is_ok_and(|value| {
        value.eq_ignore_ascii_case("same-origin")
            || value.eq_ignore_ascii_case("none")
            || (!same_origin_only && value.eq_ignore_ascii_case("same-site"))
    })
}

// State::connect appends the canonical PUBLIC_URL origin after allowed origins.
pub(super) fn same_origin(state: &State, headers: &HeaderMap, required: bool) -> bool {
    let mut values = headers.get_all(header::ORIGIN).iter();
    let Some(value) = values.next() else {
        return !required && fetch_site_allowed(headers, true);
    };
    values.next().is_none()
        && value
            .to_str()
            .ok()
            .zip(state.browser_origins.last())
            .is_some_and(|(origin, public)| origin == public)
        && fetch_site_allowed(headers, true)
}

pub(super) fn browser_credentials(headers: &HeaderMap) -> Result<(), Response> {
    if headers.contains_key(header::AUTHORIZATION) {
        Err(fail(
            StatusCode::BAD_REQUEST,
            "Browser credentials required.",
        ))
    } else {
        Ok(())
    }
}

fn js_whitespace(c: char) -> bool {
    matches!(
        c,
        '\u{0009}'..='\u{000d}' | '\u{0020}' | '\u{00a0}' | '\u{1680}' |
        '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' |
        '\u{205f}' | '\u{3000}' | '\u{feff}'
    )
}

fn clean_text(value: &str, multiline: bool) -> String {
    let normalized: String = value.nfc().collect();
    let mut cleaned = String::new();
    let mut chars = normalized.chars().peekable();
    while let Some(c) = chars.next() {
        if matches!(c, '\u{0000}'..='\u{0008}' | '\u{000b}' | '\u{000c}' |
            '\u{000e}'..='\u{001f}' | '\u{007f}' | '\u{202a}'..='\u{202e}' |
            '\u{2066}'..='\u{2069}')
        {
            continue;
        }
        if c == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            cleaned.push('\n');
        } else {
            cleaned.push(c);
        }
    }
    let collapsed = if multiline {
        let mut result = String::with_capacity(cleaned.len());
        let mut newlines = 0;
        for c in cleaned.chars() {
            if c == '\n' {
                newlines += 1;
                if newlines <= 2 {
                    result.push(c);
                }
            } else {
                newlines = 0;
                result.push(c);
            }
        }
        result
    } else {
        let mut result = String::with_capacity(cleaned.len());
        let mut space = false;
        for c in cleaned.chars() {
            if js_whitespace(c) {
                if !space {
                    result.push(' ');
                }
                space = true;
            } else {
                space = false;
                result.push(c);
            }
        }
        result
    };
    collapsed.trim_matches(js_whitespace).to_owned()
}

struct ReportInput {
    category: String,
    message: String,
    context: Option<String>,
    track: Option<Uuid>,
}

fn parse_report(value: &Value) -> Result<ReportInput, &'static str> {
    let object = value
        .as_object()
        .ok_or("Check the report details and try again.")?;
    let category = object
        .get("category")
        .and_then(Value::as_str)
        .filter(|value| {
            matches!(
                *value,
                "playback" | "lyrics" | "music-info" | "app" | "other"
            )
        })
        .ok_or("Choose what the problem is about.")?;
    let message = clean_text(
        object
            .get("message")
            .and_then(Value::as_str)
            .ok_or("Tell us what went wrong.")?,
        true,
    );
    if message.is_empty() {
        return Err("Tell us what went wrong.");
    }
    if message.encode_utf16().count() > 2000 {
        return Err("Keep your report under 2,000 characters.");
    }
    let context = match object.get("context") {
        None | Some(Value::Null) => None,
        Some(Value::String(value)) => {
            let value = clean_text(value, false);
            if value.encode_utf16().count() > 300 {
                return Err("Check the report details and try again.");
            }
            (!value.is_empty()).then_some(value)
        }
        _ => return Err("Check the report details and try again."),
    };
    Ok(ReportInput {
        category: category.to_owned(),
        message,
        context,
        // Only a shortcut for whoever fixes it, so one that can't be read is left out.
        track: object
            .get("trackId")
            .and_then(Value::as_str)
            .and_then(music_state_routes::uuid),
    })
}

pub(super) async fn bounded_json(
    request: Request,
    limit: usize,
    too_large: &'static str,
    invalid: &'static str,
) -> Result<Value, Response> {
    if request
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok())
        .is_some_and(|length| length > limit as u64)
    {
        return Err(fail(StatusCode::PAYLOAD_TOO_LARGE, too_large));
    }
    let bytes = match timeout(IO_TIMEOUT, to_bytes(request.into_body(), limit)).await {
        Ok(Ok(bytes)) => bytes,
        Ok(Err(_)) => return Err(fail(StatusCode::PAYLOAD_TOO_LARGE, too_large)),
        Err(_) => return Err(fail(StatusCode::REQUEST_TIMEOUT, "Request body timed out.")),
    };
    serde_json::from_slice(&bytes).map_err(|_| fail(StatusCode::BAD_REQUEST, invalid))
}

#[derive(Debug)]
pub(super) enum UtilityError {
    Unauthenticated,
    Forbidden,
    RateLimited,
    NotFound,
    Storage,
}

impl From<sqlx::Error> for UtilityError {
    fn from(_: sqlx::Error) -> Self {
        Self::Storage
    }
}

pub(super) type LockedFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, UtilityError>> + Send + 'a>>;

// User-before-session row locks serialize authorization with revocation and
// role changes; the worker retains the transaction if the client disconnects.
pub(super) async fn locked_operation<T, F>(
    state: &State,
    session: &PlaybackSession,
    admin: bool,
    operation: F,
) -> Result<T, UtilityError>
where
    T: Send + 'static,
    F: for<'a> FnOnce(&'a mut Transaction<'static, Postgres>) -> LockedFuture<'a, T>
        + Send
        + 'static,
{
    let state = state.clone();
    let session = session.clone();
    tokio::spawn(async move {
        let _slot = UTILITY_SLOTS
            .try_acquire()
            .map_err(|_| UtilityError::Storage)?;
        timeout(Duration::from_secs(20), async move {
            let mut tx = state.db.begin().await?;
            sqlx::query(
                "SELECT set_config('lock_timeout','5s',true),set_config('statement_timeout','10s',true)",
            )
            .execute(&mut *tx)
            .await?;
            let user = sqlx::query(
                "SELECT role::text AS role,status::text AS status FROM users WHERE id=$1 FOR SHARE",
            )
            .bind(session.user_id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(UtilityError::Unauthenticated)?;
            if user.try_get::<String, _>("status")? != "active" {
                return Err(UtilityError::Unauthenticated);
            }
            let role = user.try_get::<String, _>("role")?;
            let active = sqlx::query_scalar::<_, String>(
                "SELECT id FROM sessions WHERE id=$1 AND user_id=$2 AND expires_at>clock_timestamp() \
                 FOR SHARE",
            )
            .bind(&session.hash)
            .bind(session.user_id)
            .fetch_optional(&mut *tx)
            .await?;
            if active.is_none() {
                return Err(UtilityError::Unauthenticated);
            }
            if admin && role != "admin" {
                return Err(UtilityError::Forbidden);
            }
            let result = operation(&mut tx).await?;
            let active = sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT 1 FROM sessions WHERE id=$1 AND user_id=$2 \
                 AND expires_at>clock_timestamp())",
            )
            .bind(&session.hash)
            .bind(session.user_id)
            .fetch_one(&mut *tx)
            .await?;
            if !active {
                return Err(UtilityError::Unauthenticated);
            }
            tx.commit().await?;
            Ok(result)
        })
        .await
        .map_err(|_| UtilityError::Storage)?
    })
    .await
    .map_err(|_| UtilityError::Storage)?
}

fn issue_error(error: UtilityError) -> Response {
    match error {
        UtilityError::Unauthenticated => {
            fail(StatusCode::UNAUTHORIZED, "Sign in to report an issue.")
        }
        UtilityError::RateLimited => fail(
            StatusCode::TOO_MANY_REQUESTS,
            "You've sent several reports recently. Try again a little later.",
        ),
        _ => fail(StatusCode::INTERNAL_SERVER_ERROR, REPORT_FAILURE),
    }
}

fn admin_error(error: UtilityError) -> Response {
    match error {
        UtilityError::Unauthenticated => fail(StatusCode::UNAUTHORIZED, "Sign in again."),
        UtilityError::Forbidden => fail(StatusCode::FORBIDDEN, "Admin access required."),
        UtilityError::NotFound => fail(StatusCode::NOT_FOUND, "That report could not be found."),
        _ => fail(
            StatusCode::SERVICE_UNAVAILABLE,
            "Issue reports are unavailable. Try again later.",
        ),
    }
}

pub(super) fn timestamp(value: DateTime<Utc>) -> String {
    value.to_rfc3339_opts(SecondsFormat::Millis, true)
}

async fn submit_report(state: State, session: PlaybackSession, request: Request) -> Response {
    if !browser_auth::json_content_type(request.headers()) {
        return fail(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "Send the report as JSON.",
        );
    }
    let value = match bounded_json(
        request,
        REPORT_BODY_LIMIT,
        "That report is too large.",
        "Check the report details and try again.",
    )
    .await
    {
        Ok(value) => value,
        Err(response) => return response,
    };
    let input = match parse_report(&value) {
        Ok(input) => input,
        Err(message) => return fail(StatusCode::BAD_REQUEST, message),
    };
    let user = session.user_id;
    let result = locked_operation(&state, &session, false, move |tx| {
        Box::pin(async move {
            sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,784))")
                .bind(user.to_string())
                .execute(&mut **tx)
                .await?;
            let row = sqlx::query(
                "SELECT count(*) FILTER (WHERE created_at>clock_timestamp()-interval '10 minutes') AS recent, \
                 count(*) FILTER (WHERE created_at>clock_timestamp()-interval '24 hours') AS daily \
                 FROM issue_reports WHERE user_id=$1",
            )
            .bind(user)
            .fetch_one(&mut **tx)
            .await?;
            if row.try_get::<i64, _>("recent")? >= 5 || row.try_get::<i64, _>("daily")? >= 20 {
                return Err(UtilityError::RateLimited);
            }
            let row = sqlx::query(
                "INSERT INTO issue_reports(user_id,category,message,context,track_id,created_at) \
                 VALUES($1,$2,$3,$4,(SELECT id FROM tracks WHERE id=$5 AND source IS DISTINCT FROM 'upload'),clock_timestamp()) RETURNING id,created_at",
            )
            .bind(user)
            .bind(input.category)
            .bind(input.message)
            .bind(input.context)
            .bind(input.track)
            .fetch_one(&mut **tx)
            .await?;
            Ok(json!({
                "id":row.try_get::<Uuid,_>("id")?,
                "createdAt":timestamp(row.try_get("created_at")?),
            }))
        })
    })
    .await;
    match result {
        Ok(value) => browser_auth::reply(StatusCode::CREATED, value),
        Err(error) => issue_error(error),
    }
}

async fn report(AxumState(state): AxumState<State>, request: Request) -> Response {
    if !same_origin(&state, request.headers(), true) {
        return fail(StatusCode::FORBIDDEN, "Same-origin requests only.");
    }
    if let Err(response) = browser_credentials(request.headers()) {
        return response;
    }
    let session =
        match browser_session(&state, request.headers(), "Sign in to report an issue.").await {
            Ok(session) => session,
            Err(response) => return response,
        };
    submit_report(state, session, request).await
}

fn report_view(row: PgRow) -> Result<Value, UtilityError> {
    let reporter_name: Option<String> = row.try_get("reporter_name")?;
    let reporter_email: Option<String> = row.try_get("reporter_email")?;
    let reporter = match (reporter_name, reporter_email) {
        (Some(name), Some(email)) if !name.is_empty() && !email.is_empty() => {
            Some(json!({"name":name,"email":email}))
        }
        _ => None,
    };
    let resolved_at: Option<DateTime<Utc>> = row.try_get("resolved_at")?;
    Ok(json!({
        "id": row.try_get::<Uuid,_>("id")?,
        "category": row.try_get::<String,_>("category")?,
        "message": row.try_get::<String,_>("message")?,
        "context": row.try_get::<Option<String>,_>("context")?,
        "trackId": row.try_get::<Option<Uuid>,_>("track_id")?,
        "status": row.try_get::<String,_>("status")?,
        "createdAt": timestamp(row.try_get("created_at")?),
        "resolvedAt": resolved_at.map(timestamp),
        "reporter": reporter,
        "resolvedBy": row.try_get::<Option<String>,_>("resolver_name")?,
        "noteCount": row.try_get::<i64,_>("note_count")?,
    }))
}

const REPORT_COLUMNS: &str =
    "SELECT r.id,r.category,r.message,r.context,r.track_id,r.status,r.created_at,r.resolved_at, \
     reporter.name AS reporter_name,reporter.email AS reporter_email,resolver.name AS resolver_name, \
     (SELECT count(*) FROM issue_report_notes n WHERE n.report_id=r.id) AS note_count \
     FROM issue_reports r LEFT JOIN users reporter ON reporter.id=r.user_id \
     LEFT JOIN users resolver ON resolver.id=r.resolved_by";

async fn admin_reports(AxumState(state): AxumState<State>, request: Request) -> Response {
    if !same_origin(&state, request.headers(), false) {
        return fail(StatusCode::FORBIDDEN, "Same-origin requests only.");
    }
    if let Err(response) = browser_credentials(request.headers()) {
        return response;
    }
    let session = match browser_session(&state, request.headers(), "Sign in again.").await {
        Ok(session) => session,
        Err(response) => return response,
    };
    let result = locked_operation(&state, &session, true, |tx| {
        Box::pin(async move {
            let open = sqlx::query(&format!(
                "{REPORT_COLUMNS} WHERE r.status='open' ORDER BY r.created_at DESC,r.id ASC LIMIT 200"
            ))
            .fetch_all(&mut **tx)
            .await?
            .into_iter()
            .map(report_view)
            .collect::<Result<Vec<_>, _>>()?;
            let resolved = sqlx::query(&format!(
                "{REPORT_COLUMNS} WHERE r.status='resolved' ORDER BY r.resolved_at DESC,r.id ASC LIMIT 25"
            ))
            .fetch_all(&mut **tx)
            .await?
            .into_iter()
            .map(report_view)
            .collect::<Result<Vec<_>, _>>()?;
            let count: i64 =
                sqlx::query_scalar("SELECT count(*) FROM issue_reports WHERE status='open'")
                    .fetch_one(&mut **tx)
                    .await?;
            Ok(json!({"open":open,"resolved":resolved,"openCount":count}))
        })
    })
    .await;
    match result {
        Ok(value) => browser_auth::reply(StatusCode::OK, value),
        Err(error) => admin_error(error),
    }
}

async fn change_report(state: State, id: String, request: Request, resolved: bool) -> Response {
    if !same_origin(&state, request.headers(), true) {
        return fail(StatusCode::FORBIDDEN, "Same-origin requests only.");
    }
    if let Err(response) = browser_credentials(request.headers()) {
        return response;
    }
    let session = match browser_session(&state, request.headers(), "Sign in again.").await {
        Ok(session) => session,
        Err(response) => return response,
    };
    let id = match Uuid::parse_str(&id) {
        Ok(parsed) if parsed.hyphenated().to_string().eq_ignore_ascii_case(&id) => parsed,
        _ => return fail(StatusCode::BAD_REQUEST, "That report could not be found."),
    };
    let admin = session.user_id;
    let result = locked_operation(&state, &session, true, move |tx| {
        Box::pin(async move {
            sqlx::query(
                "UPDATE issue_reports SET status=$2, \
                 resolved_at=CASE WHEN $2='resolved' THEN clock_timestamp() ELSE NULL END, \
                 resolved_by=CASE WHEN $2='resolved' THEN $3 ELSE NULL END, \
                 updated_at=clock_timestamp() WHERE id=$1 AND status<>$2",
            )
            .bind(id)
            .bind(if resolved { "resolved" } else { "open" })
            .bind(admin)
            .execute(&mut **tx)
            .await?;
            Ok(())
        })
    })
    .await;
    match result {
        Ok(()) => browser_auth::reply(StatusCode::OK, json!({"ok":true})),
        Err(error) => admin_error(error),
    }
}

async fn resolve_report(
    AxumState(state): AxumState<State>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    change_report(state, id, request, true).await
}

async fn reopen_report(
    AxumState(state): AxumState<State>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    change_report(state, id, request, false).await
}

async fn admin_session(
    state: &State,
    headers: &HeaderMap,
    mutating: bool,
) -> Result<PlaybackSession, Response> {
    if !same_origin(state, headers, mutating) {
        return Err(fail(StatusCode::FORBIDDEN, "Same-origin requests only."));
    }
    browser_credentials(headers)?;
    browser_session(state, headers, "Sign in again.").await
}

fn report_id(id: &str) -> Result<Uuid, Response> {
    match Uuid::parse_str(id) {
        Ok(parsed) if parsed.hyphenated().to_string().eq_ignore_ascii_case(id) => Ok(parsed),
        _ => Err(fail(
            StatusCode::BAD_REQUEST,
            "That report could not be found.",
        )),
    }
}

fn like_pattern(text: &str) -> String {
    let escaped: String = text
        .chars()
        .flat_map(|c| match c {
            '\\' | '%' | '_' => vec!['\\', c],
            other => vec![other],
        })
        .collect();
    format!("%{escaped}%")
}

async fn search_reports(AxumState(state): AxumState<State>, request: Request) -> Response {
    let session = match admin_session(&state, request.headers(), false).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    let mut status: Option<String> = None;
    let mut category: Option<String> = None;
    let mut text: Option<String> = None;
    let (mut limit, mut offset) = (50i64, 0i64);
    for (key, value) in url::form_urlencoded::parse(request.uri().query().unwrap_or("").as_bytes())
    {
        match key.as_ref() {
            "status" if value == "open" || value == "resolved" => status = Some(value.into()),
            "status" if value == "all" || value.is_empty() => {}
            "category" if !value.is_empty() => category = Some(value.into()),
            "q" if !value.trim().is_empty() => {
                text = Some(like_pattern(&value.trim().chars().take(200).collect::<String>()))
            }
            "limit" => limit = value.parse::<i64>().unwrap_or(50).clamp(1, 100),
            "offset" => offset = value.parse::<i64>().unwrap_or(0).clamp(0, 100_000),
            "status" => return fail(StatusCode::BAD_REQUEST, "Status must be open, resolved or all."),
            _ => {}
        }
    }
    let result = locked_operation(&state, &session, true, move |tx| {
        Box::pin(async move {
            let filter = "WHERE ($1::text IS NULL OR r.status=$1) AND ($2::text IS NULL OR r.category=$2) \
                AND ($3::text IS NULL OR r.message ILIKE $3 OR r.context ILIKE $3 \
                OR reporter.email ILIKE $3 OR reporter.name ILIKE $3)";
            let reports = sqlx::query(&format!(
                "{REPORT_COLUMNS} {filter} ORDER BY r.created_at DESC,r.id ASC LIMIT $4 OFFSET $5"
            ))
            .bind(&status)
            .bind(&category)
            .bind(&text)
            .bind(limit)
            .bind(offset)
            .fetch_all(&mut **tx)
            .await?
            .into_iter()
            .map(report_view)
            .collect::<Result<Vec<_>, _>>()?;
            let total: i64 = sqlx::query_scalar(&format!(
                "SELECT count(*) FROM issue_reports r LEFT JOIN users reporter ON reporter.id=r.user_id {filter}"
            ))
            .bind(&status)
            .bind(&category)
            .bind(&text)
            .fetch_one(&mut **tx)
            .await?;
            Ok(json!({"reports":reports,"total":total,"limit":limit,"offset":offset}))
        })
    })
    .await;
    match result {
        Ok(value) => browser_auth::reply(StatusCode::OK, value),
        Err(error) => admin_error(error),
    }
}

async fn report_detail(
    AxumState(state): AxumState<State>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    let session = match admin_session(&state, request.headers(), false).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    let id = match report_id(&id) {
        Ok(id) => id,
        Err(response) => return response,
    };
    let result = locked_operation(&state, &session, true, move |tx| {
        Box::pin(async move {
            let row = sqlx::query(&format!("{REPORT_COLUMNS} WHERE r.id=$1"))
                .bind(id)
                .fetch_optional(&mut **tx)
                .await?
                .ok_or(UtilityError::NotFound)?;
            let mut report = report_view(row)?;
            let notes = sqlx::query(
                "SELECT n.id,n.body,n.created_at,u.name AS author FROM issue_report_notes n \
                 LEFT JOIN users u ON u.id=n.author_id WHERE n.report_id=$1 \
                 ORDER BY n.created_at ASC,n.id ASC LIMIT 200",
            )
            .bind(id)
            .fetch_all(&mut **tx)
            .await?
            .into_iter()
            .map(note_view)
            .collect::<Result<Vec<_>, _>>()?;
            report["notes"] = Value::Array(notes);
            Ok(report)
        })
    })
    .await;
    match result {
        Ok(value) => browser_auth::reply(StatusCode::OK, value),
        Err(error) => admin_error(error),
    }
}

fn note_view(row: PgRow) -> Result<Value, UtilityError> {
    Ok(json!({
        "id": row.try_get::<Uuid,_>("id")?,
        "body": row.try_get::<String,_>("body")?,
        "author": row.try_get::<Option<String>,_>("author")?,
        "createdAt": timestamp(row.try_get("created_at")?),
    }))
}

async fn add_note(
    AxumState(state): AxumState<State>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    let session = match admin_session(&state, request.headers(), true).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    if !browser_auth::json_content_type(request.headers()) {
        return fail(StatusCode::UNSUPPORTED_MEDIA_TYPE, "JSON content required.");
    }
    let id = match report_id(&id) {
        Ok(id) => id,
        Err(response) => return response,
    };
    let body = match bounded_json(request, 8 * 1024, "Note is too large.", "Invalid note.").await {
        Ok(value) => value,
        Err(response) => return response,
    };
    let note: String = body
        .get("body")
        .and_then(Value::as_str)
        .unwrap_or("")
        .nfc()
        .collect::<String>()
        .trim()
        .to_string();
    if note.is_empty() || note.chars().count() > 2000 {
        return fail(StatusCode::BAD_REQUEST, "A note must be 1 to 2000 characters.");
    }
    let author = session.user_id;
    let result = locked_operation(&state, &session, true, move |tx| {
        Box::pin(async move {
            let exists: bool =
                sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM issue_reports WHERE id=$1)")
                    .bind(id)
                    .fetch_one(&mut **tx)
                    .await?;
            if !exists {
                return Err(UtilityError::NotFound);
            }
            let row = sqlx::query(
                "WITH n AS (INSERT INTO issue_report_notes(report_id,author_id,body) \
                 VALUES($1,$2,$3) RETURNING id,body,created_at,author_id) \
                 SELECT n.id,n.body,n.created_at,u.name AS author FROM n LEFT JOIN users u ON u.id=n.author_id",
            )
            .bind(id)
            .bind(author)
            .bind(&note)
            .fetch_one(&mut **tx)
            .await?;
            sqlx::query("UPDATE issue_reports SET updated_at=clock_timestamp() WHERE id=$1")
                .bind(id)
                .execute(&mut **tx)
                .await?;
            note_view(row)
        })
    })
    .await;
    match result {
        Ok(value) => browser_auth::reply(StatusCode::CREATED, value),
        Err(error) => admin_error(error),
    }
}
