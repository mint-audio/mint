//! Questions a feature asks Mint, on a socket that only its own program has (`MINT_PLUGIN_HOST`). The socket says who
//! asks, so there is no key. Every question needs a word in `may` (or `needs`) of its `plugin.json`, and whoever installs
//! it reads what that word allows. A member goes by the alias this plugin knows, and their rights count every time.
//!
//! To add a question: give it a name in [`answer`], a word in `mint_sources::feature`, and a line in
//! `docs/feature-plugins.md`.
use super::*;
use axum::{extract::DefaultBodyLimit, Extension};

const SONGS: usize = 1_000;
/// Questions of one plugin at the same time.
const QUESTIONS: usize = 16;

pub(super) type Answer = Result<Value, (StatusCode, &'static str)>;

const FORBIDDEN: (StatusCode, &str) = (StatusCode::FORBIDDEN, "Its plugin.json doesn’t say that it may ask this.");
pub(super) const BAD: (StatusCode, &str) = (StatusCode::BAD_REQUEST, "Mint can’t read this question.");
const NOBODY: (StatusCode, &str) = (StatusCode::NOT_FOUND, "There is no such member, or they turned this off.");

pub(super) fn trouble(_: sqlx::Error) -> (StatusCode, &'static str) { (StatusCode::SERVICE_UNAVAILABLE, "Try again later.") }

/// Listens for as long as Mint runs.
pub(super) async fn run(state: &State, program: &mint_plugin::Plugin) {
    let Some(place) = program.places().host.clone() else { return };
    let router = Router::new().route("/v1/{*question}", axum::routing::post(asked)).layer(DefaultBodyLimit::max(1 << 20))
        .layer(Extension((Arc::<str>::from(program.id.as_str()), Arc::new(Semaphore::new(QUESTIONS))))).with_state(state.clone());
    loop {
        // One that a Mint before left there answers nobody.
        let _ = std::fs::remove_file(&place);
        match tokio::net::UnixListener::bind(&place) {
            Ok(listener) => { let _ = axum::serve(listener, router.clone()).await; }
            Err(error) => eprintln!("plugins: cannot listen at {}: {error}", place.display()),
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}

async fn asked(AxumState(state): AxumState<State>, Extension((id, turns)): Extension<(Arc<str>, Arc<Semaphore>)>, Path(what): Path<String>, Json(question): Json<Value>) -> Response {
    let work = async {
        let _turn = turns.acquire().await.map_err(|_| BAD)?;
        let kit = find(&state, &id).await.map_err(trouble)?.filter(Kit::works).ok_or((StatusCode::FORBIDDEN, "This plugin is off."))?;
        answer(&state, &kit, &what, &question).await
    };
    work.await.map_or_else(|(status, why)| reply(status, json!({"error": why})), |answer| reply(StatusCode::OK, answer))
}

async fn answer(state: &State, kit: &Kit, what: &str, question: &Value) -> Answer {
    let feature = &kit.feature;
    match what {
        // Where a file is, only for those that may read songs.
        "songs" if feature.may_songs || feature.may_library && !question["want"].as_array().is_some_and(|want| want.iter().any(|want| want == "file")) => songs(state, kit, question).await,
        "here" if feature.may_songs => here(state, kit, question).await,
        "space" if feature.may_server => Ok(space(state, kit).await),
        "loved" if feature.may_library => library::loved(state, kit, question).await,
        "library" if feature.may_library => library::library(state, kit, question).await,
        "collection" if feature.may_library => library::collection(state, kit, question).await,
        "like" if feature.may_library => library::like(state, kit, question).await,
        "arrange" if feature.may_library => library::arrange(state, kit, question).await,
        "playlists" if feature.may_library => library::playlists(state, kit, question).await,
        "members" if feature.may_library => library::members(state, kit, question).await,
        "find" if feature.may_library => library::find(state, kit, question).await,
        "save-playlist" if feature.may_save => library::save(state, kit, question).await,
        "mixes" if feature.may_mixes => library::mixes(state, kit, question).await,
        "taste" if feature.may_library => library::taste(state, kit, question).await,
        "new-song" if feature.may_fetch => fetching::new_song(state, kit, question).await,
        "dj-settings" if feature.may_dj => fetching::dj_settings(state).await,
        "taste" | "new-song" | "dj-settings" | "songs" | "here" | "space" | "loved" | "library" | "collection" | "like" | "arrange" | "playlists" | "members" | "find" | "save-playlist" | "mixes" => Err(FORBIDDEN),
        _ => match what.strip_prefix("give/") {
            Some(word) => given(state, kit, word, question).await,
            None => Err((StatusCode::NOT_FOUND, "This Mint doesn’t know that question.")),
        },
    }
}

/// Whoever goes by this alias at this plugin, has it on and may use Mint.
pub(super) async fn member_of(state: &State, kit: &Kit, who: &Value) -> Result<Uuid, (StatusCode, &'static str)> {
    let sql = "SELECT m.user_id FROM plugin_members m JOIN users u ON u.id=m.user_id WHERE m.plugin_id=$1 AND m.alias=$2 AND m.enabled AND u.status='active'";
    sqlx::query_scalar(sql).bind(kit.plugin.id).bind(who.as_str().ok_or(BAD)?).fetch_optional(&state.db).await.map_err(trouble)?.ok_or(NOBODY)
}

pub(super) fn ids(given: &Value) -> Result<Vec<Uuid>, (StatusCode, &'static str)> {
    let all = given.as_array().filter(|all| all.len() <= SONGS).ok_or(BAD)?;
    all.iter().map(|id| id.as_str().and_then(|id| Uuid::parse_str(id).ok()).ok_or(BAD)).collect()
}

pub(super) fn uuid_of(given: &Value) -> Result<Uuid, (StatusCode, &'static str)> { given.as_str().and_then(|id| Uuid::parse_str(id).ok()).ok_or(BAD) }

/// Songs this member can play, in this order. Others are left out. `want` can name `file`, `words` (timed lyrics), `sound`
/// (speed, key and energy, as far as Mint knows them), `art` (whether it has a cover) and `closed`, which also says which songs are here, but not for
/// this member, and which are gone.
async fn songs(state: &State, kit: &Kit, question: &Value) -> Answer {
    let (user, ids) = (member_of(state, kit, &question["who"]).await?, ids(&question["songs"])?);
    let wants = |what: &str| question["want"].as_array().is_some_and(|want| want.iter().any(|want| want == what));
    let mut songs: Vec<Value> = if wants("file") {
        ask::with_files(state, Some(user), &ids).await.map_err(trouble)?
    } else {
        let mut known = ask::known_songs(state, Some(user), &ids).await.map_err(trouble)?;
        ids.iter().filter_map(|id| known.remove(id)).map(|song| json!(song)).collect()
    };
    if wants("words") || wants("sound") || wants("art") {
        let sql = "SELECT t.id,CASE WHEN l.lyrics ~ '\\[[0-9]+:[0-9]' AND length(l.lyrics)<60000 THEN l.lyrics END AS lyrics,(a.result->'tempo'->>'bpm')::float8 AS bpm,a.result->'key'->>'camelot' AS camelot,\
             coalesce((a.result->'attributes'->>'energy')::float8,(a.result->'classification'->>'arousal')::float8) AS energy,\
             (coalesce(t.existing_library_key,'')<>'' OR coalesce(t.artwork_url,'')<>'' OR coalesce(t.youtube_video_id,'')<>'' OR coalesce(t.mb_release_group_id,'')<>'') AS art \
             FROM tracks t LEFT JOIN track_lyrics l ON l.track_id=t.id LEFT JOIN track_analysis a ON a.track_id=t.id AND a.status NOT IN ('failed','cancelled') WHERE t.id=ANY($1)";
        let rows: Vec<(Uuid, Option<String>, Option<f64>, Option<String>, Option<f64>, bool)> = sqlx::query_as(sql).bind(&ids).fetch_all(&state.db).await.map_err(trouble)?;
        let mut more: HashMap<String, _> = rows.into_iter().map(|(id, words, bpm, key, energy, art)| (id.to_string(), (words, bpm, key, energy, art))).collect();
        for song in &mut songs {
            let Some((words, bpm, key, energy, art)) = song["id"].as_str().and_then(|id| more.remove(id)) else { continue };
            if wants("art") { song["art"] = json!(art); }
            if wants("words") { song["words"] = json!(words); }
            if wants("sound") { (song["bpm"], song["camelot"], song["energy"]) = (json!(bpm), json!(key), json!(energy)); }
        }
    }
    let mut answer = json!({"songs": songs});
    if wants("closed") {
        let sql = format!("SELECT t.id,{} FROM tracks t WHERE t.id=ANY($1)", local_track::upload_access("$2"));
        let here: HashMap<Uuid, bool> = sqlx::query_as(&sql).bind(&ids).bind(user).fetch_all(&state.db).await.map_err(trouble)?.into_iter().collect();
        answer["closed"] = json!(ids.iter().filter(|id| here.get(id) == Some(&false)).collect::<Vec<_>>());
        answer["gone"] = json!(ids.iter().filter(|id| !here.contains_key(id)).collect::<Vec<_>>());
    }
    Ok(answer)
}

/// `seconds`: the shortest and the longest song a question is about. One whose length nobody knows counts as 200.
pub(super) fn lengths(question: &Value) -> Result<(i32, i32), (StatusCode, &'static str)> {
    if question["seconds"].is_null() { return Ok((0, i32::MAX)); }
    let Some([least, most]) = question["seconds"].as_array().map(Vec::as_slice) else { return Err(BAD) };
    let whole = |value: &Value| value.as_i64().and_then(|value| i32::try_from(value).ok()).ok_or(BAD);
    Ok((whole(least)?, whole(most)?))
}
pub(super) fn long(least: &str, most: &str) -> String { format!("coalesce(t.duration_sec,200) BETWEEN {least} AND {most}") }

/// Which of these songs, playlists and members are still on the server, so that what was made of the others can go. With
/// `who`, only the songs this member can play.
async fn here(state: &State, kit: &Kit, question: &Value) -> Answer {
    let mut answer = json!({});
    if !question["songs"].is_null() {
        let songs = ids(&question["songs"])?;
        let here: Vec<Uuid> = if question["who"].is_null() {
            sqlx::query_scalar("SELECT id FROM tracks WHERE id=ANY($1)").bind(songs).fetch_all(&state.db).await
        } else {
            let (user, (least, most)) = (member_of(state, kit, &question["who"]).await?, lengths(question)?);
            let sql = format!("SELECT t.id FROM tracks t WHERE t.id=ANY($1) AND {} AND {}", ask::playable("$2"), long("$3", "$4"));
            sqlx::query_scalar(&sql).bind(songs).bind(user).bind(least).bind(most).fetch_all(&state.db).await
        }.map_err(trouble)?;
        answer["songs"] = json!(here);
    }
    if !question["playlists"].is_null() {
        let here: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM music_collections WHERE id=ANY($1)").bind(ids(&question["playlists"])?).fetch_all(&state.db).await.map_err(trouble)?;
        answer["playlists"] = json!(here);
    }
    if let Some(members) = question["members"].as_array() {
        let given: Vec<&str> = members.iter().take(10_000).filter_map(Value::as_str).collect();
        let here: Vec<String> = sqlx::query_scalar("SELECT alias FROM plugin_members WHERE plugin_id=$1 AND alias=ANY($2)").bind(kit.plugin.id).bind(given).fetch_all(&state.db).await.map_err(trouble)?;
        answer["members"] = json!(here);
    }
    Ok(answer)
}

/// The room on the drive where the plugin keeps its files. `full` is when it should stop making more.
async fn space(state: &State, kit: &Kit) -> Value {
    let place = kit.program.places().cache.clone().unwrap_or_else(|| state.music_dir.clone());
    mint_pipeline_index::storage::space(&place).await.map_or_else(|| json!({"full": false}), |space| json!({"free": space.free, "total": space.total, "full": space.full()}))
}

/// Work of another plugin that this one needs. Mint looks up the song for the member, so the other one gets only what this
/// member can play.
async fn given(state: &State, kit: &Kit, word: &str, question: &Value) -> Answer {
    let needs = &kit.feature.needs;
    if needs.is_empty() { return Err(FORBIDDEN); }
    let mut question = question.as_object().map(|given| json!(given)).ok_or(BAD)?;
    if !question["song"].is_null() {
        let user = member_of(state, kit, &question["who"]).await?;
        let id = question["song"].as_str().and_then(|id| Uuid::parse_str(id).ok()).ok_or(BAD)?;
        let song = ask::with_files(state, Some(user), &[id]).await.map_err(trouble)?.pop();
        question["song"] = song.ok_or((StatusCode::NOT_FOUND, "This member can’t play that song."))?;
    }
    // The alias means nothing to the other plugin.
    question["who"] = Value::Null;
    give::give(state, word, Some(needs), question).await.ok_or((StatusCode::FAILED_DEPENDENCY, "The other plugin isn’t answering."))
}
