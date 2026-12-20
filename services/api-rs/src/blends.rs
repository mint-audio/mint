//! Browser-cookie Blends: shared taste playlists built from the merged listening habits of 2-10 members.
//!
//! A Blend is created pending, becomes active when a second member joins through its invite code
//! and is rebuilt at most daily. The track mix is computed by the pure functions below; the rest of
//! the module is cookie-session HTTP and Postgres plumbing.
use super::{music_state_routes as routes, *};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{PgConnection, Row};
use std::collections::{HashMap, HashSet, VecDeque};

#[cfg(test)]
#[path = "blends_tests.rs"]
mod tests;

const MAX_MEMBERS: i64 = 10;
const MAX_NAME_CHARS: usize = 60;
const REFRESH_SECS: i64 = 24 * 60 * 60;
const CODE_LEN: usize = 8;
const CODE_ALPHABET: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
const HISTORY_ROWS: i64 = 5000;
const BLEND_COLUMNS: &str = "b.id, b.creator_id, b.name, b.code, b.status, b.match_percent, \
     b.shared_artists::text AS shared_artists, b.member_taste::text AS member_taste, b.refreshed_at, b.updated_at";

// Mix shape: shares of the playlist; the unique share is whatever the two others leave over.
const TARGET_TRACKS: usize = 50;
const BOTH_SHARE: f64 = 0.50;
const DISCOVERY_SHARE: f64 = 0.15;
const ARTIST_CAP: usize = 3;
const MIN_PRESENT: f64 = 0.02;
const ARTIST_PRESENT: f64 = 0.05;
const ADJACENT_WEIGHT: f64 = 0.3;
const SHARED_LIMIT: usize = 6;
const DISCOVERY_ARTISTS: usize = 12;
const DISCOVERY_POOL: i64 = 300;

pub(super) fn routes() -> Router<State> {
    use axum::routing::post;
    Router::new()
        .route("/api/blends", post(create).get(list))
        .route("/api/blends/join", post(join))
        .route("/api/blends/preview/{code}", get(preview))
        .route("/api/blends/{id}", get(read))
        .route("/api/blends/{id}/refresh", post(refresh))
        .route("/api/blends/{id}/leave", post(leave))
        .route("/api/blends/{id}/rename", post(rename))
        .route("/api/blends/{id}/code", post(rotate_code))
        .layer(middleware::from_fn(private_transport))
}

async fn private_transport(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    response.headers_mut().insert(
        header::VARY,
        HeaderValue::from_static("Cookie, Authorization, Origin"),
    );
    response
}

// ---- Pure taste model -----------------------------------------------------

/// One member's history with one track, as aggregated by the database.
#[derive(Clone, Debug)]
struct Stat {
    member: usize,
    track: Uuid,
    artist_key: String,
    artist: String,
    plays: f64,
    completes: f64,
    skips: f64,
    /// Sum of `exp(-age_days / 30)` over the plays, so recent listening counts most.
    recency: f64,
    liked: bool,
    playable: bool,
}

/// A library track nobody in the Blend has listened to.
#[derive(Clone, Debug)]
struct Unheard {
    track: Uuid,
    artist_key: String,
}

fn track_affinity(s: &Stat) -> f64 {
    let completion = if s.plays > 0.0 { s.completes / s.plays } else { 0.5 };
    let skip = if s.plays > 0.0 { (s.skips / s.plays).min(1.0) } else { 0.0 };
    let base = (1.0 + s.plays).ln() * 0.5 + s.recency + if s.liked { 2.0 } else { 0.0 };
    (base * (0.6 + 0.8 * completion) * (1.0 - 0.7 * skip)).max(0.0)
}

/// Each member's affinities, scaled by their own maximum so heavy listeners do not dominate.
#[derive(Debug)]
struct Taste {
    members: usize,
    track: Vec<HashMap<Uuid, f64>>,
    artist: Vec<HashMap<String, f64>>,
    info: HashMap<Uuid, (String, bool)>,
    names: HashMap<String, String>,
    representative: HashMap<String, (Uuid, f64)>,
}

fn normalize<K: Clone + Eq + std::hash::Hash>(raw: HashMap<K, f64>) -> HashMap<K, f64> {
    let max = raw.values().copied().fold(0.0, f64::max);
    if max <= 0.0 {
        return HashMap::new();
    }
    raw.into_iter()
        .filter(|(_, v)| *v > 0.0)
        .map(|(k, v)| (k, v / max))
        .collect()
}

impl Taste {
    fn build(stats: &[Stat], members: usize) -> Taste {
        let mut track = vec![HashMap::<Uuid, f64>::new(); members];
        let mut artist = vec![HashMap::<String, f64>::new(); members];
        let mut info = HashMap::new();
        let mut names = HashMap::<String, String>::new();
        for s in stats.iter().filter(|s| s.member < members) {
            let a = track_affinity(s);
            *track[s.member].entry(s.track).or_default() += a;
            *artist[s.member].entry(s.artist_key.clone()).or_default() += a;
            info.insert(s.track, (s.artist_key.clone(), s.playable));
            names
                .entry(s.artist_key.clone())
                .and_modify(|n| {
                    if s.artist < *n {
                        n.clone_from(&s.artist);
                    }
                })
                .or_insert_with(|| s.artist.clone());
        }
        let track: Vec<_> = track.into_iter().map(normalize).collect();
        let artist: Vec<_> = artist.into_iter().map(normalize).collect();
        let mut representative = HashMap::<String, (Uuid, f64)>::new();
        for (id, (key, playable)) in &info {
            if !*playable {
                continue;
            }
            let weight: f64 = track.iter().map(|m| m.get(id).copied().unwrap_or(0.0)).sum();
            let better = representative
                .get(key)
                .is_none_or(|(best, w)| weight > *w || (weight == *w && id < best));
            if better {
                representative.insert(key.clone(), (*id, weight));
            }
        }
        Taste { members, track, artist, info, names, representative }
    }

    /// Artists at least two members listen to, strongest overlap first.
    fn shared_artists(&self) -> Vec<(String, Vec<usize>)> {
        let keys: HashSet<&String> = self.artist.iter().flat_map(|m| m.keys()).collect();
        let mut scored: Vec<(f64, String, Vec<usize>)> = keys
            .into_iter()
            .filter_map(|key| {
                let present: Vec<(usize, f64)> = (0..self.members)
                    .filter_map(|m| {
                        self.artist[m]
                            .get(key)
                            .copied()
                            .filter(|v| *v >= ARTIST_PRESENT)
                            .map(|v| (m, v))
                    })
                    .collect();
                if present.len() < 2 {
                    return None;
                }
                let geometric = present.iter().map(|(_, v)| v.ln()).sum::<f64>() / present.len() as f64;
                let score = geometric.exp() * present.len() as f64;
                Some((score, key.clone(), present.into_iter().map(|(m, _)| m).collect()))
            })
            .collect();
        scored.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        scored.into_iter().map(|(_, k, m)| (k, m)).collect()
    }

