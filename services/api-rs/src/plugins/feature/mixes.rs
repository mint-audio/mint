//! Where mixes were while they were a part of Mint. Apps from before, the DJ and the tools for AIs ask here. What they
//! want is the own call `mixes…` of the plugin `mix`. Without it there are none, and nothing new can be made.
use super::*;
use std::sync::atomic::AtomicBool;

const MIX: &str = "mix";
/// Whether some plugin can take songs apart, which a new mix needs.
static ABLE: AtomicBool = AtomicBool::new(false);

pub(crate) fn routes() -> Router<State> {
    Router::new().route("/api/player/mixes", any(list)).route("/api/player/mixes/{*rest}", any(one)).layer(middleware::from_fn(private_transport))
}

async fn here(state: &State) -> bool { matches!(find(state, MIX).await, Ok(Some(kit)) if kit.works()) }

async fn list(state: AxumState<State>, request: Request) -> Response {
    if request.method() == Method::GET && !here(&state).await {
        if let Err(response) = music_state_routes::browser_authorize(&state, request.headers(), request.method()).await { return response; }
        return reply(StatusCode::OK, json!({"able": false, "mixes": []}));
    }
    calls::call(state, Path((MIX.to_owned(), "mixes".to_owned())), request).await
}

async fn one(state: AxumState<State>, Path(rest): Path<String>, request: Request) -> Response {
    calls::call(state, Path((MIX.to_owned(), format!("mixes/{rest}"))), request).await
}

/// Whether this server makes mixes, for strangers and for the tools of an AI.
pub(crate) async fn made_here(state: &State) -> bool { ABLE.load(Ordering::Relaxed) && here(state).await }

/// Keeps it up to date as long as `program`, which takes songs apart, is there.
pub(super) async fn run(state: &State, program: &mint_plugin::Plugin) {
    loop {
        let kit = find(state, &program.id).await.ok().flatten().filter(|kit| kit.feature.gives.contains("parts"));
        let Some(kit) = kit else {
            ABLE.store(false, Ordering::Relaxed);
            return mint_mcp::help::here("mix", false);
        };
        let answer = give::give(state, "parts", None, json!({"do": "state"})).await.unwrap_or_default();
        ABLE.store(answer["able"] == true, Ordering::Relaxed);
        mint_mcp::help::here("mix", made_here(state).await);
        let _ = timeout(Duration::from_secs(if ABLE.load(Ordering::Relaxed) { 15 } else { 3 }), kit.live.back.notified()).await;
    }
}
