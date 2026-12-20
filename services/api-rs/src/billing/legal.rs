//! Terms, privacy and the other pages people have to be able to read, and the record of who agreed to which version.
//! Mint brings drafts (`docs/legal`); nothing counts until an administrator has read, changed and published them.
use super::*;

pub(in super::super) const KINDS: [(&str, &str, &str); 5] = [
    ("terms", "Terms of service", include_str!("../../../../docs/legal/terms.md")),
    ("privacy", "Privacy policy", include_str!("../../../../docs/legal/privacy.md")),
    ("refunds", "Refunds and cancelling", include_str!("../../../../docs/legal/refunds.md")),
    ("copyright", "Copyright", include_str!("../../../../docs/legal/copyright.md")),
    ("cookies", "Cookies", include_str!("../../../../docs/legal/cookies.md")),
];
/// What somebody has to agree to; the others only have to be there to read.
const AGREED: &str = "('terms','privacy')";
const LIMIT: usize = 200_000;

pub(super) fn routes() -> Router<State> {
    Router::new()
        .route("/api/legal", get(list))
        .route("/api/legal/accept", axum::routing::post(accept))
        .route("/api/legal/{kind}", get(read))
        .route("/api/admin/legal", get(all))
        .route("/api/admin/legal/{kind}", axum::routing::post(publish))
}

fn title(kind: &str) -> &'static str { KINDS.iter().find(|(name, ..)| *name == kind).map_or("", |(_, title, _)| title) }

/// What this member still has to agree to: a document they never accepted, or one that changed in a way that matters.
pub(in super::super) async fn missing(db: &PgPool, user: Uuid) -> Result<Vec<Value>, sqlx::Error> {
    let rows = sqlx::query(&format!(
        "SELECT d.kind,max(d.version) AS version,coalesce(max(a.version),0)>0 AS changed FROM legal_documents d LEFT JOIN legal_acceptances a ON a.kind=d.kind AND a.user_id=$1 \
         WHERE d.kind IN {AGREED} GROUP BY d.kind HAVING coalesce(max(a.version),0)<max(d.version) FILTER (WHERE d.ask) ORDER BY d.kind DESC"
    )).bind(user).fetch_all(db).await?;
    rows.iter().map(|row| {
        let kind: String = row.try_get("kind")?;
        Ok(json!({"title": title(&kind), "version": row.try_get::<i32, _>("version")?, "changed": row.try_get::<bool, _>("changed")?, "kind": kind}))
    }).collect()
}

/// Agrees to everything as it is now, as part of making an account.
pub(in super::super) async fn accept_all(tx: &mut sqlx::Transaction<'_, sqlx::Postgres>, email: &str) -> Result<(), sqlx::Error> {
    sqlx::query(&format!("INSERT INTO legal_acceptances(user_id,kind,version,place) SELECT u.id,d.kind,max(d.version),'signup' FROM legal_documents d, users u WHERE d.kind IN {AGREED} AND lower(u.email)=lower($1) GROUP BY u.id,d.kind ON CONFLICT DO NOTHING"))
        .bind(email).execute(&mut **tx).await?;
    Ok(())
}

pub(in super::super) async fn published(db: &PgPool) -> Result<Vec<Value>, sqlx::Error> {
    let rows = sqlx::query("SELECT kind,max(version) AS version,max(published_at) AS at FROM legal_documents GROUP BY kind").fetch_all(db).await?;
    let mut list = vec![];
    for (kind, title, _) in KINDS {
        if let Some(row) = rows.iter().find(|row| row.try_get::<String, _>("kind").is_ok_and(|name| name == kind)) {
            list.push(json!({"kind": kind, "title": title, "version": row.try_get::<i32, _>("version")?, "publishedAt": row.try_get::<DateTime<Utc>, _>("at")?}));
        }
    }
    Ok(list)
}

async fn list(AxumState(state): AxumState<State>, headers: HeaderMap) -> Response {
    let work = async {
        let documents = published(&state.db).await.map_err(oops)?;
        let missing = match browser_session(&state, &headers, "").await {
            Ok(session) if !documents.is_empty() => missing(&state.db, session.user_id).await.map_err(oops)?,
            _ => vec![],
        };
        Ok::<_, Response>(reply(StatusCode::OK, json!({"documents": documents, "missing": missing})))
    };
    match timeout(IO_TIMEOUT, work).await { Ok(Ok(response)) | Ok(Err(response)) => response, Err(_) => oops(()) }
}

/// A draft with what the administrator filled in. A part that isn't known yet stays visible as [something].
fn filled(text: &str, data: &Value, origin: &str) -> String {
    let mut text = text.to_owned();
    let plain = |name: &str, otherwise: &str| data[name].as_str().filter(|value| !value.trim().is_empty()).unwrap_or(otherwise).to_owned();
    for (name, value) in [
        ("business", plain("business", "[business name]")), ("address", plain("address", "[address]").replace('\n', ", ")), ("country", plain("country", "[country or state]")),
        ("email", plain("email", "[support address]")), ("site", origin.to_owned()), ("age", data["age"].as_i64().unwrap_or(16).to_string()), ("refund_days", data["refundDays"].as_i64().unwrap_or(14).to_string()),
    ] { text = text.replace(&format!("{{{{{name}}}}}"), &value); }
    text
}

