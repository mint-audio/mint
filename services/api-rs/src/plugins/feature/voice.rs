//! The voice control of the players. Lowering the singer is something Mint's players can do; whether there is a button
//! for it, and where a copy of the song with the singer apart comes from, is up to a feature with `player.voice`.
//!
//! The addresses are the ones Mint had when this was its own, so older apps go on working. Without such a feature they
//! answer "none", which players take as "there is no copy".
use super::*;
use mint_plugin::feature::VOICE_STATES;

pub(crate) fn routes() -> Router<State> {
    Router::new()
        .route("/api/player/sing/{id}", get(look).post(want).layer(middleware::from_fn(private_transport)))
        .route("/api/player/sing/{id}/file", get(file))
}

/// The one that does it: the first, if there are several.
pub(super) fn offered(kits: &[Kit]) -> Option<&Kit> { kits.iter().find(|kit| kit.works() && kit.feature.voice.is_some()) }

pub(super) fn told(kit: &Kit) -> Value {
    kit.feature.voice.as_ref().map_or(Value::Null, |voice| json!({"feature": kit.program.id, "name": voice.name, "icon": voice.icon}))
}

fn said(state: &str) -> Response { reply(StatusCode::OK, json!({"state": state})) }

/// What the feature has for this song, for a member who may play it.
async fn copy(state: &State, id: &str, method: &Method, headers: &HeaderMap, want: bool, limit: u32) -> Result<(Asker, Value), Response> {
    let user = music_state_routes::browser_authorize(state, headers, method).await?.user_id;
    let id = music_state_routes::uuid(id).ok_or_else(|| error(StatusCode::BAD_REQUEST, "Invalid track"))?;
    let kits = all(state).await;
    let none = || said("none");
    let asker = Asker::new(&state.db, offered(&kits).ok_or_else(none)?.clone(), user).await.map_err(oops)?;
    if !asker.on { return Err(none()); }
    if let Some(perk) = asker.kit.feature.voice.as_ref().and_then(|voice| voice.perk.as_deref()) { asker.may(perk)?; }
    if !within_limit(asker.kit.plugin.id, user, limit) { return Err(too_much()); }
    let song = if asker.kit.feature.may_songs {
        ask::with_files(state, Some(user), &[id]).await.map_err(oops)?.pop()
    } else {
        ask::songs(state, &asker, &[id]).await.map_err(oops)?.pop().map(|song| json!(song))
    };
    let song = song.ok_or_else(|| error(StatusCode::NOT_FOUND, "Track is not available"))?;
    // Without an answer the song is sung without a copy.
    let answer = asker.ask(state, Question::Voice, json!({"song": song, "want": want}), &App::read(None)).await.map_err(|_| none())?;
    Ok((asker, answer))
}

fn state_of(answer: &Value) -> &'static str { VOICE_STATES.into_iter().find(|state| answer["state"] == **state).unwrap_or("none") }

async fn look(AxumState(state): AxumState<State>, Path(id): Path<String>, method: Method, headers: HeaderMap) -> Response {
    copy(&state, &id, &method, &headers, false, READS).await.map_or_else(|response| response, |(_, answer)| said(state_of(&answer)))
}

async fn want(AxumState(state): AxumState<State>, Path(id): Path<String>, method: Method, headers: HeaderMap) -> Response {
    copy(&state, &id, &method, &headers, true, READS).await.map_or_else(|response| response, |(_, answer)| said(state_of(&answer)))
}

async fn file(AxumState(state): AxumState<State>, Path(id): Path<String>, method: Method, headers: HeaderMap) -> Response {
    let work = async {
        let (asker, answer) = copy(&state, &id, &method, &headers, false, PIECES).await?;
        let file = answer["file"].as_str().filter(|_| state_of(&answer) == "ready").ok_or_else(|| error(StatusCode::NOT_FOUND, "The song is not ready to sing"))?;
        calls::own_file(&asker, std::path::Path::new(file), "audio/ogg", &method, &headers).await
    };
    work.await.unwrap_or_else(|response| response)
}
