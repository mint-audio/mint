//! What a feature asks about the library of a member, `library` in its `may`: what they like and play, their playlists,
//! songs that go together and in which order. Whose library it is goes by the alias, and Mint looks at their rights
//! every time.
use super::host::{ids, lengths, long, member_of, trouble, uuid_of, Answer, BAD};
use super::*;
use crate::{collection_store, discovery, playback_queue, recommend, song_names, starters, taste as tastes};
use std::collections::HashSet;

/// The most songs of one answer.
const MOST: i64 = 2_000;
const TITLES: usize = 100;

/// A refusal of another part of Mint, which says itself what is wrong.
fn said((status, message): (u16, &'static str)) -> (StatusCode, &'static str) { (StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_REQUEST), message) }

fn days(question: &Value) -> i32 { question["days"].as_u64().unwrap_or(180).clamp(1, 3650) as i32 }
fn most(question: &Value) -> i64 { question["most"].as_i64().unwrap_or(MOST).clamp(1, MOST) }

/// Songs this member likes or played to the end in the last `days`, the most played first. Not what they blocked.
pub(super) async fn loved(state: &State, kit: &Kit, question: &Value) -> Answer {
    let user = member_of(state, kit, &question["who"]).await?;
    let sql = "SELECT s.track_id,bool_or(s.liked),sum(s.plays) FROM (SELECT track_id,true AS liked,0 AS plays FROM music_likes WHERE user_id=$1 \
        UNION ALL SELECT track_id,false,1 FROM music_history WHERE user_id=$1 AND completed AND created_at>now()-make_interval(days=>$2)) s \
        JOIN tracks t ON t.id=s.track_id AND t.stage='ready' WHERE NOT EXISTS (SELECT 1 FROM music_exclusions e WHERE e.user_id=$1 AND e.track_id=s.track_id) \
        GROUP BY s.track_id ORDER BY sum(s.plays)+CASE WHEN bool_or(s.liked) THEN 8 ELSE 0 END DESC,s.track_id LIMIT $3";
    let rows: Vec<(Uuid, bool, i64)> = sqlx::query_as(sql).bind(user).bind(days(question)).bind(most(question)).fetch_all(&state.db).await.map_err(trouble)?;
    Ok(json!({"songs": rows.into_iter().map(|(id, liked, plays)| json!({"id": id, "liked": liked, "plays": plays})).collect::<Vec<_>>()}))
}

/// Songs of the library this member can play, the newest first or from all over it, without those in `not`.
pub(super) async fn library(state: &State, kit: &Kit, question: &Value) -> Answer {
    let (user, not) = (member_of(state, kit, &question["who"]).await?, if question["not"].is_null() { vec![] } else { ids(&question["not"])? });
    let order = if question["random"] == true { "random()" } else { "t.created_at DESC,t.id" };
    let (least, longest) = lengths(question)?;
    let sql = format!("SELECT t.id FROM tracks t WHERE t.stage='ready' AND t.id<>ALL($2) AND {} AND {} ORDER BY {order} LIMIT $3", long("$4", "$5"), local_track::upload_access("$1"));
    let songs: Vec<Uuid> = sqlx::query_scalar(&sql).bind(user).bind(&not).bind(most(question)).bind(least).bind(longest).fetch_all(&state.db).await.map_err(trouble)?;
    Ok(json!({"songs": songs}))
}

/// The songs of something this member can open: `liked`, a playlist, an album, an artist or the library.
pub(super) async fn collection(state: &State, kit: &Kit, question: &Value) -> Answer {
    let user = member_of(state, kit, &question["who"]).await?;
    let what: playback_queue::Collection = serde_json::from_value(question["collection"].clone()).map_err(|_| BAD)?;
    let songs = playback_queue::songs_of(&state.db, user, &state.music_dir, state.acquired_dir.as_deref(), what).await.map_err(|why| said((why.status, why.message)))?;
    Ok(json!({"songs": songs}))
}

/// Songs that go with this one, as a radio would play them.
pub(super) async fn like(state: &State, kit: &Kit, question: &Value) -> Answer {
    let (user, song) = (member_of(state, kit, &question["who"]).await?, uuid_of(&question["song"])?);
    let found = discovery::discover(&state.db, user, &state.music_dir, state.acquired_dir.as_deref(), "radio", &[song], 50).await.map_err(|why| said((why.status, why.message)))?;
    Ok(json!({"songs": found.items.iter().map(|item| item.track.id).collect::<Vec<_>>()}))
}

