//! Songs that go together, for the players of both apps: radios, suggestions and an order in which each song flows into
//! the next.
use super::library_admin::json_input;
use super::*;
use serde_json::json;

const AUTH_MESSAGE: &str = "Approved membership required";

async fn member(state: &State, headers: &HeaderMap) -> Result<PlaybackSession, Response> {
    browser_session(state, headers, AUTH_MESSAGE).await
}

/// Cookie-authenticated sonic/radio discovery for the browser (playlist mixing seeds it with a playlist's songs).
pub(super) async fn discover(
    AxumState(state): AxumState<State>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> Response {
    let session = match member(&state, &headers).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    let raw = query.as_deref().unwrap_or("");
    let invalid = || error(StatusCode::BAD_REQUEST, "Invalid discovery request.");
    if raw.len() > 4096 {
        return invalid();
    }
    let (mut mode, mut seeds, mut limit) = (None, Vec::new(), 50usize);
    for (key, value) in url::form_urlencoded::parse(raw.as_bytes()) {
        match key.as_ref() {
            "mode" if mode.is_none() => mode = Some(value.into_owned()),
            "limit" => match value.parse::<usize>() {
                Ok(n) if (1..=50).contains(&n) => limit = n,
                _ => return invalid(),
            },
            "seed" if seeds.len() < 20 => match Uuid::parse_str(&value) {
                Ok(id) => seeds.push(id),
                Err(_) => return invalid(),
            },
            _ => return invalid(),
        }
    }
    let mode = mode.as_deref().unwrap_or("for-you");
    match timeout(
        Duration::from_secs(35),
        super::discovery::discover(
            &state.db,
            session.user_id,
            &state.music_dir,
            state.acquired_dir.as_deref(),
            mode,
            &seeds,
            limit,
        ),
    )
    .await
    {
        Ok(Ok(result)) => Json(result).into_response(),
        Ok(Err(e)) => error(
            StatusCode::from_u16(e.status).unwrap_or(StatusCode::BAD_REQUEST),
            e.message,
        ),
        Err(_) => unavailable(),
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct SetOrder {
    ids: Vec<Uuid>,
    flow: super::recommend::Flow,
    size: usize,
}

/// `POST /api/player/djx/order`: these songs ordered by measured energy, tempo and key.
pub(super) async fn order(AxumState(state): AxumState<State>, request: Request) -> Response {
    let headers = request.headers().clone();
    let session = match member(&state, &headers).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    let input = match json_input(&state, request).await {
        Ok(input) => input,
        Err(response) => return response,
    };
    let set = match serde_json::from_value::<SetOrder>(input) {
        Ok(set) if (1..=super::discovery::ARRANGE_LIMIT).contains(&set.ids.len()) && (1..=set.ids.len()).contains(&set.size) => set,
        _ => return error(StatusCode::BAD_REQUEST, "Those songs can’t be put in order."),
    };
    let found = super::discovery::arrange(&state.db, session.user_id, &set.ids, set.flow, set.size);
    match timeout(IO_TIMEOUT, found).await {
        Ok(Ok(ids)) => Json(json!({ "ids": ids })).into_response(),
        _ => unavailable(),
    }
}