    fn top_artists(&self, member: usize, limit: usize) -> Vec<String> {
        let mut ranked: Vec<(&String, f64)> = self.artist[member].iter().map(|(k, v)| (k, *v)).collect();
        ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(b.0)));
        ranked
            .into_iter()
            .take(limit)
            .map(|(k, _)| self.names.get(k).cloned().unwrap_or_else(|| k.clone()))
            .collect()
    }

    fn display(&self, key: &str) -> String {
        self.names.get(key).cloned().unwrap_or_else(|| key.to_owned())
    }
}

/// Cosine similarity of two artist vectors whose weights are square-rooted, which keeps one
/// obsession from deciding the whole match.
fn cosine(a: &HashMap<String, f64>, b: &HashMap<String, f64>) -> f64 {
    let dot: f64 = a
        .iter()
        .filter_map(|(k, x)| b.get(k).map(|y| (x * y).sqrt()))
        .sum();
    let norm = |m: &HashMap<String, f64>| m.values().sum::<f64>().sqrt();
    let (na, nb) = (norm(a), norm(b));
    if na == 0.0 || nb == 0.0 {
        0.0
    } else {
        (dot / (na * nb)).clamp(0.0, 1.0)
    }
}

/// Average pairwise artist overlap mapped to 0..=100; square-rooted because real listeners
/// rarely overlap on more than a fraction of their artists.
fn match_percent(taste: &Taste) -> Option<u8> {
    if taste.members < 2 {
        return None;
    }
    let (mut sum, mut pairs) = (0.0, 0.0);
    for i in 0..taste.members {
        for j in i + 1..taste.members {
            sum += cosine(&taste.artist[i], &taste.artist[j]);
            pairs += 1.0;
        }
    }
    Some((100.0 * (sum / pairs).sqrt()).round().clamp(0.0, 100.0) as u8)
}

fn match_label(percent: u8) -> &'static str {
    match percent {
        90..=100 => "Soulmates",
        70..=89 => "In sync",
        50..=69 => "Common ground",
        25..=49 => "Opposites attract",
        _ => "Fresh territory",
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    Both,
    Member,
    Discovery,
}

impl Source {
    fn as_str(self) -> &'static str {
        match self {
            Source::Both => "both",
            Source::Member => "member",
            Source::Discovery => "discovery",
        }
    }
}

#[derive(Clone, Debug)]
struct Pick {
    track: Uuid,
    artist_key: String,
    source: Source,
    members: Vec<usize>,
}

struct Cand {
    pick: Pick,
    score: f64,
}

fn seed_for(blend: Uuid, day: i64) -> u64 {
    let mut hasher = Sha256::new();
    hasher.update(blend.as_bytes());
    hasher.update(day.to_be_bytes());
    u64::from_be_bytes(hasher.finalize()[..8].try_into().unwrap_or([0; 8]))
}

/// A stable pseudo-random value in `0..1` for this seed and track.
fn jitter(seed: u64, track: Uuid) -> f64 {
    let mut hasher = Sha256::new();
    hasher.update(seed.to_be_bytes());
    hasher.update(track.as_bytes());
    let n = u64::from_be_bytes(hasher.finalize()[..8].try_into().unwrap_or([0; 8]));
    (n >> 11) as f64 / (1u64 << 53) as f64
}

fn sort_pool(mut pool: Vec<Cand>) -> VecDeque<Cand> {
    pool.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.pick.track.cmp(&b.pick.track))
    });
    pool.into()
}

fn take(pool: &mut VecDeque<Cand>, counts: &mut HashMap<String, usize>) -> Option<Pick> {
    while let Some(c) = pool.pop_front() {
        let used = counts.entry(c.pick.artist_key.clone()).or_default();
        if *used < ARTIST_CAP {
            *used += 1;
            return Some(c.pick);
        }
    }
    None
}

/// Chooses the playlist: tracks several members love, an even share of each member's own
/// favorites and unheard library tracks by artists they share.
fn select(taste: &Taste, unheard: &[Unheard], seed: u64, target: usize) -> Vec<Pick> {
    let n = taste.members;
    if n == 0 {
        return Vec::new();
    }
    let wobble = |track: Uuid| 0.85 + 0.3 * jitter(seed, track);
    let mut both = Vec::new();
    let mut single: Vec<Vec<Cand>> = (0..n).map(|_| Vec::new()).collect();
    for (track, (artist, playable)) in &taste.info {
        if !playable {
            continue;
        }
        let present: Vec<(usize, f64)> = (0..n)
            .filter_map(|m| {
                taste.track[m]
                    .get(track)
                    .copied()
                    .filter(|v| *v >= MIN_PRESENT)
                    .map(|v| (m, v))
            })
            .collect();
        match present.as_slice() {
            [] => {}
            [(m, v)] => {
                let adjacent = (0..n)
                    .filter(|o| o != m)
                    .filter_map(|o| taste.artist[o].get(artist).copied())
                    .fold(0.0, f64::max);
                single[*m].push(Cand {
                    pick: Pick { track: *track, artist_key: artist.clone(), source: Source::Member, members: vec![*m] },
                    score: (v + ADJACENT_WEIGHT * adjacent) * wobble(*track),
                });
            }
            _ => both.push(Cand {
                pick: Pick {
                    track: *track,
                    artist_key: artist.clone(),
                    source: Source::Both,
                    members: present.iter().map(|(m, _)| *m).collect(),
                },
                score: present.iter().map(|(_, v)| v).sum::<f64>() * wobble(*track),
            }),
        }
    }
    let mut discovery = Vec::new();
    let mut seen = HashSet::new();
    for u in unheard {
        if taste.info.contains_key(&u.track) || !seen.insert(u.track) {
            continue;
        }
        let present: Vec<(usize, f64)> = (0..n)
            .filter_map(|m| {
                taste.artist[m]
                    .get(&u.artist_key)
                    .copied()
                    .filter(|v| *v >= ARTIST_PRESENT)
                    .map(|v| (m, v))
            })
            .collect();
        if present.len() < 2 {
            continue;
        }
        discovery.push(Cand {
            pick: Pick {
                track: u.track,
                artist_key: u.artist_key.clone(),
                source: Source::Discovery,
                members: present.iter().map(|(m, _)| *m).collect(),
            },
            score: present.iter().map(|(_, v)| v).sum::<f64>() / present.len() as f64 * wobble(u.track),
        });
    }
    let mut both = sort_pool(both);
    // One discovery per artist is taken ahead of the shared favorites so they never crowd it out
    // of the per-artist cap; the remainder only fills leftover slots.
    let mut discovery_rest = VecDeque::new();
    let mut discovery = {
        let mut firsts = VecDeque::new();
        let mut artists = HashSet::new();
        for c in sort_pool(discovery) {
            if artists.insert(c.pick.artist_key.clone()) {
                firsts.push_back(c);
            } else {
                discovery_rest.push_back(c);
            }
        }
        firsts
    };
    let mut single: Vec<VecDeque<Cand>> = single.into_iter().map(sort_pool).collect();

    let mut counts = HashMap::new();
    let mut chosen: Vec<Pick> = Vec::new();
    let both_quota = (target as f64 * BOTH_SHARE).round() as usize;
    let discovery_quota = (target as f64 * DISCOVERY_SHARE).round() as usize;
    let mut added = 0;
    while added < discovery_quota {
        match take(&mut discovery, &mut counts) {
            Some(p) => {
                chosen.push(p);
                added += 1;
            }
            None => break,
        }
    }
    while chosen.len() < added + both_quota {
        match take(&mut both, &mut counts) {
            Some(p) => chosen.push(p),
            None => break,
        }
    }
    // Round-robin keeps each member's unique share within one track of the others; a member who
    // runs out simply stops contributing and the rest continue.
    let start = (seed % n as u64) as usize;
    'unique: loop {
        let mut progress = false;
        for i in 0..n {
            if chosen.len() >= target {
                break 'unique;
            }
            if let Some(p) = take(&mut single[(start + i) % n], &mut counts) {
                chosen.push(p);
                progress = true;
            }
        }
        if !progress {
            break;
        }
    }
    while chosen.len() < target {
        match take(&mut both, &mut counts)
            .or_else(|| take(&mut discovery, &mut counts))
            .or_else(|| take(&mut discovery_rest, &mut counts))
        {
            Some(p) => chosen.push(p),
            None => break,
        }
    }
    interleave(chosen, n, seed)
}

