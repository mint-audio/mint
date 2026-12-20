//! Bringing music over once, for one account. The plugins of other services read what is there; choosing, matching and
//! everything after that is here. Tables and addresses still have the name of the service this began with.
use super::*;
use mint_pipeline_index::spotify_import::Refused;
use serde_json::{json, Value};

const AUTH: &str = "Approved membership required.";
const FAILURE: &str = "The import could not be completed. Try again.";
const NOT_SIGNED_IN: &str = "Signing in did not work. Start the import again.";

/// What a playlist that was brought over says about itself.
pub(super) fn description(service: Option<&str>) -> String {
    service.map_or_else(|| "Imported".into(), |name| format!("Imported from {name}"))
}

/// Where a service sends people back to after they signed in.
pub(super) fn callback_url(state: &State, service: &str) -> String {
    format!("{}/api/oauth/{service}/import/callback", origin(state))
}

fn reply(status: StatusCode, body: Value) -> Response {
    let mut response = (status, Json(body)).into_response();
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    response
}

fn fail(status: StatusCode, message: &str) -> Response {
    reply(status, json!({"error": message}))
}

fn origin(state: &State) -> &str {
    state
        .browser_origins
        .last()
        .map(String::as_str)
        .unwrap_or("")
}

/// With "plugins" only the plugins that bring their own music could supply the songs.
pub(super) async fn enabled(state: &State) -> bool {
    match std::env::var("MINT_API_SPOTIFY_IMPORT").as_deref() {
        Ok("true") => true,
        Ok("plugins") => plugins::can_supply(state).await,
        _ => false,
    }
}

fn random_token(bytes: usize) -> String {
    let mut random = vec![0; bytes];
    OsRng.fill_bytes(&mut random);
    URL_SAFE_NO_PAD.encode(random)
}

async fn start(state: &State, user: Uuid, service: &str) -> Result<Response, Response> {
    let unconfigured = || fail(StatusCode::SERVICE_UNAVAILABLE, "Signing in to that service isn’t set up on this server.");
    let broken = |_| fail(StatusCode::SERVICE_UNAVAILABLE, FAILURE);
    if !enabled(state).await {
        return Err(unconfigured());
    }
    let service = plugins::imports::service(state, service).await.ok_or_else(unconfigured)?;
    if !service.signs_in(&state.db).await {
        return Err(unconfigured());
    }
    let key = secrets::encryption_key().map_err(broken)?;
    let state_token = random_token(32);
    let sign_in = service.sign_in(&state.db, &callback_url(state, service.id()), &state_token).await
        .map_err(|refused| fail(StatusCode::SERVICE_UNAVAILABLE, &refused.message))?;
    let encrypted = secrets::encrypt_secret(&key, &sign_in.keep).map_err(broken)?;
    let begin = async {
        let mut tx = state.db.begin().await?;
        sqlx::query("DELETE FROM spotify_import_oauth WHERE expires_at <= now()").execute(&mut *tx).await?;
        sqlx::query("UPDATE spotify_imports SET status='cancelled',reader_claimed_until=NULL,updated_at=now() WHERE user_id=$1 AND status='authorizing' AND created_at <= now()-interval '1 hour'")
            .bind(user).execute(&mut *tx).await?;
        let id: Uuid = sqlx::query_scalar("INSERT INTO spotify_imports(user_id,status,provider,service_name) VALUES($1,'authorizing',$2,$3) RETURNING id")
            .bind(user).bind(service.id()).bind(&service.name).fetch_one(&mut *tx).await?;
        sqlx::query("INSERT INTO spotify_import_oauth(hash,user_id,import_id,verifier_enc,expires_at) VALUES($1,$2,$3,$4,now()+interval '10 minutes')")
            .bind(hash(&state_token)).bind(user).bind(id).bind(encrypted).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok::<_, sqlx::Error>(id)
    };
    let id = begin.await.map_err(|_| fail(StatusCode::SERVICE_UNAVAILABLE, FAILURE))?;
    Ok(reply(StatusCode::OK, json!({"url":sign_in.url,"importId":id})))
}

/// Somebody came back from `service`. The import id is returned even when signing in failed, so that the apps can show
/// why; it is true only when the import actually moved to scanning.
pub(super) async fn complete(state: &State, service: &str, state_token: &str, code: &str) -> Option<(Uuid, bool)> {
    if state_token.is_empty() || state_token.len() > 200 || code.is_empty() || code.len() > 2000 {
        return None;
    }
    let row = timeout(IO_TIMEOUT, sqlx::query_as::<_, (Uuid, String)>(
        "DELETE FROM spotify_import_oauth o USING spotify_imports i WHERE o.hash=$1 AND o.expires_at>now() AND i.id=o.import_id AND i.provider=$2 RETURNING o.import_id,o.verifier_enc"
    ).bind(hash(state_token)).bind(service).fetch_optional(&state.db)).await.ok()?.ok()??;
    let (id, encrypted) = row;
    let failed = |message: &str| Refused { why: mint_plugin::import::Why::Unavailable, message: message.into() };
    let result = async {
        let key = secrets::encryption_key().map_err(|()| failed(NOT_SIGNED_IN))?;
        let keep = secrets::decrypt_secret(&key, &encrypted).map_err(|()| failed(NOT_SIGNED_IN))?;
        let found = plugins::imports::service(state, service).await.ok_or_else(|| failed(NOT_SIGNED_IN))?;
        let token = found.signed_in(&state.db, &callback_url(state, service), code, &keep).await?;
        let encrypted = secrets::encrypt_secret(&key, &token).map_err(|()| failed(NOT_SIGNED_IN))?;
        let updated = sqlx::query("UPDATE spotify_imports SET status='scanning',access_token_enc=$2,reader_claimed_until=NULL,error=NULL,updated_at=now()-interval '1 hour' WHERE id=$1 AND status='authorizing'")
            .bind(id).bind(encrypted).execute(&state.db).await.map_err(|_| failed(NOT_SIGNED_IN))?;
        Ok::<bool, Refused>(updated.rows_affected() == 1)
    }.await;
    let refused = match result {
        Ok(connected) => return Some((id, connected)),
        Err(refused) => refused,
    };
    sqlx::query("UPDATE spotify_imports SET status='failed',access_token_enc=NULL,reader_claimed_until=NULL,error=$2,error_kind=$3,updated_at=now() WHERE id=$1 AND status='authorizing'")
        .bind(id).bind(refused.message).bind(refused.why.word()).execute(&state.db).await.ok()?;
    Some((id, false))
}

