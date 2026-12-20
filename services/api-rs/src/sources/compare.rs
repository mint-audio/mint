//! "Compare sources": asks all sources for a few songs and fetches the beginning of each, to see how they do. One at a
//! time and not all the time; nothing is kept, and volunteers are only asked, because they can't send a part of a song.
use super::*;
use std::sync::{Mutex, MutexGuard, OnceLock};
use tokio::{task::AbortHandle, time::Instant};

const MOST_SONGS: usize = 5;
const PART: u64 = 2 << 20;
const REST: Duration = Duration::from_secs(600);
const LOOK: Duration = Duration::from_secs(10);
const LONGEST: Duration = Duration::from_secs(30);

#[derive(Default)]
struct Running { state: Option<&'static str>, total: usize, songs: Vec<Value>, begun: Option<Instant>, work: Option<AbortHandle> }

fn running() -> MutexGuard<'static, Running> {
    static RUNNING: OnceLock<Mutex<Running>> = OnceLock::new();
    RUNNING.get_or_init(Mutex::default).lock().unwrap_or_else(|e| e.into_inner())
}

pub(super) fn shown() -> Value {
    let now = running();
    json!({"state": now.state.unwrap_or("none"), "done": now.songs.len(), "total": now.total, "songs": now.songs})
}

pub(super) fn stop() {
    let mut now = running();
    if now.state == Some("running") {
        now.state = Some("stopped");
        if let Some(work) = now.work.take() { work.abort(); }
    }
}

/// Starts with these songs, or with a few new ones. The text says why not.
pub(super) async fn start(state: &State, chosen: Vec<Uuid>) -> Result<(), &'static str> {
    const DOWN: &str = "Mint’s database didn’t answer. Try again.";
    let songs: Vec<(Uuid, String, String)> = sqlx::query_as(
        "SELECT id,title,artist FROM tracks WHERE CASE WHEN cardinality($1::uuid[])>0 THEN id=ANY($1) ELSE stage='ready' END AND existing_file_path IS NULL AND remote_at IS NULL \
         AND (source='cobalt' AND youtube_video_id IS NOT NULL OR catalog_song_key LIKE 'plugin:%') ORDER BY created_at DESC LIMIT $2",
    ).bind(&chosen).bind(if chosen.is_empty() { 3 } else { MOST_SONGS as i64 }).fetch_all(&state.db).await.map_err(|_| DOWN)?;
    if songs.is_empty() { return Err("Mint has no songs from sources to compare with yet."); }
    let mut now = running();
    if now.state == Some("running") { return Err("Mint is already comparing sources."); }
    if now.begun.is_some_and(|begun| begun.elapsed() < REST) { return Err("Sources were compared a few minutes ago. Wait a little before the next time."); }
    let (state, total) = (state.clone(), songs.len());
    let work = tokio::spawn(async move {
        for (id, title, artist) in songs {
            let (reason, offers) = song(&state, id).await;
            running().songs.push(json!({"trackId": id, "title": title, "artist": artist, "reason": reason, "offers": offers}));
        }
        running().state = Some("done");
    });
    *now = Running { state: Some("running"), total, songs: Vec::new(), begun: Some(Instant::now()), work: Some(work.abort_handle()) };
    Ok(())
}

#[cfg(test)]
pub(super) fn forget() { *running() = Running::default(); }

/// What all sources have for one song, which one Mint would take, and how quickly its beginning came.
async fn song(state: &State, track: Uuid) -> (Option<String>, Vec<Value>) {
    let (Some(wanted), Ok(setup)) = (later::wanted(state, track).await, Setup::read(&state.db).await) else { return (None, Vec::new()) };
    let sources = ask::who(state, &wanted, &setup, true).await;
    let asked = ask::gather(state, &wanted, sources.clone(), LOOK).await;
    let pasts = pasts(&state.db).await;
    let (mut offers, mut answers) = heard(&wanted, &pasts, asked);
    let mut speeds = vec![None; answers.len()];
    for at in 0..offers.len() {
        let Some(source) = sources.iter().find(|source| source.key == offers[at].source && source.worker() == offers[at].volunteer.as_deref()) else { continue };
        match part(state, source, &offers[at].item).await {
            None => {}
            Some(Err(())) => answers[at].answer = "failed",
            Some(Ok((start, speed))) => {
                // As it was just now, with the time that the whole file would take.
                let sums = Sums { tried: 1, start_ms: (start.as_millis() as i64).max(1), fetch_ms: 1_000_000, bytes: (speed * 1000.0) as i64, ..Sums::default() };
                let quality = &offers[at].quality;
                offers[at].past.start_ms = if quality.bytes.is_some() || quality.bitrate.is_some() { sums.past(quality, offers[at].seconds).start_ms } else { Some(start.as_millis() as u32) };
                (answers[at].start_ms, speeds[at]) = (offers[at].past.start_ms, Some(speed.round()));
            }
        }
    }
    let working: Vec<usize> = (0..offers.len()).filter(|at| answers[*at].answer == "yes").collect();
    let choice = choose::choose(&working.iter().map(|at| offers[*at].clone()).collect::<Vec<_>>(), &setup.rules(None, None));
    let taken = choice.as_ref().and_then(|choice| working.get(*choice.order.first()?).copied());
    let views = answers.iter().enumerate().map(|(at, answer)| {
        let mut view = views::offer(&view(answer, taken == Some(at)), true);
        view["speed"] = json!(speeds[at]);
        view
    }).collect();
    (choice.map(|choice| choice.reason), views)
}

/// The time until the first byte and the bytes a second after it. None for volunteers.
async fn part(state: &State, source: &Source, item: &str) -> Option<Result<(Duration, f64), ()>> {
    let folder = state.acquired_dir.as_deref()?;
    let seen = Arc::new(Mutex::new((None::<Instant>, None::<Instant>, 0u64, 0u64)));
    let full = Arc::new(tokio::sync::Notify::new());
    let (marks, enough, begun) = (seen.clone(), full.clone(), Instant::now());
    let told: ProgressFn = Arc::new(move |now: Progress| {
        let mut marks = marks.lock().unwrap_or_else(|e| e.into_inner());
        if marks.0.is_none() { (marks.0, marks.2) = (Some(Instant::now()), now.downloaded); }
        (marks.1, marks.3) = (Some(Instant::now()), now.downloaded);
        if now.downloaded >= PART { enough.notify_one(); }
    });
    let work = async {
        match &source.who {
            Who::Plugin(plugin) => plugin.file(item, folder, Some(PART), &told).await.is_ok(),
            Who::Downloader(downloader) => tokio::select! {
                got = pull(downloader, item, folder, told.clone()) => got.is_ok(),
                _ = full.notified() => true,
            },
            Who::Volunteer { .. } => true,
        }
    };
    if source.worker().is_some() { return None; }
    let done = timeout(LONGEST, work).await;
    let marks = seen.lock().unwrap_or_else(|e| e.into_inner());
    let (Some(first), Some(last), false) = (marks.0, marks.1, done == Ok(false)) else { return Some(Err(())) };
    let (took, bytes) = ((last - first).as_secs_f64(), marks.3.saturating_sub(marks.2));
    // All of it at once says little about the speed; then the whole time counts.
    let speed = if took > 0.0 && bytes > 0 { bytes as f64 / took } else { marks.3 as f64 / (last - begun).as_secs_f64().max(0.001) };
    Some(Ok((first - begun, speed)))
}