/// Spreads the lanes (both, each member, discovery) evenly through the list and avoids
/// back-to-back tracks by one artist whenever another choice exists.
fn interleave(picks: Vec<Pick>, members: usize, seed: u64) -> Vec<Pick> {
    let lanes = members + 2;
    let mut queues: Vec<VecDeque<Pick>> = (0..lanes).map(|_| VecDeque::new()).collect();
    for p in picks {
        let lane = match p.source {
            Source::Both => 0,
            Source::Member => 1 + p.members.first().copied().unwrap_or(0).min(members.saturating_sub(1)),
            Source::Discovery => lanes - 1,
        };
        queues[lane].push_back(p);
    }
    let totals: Vec<usize> = queues.iter().map(VecDeque::len).collect();
    let mut placed = vec![0usize; lanes];
    let rotate = (seed >> 8) as usize % lanes;
    let mut out: Vec<Pick> = Vec::with_capacity(totals.iter().sum());
    loop {
        let next = (0..lanes)
            .filter(|l| !queues[*l].is_empty())
            .min_by(|a, b| {
                let fa = (placed[*a] + 1) as f64 / totals[*a] as f64;
                let fb = (placed[*b] + 1) as f64 / totals[*b] as f64;
                fa.total_cmp(&fb)
                    .then_with(|| ((a + rotate) % lanes).cmp(&((b + rotate) % lanes)))
            });
        let Some(lane) = next else { break };
        let last = out.last().map(|p| p.artist_key.as_str());
        let index = queues[lane]
            .iter()
            .position(|p| Some(p.artist_key.as_str()) != last)
            .unwrap_or(0);
        if let Some(p) = queues[lane].remove(index) {
            placed[lane] += 1;
            out.push(p);
        }
    }
    out
}

// ---- Names and codes ------------------------------------------------------

/// A random invite code; playlist share links use it too.
pub(super) fn new_code(length: usize) -> String {
    let mut bytes = vec![0u8; length];
    OsRng.fill_bytes(&mut bytes);
    bytes
        .iter()
        .map(|b| CODE_ALPHABET[(*b & 31) as usize] as char)
        .collect()
}

fn normalize_code(input: &str) -> Option<String> {
    let code: String = input
        .trim()
        .chars()
        .filter(|c| *c != '-' && !c.is_whitespace())
        .map(|c| c.to_ascii_uppercase())
        .collect();
    (code.len() == CODE_LEN && code.bytes().all(|b| CODE_ALPHABET.contains(&b))).then_some(code)
}

fn clean_name(input: &str) -> Option<String> {
    let name = input.trim();
    (!name.is_empty()
        && name.chars().count() <= MAX_NAME_CHARS
        && !name.chars().any(char::is_control))
    .then(|| name.to_owned())
}

fn default_name(user_name: &str) -> String {
    let first = user_name.split_whitespace().next().unwrap_or("Your");
    let first: String = first.chars().filter(|c| !c.is_control()).take(40).collect();
    format!("{first}'s Blend")
}

fn is_stale(refreshed: Option<DateTime<Utc>>, now: DateTime<Utc>) -> bool {
    refreshed.is_none_or(|at| now - at >= chrono::Duration::seconds(REFRESH_SECS))
}

fn day_number(now: DateTime<Utc>) -> i64 {
    now.timestamp().div_euclid(86_400)
}

// ---- Errors and plumbing --------------------------------------------------

enum BlendErr {
    Invalid,
    Forbidden,
    NotFound,
    Full,
    Unavailable,
}

impl From<sqlx::Error> for BlendErr {
    fn from(_: sqlx::Error) -> Self {
        BlendErr::Unavailable
    }
}

impl BlendErr {
    fn response(self) -> Response {
        match self {
            BlendErr::Invalid => error(StatusCode::BAD_REQUEST, "Invalid Blend request."),
            BlendErr::Forbidden => error(StatusCode::FORBIDDEN, "Only the Blend creator can do that."),
            BlendErr::NotFound => error(StatusCode::NOT_FOUND, "Blend not found."),
            BlendErr::Full => error(StatusCode::CONFLICT, "This Blend is full."),
            BlendErr::Unavailable => unavailable(),
        }
    }
}

type Res<T> = Result<T, BlendErr>;

