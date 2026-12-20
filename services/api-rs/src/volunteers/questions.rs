//! Questions to volunteers with plugins of their own (protocol 3): who has this song? Their programs hold a request open
//! and answer at once, so Mint never waits for somebody who can't help. All of it is in memory, and a question never says
//! who asked.
use super::*;
use crate::{plugins::supply, sources::{Heard, Hit}};
use mint_pipeline_index::acquisition::{choose::Highest, offers::Wanted};
use std::{collections::HashMap, sync::{Mutex, MutexGuard, OnceLock}};
use tokio::{sync::{oneshot, Notify}, time::Instant};

/// How long a program's request stays open without a question.
const HELD: Duration = Duration::from_secs(25);
/// Between two of its requests a program still counts as listening.
const LISTENING: Duration = Duration::from_secs(15);
const LONGEST_LATER: u64 = 3600;

struct Open { worker: String, plugin: String, question: Value, until: Instant, told: bool, answer: oneshot::Sender<Vec<Value>>, }

#[derive(Default)]
struct Desk {
    open: HashMap<Uuid, Open>,
    listening: HashMap<String, Ear>,
    closed: bool,
}

/// One program that listens.
struct Ear { /** How many requests it holds open. */ held: usize, last: Instant, bell: Arc<Notify> }

impl Ear { fn hears(&self) -> bool { self.held > 0 || self.last.elapsed() < LISTENING } }

/// A program's open request. It ends with its connection, so one that went away isn't asked for long.
struct Listening(String);

impl Listening {
    fn begin(worker: String) -> (Self, Arc<Notify>) {
        let mut desk = desk();
        desk.listening.retain(|_, ear| ear.hears());
        let ear = desk.listening.entry(worker.clone()).or_insert_with(|| Ear { held: 0, last: Instant::now(), bell: Arc::default() });
        ear.held += 1;
        (Self(worker), ear.bell.clone())
    }
}

impl Drop for Listening {
    fn drop(&mut self) {
        if let Some(ear) = desk().listening.get_mut(&self.0) { (ear.held, ear.last) = (ear.held.saturating_sub(1), Instant::now()); }
    }
}

fn desk() -> MutexGuard<'static, Desk> {
    static DESK: OnceLock<Mutex<Desk>> = OnceLock::new();
    DESK.get_or_init(Mutex::default).lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether any program listens, which costs nothing to find out.
pub(crate) fn anybody() -> bool { desk().listening.values().any(Ear::hears) }

pub(crate) fn listens(worker: &str) -> bool { desk().listening.get(worker).is_some_and(Ear::hears) }

/// Wakes a program's request because there is something for it.
pub(crate) fn ring(worker: &str) {
    if let Some(ear) = desk().listening.get(worker) { ear.bell.notify_one(); }
}

/// Ends the open requests, so that Mint needn't wait for them when it stops.
pub(crate) fn close() {
    let mut desk = desk();
    desk.closed = true;
    desk.listening.values().for_each(|ear| ear.bell.notify_one());
}

/// Takes a question back when nobody wants the answer any more.
struct Asked(Uuid);

impl Drop for Asked { fn drop(&mut self) { desk().open.remove(&self.0); } }

/// Asks one plugin of one volunteer for a song. `item` is the plugin's own id, where that is known. The program is told
/// to answer within `wait`, but may be later.
pub(crate) async fn ask(worker: &str, plugin: &str, item: Option<&str>, wanted: &Wanted, highest: Highest, wait: Duration) -> Heard {
    let (id, (answer, answered)) = (Uuid::new_v4(), oneshot::channel());
    let song = &wanted.song;
    let question = json!({"id": id, "song": {"title": song.title, "artists": song.artists, "album": song.album, "seconds": song.duration_ms.map(|ms| ms / 1000), "isrc": song.isrc},
        "exact": item.map(|item| json!({"plugin": plugin, "item": item})).into_iter().collect::<Vec<_>>(), "plugins": [plugin]});
    let _asked = Asked(id);
    desk().open.insert(id, Open { worker: worker.to_owned(), plugin: plugin.to_owned(), question, until: Instant::now() + wait, told: false, answer });
    ring(worker);
    match answered.await {
        Ok(said) => hear(wanted, item, highest, &said),
        Err(_) => Heard::Failed,
    }
}

