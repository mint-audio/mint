//! The artists a new listener can pick from, and the ones they picked.
//!
//! Picks are kept apart from follows: following brings an artist's whole catalog into the library.
use super::browser_home::{starter_tiles, Tile};
use super::catalog_pages::valid_artist_browse_id;
use super::{music_state_routes as routes, *};
use serde::Deserialize;
use serde_json::json;
use std::collections::HashSet;

/// `STARTER_LIMIT` in `packages/client/src/home.ts` matches it.
const PICKS: usize = 12;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Picks {
    artists: Vec<Pick>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Pick {
    pub(super) id: String,
    pub(super) name: String,
}

fn invalid() -> Response {
    error(StatusCode::BAD_REQUEST, "Pick up to 12 artists.")
}

/// Trims the names; `None` unless every artist is valid and there only once.
fn checked_picks(mut picks: Vec<Pick>) -> Option<Vec<Pick>> {
    let mut seen = HashSet::new();
    for pick in &mut picks {
        pick.name = pick.name.trim().to_owned();
    }
    (picks.len() <= PICKS
        && picks.iter().all(|pick| {
            valid_artist_browse_id(&pick.id)
                && browser_catalog_search::valid_text(&pick.name, 512, false)
                && seen.insert(pick.id.as_str())
        }))
    .then_some(picks)
}

pub(super) async fn save(db: &PgPool, user: Uuid, picks: &[Pick]) -> Result<(), sqlx::Error> {
    let (ids, names): (Vec<&str>, Vec<&str>) =
        picks.iter().map(|pick| (pick.id.as_str(), pick.name.as_str())).unzip();
    let mut tx = db.begin().await?;
    sqlx::query("DELETE FROM music_artist_picks WHERE user_id=$1 AND artist_id<>ALL($2)")
        .bind(user)
        .bind(&ids)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "INSERT INTO music_artist_picks(user_id,artist_id,name,position) \
         SELECT $1,p.id,p.name,p.i FROM unnest($2::text[],$3::text[]) WITH ORDINALITY AS p(id,name,i) \
         ON CONFLICT (user_id,artist_id) DO UPDATE SET name=EXCLUDED.name,position=EXCLUDED.position",
    )
    .bind(user)
    .bind(&ids)
    .bind(&names)
    .execute(&mut *tx)
    .await?;
    tx.commit().await
}

/// The artists a listener picked and hasn't blocked since, first pick first.
pub(super) async fn picked(db: &PgPool, user: Uuid) -> Result<Vec<Pick>, sqlx::Error> {
    let rows: Vec<(String, String)> = sqlx::query_as(&format!(
        "SELECT p.artist_id,p.name FROM music_artist_picks p WHERE p.user_id=$1 \
         AND NOT EXISTS (SELECT 1 FROM music_artist_exclusions e WHERE e.user_id=$1 AND e.artist={}) \
         ORDER BY p.position,p.artist_id",
        taste::artist_key("p.name")
    ))
    .bind(user)
    .fetch_all(db)
    .await?;
    Ok(rows.into_iter().map(|(id, name)| Pick { id, name }).collect())
}

pub(super) async fn starters(AxumState(state): AxumState<State>, request: Request) -> Response {
    match starters_inner(state, request).await {
        Ok(response) | Err(response) => response,
    }
}

async fn starters_inner(state: State, request: Request) -> Result<Response, Response> {
    let session = routes::browser_authorize(&state, request.headers(), request.method()).await?;
    if request.uri().query().is_some_and(|query| !query.is_empty()) {
        return Err(invalid());
    }
    if request.method() == Method::PUT {
        let body: Picks = routes::body(&state, &session, request).await?;
        let picks = checked_picks(body.artists).ok_or_else(invalid)?;
        routes::checked(&state, &session, async {
            save(&state.db, session.user_id, &picks).await.map_err(|_| unavailable())
        })
        .await?;
        return Ok(Json(json!({ "saved": picks.len() })).into_response());
    }
    routes::empty_body(&state, &session, request).await?;
    let artists: Vec<Tile> = routes::checked(&state, &session, async {
        if browser_catalog_search::music_off() {
            return Ok(Vec::new());
        }
        let origin = browser_catalog_search::catalog_origin().ok_or_else(unavailable)?;
        starter_tiles(&state.db, session.user_id, origin).await.ok_or_else(unavailable)
    })
    .await?;
    Ok(Json(json!({ "artists": artists })).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_are_few_valid_and_unique() {
        let pick = |n: usize| Pick { id: format!("UC{n:0>22}"), name: format!(" Artist {n} ") };
        let saved = checked_picks((0..PICKS).map(pick).collect()).unwrap();
        assert_eq!(saved[1].name, "Artist 1");
        assert!(checked_picks(Vec::new()).is_some());
        assert!(checked_picks((0..=PICKS).map(pick).collect()).is_none());
        assert!(checked_picks(vec![pick(1), pick(1)]).is_none());
        assert!(checked_picks(vec![Pick { id: "UC_short".into(), name: "A".into() }]).is_none());
        assert!(checked_picks(vec![Pick { name: "  ".into(), ..pick(1) }]).is_none());
    }
}