pub(super) async fn callback(
    AxumState(state): AxumState<State>,
    Path(service): Path<String>,
    RawQuery(query): RawQuery,
) -> Response {
    let params: std::collections::HashMap<String, String> =
        url::form_urlencoded::parse(query.as_deref().unwrap_or("").as_bytes())
            .into_owned()
            .collect();
    let id = if params.contains_key("error") {
        None
    } else {
        complete(
            &state,
            &service,
            params.get("state").map(String::as_str).unwrap_or(""),
            params.get("code").map(String::as_str).unwrap_or(""),
        )
        .await
    };
    let target = match id {
        Some((id, _)) => format!(
            "{}/app/settings?section=services&spotify_import={id}",
            origin(&state)
        ),
        None => format!(
            "{}/app/settings?section=services&spotify_import_error=1",
            origin(&state)
        ),
    };
    (
        StatusCode::FOUND,
        [(header::LOCATION, target)],
        [
            (header::CACHE_CONTROL, "no-store"),
            (header::REFERRER_POLICY, "no-referrer"),
        ],
    )
        .into_response()
}

/// `provider` is one of the words that apps from before plugins know.
const SUMMARY: &str = "json_build_object('id',i.id,'provider',CASE WHEN i.provider IN ('spotify','youtube') THEN i.provider ELSE 'list' END,'service',i.service_name,'status',i.status,'error',i.error,'errorKind',i.error_kind,'createdAt',i.created_at,'counts',json_build_object('pending',count(t.id) FILTER (WHERE t.status='pending'),'imported',count(t.id) FILTER (WHERE t.status='imported'),'failed',count(t.id) FILTER (WHERE t.status='failed')))";

async fn overview(state: &State, user: Uuid) -> Result<Value, ()> {
    let enabled = enabled(state).await;
    let mut services = Vec::new();
    for service in if enabled { plugins::imports::services(state).await } else { Vec::new() } {
        services.push(service.told(&state.db).await);
    }
    let configured = services.iter().any(|service| service["account"] == true);
    // Apps from before plugins only know this one.
    let spotify = services.iter().any(|service| service["id"] == "spotify" && service["account"] == true);
    let offer = if configured {
        sqlx::query_scalar::<_, Uuid>("INSERT INTO spotify_import_offers(user_id) SELECT $1 WHERE NOT EXISTS (SELECT 1 FROM spotify_imports WHERE user_id=$1) ON CONFLICT DO NOTHING RETURNING user_id")
            .bind(user).fetch_optional(&state.db).await.map_err(|_| ())?.is_some()
    } else {
        false
    };
    let sql = format!("SELECT {SUMMARY} FROM spotify_imports i LEFT JOIN spotify_import_items t ON t.import_id=i.id WHERE i.user_id=$1 AND i.status IN ('scanning','ready','running','done','failed') GROUP BY i.id ORDER BY i.created_at DESC LIMIT 50");
    let imports: Vec<Value> = sqlx::query_scalar(&sql)
        .bind(user)
        .fetch_all(&state.db)
        .await
        .map_err(|_| ())?;
    Ok(json!({"configured":spotify,"providers":{"spotify":spotify,"youtube":false},"services":services,"lists":enabled,"offer":offer,"imports":imports}))
}

async fn detail(
    state: &State,
    user: Uuid,
    id: Uuid,
    limit: i64,
) -> Result<Option<Value>, sqlx::Error> {
    let sql = format!("SELECT {SUMMARY} FROM spotify_imports i LEFT JOIN spotify_import_items t ON t.import_id=i.id WHERE i.user_id=$1 AND i.id=$2 GROUP BY i.id");
    let Some(mut view): Option<Value> = sqlx::query_scalar(&sql)
        .bind(user)
        .bind(id)
        .fetch_optional(&state.db)
        .await?
    else {
        return Ok(None);
    };
    let sources: Vec<Value> = sqlx::query_scalar("SELECT json_build_object('id',id,'kind',kind,'title',title,'owner',owner,'total',total,'selected',selected,'state',state,'error',error) FROM spotify_import_sources WHERE import_id=$1 ORDER BY kind,title LIMIT 20000")
        .bind(id).fetch_all(&state.db).await?;
    let failed: Vec<Value> = sqlx::query_scalar("SELECT json_build_object('id',t.id,'kind',t.kind,'title',t.title,'artists',t.artists,'album',t.album,'reason',t.reason,'canAttachSource',t.kind='song' AND COALESCE(s.selected AND s.state='fetched',false),'canRetry',COALESCE(s.selected AND s.state='fetched',false),'source',s.title) FROM spotify_import_items t LEFT JOIN spotify_import_sources s ON s.id=t.source_id WHERE t.import_id=$1 AND t.status='failed' ORDER BY t.updated_at LIMIT $2")
        .bind(id).bind(limit.clamp(1,3000)).fetch_all(&state.db).await?;
    view["sources"] = json!(sources);
    view["failed"] = json!(failed);
    // Tells the phone app this server can also retry everything and take a song found by hand.
    view["lists"] = json!(true);
    Ok(Some(view))
}