/// What somebody's history says about their taste: the newest songs of the library and everything they like, with
/// title and artist; how each song went down (heard, to the end, left early); the artists they picked when they
/// started; and what Mint mustn't choose for them.
pub(super) async fn taste(state: &State, kit: &Kit, question: &Value) -> Answer {
    let user = member_of(state, kit, &question["who"]).await?;
    let db = &state.db;
    let sql = format!("WITH here AS (SELECT t.id,left(t.title,300) AS title,left(t.artist,300) AS artist,t.created_at,EXISTS(SELECT 1 FROM music_likes l WHERE l.user_id=$1 AND l.track_id=t.id) AS liked FROM tracks t WHERE {}) \
        (SELECT id,title,artist,liked FROM here ORDER BY created_at DESC,id LIMIT $2) UNION (SELECT id,title,artist,liked FROM here WHERE liked ORDER BY created_at DESC,id LIMIT $2)", ask::playable("$1"));
    let count = format!("SELECT count(*) FROM tracks t WHERE {}", ask::playable("$1"));
    let (library, total, songs, picks, closed, artists) = tokio::try_join!(
        sqlx::query_as::<_, (Uuid, String, String, bool)>(&sql).bind(user).bind(MOST).fetch_all(db),
        sqlx::query_scalar::<_, i64>(&count).bind(user).fetch_one(db),
        tastes::songs(db, user),
        starters::picked(db, user),
        sqlx::query_scalar::<_, Uuid>("SELECT track_id FROM music_exclusions WHERE user_id=$1 LIMIT 10000").bind(user).fetch_all(db),
        sqlx::query_scalar::<_, String>("SELECT artist FROM music_artist_exclusions WHERE user_id=$1 LIMIT 10000").bind(user).fetch_all(db),
    ).map_err(trouble)?;
    Ok(json!({"songs": library.into_iter().map(|(id, title, artist, liked)| json!({"id": id, "title": title, "artist": artist, "liked": liked})).collect::<Vec<_>>(), "total": total,
        "heard": songs, "picks": picks.into_iter().map(|pick| pick.name).collect::<Vec<_>>(), "not": {"songs": closed, "artists": artists}}))
}

/// The `size` of these songs that go together best, in the order for this `vibe` or this `flow`, a short set that stays
/// `smooth`, calms down (`calm`) or goes up (`build`). With `first` the first one starts, in a `vibe`.
/// Songs that Mint hasn't listened to yet are next, so that the same question has a better answer later.
pub(super) async fn arrange(state: &State, kit: &Kit, question: &Value) -> Answer {
    let (user, songs) = (member_of(state, kit, &question["who"]).await?, ids(&question["songs"])?);
    let flow: Option<recommend::Flow> = serde_json::from_value(question["flow"].clone()).map_err(|_| BAD)?;
    let vibe: recommend::Vibe = if flow.is_some() { recommend::Vibe::Smooth } else { serde_json::from_value(question["vibe"].clone()).map_err(|_| BAD)? };
    let size = question["size"].as_u64().filter(|size| (1..=100).contains(size)).ok_or(BAD)? as usize;
    if songs.len() > discovery::ARRANGE_LIMIT { return Err(BAD); }
    // Only songs that are here and for them, in the order they came.
    let sql = format!("SELECT t.id FROM tracks t WHERE t.id=ANY($1) AND t.stage IN ('ready','analyzing') AND {}", local_track::upload_access("$2"));
    let here: HashSet<Uuid> = sqlx::query_scalar(&sql).bind(&songs).bind(user).fetch_all(&state.db).await.map_err(trouble)?.into_iter().collect();
    let first = question["first"] == true && songs.first().is_some_and(|song| here.contains(song));
    let songs: Vec<Uuid> = songs.into_iter().filter(|song| here.contains(song)).collect();
    if let Some(flow) = flow {
        let size = size.min(songs.len());
        return Ok(json!({"songs": if size == 0 { vec![] } else { discovery::arrange(&state.db, user, &songs, flow, size).await.map_err(trouble)? }}));
    }
    let hurry = sqlx::query("UPDATE track_analysis SET updated_at='epoch' WHERE status='pending' AND track_id=ANY($1)").bind(&songs).execute(&state.db);
    let _ = timeout(IO_TIMEOUT, hurry).await;
    let order = discovery::mix(&state.db, user, &songs, size, vibe, first).await.map_err(trouble)?;
    Ok(json!({"songs": order}))
}

/// The playlists this member sees, and whether they can change each.
pub(super) async fn playlists(state: &State, kit: &Kit, question: &Value) -> Answer {
    let user = member_of(state, kit, &question["who"]).await?;
    let sql = "SELECT c.id,left(c.title,200),c.owner_id=$1,c.owner_id=$1 OR coalesce(m.can_edit,false) FROM music_collections c \
        LEFT JOIN music_members m ON m.collection_id=c.id AND m.user_id=$1 AND m.accepted WHERE c.owner_id=$1 OR m.user_id IS NOT NULL ORDER BY c.updated_at DESC LIMIT 5000";
    let rows: Vec<(Uuid, String, bool, bool)> = sqlx::query_as(sql).bind(user).fetch_all(&state.db).await.map_err(trouble)?;
    Ok(json!({"playlists": rows.into_iter().map(|(id, title, mine, edit)| json!({"id": id, "title": title, "mine": mine, "edit": edit})).collect::<Vec<_>>()}))
}