async fn read(AxumState(state): AxumState<State>, Path(kind): Path<String>) -> Response {
    let row = timeout(IO_TIMEOUT, sqlx::query("SELECT version,body,published_at FROM legal_documents WHERE kind=$1 ORDER BY version DESC LIMIT 1").bind(&kind).fetch_optional(&state.db)).await;
    let view = |row: PgRow| Ok::<_, sqlx::Error>(json!({"kind": kind, "title": title(&kind), "version": row.try_get::<i32, _>("version")?, "body": row.try_get::<String, _>("body")?, "publishedAt": row.try_get::<DateTime<Utc>, _>("published_at")?}));
    match row {
        Ok(Ok(Some(row))) => view(row).map_or_else(oops, |body| reply(StatusCode::OK, body)),
        Ok(Ok(None)) => fail(StatusCode::NOT_FOUND, "This Mint hasn’t published that page."),
        _ => oops(()),
    }
}

async fn accept(AxumState(state): AxumState<State>, request: Request) -> Response {
    let (session, body) = match member_body(&state, request, 2000).await { Ok(read) => read, Err(response) => return response };
    let place = if body["place"] == "app" { "app" } else { "web" };
    for document in body["documents"].as_array().into_iter().flatten().take(KINDS.len()) {
        let (Some(kind), Some(version)) = (document["kind"].as_str(), document["version"].as_i64().and_then(|version| i32::try_from(version).ok())) else { return fail(StatusCode::BAD_REQUEST, "Say which document.") };
        // Only the newest version can be agreed to, so that nobody accepts words they didn't see.
        let write = sqlx::query("INSERT INTO legal_acceptances(user_id,kind,version,place) SELECT $1,$2,$3,$4 WHERE $3=(SELECT max(version) FROM legal_documents WHERE kind=$2) ON CONFLICT DO NOTHING")
            .bind(session.user_id).bind(kind).bind(version).bind(place).execute(&state.db);
        if !matches!(timeout(IO_TIMEOUT, write).await, Ok(Ok(_))) { return oops(()); }
    }
    match timeout(IO_TIMEOUT, missing(&state.db, session.user_id)).await {
        Ok(Ok(missing)) => reply(StatusCode::OK, json!({"missing": missing})),
        _ => oops(()),
    }
}

async fn all(AxumState(state): AxumState<State>, headers: HeaderMap) -> Response {
    let origin = state.browser_origins.last().cloned().unwrap_or_default();
    let work = async {
        admin_only(&state, &headers, false).await?;
        let data = settings(&state.db).await.map_err(oops)?.data;
        let rows = sqlx::query("SELECT DISTINCT ON (d.kind) d.*,(SELECT count(*) FROM legal_acceptances a WHERE a.kind=d.kind AND a.version=d.version) AS agreed FROM legal_documents d ORDER BY d.kind,d.version DESC").fetch_all(&state.db).await.map_err(oops)?;
        let members: i64 = sqlx::query_scalar("SELECT count(*) FROM users WHERE status='active'").fetch_one(&state.db).await.map_err(oops)?;
        let list: Vec<Value> = KINDS.iter().map(|(kind, title, draft)| {
            let row = rows.iter().find(|row| row.try_get::<String, _>("kind").is_ok_and(|name| name == *kind));
            json!({
                "kind": kind, "title": title, "draft": filled(draft, &data, &origin), "agrees": AGREED.contains(&format!("'{kind}'")),
                "version": row.and_then(|row| row.try_get::<i32, _>("version").ok()), "body": row.and_then(|row| row.try_get::<String, _>("body").ok()),
                "publishedAt": row.and_then(|row| row.try_get::<DateTime<Utc>, _>("published_at").ok()), "agreed": row.and_then(|row| row.try_get::<i64, _>("agreed").ok()),
            })
        }).collect();
        Ok::<_, Response>(reply(StatusCode::OK, json!({"documents": list, "members": members})))
    };
    match timeout(READ_TIMEOUT, work).await { Ok(Ok(response)) | Ok(Err(response)) => response, Err(_) => oops(()) }
}

async fn publish(AxumState(state): AxumState<State>, Path(kind): Path<String>, request: Request) -> Response {
    let (admin, body) = match admin_body(&state, request, LIMIT).await { Ok(read) => read, Err(response) => return response };
    if title(&kind).is_empty() { return fail(StatusCode::NOT_FOUND, "There is no such page."); }
    let Some(text) = body["body"].as_str().map(str::trim).filter(|text| !text.is_empty() && !text.contains('\0')) else { return fail(StatusCode::BAD_REQUEST, "Write something first.") };
    if text.contains("{{") || ["[business name]", "[address]", "[country or state]", "[support address]"].iter().any(|gap| text.contains(gap)) {
        return fail(StatusCode::BAD_REQUEST, "Fill in the parts in [brackets] first.");
    }
    let work = async {
        let mut tx = state.db.begin().await?;
        sqlx::query("LOCK TABLE legal_documents IN EXCLUSIVE MODE").execute(&mut *tx).await?;
        let version: i32 = sqlx::query_scalar("SELECT coalesce(max(version),0)+1 FROM legal_documents WHERE kind=$1").bind(&kind).fetch_one(&mut *tx).await?;
        sqlx::query("INSERT INTO legal_documents(kind,version,body,ask,published_by) VALUES($1,$2,$3,$4,$5)")
            .bind(&kind).bind(version).bind(text).bind(version == 1 || body["ask"] != false).bind(admin.user_id).execute(&mut *tx).await?;
        // Whoever publishes it has read it.
        sqlx::query("INSERT INTO legal_acceptances(user_id,kind,version,place) VALUES($1,$2,$3,'web')").bind(admin.user_id).bind(&kind).bind(version).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok::<_, sqlx::Error>(version)
    };
    match timeout(IO_TIMEOUT, work).await { Ok(Ok(version)) => reply(StatusCode::OK, json!({"version": version})), _ => oops(()) }
}