async fn detail_response(state: &State, user: Uuid, id: Uuid, limit: i64) -> Response {
    match timeout(READ_TIMEOUT, detail(state, user, id, limit)).await {
        Ok(Ok(Some(value))) => reply(StatusCode::OK, value),
        Ok(Ok(None)) => fail(StatusCode::NOT_FOUND, "That import was not found."),
        _ => fail(StatusCode::SERVICE_UNAVAILABLE, FAILURE),
    }
}

/// The member's playlist for something they import: the one an earlier import of it filled, or a new one.
pub(super) async fn playlist_for(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    user: Uuid,
    provider_id: &str,
    title: &str,
    description: &str,
) -> Result<Uuid, sqlx::Error> {
    let previous: Option<Uuid> = sqlx::query_scalar("SELECT s.collection_id FROM spotify_import_sources s JOIN spotify_imports i ON i.id=s.import_id JOIN music_collections c ON c.id=s.collection_id WHERE i.user_id=$1 AND c.owner_id=$1 AND s.kind='playlist' AND s.provider_id=$2 ORDER BY i.created_at DESC LIMIT 1")
        .bind(user).bind(provider_id).fetch_optional(&mut **tx).await?;
    match previous {
        Some(id) => Ok(id),
        None => sqlx::query_scalar("INSERT INTO music_collections(owner_id,title,description) VALUES($1,$2,$3) RETURNING id")
            .bind(user).bind(title.chars().take(200).collect::<String>()).bind(description).fetch_one(&mut **tx).await,
    }
}

async fn confirm(state: &State, user: Uuid, id: Uuid) -> Result<(), (StatusCode, &'static str)> {
    let unavailable = || (StatusCode::SERVICE_UNAVAILABLE, FAILURE);
    let mut tx = state.db.begin().await.map_err(|_| unavailable())?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 784))")
        .bind(format!("import:{id}"))
        .execute(&mut *tx)
        .await
        .map_err(|_| unavailable())?;
    let found: Option<(String, Option<String>)> = sqlx::query_as(
        "SELECT status,service_name FROM spotify_imports WHERE id=$1 AND user_id=$2 FOR UPDATE",
    )
    .bind(id)
    .bind(user)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|_| unavailable())?;
    let description = description(found.as_ref().and_then(|(_, service)| service.as_deref()));
    match found.as_ref().map(|(status, _)| status.as_str()) {
        None => return Err((StatusCode::NOT_FOUND, "That import was not found.")),
        Some("scanning") => {
            return Err((
                StatusCode::CONFLICT,
                "Your choices are still loading. Try again in a moment.",
            ))
        }
        Some("ready") => {}
        _ => {
            return Err((
                StatusCode::CONFLICT,
                "This import is not waiting for confirmation.",
            ))
        }
    }
    let chosen: i64 = sqlx::query_scalar("SELECT count(*) FROM spotify_import_sources WHERE import_id=$1 AND selected AND state<>'empty'")
        .bind(id).fetch_one(&mut *tx).await.map_err(|_| unavailable())?;
    if chosen == 0 {
        return Err((
            StatusCode::BAD_REQUEST,
            "Select at least one item to import.",
        ));
    }
    sqlx::query(
        "DELETE FROM spotify_import_sources WHERE import_id=$1 AND (NOT selected OR state='empty')",
    )
    .bind(id)
    .execute(&mut *tx)
    .await
    .map_err(|_| unavailable())?;
    let playlists = sqlx::query("SELECT id,provider_id,title FROM spotify_import_sources WHERE import_id=$1 AND kind='playlist'")
        .bind(id).fetch_all(&mut *tx).await.map_err(|_| unavailable())?;
    for row in playlists {
        let source_id: Uuid = row.try_get("id").map_err(|_| unavailable())?;
        let provider: String = row.try_get("provider_id").map_err(|_| unavailable())?;
        let title: String = row.try_get("title").map_err(|_| unavailable())?;
        let collection = playlist_for(&mut tx, user, &provider, &title, &description)
            .await
            .map_err(|_| unavailable())?;
        sqlx::query("UPDATE spotify_import_sources SET collection_id=$2 WHERE id=$1")
            .bind(source_id)
            .bind(collection)
            .execute(&mut *tx)
            .await
            .map_err(|_| unavailable())?;
    }
    sqlx::query("UPDATE spotify_import_sources SET state='pending' WHERE import_id=$1")
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(|_| unavailable())?;
    sqlx::query("UPDATE spotify_import_items SET next_attempt_at=now() WHERE import_id=$1 AND status='pending'").bind(id).execute(&mut *tx).await.map_err(|_| unavailable())?;
    sqlx::query("UPDATE spotify_imports SET status='running',confirmed_at=now(),reader_claimed_until=NULL,updated_at=now()-interval '1 hour' WHERE id=$1")
        .bind(id).execute(&mut *tx).await.map_err(|_| unavailable())?;
    tx.commit().await.map_err(|_| unavailable())?;
    Ok(())
}