macro_rules! try_response {
    ($e:expr) => {
        match $e {
            Ok(value) => value,
            Err(response) => return response,
        }
    };
}

async fn auth(
    state: &State,
    headers: &HeaderMap,
    method: &Method,
    rate: Option<(&str, i64)>,
) -> Result<PlaybackSession, Response> {
    let session = routes::browser_authorize(state, headers, method).await?;
    if let Some((name, max)) = rate {
        match limit(state, &format!("{name}:{}", session.user_id), max, 60).await {
            Ok(true) => {}
            Ok(false) => {
                let mut response = error(
                    StatusCode::TOO_MANY_REQUESTS,
                    "Too many Blend requests. Wait a moment and try again.",
                );
                response
                    .headers_mut()
                    .insert(header::RETRY_AFTER, HeaderValue::from_static("60"));
                return Err(response);
            }
            Err(()) => return Err(unavailable()),
        }
    }
    Ok(session)
}

fn parse_id(id: &str) -> Result<Uuid, Response> {
    routes::uuid(id).ok_or_else(|| BlendErr::Invalid.response())
}

fn no_query(request: &Request) -> Result<(), Response> {
    if request.uri().query().is_some() {
        return Err(BlendErr::Invalid.response());
    }
    Ok(())
}

async fn drain(state: &State, session: &PlaybackSession, request: Request) -> Result<(), Response> {
    routes::checked(state, session, async {
        match timeout(IO_TIMEOUT, to_bytes(request.into_body(), 64)).await {
            Ok(Ok(_)) => Ok(()),
            Ok(Err(_)) => Err(BlendErr::Invalid.response()),
            Err(_) => Err(error(StatusCode::REQUEST_TIMEOUT, "Request body timed out.")),
        }
    })
    .await
}

async fn reply(
    state: &State,
    session: &PlaybackSession,
    status: StatusCode,
    work: impl Future<Output = Res<Value>>,
) -> Response {
    match routes::checked(state, session, async { work.await.map_err(BlendErr::response) }).await {
        Ok(body) => (status, Json(body)).into_response(),
        Err(response) => response,
    }
}

// ---- Database -------------------------------------------------------------

struct BlendRow {
    id: Uuid,
    creator_id: Uuid,
    name: String,
    code: String,
    status: String,
    match_percent: Option<i32>,
    shared_artists: Value,
    member_taste: Value,
    refreshed_at: Option<DateTime<Utc>>,
    updated_at: DateTime<Utc>,
}