/// The best of what a volunteer's plugin said. It counts like any source's answer, also when the song was asked for by its
/// id: plugins from different makers can have the same id, so what it has must also be called like the song.
fn hear(wanted: &Wanted, exact: Option<&str>, highest: Highest, said: &[Value]) -> Heard {
    let offers: Vec<Value> = said.iter().filter_map(|said| said["offer"].as_object().map(|_| said["offer"].clone())).collect();
    if let Some((item, single)) = supply::best(wanted, supply::read_offers(&offers), highest, exact) {
        return Heard::Yes(Hit { item: item.id, seconds: item.duration.unwrap_or_default(), quality: item.quality.unwrap_or_default(), single });
    }
    match said.iter().find_map(|said| said["later"].as_u64()) {
        Some(seconds) => Heard::Later(Duration::from_secs(seconds.clamp(30, LONGEST_LATER))),
        None => Heard::No,
    }
}

/// Questions and work for a program, as soon as there are any.
pub(crate) async fn wait(AxumState(state): AxumState<State>, headers: HeaderMap, request: Request) -> Response {
    let who = match agent(&state, &headers).await { Ok(who) => who, Err(response) => return response };
    if let Err(response) = json_body(request, 4096).await { return response; }
    let (worker, until) = (who.id.to_string(), Instant::now() + HELD);
    let at_once = sqlx::query_scalar::<_, Option<Value>>("SELECT capabilities FROM workers WHERE id=$1").bind(who.id).fetch_one(&state.db).await.ok().flatten().map_or(1, |capable| at_once(&capable));
    let (_listening, bell) = Listening::begin(worker.clone());
    loop {
        let (questions, closed) = {
            let mut desk = desk();
            let now = Instant::now();
            let questions: Vec<Value> = desk.open.values_mut().filter(|open| open.worker == worker && !open.told && open.until > now).map(|open| {
                open.told = true;
                let mut question = open.question.clone();
                question["expiresInMs"] = json!((open.until - now).as_millis() as u64);
                question
            }).collect();
            (questions, desk.closed)
        };
        // Only as many as it may claim at once, or it would ask again without end.
        let job = sqlx::query_scalar::<_, bool>("SELECT count(*) FILTER (WHERE status='open')>0 AND count(*) FILTER (WHERE status='claimed')<$2 FROM volunteer_tasks WHERE worker_id=$1 AND plugin IS NOT NULL AND status IN ('open','claimed')").bind(who.id).bind(at_once).fetch_one(&state.db).await.unwrap_or(false);
        if closed || job || !questions.is_empty() || Instant::now() >= until { return Json(json!({"questions": questions, "job": job})).into_response(); }
        let _ = tokio::time::timeout_at(until, bell.notified()).await;
    }
}

/// What a program found. It may answer for each of its plugins on its own.
pub(crate) async fn answers(AxumState(state): AxumState<State>, headers: HeaderMap, request: Request) -> Response {
    let who = match agent(&state, &headers).await { Ok(who) => who, Err(response) => return response };
    let body = match json_body(request, 64 * 1024).await { Ok(body) => body, Err(response) => return response };
    let Some(id) = body["id"].as_str().and_then(|id| Uuid::parse_str(id).ok()) else { return coded(StatusCode::BAD_REQUEST, "id required", "bad-request") };
    let rows = |name: &str| body[name].as_array().cloned().unwrap_or_default();
    let mut desk = desk();
    if let Some(open) = desk.open.get(&id).filter(|open| open.worker == who.id.to_string()) {
        let mine = |row: &Value| row["plugin"] == open.plugin.as_str();
        let mut said: Vec<Value> = rows("offers").into_iter().filter(mine).take(5).map(|offer| json!({"offer": offer})).collect();
        said.extend(rows("later").into_iter().filter(mine).take(1).map(|row| json!({"later": row["seconds"].as_u64().unwrap_or(600)})));
        let missing = rows("missing").iter().any(|plugin| *plugin == open.plugin.as_str());
        if missing || !said.is_empty() {
            if let Some(open) = desk.open.remove(&id) { let _ = open.answer.send(said); }
        }
    }
    StatusCode::NO_CONTENT.into_response()
}