fn youtube_id(value: &str) -> Option<String> {
    let url = url::Url::parse(value.trim()).ok()?;
    if url.scheme() != "https"
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    let id = match url.host_str()? {
        "youtu.be" => url.path().strip_prefix('/')?.to_owned(),
        "youtube.com" | "www.youtube.com" | "music.youtube.com" if url.path() == "/watch" => {
            url.query_pairs().find(|(k, _)| k == "v")?.1.into_owned()
        }
        _ => return None,
    };
    (id.len() == 11
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-'))
    .then_some(id)
}

#[derive(Debug, PartialEq)]
enum GrantError {
    Disabled,
    Misconfigured(&'static str),
    InsecureAddress,
}

/// Explains why upload grants cannot be issued. Administrators get the specific setting in the server log;
/// members only see whether the server address needs HTTPS, never secrets or configured values.
fn grant_failure(error: GrantError) -> Response {
    match error {
        GrantError::Disabled => fail(
            StatusCode::SERVICE_UNAVAILABLE,
            "Uploads for imports are unavailable on this server.",
        ),
        GrantError::Misconfigured(setting) => {
            eprintln!("Import upload grant refused: {setting}");
            fail(
                StatusCode::SERVICE_UNAVAILABLE,
                "Uploads for imports are not set up correctly on this server. Ask the server administrator to check its upload settings.",
            )
        }
        GrantError::InsecureAddress => {
            eprintln!("Import upload grant refused: HUB_URL or PUBLIC_URL must be an https:// address (plain http is only allowed for localhost or 127.0.0.1)");
            fail(
                StatusCode::SERVICE_UNAVAILABLE,
                "Uploads need this server to use a secure https:// address. Ask the server administrator to set one up.",
            )
        }
    }
}

fn upload_grant(item: Uuid, user: Uuid, state: &State) -> Result<Value, GrantError> {
    use hmac::{Hmac, Mac};
    if std::env::var("MINT_API_SPOTIFY_UPLOAD").as_deref() != Ok("true") {
        return Err(GrantError::Disabled);
    }
    let secret = std::env::var("MINT_SIGNING_SECRET")
        .map_err(|_| GrantError::Misconfigured("MINT_SIGNING_SECRET is not set"))?;
    if secret.encode_utf16().count() < 32 {
        return Err(GrantError::Misconfigured(
            "MINT_SIGNING_SECRET must be at least 32 characters",
        ));
    }
    let hub = std::env::var("HUB_URL").unwrap_or_else(|_| origin(state).to_owned());
    let invalid = GrantError::Misconfigured(
        "HUB_URL or PUBLIC_URL must be an absolute URL without credentials, query or fragment",
    );
    let endpoint = url::Url::parse(&hub)
        .map_err(|_| GrantError::Misconfigured("HUB_URL or PUBLIC_URL is not a valid URL"))?;
    if endpoint.host_str().is_none()
        || !endpoint.username().is_empty()
        || endpoint.password().is_some()
        || endpoint.query().is_some()
        || endpoint.fragment().is_some()
    {
        return Err(invalid);
    }
    if !(endpoint.scheme() == "https"
        || (endpoint.scheme() == "http"
            && matches!(endpoint.host_str(), Some("localhost" | "127.0.0.1"))))
    {
        return Err(GrantError::InsecureAddress);
    }
    let max_mb = std::env::var("MAX_UPLOAD_MB")
        .unwrap_or_else(|_| "200".into())
        .parse::<u64>()
        .map_err(|_| GrantError::Misconfigured("MAX_UPLOAD_MB must be a whole number"))?;
    let max_bytes =
        max_mb
            .checked_mul(1024 * 1024)
            .filter(|n| *n > 0)
            .ok_or(GrantError::Misconfigured(
                "MAX_UPLOAD_MB must be greater than zero",
            ))?;
    let payload = json!({"itemId":item,"userId":user,"p":"spotify-import-upload","exp":Utc::now().timestamp_millis()+1_800_000});
    let body = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&payload).expect("serializable claim"));
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(secret.as_bytes())
        .expect("HMAC accepts any key length");
    mac.update(body.as_bytes());
    let token = format!(
        "{body}.{}",
        URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes())
    );
    Ok(
        json!({"url":format!("{}/ingest/spotify-import/{item}",hub.trim_end_matches('/')),"token":token,"maxBytes":max_bytes}),
    )
}