fn blend_row(row: &sqlx::postgres::PgRow) -> Result<BlendRow, sqlx::Error> {
    let json = |column: &str| -> Result<Value, sqlx::Error> {
        let text: String = row.try_get(column)?;
        Ok(serde_json::from_str(&text).unwrap_or_else(|_| json!([])))
    };
    Ok(BlendRow {
        id: row.try_get("id")?,
        creator_id: row.try_get("creator_id")?,
        name: row.try_get("name")?,
        code: row.try_get("code")?,
        status: row.try_get("status")?,
        match_percent: row.try_get("match_percent")?,
        shared_artists: json("shared_artists")?,
        member_taste: json("member_taste")?,
        refreshed_at: row.try_get("refreshed_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

/// Loads a Blend the user belongs to; optionally row-locks it for a mutation.
async fn member_blend(conn: &mut PgConnection, id: Uuid, user: Uuid, lock: bool) -> Res<BlendRow> {
    let sql = format!(
        "SELECT {BLEND_COLUMNS} FROM blends b JOIN blend_members m ON m.blend_id=b.id AND m.user_id=$2 \
         WHERE b.id=$1{}",
        if lock { " FOR UPDATE OF b" } else { "" }
    );
    let row = sqlx::query(&sql)
        .bind(id)
        .bind(user)
        .fetch_optional(&mut *conn)
        .await?;
    Ok(blend_row(&row.ok_or(BlendErr::NotFound)?)?)
}

async fn members_of(conn: &mut PgConnection, ids: &[Uuid]) -> Res<HashMap<Uuid, Vec<(Uuid, String)>>> {
    let rows = sqlx::query(
        "SELECT m.blend_id, m.user_id, u.name FROM blend_members m JOIN users u ON u.id=m.user_id \
         WHERE m.blend_id = ANY($1) ORDER BY m.joined_at, m.user_id",
    )
    .bind(ids)
    .fetch_all(conn)
    .await?;
    let mut out: HashMap<Uuid, Vec<(Uuid, String)>> = HashMap::new();
    for row in rows {
        out.entry(row.try_get("blend_id")?)
            .or_default()
            .push((row.try_get("user_id")?, row.try_get("name")?));
    }
    Ok(out)
}

const HAS_ARTWORK: &str = "(coalesce(t.existing_library_key,'') <> '' OR coalesce(t.artwork_url,'') <> '' OR \
     coalesce(t.youtube_video_id,'') <> '' OR coalesce(t.mb_release_group_id,'') <> '')";

fn summary(
    b: &BlendRow,
    members: &[(Uuid, String)],
    track_count: i64,
    artwork: Vec<String>,
) -> serde_json::Map<String, Value> {
    let Value::Object(map) = json!({
        "id": b.id,
        "name": b.name,
        "status": b.status,
        "memberCount": members.len(),
        "members": members.iter().map(|(id, name)| json!({"userId": id, "name": name})).collect::<Vec<_>>(),
        "matchPercent": b.match_percent,
        "trackCount": track_count,
        "artworkUrls": artwork,
        "refreshedAt": b.refreshed_at.map(|t| t.to_rfc3339()),
        "updatedAt": browser_utilities::timestamp(b.updated_at),
    }) else {
        unreachable!("json! object literal")
    };
    map
}

async fn list_blends(state: &State, user: Uuid) -> Res<Value> {
    let mut conn = state.db.acquire().await?;
    let rows = sqlx::query(&format!(
        "SELECT {BLEND_COLUMNS} FROM blends b JOIN blend_members m ON m.blend_id=b.id AND m.user_id=$1 \
         ORDER BY b.updated_at DESC, b.id LIMIT 200"
    ))
    .bind(user)
    .fetch_all(&mut *conn)
    .await?;
    let blends = rows.iter().map(blend_row).collect::<Result<Vec<_>, _>>()?;
    let ids: Vec<Uuid> = blends.iter().map(|b| b.id).collect();
    let members = members_of(&mut conn, &ids).await?;
    let counts: HashMap<Uuid, i64> = sqlx::query("SELECT blend_id, count(*) AS n FROM blend_tracks WHERE blend_id = ANY($1) GROUP BY blend_id")
        .bind(&ids)
        .fetch_all(&mut *conn)
        .await?
        .iter()
        .map(|r| Ok((r.try_get("blend_id")?, r.try_get("n")?)))
        .collect::<Result<_, sqlx::Error>>()?;
    let mut art = artwork_urls(&mut conn, &ids).await?;
    let list: Vec<Value> = blends
        .iter()
        .map(|b| {
            let who = members.get(&b.id).map(Vec::as_slice).unwrap_or_default();
            Value::Object(summary(b, who, counts.get(&b.id).copied().unwrap_or(0), art.remove(&b.id).unwrap_or_default()))
        })
        .collect();
    Ok(json!({"blends": list}))
}

/// Up to four artwork URLs per Blend, from its first tracks that have artwork.
async fn artwork_urls(conn: &mut PgConnection, ids: &[Uuid]) -> Res<HashMap<Uuid, Vec<String>>> {
    let rows = sqlx::query(&format!(
        "SELECT bt.blend_id, bt.track_id FROM blend_tracks bt JOIN tracks t ON t.id=bt.track_id \
         WHERE bt.blend_id = ANY($1) AND bt.position < 24 AND {HAS_ARTWORK} ORDER BY bt.blend_id, bt.position"
    ))
    .bind(ids)
    .fetch_all(conn)
    .await?;
    let mut out: HashMap<Uuid, Vec<String>> = HashMap::new();
    for row in rows {
        let urls = out.entry(row.try_get("blend_id")?).or_default();
        if urls.len() < 4 {
            urls.push(format!("/api/artwork/{}", row.try_get::<Uuid, _>("track_id")?));
        }
    }
    Ok(out)
}

async fn view(conn: &mut PgConnection, id: Uuid, user: Uuid) -> Res<Value> {
    let b = member_blend(&mut *conn, id, user, false).await?;
    let members = members_of(&mut *conn, &[id]).await?.remove(&id).unwrap_or_default();
    let current: HashSet<Uuid> = members.iter().map(|(id, _)| *id).collect();
    let rows = sqlx::query(&format!(
        "SELECT bt.track_id, bt.source, bt.attributed_to, t.title, t.artist, t.album, \
         coalesce(t.duration_sec, t.existing_duration_sec) AS duration, {HAS_ARTWORK} AS has_artwork, \
         coalesce(t.explicit,false) AS explicit FROM blend_tracks bt JOIN tracks t ON t.id=bt.track_id WHERE bt.blend_id=$1 ORDER BY bt.position"
    ))
    .bind(id)
    .fetch_all(&mut *conn)
    .await?;
    let mut tracks = Vec::with_capacity(rows.len());
    let mut artwork = Vec::new();
    for row in &rows {
        let track: Uuid = row.try_get("track_id")?;
        let has_art: bool = row.try_get("has_artwork")?;
        if has_art && artwork.len() < 4 && tracks.len() < 24 {
            artwork.push(format!("/api/artwork/{track}"));
        }
        let by: Vec<Uuid> = row.try_get("attributed_to")?;
        tracks.push(json!({
            "trackId": track,
            "title": row.try_get::<String, _>("title")?,
            "artist": row.try_get::<String, _>("artist")?,
            "album": row.try_get::<Option<String>, _>("album")?,
            "artworkUrl": has_art.then(|| format!("/api/artwork/{track}")),
            "explicit": row.try_get::<bool, _>("explicit")?,
            "durationSec": row.try_get::<Option<i32>, _>("duration")?,
            "source": row.try_get::<String, _>("source")?,
            "attributedTo": by.into_iter().filter(|u| current.contains(u)).collect::<Vec<_>>(),
        }));
    }
    let mut body = summary(&b, &members, tracks.len() as i64, artwork);
    let taste: Vec<Value> = members
        .iter()
        .map(|(uid, name)| {
            let top = b
                .member_taste
                .as_array()
                .and_then(|all| all.iter().find(|m| m["userId"] == json!(uid)))
                .map(|m| m["topArtists"].clone())
                .unwrap_or_else(|| json!([]));
            json!({"userId": uid, "name": name, "topArtists": top})
        })
        .collect();
    let active = b.status == "active";
    body.insert("code".into(), json!(b.code));
    body.insert("creatorId".into(), json!(b.creator_id));
    body.insert("isCreator".into(), json!(b.creator_id == user));
    body.insert(
        "matchLabel".into(),
        json!(b.match_percent.map(|p| match_label(p.clamp(0, 100) as u8))),
    );
    body.insert("sharedArtists".into(), b.shared_artists.clone());
    body.insert("memberTaste".into(), json!(taste));
    body.insert(
        "nextRefreshAt".into(),
        json!(b.refreshed_at.filter(|_| active).map(|t| (t + chrono::Duration::seconds(REFRESH_SECS)).to_rfc3339())),
    );
    body.insert("tracks".into(), json!(tracks));
    Ok(Value::Object(body))
}

fn library_roots(state: &State) -> (String, Option<String>) {
    let root = state.music_dir.to_string_lossy().trim_end_matches('/').to_owned();
    let acquired = state
        .acquired_dir
        .as_ref()
        .and_then(|path| path.to_str())
        .map(|path| path.trim_end_matches('/').to_owned());
    (root, acquired)
}

/// Playable library tracks that no member has excluded; uploads are left out because another
/// member could not stream them.
fn visible(members: &str) -> String {
    format!(
        "({}) AND t.source IS DISTINCT FROM 'upload' AND octet_length(t.title)<=1000 \
         AND octet_length(t.artist)<=1000 AND octet_length(coalesce(t.album,''))<=1000 \
         AND {} AND {}",
        super::playback_queue::playable(),
        super::local_track::clean_access(&format!("=ANY({members})")),
        super::taste::allowed(&format!("=ANY({members})"))
    )
}

async fn gather(
    conn: &mut PgConnection,
    state: &State,
    members: &[Uuid],
    now: DateTime<Utc>,
) -> Res<Vec<Stat>> {
    let (root, acquired) = library_roots(state);
    let aa = super::playback_queue::album_artist("t.artist");
    let rows = sqlx::query(&format!(
        "WITH h AS (SELECT user_id, track_id, created_at, listened_ms, completed FROM ( \
            SELECT mh.user_id, mh.track_id, mh.created_at, mh.listened_ms, mh.completed, \
                   row_number() OVER (PARTITION BY mh.user_id ORDER BY mh.created_at DESC) AS rn \
            FROM music_history mh WHERE mh.user_id = ANY($3)) r WHERE rn <= {HISTORY_ROWS}), \
         agg AS (SELECT user_id, track_id, count(*)::float8 AS plays, \
            (count(*) FILTER (WHERE completed))::float8 AS completes, \
            (count(*) FILTER (WHERE NOT completed AND listened_ms < 30000))::float8 AS skips, \
            sum(exp(-greatest(extract(epoch FROM ($4::timestamptz - created_at)), 0) / 2592000.0))::float8 AS recency \
            FROM h GROUP BY user_id, track_id), \
         lk AS (SELECT user_id, track_id FROM music_likes WHERE user_id = ANY($3)), \
         k AS (SELECT user_id, track_id FROM agg UNION SELECT user_id, track_id FROM lk) \
         SELECT k.user_id, k.track_id, {aa} AS artist, lower(btrim({aa})) AS artist_key, \
            coalesce(a.plays, 0)::float8 AS plays, coalesce(a.completes, 0)::float8 AS completes, \
            coalesce(a.skips, 0)::float8 AS skips, coalesce(a.recency, 0)::float8 AS recency, \
            (lk.track_id IS NOT NULL) AS liked, ({visible}) AS playable \
         FROM k JOIN tracks t ON t.id=k.track_id \
         LEFT JOIN agg a ON a.user_id=k.user_id AND a.track_id=k.track_id \
         LEFT JOIN lk ON lk.user_id=k.user_id AND lk.track_id=k.track_id \
         WHERE btrim(t.artist) <> '' AND octet_length(t.artist)<=1000 \
           AND (k.user_id,k.track_id) NOT IN (SELECT user_id,track_id FROM music_exclusions WHERE user_id = ANY($3)) \
           AND (k.user_id,{blocked}) NOT IN (SELECT user_id,artist FROM music_artist_exclusions WHERE user_id = ANY($3))",
        visible = visible("$3"),
        blocked = super::taste::artist_key("t.artist")
    ))
    .bind(&root)
    .bind(&acquired)
    .bind(members)
    .bind(now)
    .fetch_all(conn)
    .await?;
    let index: HashMap<Uuid, usize> = members.iter().enumerate().map(|(i, u)| (*u, i)).collect();
    rows.iter()
        .map(|row| {
            let user: Uuid = row.try_get("user_id")?;
            Ok(Stat {
                member: index.get(&user).copied().unwrap_or(usize::MAX),
                track: row.try_get("track_id")?,
                artist_key: row.try_get("artist_key")?,
                artist: row.try_get("artist")?,
                plays: row.try_get("plays")?,
                completes: row.try_get("completes")?,
                skips: row.try_get("skips")?,
                recency: row.try_get("recency")?,
                liked: row.try_get("liked")?,
                playable: row.try_get("playable")?,
            })
        })
        .collect::<Result<_, sqlx::Error>>()
        .map_err(Into::into)
}

async fn unheard_tracks(
    conn: &mut PgConnection,
    state: &State,
    members: &[Uuid],
    artists: &[String],
    seed: u64,
) -> Res<Vec<Unheard>> {
    if artists.is_empty() {
        return Ok(Vec::new());
    }
    let (root, acquired) = library_roots(state);
    let aa = super::playback_queue::album_artist("t.artist");
    let rows = sqlx::query(&format!(
        "SELECT t.id, lower(btrim({aa})) AS artist_key FROM tracks t \
         WHERE lower(btrim({aa})) = ANY($3) AND {visible} \
         ORDER BY md5(t.id::text || $4::text), t.id LIMIT {DISCOVERY_POOL}",
        visible = visible("$5")
    ))
    .bind(&root)
    .bind(&acquired)
    .bind(artists)
    .bind(seed.to_string())
    .bind(members)
    .fetch_all(conn)
    .await?;
    rows.iter()
        .map(|row| Ok(Unheard { track: row.try_get("id")?, artist_key: row.try_get("artist_key")? }))
        .collect::<Result<_, sqlx::Error>>()
        .map_err(Into::into)
}

/// Rebuilds the playlist and taste summary. The caller holds the Blend row lock.
async fn refresh_blend(state: &State, conn: &mut PgConnection, id: Uuid, now: DateTime<Utc>) -> Res<()> {
    sqlx::query("SET LOCAL statement_timeout = '15s'").execute(&mut *conn).await?;
    let members: Vec<Uuid> = members_of(&mut *conn, &[id])
        .await?
        .remove(&id)
        .unwrap_or_default()
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    let seed = seed_for(id, day_number(now));
    let stats = gather(&mut *conn, state, &members, now).await?;
    let taste = Taste::build(&stats, members.len());
    let shared = taste.shared_artists();
    let keys: Vec<String> = shared.iter().take(DISCOVERY_ARTISTS).map(|(k, _)| k.clone()).collect();
    let unheard = unheard_tracks(&mut *conn, state, &members, &keys, seed).await?;
    let picks = select(&taste, &unheard, seed, TARGET_TRACKS);

    let rows: Vec<Value> = picks
        .iter()
        .enumerate()
        .map(|(i, p)| {
            json!({
                "p": i,
                "t": p.track,
                "s": p.source.as_str(),
                "a": p.members.iter().filter_map(|m| members.get(*m)).collect::<Vec<_>>(),
            })
        })
        .collect();
    sqlx::query("DELETE FROM blend_tracks WHERE blend_id=$1")
        .bind(id)
        .execute(&mut *conn)
        .await?;
    sqlx::query(
        "INSERT INTO blend_tracks (blend_id, position, track_id, source, attributed_to) \
         SELECT $1::uuid, (e->>'p')::int, (e->>'t')::uuid, e->>'s', \
                ARRAY(SELECT jsonb_array_elements_text(e->'a')::uuid) \
         FROM jsonb_array_elements($2::text::jsonb) e",
    )
    .bind(id)
    .bind(Value::Array(rows).to_string())
    .execute(&mut *conn)
    .await?;

    let shared_json: Vec<Value> = shared
        .iter()
        .take(SHARED_LIMIT)
        .map(|(key, _)| {
            json!({
                "name": taste.display(key),
                "imageUrl": taste.representative.get(key).map(|(t, _)| format!("/api/artwork/{t}")),
            })
        })
        .collect();
    let taste_json: Vec<Value> = members
        .iter()
        .enumerate()
        .map(|(m, uid)| json!({"userId": uid, "topArtists": taste.top_artists(m, 3)}))
        .collect();
    sqlx::query(
        "UPDATE blends SET status='active', match_percent=$2, shared_artists=$3::text::jsonb, \
         member_taste=$4::text::jsonb, refreshed_at=$5, updated_at=$5 WHERE id=$1",
    )
    .bind(id)
    .bind(match_percent(&taste).map(i32::from))
    .bind(Value::Array(shared_json).to_string())
    .bind(Value::Array(taste_json).to_string())
    .bind(now)
    .execute(conn)
    .await?;
    Ok(())
}

async fn lock_user(conn: &mut PgConnection, user: Uuid) -> Res<()> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,786))")
        .bind(user.to_string())
        .execute(conn)
        .await?;
    Ok(())
}

// ---- Operations -----------------------------------------------------------

async fn create_blend(state: &State, user: Uuid) -> Res<Value> {
    let now = Utc::now();
    let mut tx = state.db.begin().await?;
    lock_user(&mut tx, user).await?;
    let pending: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM blends WHERE creator_id=$1 AND status='pending' ORDER BY created_at LIMIT 1",
    )
    .bind(user)
    .fetch_optional(&mut *tx)
    .await?;
    let id = match pending {
        Some(id) => id,
        None => {
            let user_name: String = sqlx::query_scalar("SELECT name FROM users WHERE id=$1")
                .bind(user)
                .fetch_one(&mut *tx)
                .await?;
            let name = default_name(&user_name);
            let mut id = None;
            for _ in 0..8 {
                id = sqlx::query_scalar::<_, Uuid>(
                    "INSERT INTO blends (creator_id, name, code, created_at, updated_at) \
                     VALUES ($1, $2, $3, $4, $4) ON CONFLICT (code) DO NOTHING RETURNING id",
                )
                .bind(user)
                .bind(&name)
                .bind(new_code(CODE_LEN))
                .bind(now)
                .fetch_optional(&mut *tx)
                .await?;
                if id.is_some() {
                    break;
                }
            }
            let id = id.ok_or(BlendErr::Unavailable)?;
            sqlx::query("INSERT INTO blend_members (blend_id, user_id, joined_at) VALUES ($1, $2, $3)")
                .bind(id)
                .bind(user)
                .bind(now)
                .execute(&mut *tx)
                .await?;
            id
        }
    };
    let body = view(&mut tx, id, user).await?;
    tx.commit().await?;
    Ok(body)
}