/// The plugins that a program says it has, without anything odd.
pub(super) fn plugins(body: &Value) -> Value {
    let known = |plugin: &Value| {
        let id = plugin["id"].as_str().filter(|id| (1..=100).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)))?;
        Some(json!({"id": id, "name": text(plugin, "name", 60).unwrap_or_else(|| id.to_owned()), "version": text(plugin, "version", 40), "ready": plugin["ready"] == true, "trouble": text(plugin, "trouble", 300),
            "commercial": plugin["commercial"] == true}))
    };
    json!(body["plugins"].as_array().into_iter().flatten().take(50).filter_map(known).collect::<Vec<_>>())
}

#[cfg(test)]
mod tests {
    use super::*;
    use mint_pipeline_index::acquisition::import_resolution::ImportMetadata;

    #[test]
    fn an_answer_counts_like_any_sources() {
        let song = ImportMetadata { title: "Night Bus".into(), artists: vec!["Paper Lanterns".into()], album: None, duration_ms: Some(200_000), isrc: None };
        let wanted = Wanted { track: String::new(), source: "program:rare".into(), item: "x1".into(), quality: Default::default(), explicit: None, song };
        let says = |item: &str, title: Option<&str>, seconds: i32| json!({"offer": {"plugin": "rare", "item": item, "title": title, "artist": title.map(|_| "Paper Lanterns"), "seconds": title.map(|_| seconds), "quality": {"codec": "opus", "lossless": false}}});
        let heard = |said: &[Value], exact| match hear(&wanted, exact, Highest::Cd, said) { Heard::Yes(hit) => Some(hit.item), _ => None };
        assert_eq!(heard(&[says("a", Some("Night Bus (Live)"), 200), says("b", Some("Night Bus"), 201)], None).as_deref(), Some("b"));
        assert_eq!(heard(&[says("b", Some("Night Bus"), 240)], None), None);
        // The very song that was asked for has to be called like it too.
        assert_eq!(heard(&[says("x1", Some("Night Bus"), 200)], Some("x1")).as_deref(), Some("x1"));
        assert_eq!(heard(&[says("x1", None, 0)], Some("x1")), None);
        assert_eq!(heard(&[says("x1", None, 0)], None), None);
        assert_eq!(heard(&[says("x1", Some("Day Bus"), 200)], Some("x1")), None);
        // A clean song: only the very upload, or one with the recording's number, may stand in.
        let clean = Wanted { explicit: Some(false), ..wanted.clone() };
        assert_eq!(match hear(&clean, Some("x1"), Highest::Cd, &[says("x1", Some("Night Bus"), 200)]) { Heard::Yes(hit) => Some(hit.item), _ => None }.as_deref(), Some("x1"));
        // Another that doesn't say whether it is explicit is the song only if there is no explicit version.
        assert!(matches!(hear(&clean, None, Highest::Cd, &[says("b", Some("Night Bus"), 200)]), Heard::Yes(hit) if hit.single));
        let mut explicit = says("b", Some("Night Bus"), 200);
        explicit["offer"]["explicit"] = json!(true);
        assert!(hear(&clean, None, Highest::Cd, &[explicit]) == Heard::No);
        // Volunteers' programs said `false` for "not said" too.
        let mut unsaid = says("b", Some("Night Bus"), 200);
        unsaid["offer"]["explicit"] = json!(false);
        assert!(matches!(hear(&clean, None, Highest::Cd, &[unsaid]), Heard::Yes(hit) if hit.single));
        // Of several copies the best within the limit.
        let copy = |item: &str, lossless: bool, depth: u32| { let mut said = says(item, Some("Night Bus"), 200); said["offer"]["quality"] = json!({"codec": if lossless { "flac" } else { "mp3" }, "lossless": lossless, "bitDepth": depth, "bitrate": 320}); said };
        assert_eq!(heard(&[copy("mp3", false, 0), copy("cd", true, 16), copy("studio", true, 24)], None).as_deref(), Some("cd"));
        assert!(hear(&wanted, None, Highest::Cd, &[json!({"later": 5})]) == Heard::Later(Duration::from_secs(30)));
    }

    #[test]
    fn only_tidy_plugins_are_written_down() {
        let kept = plugins(&json!({"plugins": [{"id": "a-b", "name": "A\nB", "version": "1", "ready": true, "trouble": null, "commercial": "yes"}, {"id": "a b", "ready": true}, 5]}));
        assert_eq!(kept.as_array().map(Vec::len), Some(1));
        assert_eq!((&kept[0]["id"], &kept[0]["ready"], &kept[0]["trouble"], &kept[0]["commercial"]), (&json!("a-b"), &json!(true), &Value::Null, &json!(false)));
    }
}