/// Saves a playlist for a member who asked for it, `save-playlists` in `may`. Songs they can't play are left out.
pub(super) async fn save(state: &State, kit: &Kit, question: &Value) -> Answer {
    let (user, songs) = (member_of(state, kit, &question["who"]).await?, ids(&question["songs"])?);
    let made = linked::watch(state.links.clone(), None, async {
        let mut tx = state.db.begin().await.map_err(trouble)?;
        let made = collection_store::create_collection_in(&mut tx, user, json!({"title": question["title"], "trackIds": songs, "skipMissing": true})).await.map_err(|why| said((why.status, why.message)))?;
        tx.commit().await.map_err(trouble)?;
        Ok(made)
    }).await?;
    Ok(json!({"id": made["id"], "title": made["title"]}))
}

/// Everybody who uses this plugin; with `days` only who listened in that time, the last one first.
pub(super) async fn members(state: &State, kit: &Kit, question: &Value) -> Answer {
    // Who never opened it has no alias yet.
    let give = format!("INSERT INTO plugin_members(plugin_id,user_id,alias) SELECT $1,u.id,{} FROM users u WHERE u.status='active' ON CONFLICT (plugin_id,user_id) DO NOTHING", heard::ALIAS);
    sqlx::query(&give).bind(kit.plugin.id).execute(&state.db).await.map_err(trouble)?;
    let sql = "SELECT m.alias FROM plugin_members m JOIN users u ON u.id=m.user_id AND u.status='active' \
        LEFT JOIN LATERAL (SELECT max(h.created_at) AS at FROM music_history h WHERE h.user_id=m.user_id) h ON true \
        WHERE m.plugin_id=$1 AND m.enabled AND ($2::int IS NULL OR h.at>now()-make_interval(days=>$2)) ORDER BY h.at DESC NULLS LAST,m.alias LIMIT 10000";
    let within = question["days"].as_u64().map(|_| days(question));
    let all: Vec<String> = sqlx::query_scalar(sql).bind(kit.plugin.id).bind(within).fetch_all(&state.db).await.map_err(trouble)?;
    Ok(json!({"members": all}))
}

// ----- which song somebody means --------------------------------------------------------------------------------

/// The songs of the library behind titles and artists, however they are written; `null` for one that isn't here.
pub(super) async fn find(state: &State, kit: &Kit, question: &Value) -> Answer {
    let user = member_of(state, kit, &question["who"]).await?;
    let titles = question["titles"].as_array().filter(|titles| titles.len() <= TITLES).ok_or(BAD)?;
    let prefer: HashSet<Uuid> = if question["prefer"].is_null() { HashSet::new() } else {
        question["prefer"].as_array().ok_or(BAD)?.iter().filter_map(|id| uuid_of(id).ok()).collect()
    };
    let (least, longest) = lengths(question)?;
    // Both are numbers.
    let songs = song_names::Songs::of(&state.db, user, &long(&least.to_string(), &longest.to_string()), prefer).await.map_err(trouble)?;
    let titles: Vec<(String, String)> = titles.iter().map(|one| (one["title"].as_str().unwrap_or_default().to_owned(), one["artist"].as_str().unwrap_or_default().to_owned())).collect();
    let found: Vec<Value> = titles.iter().map(|(title, artist)| songs.find(title, artist).map_or(Value::Null, |song| json!({"id": song.id, "title": song.title, "artist": song.artist}))).collect();
    Ok(json!({"songs": found}))
}

// ----- the mixes Mint kept itself -------------------------------------------------------------------------------

/// The mixes from before Mix was a plugin, `mixes` in `may`, 200 at a time: the next question says `after` the last id.
/// Nothing is changed here, so the release before still finds them.
pub(super) async fn mixes(state: &State, kit: &Kit, question: &Value) -> Answer {
    let after = if question["after"].is_null() { Uuid::nil() } else { uuid_of(&question["after"])? };
    let give = format!("INSERT INTO plugin_members(plugin_id,user_id,alias) SELECT $1,o.owner_id,{} FROM (SELECT DISTINCT owner_id FROM music_mixes) o ON CONFLICT (plugin_id,user_id) DO NOTHING", heard::ALIAS);
    sqlx::query(&give).bind(kit.plugin.id).execute(&state.db).await.map_err(trouble)?;
    let sql = "SELECT jsonb_build_object('id',m.id,'owner',p.alias,'playlist',m.collection_id,'title',m.title,'recipe',m.recipe,'revision',m.revision,'kept',m.kept,'source',m.source,'heard',m.heard,\
        'created',(extract(epoch FROM m.created_at)*1000)::bigint,'updated',(extract(epoch FROM m.updated_at)*1000)::bigint) \
        FROM music_mixes m JOIN plugin_members p ON p.plugin_id=$1 AND p.user_id=m.owner_id WHERE m.id>$2 ORDER BY m.id LIMIT 200";
    let all: Vec<Value> = sqlx::query_scalar(sql).bind(kit.plugin.id).bind(after).fetch_all(&state.db).await.map_err(trouble)?;
    Ok(json!({"mixes": all}))
}