async fn preview_blend(state: &State, code: &str) -> Res<Value> {
    let code = normalize_code(code).ok_or(BlendErr::NotFound)?;
    let mut conn = state.db.acquire().await?;
    let row = sqlx::query(
        "SELECT b.id, b.status, b.creator_id, u.name, \
         (SELECT count(*) FROM blend_members m WHERE m.blend_id=b.id) AS members \
         FROM blends b JOIN users u ON u.id=b.creator_id WHERE b.code=$1",
    )
    .bind(&code)
    .fetch_optional(&mut *conn)
    .await?
    .ok_or(BlendErr::NotFound)?;
    Ok(json!({
        "code": code,
        "status": row.try_get::<String, _>("status")?,
        "creator": {"userId": row.try_get::<Uuid, _>("creator_id")?, "name": row.try_get::<String, _>("name")?},
        "memberCount": row.try_get::<i64, _>("members")?,
    }))
}

async fn join_blend(state: &State, user: Uuid, code: &str) -> Res<Value> {
    let code = normalize_code(code).ok_or(BlendErr::NotFound)?;
    let now = Utc::now();
    let mut tx = state.db.begin().await?;
    let id: Uuid = sqlx::query_scalar("SELECT id FROM blends WHERE code=$1 FOR UPDATE")
        .bind(&code)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(BlendErr::NotFound)?;
    let already: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM blend_members WHERE blend_id=$1 AND user_id=$2)",
    )
    .bind(id)
    .bind(user)
    .fetch_one(&mut *tx)
    .await?;
    if !already {
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM blend_members WHERE blend_id=$1")
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
        if count >= MAX_MEMBERS {
            return Err(BlendErr::Full);
        }
        sqlx::query("INSERT INTO blend_members (blend_id, user_id, joined_at) VALUES ($1, $2, $3)")
            .bind(id)
            .bind(user)
            .bind(now)
            .execute(&mut *tx)
            .await?;
        refresh_blend(state, &mut tx, id, now).await?;
    }
    sqlx::query("DELETE FROM member_invites WHERE user_id=$1 AND blend_id=$2").bind(user).bind(id).execute(&mut *tx).await?;
    let body = view(&mut tx, id, user).await?;
    tx.commit().await?;
    Ok(body)
}