async fn item_action(
    state: &State,
    user: Uuid,
    id: Uuid,
    action: &str,
    body: Option<Value>,
) -> Response {
    let video = if action == "source" {
        match body
            .as_ref()
            .and_then(|b| b.get("url"))
            .and_then(Value::as_str)
            .filter(|s| s.len() <= 2048)
            .and_then(youtube_id)
        {
            Some(id) => Some(id),
            None => {
                return fail(
                    StatusCode::BAD_REQUEST,
                    "Use a link to a single song.",
                )
            }
        }
    } else {
        None
    };
    let mut tx = match state.db.begin().await {
        Ok(tx) => tx,
        Err(_) => return fail(StatusCode::SERVICE_UNAVAILABLE, FAILURE),
    };
    let row = sqlx::query("SELECT t.status,t.kind,t.import_id,COALESCE(s.selected AND s.state='fetched',false) AS readable FROM spotify_import_items t JOIN spotify_imports i ON i.id=t.import_id LEFT JOIN spotify_import_sources s ON s.id=t.source_id WHERE t.id=$1 AND i.user_id=$2 FOR UPDATE OF t")
        .bind(id).bind(user).fetch_optional(&mut *tx).await;
    let row = match row {
        Ok(Some(row)) => row,
        Ok(None) => return fail(StatusCode::NOT_FOUND, "That item was not found."),
        Err(_) => return fail(StatusCode::SERVICE_UNAVAILABLE, FAILURE),
    };
    let status: String = row.get("status");
    let kind: String = row.get("kind");
    if status != "failed" || (action != "retry" && kind != "song") {
        return fail(
            StatusCode::CONFLICT,
            if action == "retry" {
                "Only a failed item can be retried."
            } else if action == "upload" {
                "Only a failed song can take an uploaded file."
            } else {
                "Only a failed song can take a source link."
            },
        );
    }
    // The worker and upload receiver only process items whose source was read to the end; the token is
    // discarded after that read, so an unread source (for example a failed album tracklist) cannot be re-read here.
    if !row.get::<bool, _>("readable") {
        return fail(
            StatusCode::CONFLICT,
            if kind == "album" {
                "This album's songs could not be read, so it can't be retried here. Start a new import to try it again."
            } else {
                "The list this came from could not be read, so it can't be retried here. Start a new import to try it again."
            },
        );
    }
    if action == "upload" {
        return match upload_grant(id, user, state) {
            Ok(grant) => reply(StatusCode::OK, grant),
            Err(error) => grant_failure(error),
        };
    }
    let import_id: Uuid = row.get("import_id");
    let updated = sqlx::query("UPDATE spotify_import_items SET status='pending',user_youtube_video_id=COALESCE($2,user_youtube_video_id),attempts=0,first_attempt_at=NULL,next_attempt_at=now(),reason=NULL,claimed_until=NULL,updated_at=now() WHERE id=$1")
        .bind(id).bind(video).execute(&mut *tx).await;
    if updated.is_err() || sqlx::query("UPDATE spotify_imports SET status='running',reader_claimed_until=NULL,updated_at=now() WHERE id=$1 AND user_id=$2 AND status='done'")
        .bind(import_id).bind(user).execute(&mut *tx).await.is_err() || tx.commit().await.is_err() {
        return fail(StatusCode::SERVICE_UNAVAILABLE, FAILURE);
    }
    reply(StatusCode::OK, json!({"ok":true}))
}

/// The member found a missed song themselves: it goes where the import would have put it.
async fn pick(state: &State, user: Uuid, item: Uuid, track: Uuid) -> Response {
    let picked: Result<Response, anyhow::Error> = async {
        let mut tx = state.db.begin().await?;
        // Taken first, like the import worker does, so the two never wait on each other.
        sqlx::query("SELECT 1 FROM spotify_imports p JOIN users u ON u.id=p.user_id WHERE p.user_id=$2 AND p.id=(SELECT import_id FROM spotify_import_items WHERE id=$1) FOR UPDATE OF p,u")
            .bind(item).bind(user).execute(&mut *tx).await?;
        let row: Option<(String, String, String, Option<Uuid>)> = sqlx::query_as(
            "SELECT t.status,t.kind,s.kind,c.id FROM spotify_import_items t JOIN spotify_imports i ON i.id=t.import_id
             JOIN spotify_import_sources s ON s.id=t.source_id LEFT JOIN music_collections c ON c.id=s.collection_id AND c.owner_id=i.user_id
             WHERE t.id=$1 AND i.user_id=$2 FOR UPDATE OF t",
        )
        .bind(item).bind(user).fetch_optional(&mut *tx).await?;
        let Some((status, kind, source, collection)) = row else {
            return Ok(fail(StatusCode::NOT_FOUND, "That item was not found."));
        };
        if status != "failed" || kind != "song" {
            return Ok(fail(StatusCode::CONFLICT, "That song is already taken care of."));
        }
        if source == "playlist" && collection.is_none() {
            return Ok(fail(StatusCode::CONFLICT, "That playlist is gone, so the song has nowhere to go."));
        }
        let allowed: bool = sqlx::query_scalar(&format!(
            "SELECT EXISTS(SELECT 1 FROM tracks t WHERE t.id=$1 AND {})",
            local_track::upload_access("$2")
        ))
        .bind(track).bind(user).fetch_one(&mut *tx).await?;
        if !allowed {
            return Ok(fail(StatusCode::NOT_FOUND, "That song was not found."));
        }
        mint_pipeline_index::spotify_import_items::attach(
            &mut tx,
            &user.to_string(),
            &source,
            collection.map(|id| id.to_string()).as_deref(),
            &track.to_string(),
            "request",
            &item.to_string(),
        )
        .await?;
        sqlx::query("UPDATE spotify_import_items SET status='imported',track_id=$2,reason=NULL,claimed_until=NULL,updated_at=now() WHERE id=$1")
            .bind(item).bind(track).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(reply(StatusCode::OK, json!({"ok":true})))
    }
    .await;
    picked.unwrap_or_else(|_| fail(StatusCode::SERVICE_UNAVAILABLE, FAILURE))
}

