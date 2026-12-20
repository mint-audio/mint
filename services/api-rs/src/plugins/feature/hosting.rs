//! Plugins that host the music, `player.host` in their `plugin.json`. Mint's players take their sets, speak their lines
//! and go on behind a locked screen; choosing and writing is the plugin's. An app asks `POST /api/features/{id}/host`,
//! and Mint puts the songs in: only those this member can play.
//!
//! Where the DJ was while it was a part of Mint (`/api/player/djx`, `/api/admin/djx`), apps from before and the tools
//! for AIs still ask. That goes on as the plugin's own calls.
use super::*;
use crate::{library_admin, player_items};
use axum::body::{to_bytes, Body};

const HOST: u32 = 121;
const DOES: [&str; 7] = ["hello", "set", "line", "heard", "reserve", "mix", "preview"];
const DJ: &str = "dj";

pub(crate) fn routes() -> Router<State> {
    use axum::routing::post;
    Router::new()
        .route("/api/player/djx", get(config))
        .route("/api/player/djx/speech", post(speech))
        .route("/api/player/djx/script", post(script))
        .route("/api/admin/djx", get(admin_look).post(admin_change))
        .route("/api/admin/djx/preview", post(admin_preview))
        .route("/api/admin/djx/voices", get(admin_voices))
        .layer(middleware::from_fn(private_transport))
}

/// The one that does it: the first, if there are several.
pub(super) fn offered(kits: &[Kit]) -> Option<&Kit> { kits.iter().find(|kit| kit.works() && kit.feature.host.is_some()) }

/// `sets` is the plugin it plays ready sets of, if that is there and this member uses it.
pub(super) fn told(kit: &Kit, kits: &[Kit], off: &[Uuid]) -> Value {
    let Some(host) = &kit.feature.host else { return Value::Null };
    let sets = kits.iter().find(|other| other.works() && other.feature.dj && kit.feature.uses.contains(&other.program.id) && !off.contains(&other.plugin.id));
    json!({"feature": kit.program.id, "name": host.name, "colors": kit.feature.colors,
        "card": host.card.as_ref().map(|[kicker, title, text]| json!({"kicker": kicker, "title": title, "text": text})),
        "voices": host.voices.as_ref().map(|voices| json!({"page": voices.app, "from": voices.from})), "sets": sets.map(|kit| kit.program.id.clone())})
}

/// Whether somebody hosts the music here, for strangers and for the tools of an AI.
pub(crate) async fn hosted(state: &State) -> bool { offered(&all(state).await).is_some() }

pub(super) async fn ask(AxumState(state): AxumState<State>, Path(id): Path<String>, request: Request) -> Response {
    let work = async {
        let (session, mut question) = billing::member_body(&state, request, MAX_QUESTION).await?;
        let user = session.user_id;
        let asker = admit(&state, user, &id, HOST, |_| false).await?;
        if asker.kit.feature.host.is_none() { return Err(gone()); }
        let what = question["do"].as_str().filter(|what| DOES.contains(what)).map(str::to_owned).ok_or_else(|| fail(StatusCode::BAD_REQUEST, "This can’t be asked."))?;
        // What somebody plays in a private session teaches nobody anything.
        if question.get("heard").is_some() && private(&state.db, user).await.map_err(oops)? {
            if what == "heard" { return Ok(reply(StatusCode::OK, json!({}))); }
            question["heard"] = json!([]);
        }
        let mut answer = asker.ask(&state, Question::Host, json!({"ask": question}), &App::read(None)).await?;
        if what == "set" && answer["set"].is_object() {
            answer["set"]["songs"] = json!(items(&state, &asker, &answer["set"]["songs"]).await?);
        }
        Ok(reply(StatusCode::OK, answer))
    };
    work.await.unwrap_or_else(|response: Response| response)
}

pub(super) async fn private(db: &PgPool, user: Uuid) -> Result<bool, sqlx::Error> {
    Ok(sqlx::query_scalar("SELECT private_session FROM music_preferences WHERE user_id=$1").bind(user).fetch_optional(db).await?.unwrap_or(false))
}

/// The songs as a player takes them. One that is gone, or not for this member, is left out.
async fn items(state: &State, asker: &Asker, given: &Value) -> Result<Vec<Value>, Response> {
    let ids: Vec<Uuid> = given.as_array().into_iter().flatten().take(25).filter_map(|id| Uuid::parse_str(id.as_str()?).ok()).collect();
    let here = format!("SELECT t.id FROM tracks t WHERE t.id=ANY($1) AND {}", ask::playable("$2"));
    let here: std::collections::HashSet<Uuid> = sqlx::query_scalar(&here).bind(&ids).bind(asker.user).fetch_all(&state.db).await.map_err(oops)?.into_iter().collect();
    let mut seen = std::collections::HashSet::new();
    let ids: Vec<Uuid> = ids.into_iter().filter(|id| here.contains(id) && seen.insert(*id)).collect();
    if ids.is_empty() { return Ok(Vec::new()); }
    player_items::items(state, asker.user, &ids).await.ok_or_else(unavailable)
}

// ----- where the DJ was ------------------------------------------------------------------------------------------

async fn works(state: &State) -> bool { matches!(find(state, DJ).await, Ok(Some(kit)) if kit.works()) }

async fn pass(state: AxumState<State>, path: &str, request: Request) -> Response {
    calls::call(state, Path((DJ.to_owned(), path.to_owned())), request).await
}

async fn config(state: AxumState<State>, request: Request) -> Response {
    if works(&state).await { return pass(state, "djx", request).await; }
    if let Err(response) = music_state_routes::browser_authorize(&state, request.headers(), request.method()).await { return response; }
    reply(StatusCode::OK, json!({"personas": [], "voice": {"enabled": false}, "writer": {"enabled": false}, "acquisition": {"enabled": false, "maxPerSession": 0}}))
}
async fn speech(state: AxumState<State>, request: Request) -> Response { pass(state, "djx/speech", request).await }
async fn script(state: AxumState<State>, request: Request) -> Response { pass(state, "djx/script", request).await }
async fn admin_look(state: AxumState<State>, request: Request) -> Response { pass(state, "admin/djx", request).await }
async fn admin_preview(state: AxumState<State>, request: Request) -> Response { pass(state, "admin/djx/preview", request).await }
async fn admin_voices(state: AxumState<State>, request: Request) -> Response { pass(state, "admin/djx/voices", request).await }

/// Emptying the library had its place here too, and is still Mint's own.
async fn admin_change(state: AxumState<State>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let Ok(body) = to_bytes(body, 32 << 10).await else { return fail(StatusCode::PAYLOAD_TOO_LARGE, "Request too large") };
    let resets = serde_json::from_slice::<Value>(&body).is_ok_and(|body| body["action"] == "reset-library");
    let request = Request::from_parts(parts, Body::from(body));
    if resets { library_admin::reset(&state, request).await } else { pass(state, "admin/djx", request).await }
}