async fn read_blend(state: &State, user: Uuid, id: Uuid) -> Res<Value> {
    let now = Utc::now();
    let mut conn = state.db.acquire().await?;
    let blend = member_blend(&mut conn, id, user, false).await?;
    if blend.status != "active" || !is_stale(blend.refreshed_at, now) {
        return view(&mut conn, id, user).await;
    }
    drop(conn);
    let mut tx = state.db.begin().await?;
    let locked = member_blend(&mut tx, id, user, true).await?;
    if locked.status == "active" && is_stale(locked.refreshed_at, now) {
        refresh_blend(state, &mut tx, id, now).await?;
    }
    let body = view(&mut tx, id, user).await?;
    tx.commit().await?;
    Ok(body)
}

async fn refresh_now(state: &State, user: Uuid, id: Uuid) -> Res<Value> {
    let now = Utc::now();
    let mut tx = state.db.begin().await?;
    let blend = member_blend(&mut tx, id, user, true).await?;
    if blend.status == "active" {
        refresh_blend(state, &mut tx, id, now).await?;
    }
    let body = view(&mut tx, id, user).await?;
    tx.commit().await?;
    Ok(body)
}

async fn leave_blend(state: &State, user: Uuid, id: Uuid) -> Res<Value> {
    let mut tx = state.db.begin().await?;
    let blend = member_blend(&mut tx, id, user, true).await?;
    depart(&mut tx, id, blend.creator_id, user).await?;
    tx.commit().await?;
    Ok(json!({"ok": true}))
}

/// Takes a member whose account is being deleted out of all their Blends.
pub(super) async fn leave_all(conn: &mut PgConnection, user: Uuid) -> Result<(), ()> {
    let blends: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT id,creator_id FROM blends WHERE id IN (SELECT blend_id FROM blend_members WHERE user_id=$1) ORDER BY id FOR UPDATE",
    )
    .bind(user)
    .fetch_all(&mut *conn)
    .await
    .map_err(|_| ())?;
    for (id, creator) in blends {
        depart(&mut *conn, id, creator, user).await.map_err(|_| ())?;
    }
    Ok(())
}