/// Tries every missed song of one import again.
async fn retry_all(state: &State, user: Uuid, id: Uuid) -> Result<Response, sqlx::Error> {
    let mut tx = state.db.begin().await?;
    let status: Option<String> =
        sqlx::query_scalar("SELECT status FROM spotify_imports WHERE id=$1 AND user_id=$2 FOR UPDATE")
            .bind(id)
            .bind(user)
            .fetch_optional(&mut *tx)
            .await?;
    match status.as_deref() {
        None => return Ok(fail(StatusCode::NOT_FOUND, "That import was not found.")),
        Some("running" | "done") => {}
        Some(_) => return Ok(fail(StatusCode::CONFLICT, "This import has nothing to retry.")),
    }
    // A song without an artist can never be matched; it is only found by hand.
    let retried = sqlx::query("UPDATE spotify_import_items t SET status='pending',attempts=0,first_attempt_at=NULL,next_attempt_at=now(),reason=NULL,claimed_until=NULL,updated_at=now() FROM spotify_import_sources s WHERE t.import_id=$1 AND t.status='failed' AND s.id=t.source_id AND s.selected AND s.state='fetched' AND t.artists<>'[]'::jsonb")
        .bind(id).execute(&mut *tx).await?.rows_affected();
    if retried > 0 {
        sqlx::query("UPDATE spotify_imports SET status='running',reader_claimed_until=NULL,updated_at=now() WHERE id=$1")
            .bind(id).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(reply(StatusCode::OK, json!({"ok":true})))
}

pub(super) async fn handle(AxumState(state): AxumState<State>, request: Request) -> Response {
    let path = request.uri().path().to_owned();
    let rest = path
        .strip_prefix("/api/spotify-import")
        .unwrap_or("")
        .trim_matches('/');
    let parts: Vec<&str> = if rest.is_empty() {
        vec![]
    } else {
        rest.split('/').collect()
    };
    let method = request.method().clone();
    let user = match browser_session(&state, request.headers(), AUTH).await {
        Ok(session) => session.user_id,
        Err(response) => return response,
    };
    if method != Method::GET {
        if !browser_auth::origin_allowed(&state, request.headers(), true) {
            return fail(StatusCode::FORBIDDEN, "Request origin not allowed.");
        }

        match limit(&state, &format!("spotify-import:{user}"), 60, 600).await {
            Ok(true) => {}
            Ok(false) => {
                return fail(
                    StatusCode::TOO_MANY_REQUESTS,
                    "Too many import actions. Try again shortly.",
                )
            }
            Err(_) => return fail(StatusCode::SERVICE_UNAVAILABLE, FAILURE),
        }
    }
    let failed_limit = request
        .uri()
        .query()
        .and_then(|q| {
            url::form_urlencoded::parse(q.as_bytes())
                .find(|(k, _)| k == "failedLimit")
                .and_then(|(_, v)| v.parse::<i64>().ok())
        })
        .filter(|n| *n > 0)
        .unwrap_or(300);
    if method == Method::GET {
        if parts.is_empty() {
            return match timeout(READ_TIMEOUT, overview(&state, user)).await {
                Ok(Ok(value)) => reply(StatusCode::OK, value),
                _ => fail(StatusCode::SERVICE_UNAVAILABLE, FAILURE),
            };
        }
        if parts.len() == 1 {
            if let Ok(id) = Uuid::parse_str(parts[0]) {
                return detail_response(&state, user, id, failed_limit).await;
            }
        }
        return fail(StatusCode::NOT_FOUND, "That import address was not found.");
    }
    if method == Method::POST && parts.as_slice() == ["start"] {
        // Apps from before plugins don't name a service.
        let body = match timeout(IO_TIMEOUT, to_bytes(request.into_body(), 4096)).await {
            Ok(Ok(bytes)) => serde_json::from_slice::<Value>(&bytes).unwrap_or_default(),
            _ => return fail(StatusCode::BAD_REQUEST, "Check the request and try again."),
        };
        return match timeout(Duration::from_secs(30), start(&state, user, body["service"].as_str().unwrap_or("spotify"))).await {
            Ok(Ok(response)) => response,
            Ok(Err(response)) => response,
            Err(_) => fail(StatusCode::SERVICE_UNAVAILABLE, FAILURE),
        };
    }
    if method == Method::POST && parts.as_slice() == ["decline"] {
        return match timeout(
            IO_TIMEOUT,
            sqlx::query("INSERT INTO spotify_imports(user_id,status) VALUES($1,'cancelled')")
                .bind(user)
                .execute(&state.db),
        )
        .await
        {
            Ok(Ok(_)) => reply(StatusCode::OK, json!({"ok":true})),
            _ => fail(StatusCode::SERVICE_UNAVAILABLE, FAILURE),
        };
    }
    if method == Method::POST && parts.as_slice() == ["list"] {
        if !enabled(&state).await {
            return fail(StatusCode::SERVICE_UNAVAILABLE, "Imports are turned off on this server.");
        }
        if !browser_auth::json_content_type(request.headers()) {
            return fail(StatusCode::UNSUPPORTED_MEDIA_TYPE, "JSON content required");
        }
        let body = match timeout(READ_TIMEOUT, to_bytes(request.into_body(), import_list::MAX_BODY)).await {
            Ok(Ok(bytes)) => bytes,
            _ => return fail(StatusCode::PAYLOAD_TOO_LARGE, "That list is too long. Bring it over in parts."),
        };
        let Ok(body) = serde_json::from_slice(&body) else {
            return fail(StatusCode::BAD_REQUEST, "Check the request and try again.");
        };
        return match import_list::create(&state, user, body).await {
            Ok(id) => detail_response(&state, user, id, 300).await,
            Err((status, message)) => fail(status, &message),
        };
    }
    let needs_body = method == Method::PATCH
        || (method == Method::POST
            && parts.len() == 3
            && parts[0] == "items"
            && parts[2] == "source");
    let body = if needs_body {
        if !browser_auth::json_content_type(request.headers()) {
            return fail(StatusCode::UNSUPPORTED_MEDIA_TYPE, "JSON content required");
        }
        let max = if method == Method::PATCH {
            1_000_000
        } else {
            4096
        };
        match timeout(IO_TIMEOUT, to_bytes(request.into_body(), max)).await {
            Ok(Ok(bytes)) => match serde_json::from_slice::<Value>(&bytes) {
                Ok(value) => Some(value),
                Err(_) => return fail(StatusCode::BAD_REQUEST, "Check the request and try again."),
            },
            _ => return fail(StatusCode::BAD_REQUEST, "Check the request and try again."),
        }
    } else {
        None
    };
    if method == Method::POST
        && parts.len() == 3
        && parts[0] == "items"
        && ["source", "retry", "upload"].contains(&parts[2])
    {
        if let Ok(id) = Uuid::parse_str(parts[1]) {
            let track = body.as_ref().and_then(|b| b["trackId"].as_str()).and_then(|v| Uuid::parse_str(v).ok());
            if let Some(track) = track {
                return match timeout(READ_TIMEOUT, pick(&state, user, id, track)).await {
                    Ok(response) => response,
                    Err(_) => fail(StatusCode::SERVICE_UNAVAILABLE, FAILURE),
                };
            }
            return match timeout(READ_TIMEOUT, item_action(&state, user, id, parts[2], body)).await
            {
                Ok(response) => response,
                Err(_) => fail(StatusCode::SERVICE_UNAVAILABLE, FAILURE),
            };
        }
        return fail(StatusCode::BAD_REQUEST, "Check the request and try again.");
    }
    let id = match parts.first().and_then(|s| Uuid::parse_str(s).ok()) {
        Some(id) => id,
        None => return fail(StatusCode::NOT_FOUND, "That import address was not found."),
    };
    if method == Method::PATCH && parts.len() == 1 {
        let Some(value) = body.as_ref() else {
            return fail(StatusCode::BAD_REQUEST, "Check the request and try again.");
        };
        let Some(selected) = value.get("selected").and_then(Value::as_bool) else {
            return fail(StatusCode::BAD_REQUEST, "Check the request and try again.");
        };
        let Some(sources) = value
            .get("sourceIds")
            .and_then(Value::as_array)
            .filter(|v| v.len() <= 20_000)
        else {
            return fail(StatusCode::BAD_REQUEST, "Check the request and try again.");
        };
        let ids: Option<Vec<Uuid>> = sources
            .iter()
            .map(|v| v.as_str().and_then(|s| Uuid::parse_str(s).ok()))
            .collect();
        let Some(ids) = ids else {
            return fail(StatusCode::BAD_REQUEST, "Check the request and try again.");
        };
        let mut tx = match state.db.begin().await {
            Ok(tx) => tx,
            Err(_) => return fail(StatusCode::SERVICE_UNAVAILABLE, FAILURE),
        };
        let status: Result<Option<String>, _> = sqlx::query_scalar(
            "SELECT status FROM spotify_imports WHERE id=$1 AND user_id=$2 FOR UPDATE",
        )
        .bind(id)
        .bind(user)
        .fetch_optional(&mut *tx)
        .await;
        match status {
            Ok(Some(s)) if s == "ready" || s == "scanning" => {}
            Ok(Some(_)) => {
                return fail(
                    StatusCode::CONFLICT,
                    "This import is not waiting for a selection.",
                )
            }
            Ok(None) => return fail(StatusCode::NOT_FOUND, "That import was not found."),
            Err(_) => return fail(StatusCode::SERVICE_UNAVAILABLE, FAILURE),
        }
        if sqlx::query("UPDATE spotify_import_sources SET selected=$3 WHERE import_id=$1 AND id=ANY($2) AND state<>'empty'")
            .bind(id).bind(&ids).bind(selected).execute(&mut *tx).await.is_err() || tx.commit().await.is_err() {
            return fail(StatusCode::SERVICE_UNAVAILABLE, FAILURE);
        }
        return detail_response(&state, user, id, 300).await;
    }
    if method == Method::POST && parts.len() == 2 && parts[1] == "confirm" {
        return match timeout(READ_TIMEOUT, confirm(&state, user, id)).await {
            Ok(Ok(())) => detail_response(&state, user, id, 300).await,
            Ok(Err((status, message))) => fail(status, message),
            Err(_) => fail(StatusCode::SERVICE_UNAVAILABLE, FAILURE),
        };
    }
    if method == Method::POST && parts.len() == 2 && parts[1] == "retry" {
        return match timeout(READ_TIMEOUT, retry_all(&state, user, id)).await {
            Ok(Ok(response)) => response,
            _ => fail(StatusCode::SERVICE_UNAVAILABLE, FAILURE),
        };
    }
    if method == Method::POST && parts.len() == 2 && parts[1] == "cancel" {
        return match timeout(IO_TIMEOUT, sqlx::query("UPDATE spotify_imports SET status='cancelled',access_token_enc=NULL,reader_claimed_until=NULL,updated_at=now() WHERE id=$1 AND user_id=$2 AND status IN ('authorizing','scanning','ready')")
            .bind(id).bind(user).execute(&state.db)).await {
                Ok(Ok(_)) => reply(StatusCode::OK, json!({"ok":true})),
                _ => fail(StatusCode::SERVICE_UNAVAILABLE, FAILURE),
            };
    }
    fail(StatusCode::NOT_FOUND, "That import address was not found.")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis_read::tests::{isolated_database, state, uuid};
    use anyhow::Result;

    #[test]
    fn source_link_rejects_untrusted_video_urls() {
        assert_eq!(
            youtube_id("https://www.youtube.com/watch?v=abcdefghijk").as_deref(),
            Some("abcdefghijk")
        );
        assert_eq!(
            youtube_id("https://youtu.be/abcdefghijk").as_deref(),
            Some("abcdefghijk")
        );
        assert!(youtube_id("https://youtube.com.evil.example/watch?v=abcdefghijk").is_none());
        assert!(youtube_id("https://youtube.com:444/watch?v=abcdefghijk").is_none());
        assert!(youtube_id("https://user@youtube.com/watch?v=abcdefghijk").is_none());
    }

    #[tokio::test]
    async fn confirmation_preserves_ownership_and_worker_schedule() -> Result<()> {
        let (scratch, _postgres, pool) = isolated_database().await?;
        sqlx::query(
            "ALTER TABLE spotify_imports ADD COLUMN IF NOT EXISTS reader_claimed_until timestamptz",
        )
        .execute(&pool)
        .await?;
        let state = state(pool.clone(), &scratch.0);
        let owner = uuid(8001);
        let other = uuid(8002);
        for (id, email) in [
            (owner, "spotify-owner@example.test"),
            (other, "spotify-other@example.test"),
        ] {
            sqlx::query("INSERT INTO users(id,email,name,password_hash,status,role) VALUES($1,$2,'Fixture','unused','active','user')")
                .bind(id).bind(email).execute(&pool).await?;
        }
        let import: Uuid = sqlx::query_scalar("INSERT INTO spotify_imports(user_id,status,access_token_enc) VALUES($1,'ready','encrypted') RETURNING id")
            .bind(owner).fetch_one(&pool).await?;
        let source: Uuid = sqlx::query_scalar("INSERT INTO spotify_import_sources(import_id,kind,provider_id,title,total,selected) VALUES($1,'playlist','example','Playlist',2,true) RETURNING id")
            .bind(import).fetch_one(&pool).await?;
        let unselected: Uuid = sqlx::query_scalar("INSERT INTO spotify_import_sources(import_id,kind,provider_id,title,total,selected) VALUES($1,'album','unselected','Unselected',1,false) RETURNING id")
            .bind(import).fetch_one(&pool).await?;
        sqlx::query("INSERT INTO spotify_import_items(import_id,source_id,position,kind,title,artists) VALUES($1,$2,0,'album','Unselected','[]'::jsonb)")
            .bind(import).bind(unselected).execute(&pool).await?;
        let album: Uuid = sqlx::query_scalar("INSERT INTO spotify_imports(user_id,status,access_token_enc,reader_claimed_until) VALUES($1,'ready','album-token',now()+interval '5 minutes') RETURNING id")
            .bind(owner).fetch_one(&pool).await?;
        sqlx::query("INSERT INTO spotify_import_sources(import_id,kind,provider_id,title,total,selected) VALUES($1,'album','album','Album',1,true)")
            .bind(album).execute(&pool).await?;
        assert!(detail(&state, other, import, 300).await?.is_none());
        assert_eq!(
            confirm(&state, other, import).await.unwrap_err().0,
            StatusCode::NOT_FOUND
        );
        confirm(&state, owner, import).await.unwrap();
        let remaining: i64 =
            sqlx::query_scalar("SELECT count(*) FROM spotify_import_items WHERE source_id=$1")
                .bind(unselected)
                .fetch_one(&pool)
                .await?;
        assert_eq!(remaining, 0);
        let row = sqlx::query("SELECT status,access_token_enc,confirmed_at IS NOT NULL AS confirmed,updated_at < now()-interval '50 minutes' AS backdated FROM spotify_imports WHERE id=$1")
            .bind(import).fetch_one(&pool).await?;
        assert_eq!(row.get::<String, _>("status"), "running");
        assert_eq!(
            row.get::<Option<String>, _>("access_token_enc").as_deref(),
            Some("encrypted")
        );
        assert!(row.get::<bool, _>("confirmed") && row.get::<bool, _>("backdated"));
        let row = sqlx::query("SELECT state,collection_id FROM spotify_import_sources WHERE id=$1")
            .bind(source)
            .fetch_one(&pool)
            .await?;
        assert_eq!(row.get::<String, _>("state"), "pending");
        let collection = row.get::<Option<Uuid>, _>("collection_id").unwrap();
        sqlx::query("UPDATE music_collections SET owner_id=$2 WHERE id=$1")
            .bind(collection)
            .bind(other)
            .execute(&pool)
            .await?;
        let repeat: Uuid = sqlx::query_scalar("INSERT INTO spotify_imports(user_id,status,access_token_enc) VALUES($1,'ready','encrypted') RETURNING id")
            .bind(owner).fetch_one(&pool).await?;
        let repeat_source: Uuid = sqlx::query_scalar("INSERT INTO spotify_import_sources(import_id,kind,provider_id,title,total,selected) VALUES($1,'playlist','example','Playlist',2,true) RETURNING id")
            .bind(repeat).fetch_one(&pool).await?;
        confirm(&state, owner, repeat).await.unwrap();
        let new_collection: Uuid =
            sqlx::query_scalar("SELECT collection_id FROM spotify_import_sources WHERE id=$1")
                .bind(repeat_source)
                .fetch_one(&pool)
                .await?;
        assert_ne!(collection, new_collection);
        let new_owner: Uuid =
            sqlx::query_scalar("SELECT owner_id FROM music_collections WHERE id=$1")
                .bind(new_collection)
                .fetch_one(&pool)
                .await?;
        assert_eq!(new_owner, owner);
        assert_eq!(
            confirm(&state, owner, import).await.unwrap_err().0,
            StatusCode::CONFLICT
        );
        let result = detail(&state, owner, import, 300).await?.unwrap();
        assert_eq!(result["sources"][0]["id"], source.to_string());
        assert_eq!(result["counts"]["pending"], 0);
        confirm(&state, owner, album).await.unwrap();
        let row = sqlx::query("SELECT i.access_token_enc,i.reader_claimed_until,s.state FROM spotify_imports i JOIN spotify_import_sources s ON s.import_id=i.id WHERE i.id=$1")
            .bind(album).fetch_one(&pool).await?;
        assert_eq!(row.get::<String, _>("state"), "pending");
        assert_eq!(
            row.get::<Option<String>, _>("access_token_enc").as_deref(),
            Some("album-token")
        );
        assert!(row
            .get::<Option<DateTime<Utc>>, _>("reader_claimed_until")
            .is_none());
        Ok(())
    }
}
