//! What the front page may say to people who aren't signed in: how much there is to hear, and what it costs.
//! Never a title, a name or anything else from somebody's library, and never the name of a plugin.
use super::*;
use std::sync::{atomic::{AtomicI32, Ordering}, OnceLock};
use tokio::time::Instant;

static VISITS: [(&str, AtomicI32); 2] = [("home", AtomicI32::new(0)), ("plans", AtomicI32::new(0))];
const FRESH: Duration = Duration::from_secs(20);

pub(super) fn routes() -> Router<State> { Router::new().route("/api/public/home", get(home)) }

async fn look(state: &State) -> Result<Value, sqlx::Error> {
    let db = &state.db;
    for (step, visits) in &VISITS {
        let n = visits.swap(0, Ordering::Relaxed);
        if n > 0 && on() { sqlx::query("INSERT INTO billing_days(day,step,n) VALUES(current_date,$1,$2) ON CONFLICT (day,step) DO UPDATE SET n=billing_days.n+excluded.n").bind(step).bind(n).execute(db).await?; }
    }
    let stats = sqlx::query(
        "SELECT count(*) AS songs,count(DISTINCT lower(artist)) AS artists,coalesce(sum(coalesce(existing_duration_sec,duration_sec)),0)::bigint/3600 AS hours,\
         (SELECT count(*) FROM music_history WHERE created_at>now()-interval '7 days') AS plays,(SELECT count(*) FROM music_collections) AS playlists,\
         (SELECT count(DISTINCT user_id) FROM music_history WHERE created_at>now()-interval '15 minutes') AS listening \
         FROM tracks WHERE stage IN ('ready','analyzing')",
    ).fetch_one(db).await?;
    let number = |name: &str| stats.try_get::<i64, _>(name).unwrap_or(0);
    let settings = settings(db).await?;
    let open = on() && selling(&settings);
    let words = |name: &str| settings.data[name].as_str().unwrap_or("").to_owned();
    // What this Mint can do, only as yes or no: strangers never learn where its music comes from.
    let (android, windows) = phone_app::apps().await;
    let can = json!({"free": plugins::free(state).await, "mix": plugins::mixes::made_here(state).await, "dj": plugins::hosted(state).await, "stations": plugins::catalog_here(state),
        "android": android, "windows": windows});
    Ok(json!({
        "stats": {"songs": number("songs"), "artists": number("artists"), "hours": number("hours"), "plays": number("plays"), "playlists": number("playlists"), "listening": number("listening")},
        "selling": open, "currency": currency(&settings.data), "test": open && stripe::testing(),
        "headline": if open { words("headline") } else { String::new() }, "text": if open { words("text") } else { String::new() }, "business": words("business"),
        "plans": if open { open_plans(db).await? } else { vec![] }, "offers": if open { offers(db, &["all"]).await? } else { vec![] },
        "extra": if open { extra(state).await } else { json!([]) }, "legal": legal::published(db).await?, "can": can,
    }))
}

/// `?seen=home` or `plans` counts a visit. One answer serves everybody for a moment, so a crowd costs one question.
async fn home(AxumState(state): AxumState<State>, RawQuery(query): RawQuery) -> Response {
    if let Some((_, visits)) = VISITS.iter().find(|(step, _)| query.as_deref().and_then(|query| query.strip_prefix("seen=")) == Some(step)) { visits.fetch_add(1, Ordering::Relaxed); }
    static KEPT: OnceLock<tokio::sync::Mutex<Option<(Instant, Value)>>> = OnceLock::new();
    let mut kept = KEPT.get_or_init(Default::default).lock().await;
    if kept.as_ref().is_none_or(|(at, _)| at.elapsed() > FRESH) || cfg!(test) {
        match timeout(IO_TIMEOUT, look(&state)).await {
            Ok(Ok(fresh)) => *kept = Some((Instant::now(), fresh)),
            _ if kept.is_none() => return fail(StatusCode::SERVICE_UNAVAILABLE, "Try again later."),
            _ => {}
        }
    }
    let mut response = Json(kept.as_ref().map(|(_, body)| body.clone())).into_response();
    response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("public, max-age=15"));
    response
}