/// The caller has locked the Blend. It goes with its last member.
async fn depart(conn: &mut PgConnection, id: Uuid, creator: Uuid, user: Uuid) -> Res<()> {
    sqlx::query("DELETE FROM blend_members WHERE blend_id=$1 AND user_id=$2")
        .bind(id)
        .bind(user)
        .execute(&mut *conn)
        .await?;
    let next: Option<Uuid> = sqlx::query_scalar(
        "SELECT user_id FROM blend_members WHERE blend_id=$1 ORDER BY joined_at, user_id LIMIT 1",
    )
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?;
    match next {
        None => {
            sqlx::query("DELETE FROM blends WHERE id=$1").bind(id).execute(conn).await?;
        }
        Some(next) => {
            // The remaining members get a rebuilt mix on the next read.
            sqlx::query("UPDATE blends SET creator_id=$2, refreshed_at=NULL, updated_at=$3 WHERE id=$1")
                .bind(id)
                .bind(if creator == user { next } else { creator })
                .bind(Utc::now())
                .execute(conn)
                .await?;
        }
    }
    Ok(())
}

async fn rename_blend(state: &State, user: Uuid, id: Uuid, name: String) -> Res<Value> {
    let mut tx = state.db.begin().await?;
    member_blend(&mut tx, id, user, true).await?;
    sqlx::query("UPDATE blends SET name=$2, updated_at=now() WHERE id=$1")
        .bind(id)
        .bind(name)
        .execute(&mut *tx)
        .await?;
    let body = view(&mut tx, id, user).await?;
    tx.commit().await?;
    Ok(body)
}

async fn rotate_blend_code(state: &State, user: Uuid, id: Uuid) -> Res<Value> {
    let mut tx = state.db.begin().await?;
    let blend = member_blend(&mut tx, id, user, true).await?;
    if blend.creator_id != user {
        return Err(BlendErr::Forbidden);
    }
    let mut rotated = false;
    for _ in 0..8 {
        let done = sqlx::query(
            "UPDATE blends SET code=$2, updated_at=now() WHERE id=$1 \
             AND NOT EXISTS (SELECT 1 FROM blends o WHERE o.code=$2)",
        )
        .bind(id)
        .bind(new_code(CODE_LEN))
        .execute(&mut *tx)
        .await?;
        if done.rows_affected() == 1 {
            rotated = true;
            break;
        }
    }
    if !rotated {
        return Err(BlendErr::Unavailable);
    }
    let body = view(&mut tx, id, user).await?;
    tx.commit().await?;
    Ok(body)
}

// ---- Handlers -------------------------------------------------------------

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateBody {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct JoinBody {
    code: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RenameBody {
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CodeBody {
    rotate: bool,
}

async fn create(AxumState(state): AxumState<State>, request: Request) -> Response {
    let session = try_response!(auth(&state, request.headers(), request.method(), Some(("blend-create", 10))).await);
    try_response!(no_query(&request));
    let _: CreateBody = try_response!(routes::body(&state, &session, request).await);
    reply(&state, &session, StatusCode::CREATED, create_blend(&state, session.user_id)).await
}

async fn list(AxumState(state): AxumState<State>, request: Request) -> Response {
    let session = try_response!(auth(&state, request.headers(), request.method(), Some(("blend-read", 120))).await);
    try_response!(no_query(&request));
    try_response!(routes::empty_body(&state, &session, request).await);
    reply(&state, &session, StatusCode::OK, list_blends(&state, session.user_id)).await
}

async fn preview(
    AxumState(state): AxumState<State>,
    Path(code): Path<String>,
    request: Request,
) -> Response {
    let session = try_response!(auth(&state, request.headers(), request.method(), Some(("blend-preview", 60))).await);
    try_response!(no_query(&request));
    try_response!(routes::empty_body(&state, &session, request).await);
    reply(&state, &session, StatusCode::OK, preview_blend(&state, &code)).await
}

async fn join(AxumState(state): AxumState<State>, request: Request) -> Response {
    let session = try_response!(auth(&state, request.headers(), request.method(), Some(("blend-join", 20))).await);
    try_response!(no_query(&request));
    let body: JoinBody = try_response!(routes::body(&state, &session, request).await);
    reply(&state, &session, StatusCode::OK, join_blend(&state, session.user_id, &body.code)).await
}

async fn read(
    AxumState(state): AxumState<State>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    let session = try_response!(auth(&state, request.headers(), request.method(), Some(("blend-read", 120))).await);
    let id = try_response!(parse_id(&id));
    try_response!(no_query(&request));
    try_response!(routes::empty_body(&state, &session, request).await);
    reply(&state, &session, StatusCode::OK, read_blend(&state, session.user_id, id)).await
}

async fn refresh(AxumState(state): AxumState<State>, Path(id): Path<String>, request: Request) -> Response {
    let session = try_response!(auth(&state, request.headers(), request.method(), Some(("blend-refresh", 6))).await);
    let id = try_response!(parse_id(&id));
    try_response!(no_query(&request));
    try_response!(drain(&state, &session, request).await);
    reply(&state, &session, StatusCode::OK, refresh_now(&state, session.user_id, id)).await
}

async fn leave(AxumState(state): AxumState<State>, Path(id): Path<String>, request: Request) -> Response {
    let session = try_response!(auth(&state, request.headers(), request.method(), Some(("blend-write", 60))).await);
    let id = try_response!(parse_id(&id));
    try_response!(no_query(&request));
    try_response!(drain(&state, &session, request).await);
    reply(&state, &session, StatusCode::OK, leave_blend(&state, session.user_id, id)).await
}

async fn rename(AxumState(state): AxumState<State>, Path(id): Path<String>, request: Request) -> Response {
    let session = try_response!(auth(&state, request.headers(), request.method(), Some(("blend-write", 60))).await);
    let id = try_response!(parse_id(&id));
    try_response!(no_query(&request));
    let body: RenameBody = try_response!(routes::body(&state, &session, request).await);
    let name = try_response!(clean_name(&body.name).ok_or_else(|| BlendErr::Invalid.response()));
    reply(&state, &session, StatusCode::OK, rename_blend(&state, session.user_id, id, name)).await
}

async fn rotate_code(AxumState(state): AxumState<State>, Path(id): Path<String>, request: Request) -> Response {
    let session = try_response!(auth(&state, request.headers(), request.method(), Some(("blend-write", 60))).await);
    let id = try_response!(parse_id(&id));
    try_response!(no_query(&request));
    let body: CodeBody = try_response!(routes::body(&state, &session, request).await);
    if !body.rotate {
        return BlendErr::Invalid.response();
    }
    reply(&state, &session, StatusCode::OK, rotate_blend_code(&state, session.user_id, id)).await
}
