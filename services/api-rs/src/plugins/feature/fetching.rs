//! New songs that a plugin asks for in a member's name, `new-songs` in its `may`: Mint looks for one by artists it
//! names, and gets it the way it gets every song somebody asks for. The member's rights and limits count.
use super::host::{ids, member_of, trouble, Answer, BAD};
use super::*;
use crate::{browser_catalog_search, catalog_pages, song_requests};
use std::collections::HashSet;

const ARTISTS: usize = 4;
const LONGEST: Duration = Duration::from_secs(40);

pub(super) async fn new_song(state: &State, kit: &Kit, question: &Value) -> Answer {
    let user = member_of(state, kit, &question["who"]).await?;
    if !question["songs"].is_null() { return known(state, user, &ids(&question["songs"])?, question["hurry"] == true).await; }
    let artists: Vec<&str> = question["artists"].as_array().ok_or(BAD)?.iter().filter_map(Value::as_str).filter(|name| browser_catalog_search::valid_text(name, 200, false)).take(ARTISTS).collect();
    let not: HashSet<&str> = question["not"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    let found = timeout(LONGEST, look(state, user, &artists, &not)).await.ok().flatten();
    Ok(json!({"song": found}))
}

/// One of an artist's best songs that this member doesn't have yet, on its way.
async fn look(state: &State, user: Uuid, artists: &[&str], not: &HashSet<&str>) -> Option<Value> {
    let origin = browser_catalog_search::catalog_origin()?;
    for name in artists {
        let found = async {
            let _turn = browser_catalog_search::acquire_slot().await?;
            let id = catalog_pages::search_artist_id(origin, name).await.ok()??;
            let songs = catalog_pages::query_artist_songs(origin, &id).await.ok()?;
            Some((id, catalog_pages::new_songs(&state.db, user, songs).await.ok()?))
        };
        let Some((artist, songs)) = found.await else { continue };
        let mut best: Vec<_> = songs.into_iter().filter(|song| !not.contains(song.id.as_str())).take(6).collect();
        if best.is_empty() { continue; }
        // A little luck among the best few, so that it isn't the same one every time.
        let song = best.swap_remove((Uuid::new_v4().as_u128() % best.len() as u128) as usize);
        let Some((track, ready)) = song_requests::ask_for(state, user, &artist, &song.id).await else { continue };
        return Some(json!({"id": track, "ref": song.id, "title": song.title, "artist": song.artist.unwrap_or_else(|| (*name).to_owned()), "for": name, "ready": ready}));
    }
    None
}

/// How far songs are that it asked for. With `hurry` they go before others.
async fn known(state: &State, user: Uuid, songs: &[Uuid], hurry: bool) -> Answer {
    if songs.len() > 50 { return Err(BAD); }
    let rows: Vec<(Uuid, String)> = sqlx::query_as("SELECT t.id,t.stage::text FROM tracks t JOIN user_tracks u ON u.track_id=t.id AND u.user_id=$2 WHERE t.id=ANY($1)").bind(songs).bind(user).fetch_all(&state.db).await.map_err(trouble)?;
    let state_of = |stage: &str| match stage { "ready" | "analyzing" => "ready", "failed" => "failed", _ => "coming" };
    if hurry { for (id, stage) in &rows { if state_of(stage) == "coming" { song_requests::hurry(state, user, *id).await; } } }
    Ok(json!({"songs": rows.iter().map(|(id, stage)| json!({"id": id, "state": state_of(stage)})).collect::<Vec<_>>()}))
}

/// What an administrator had set up for the DJ while it was a part of Mint: the keys and addresses of its voice and its
/// writer, its personas and how much new music it may bring, `dj` in `may`. Nothing is changed here, so the release
/// before still finds it.
pub(super) async fn dj_settings(state: &State) -> Answer {
    let rows: Vec<(String, String)> = sqlx::query_as("SELECT key,value FROM djx_settings WHERE key IN ('fish','writer','personas','acquisition')").fetch_all(&state.db).await.map_err(trouble)?;
    Ok(rows.into_iter().filter_map(|(key, value)| Some((key, serde_json::from_str::<Value>(&value).ok()?))).collect())
}
