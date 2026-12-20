//! What Mint keeps of the outside world, so it asks only for what is new.
//!
//! Two tiers: a bounded in-memory map in front of an optional directory that survives restarts. Every
//! [`Kind`] of answer says how long it is taken as it is (`fresh`) and how long it is kept at all (`keep`).
//! Between the two it is still served at once while a single background read replaces it. Concurrent misses
//! for one key share one read. Failures are never kept, and a failed refresh keeps the old answer.
//!
//! An answer that comes back unchanged is left alone twice as long next time, as often as its kind
//! allows; one that did change starts over.
//!
//! [`Cache::used`] counts people, not background jobs. Those counts halve every two weeks and are kept on
//! disk. They decide what [`Cache::due`] refreshes before anyone has to see it old, and what goes last when
//! the directory is full.
//!
//! Disk entries are `<sha256(key)>.page` files: one JSON header line followed by the body. Writes go through
//! a temporary file and a rename, so readers never see partial entries.

pub mod stats;
use stats::Outcome;
use std::future::Future;

use bytes::Bytes;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const HOUR: u64 = 60 * 60;
const DAY: u64 = 24 * HOUR;
/// As far as unchanged answers are counted.
const MAX_STRETCH: u8 = 8;
/// Nothing is kept longer than this, whatever its kind says.
const MAX_KEEP: Duration = Duration::from_secs(400 * DAY);
const HALF_LIFE: f64 = (14 * DAY) as f64;
const MAX_POPULAR: usize = 20_000;
/// Opened a few times lately. Once is chance.
const POPULAR: f64 = 2.5;
const POPULAR_FILE: &str = "popular.json";
const MAX_HEADER_BYTES: usize = 4096;
const PRUNE_EVERY: usize = 256;
const PAGE_SUFFIX: &str = ".page";
const TEMP_MARKER: &str = ".tmp-";

/// One sort of answer. `name` is what the Health page calls it.
#[derive(Debug)]
pub struct Kind {
    pub name: &'static str,
    pub fresh: Duration,
    pub keep: Duration,
    /// How many times an answer that stays the same may double its time.
    pub stretch: u8,
}

impl Kind {
    pub const fn hours(name: &'static str, fresh: u64, keep_days: u64, stretch: u8) -> Self {
        Self {
            name,
            fresh: Duration::from_secs(fresh * HOUR),
            keep: Duration::from_secs(keep_days * DAY),
            stretch,
        }
    }

    fn fresh(&self, same: u8) -> Duration {
        self.fresh
            .saturating_mul(1 << same.min(self.stretch).min(MAX_STRETCH))
            .min(self.keep / 2)
            .max(self.fresh)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub entries: usize,
    pub bytes: usize,
    pub entry_bytes: usize,
    pub disk_bytes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            entries: 1024,
            bytes: 64 << 20,
            entry_bytes: 2 << 20,
            disk_bytes: 1 << 30,
        }
    }
}

pub enum Lookup {
    Fresh(Bytes),
    /// `refresh` is true for exactly one caller until the refresh is stored or abandoned.
    Stale {
        body: Bytes,
        refresh: bool,
    },
    Miss,
}

struct Entry {
    body: Bytes,
    fetched: SystemTime,
    /// How many reads in a row brought back the same.
    same: u8,
    used: Instant,
    refreshing: bool,
    /// The answer said that it is good for no longer than this.
    most: Option<Duration>,
}

impl Entry {
    fn gone(&self, age: Duration) -> bool {
        self.most.is_some_and(|most| age >= most)
    }
}

/// How much people use something: `score` as it was at `at`, in Unix seconds.
#[derive(Clone, Copy, Serialize, Deserialize)]
struct Popular {
    score: f64,
    at: u64,
    /// When the answer in the cache was read, and how often it came back the same.
    fetched: u64,
    same: u8,
}

impl Popular {
    fn now(&self, now: u64) -> f64 {
        self.score * 0.5f64.powf(now.saturating_sub(self.at) as f64 / HALF_LIFE)
    }
}

fn unix(at: SystemTime) -> u64 {
    at.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

#[derive(Default)]
struct Inner {
    entries: HashMap<String, Entry>,
    bytes: usize,
    flights: HashMap<String, Arc<tokio::sync::Mutex<()>>>,
    popular: HashMap<String, Popular>,
    popular_changed: bool,
}

pub struct Flight {
    pub lock: Arc<tokio::sync::Mutex<()>>,
    pages: Cache,
    key: String,
}

impl Drop for Flight {
    fn drop(&mut self) {
        if let Ok(mut inner) = self.pages.inner.lock() {
            // Only the map and this caller still hold it: nobody else is waiting.
            if Arc::strong_count(&self.lock) <= 2 {
                inner.flights.remove(&self.key);
            }
        }
    }
}

#[derive(Clone)]
pub struct Cache {
    inner: Arc<Mutex<Inner>>,
    /// Stale pages refresh one at a time, so they never fill the search slots listeners need.
    pub refreshing: Arc<tokio::sync::Mutex<()>>,
    disk: Option<Arc<Disk>>,
    limits: Limits,
}

impl Default for Cache {
    fn default() -> Self {
        Self::new(Limits::default())
    }
}

fn age(fetched: SystemTime, now: SystemTime) -> Duration {
    now.duration_since(fetched).unwrap_or_default()
}

impl Cache {
    pub fn new(limits: Limits) -> Self {
        Self {
            inner: Arc::default(),
            refreshing: Arc::default(),
            disk: None,
            limits,
        }
    }

    /// Persists pages under `dir` (created if needed) and prunes it once now.
    pub fn with_disk(mut self, dir: PathBuf) -> io::Result<Self> {
        let disk = Disk::open(dir, self.limits.entry_bytes)?;
        let popular = disk.read_popular();
        disk.prune(MAX_KEEP, self.limits.disk_bytes, &popular);
        if let Ok(mut inner) = self.inner.lock() {
            inner.popular = popular;
        }
        self.disk = Some(Arc::new(disk));
        Ok(self)
    }

    pub fn disk_dir(&self) -> Option<&Path> {
        self.disk.as_deref().map(|disk| disk.dir.as_path())
    }

    pub fn lookup(&self, kind: &Kind, key: &str) -> Lookup {
        let Ok(mut inner) = self.inner.lock() else {
            return Lookup::Miss;
        };
        let Some(entry) = inner.entries.get_mut(key) else {
            return Lookup::Miss;
        };
        let age = age(entry.fetched, SystemTime::now());
        if age >= kind.keep || entry.gone(age) {
            inner.remove(key);
            return Lookup::Miss;
        }
        entry.used = Instant::now();
        if age < kind.fresh(entry.same) {
            return Lookup::Fresh(entry.body.clone());
        }
        let refresh = !entry.refreshing;
        entry.refreshing = true;
        Lookup::Stale {
            body: entry.body.clone(),
            refresh,
        }
    }

    /// Promotes a page persisted on disk (e.g. before a restart) into memory. Returns whether
    /// one was found; follow with [`Self::lookup`].
    pub async fn load(&self, kind: &Kind, key: &str) -> bool {
        let Some(disk) = self.disk.clone() else {
            return false;
        };
        let (owned, keep) = (key.to_owned(), kind.keep);
        let Ok(Some((body, fetched, same))) =
            tokio::task::spawn_blocking(move || disk.read(&owned, keep)).await
        else {
            return false;
        };
        self.insert(key.to_owned(), body, fetched, same);
        true
    }

    /// The body only while fresh; used after waiting on another caller's read.
    pub fn fresh(&self, kind: &Kind, key: &str) -> Option<Bytes> {
        let mut inner = self.inner.lock().ok()?;
        let entry = inner.entries.get_mut(key)?;
        let age = age(entry.fetched, SystemTime::now());
        (age < kind.fresh(entry.same) && !entry.gone(age)).then(|| {
            entry.used = Instant::now();
            entry.body.clone()
        })
    }

    /// The whole way for an answer somebody waits for: from here, or from `fetch`, which runs at most once
    /// for everyone asking at the same time. What has grown old is answered at once and replaced behind it.
    pub async fn get<E, F>(
        &self,
        kind: &'static Kind,
        key: &str,
        fetch: impl FnOnce() -> F,
    ) -> Result<Bytes, E>
    where
        E: Send,
        F: Future<Output = Result<Bytes, E>> + Send + 'static,
    {
        let tell = |outcome| stats::count(kind.name, outcome);
        let mut lookup = self.lookup(kind, key);
        if matches!(lookup, Lookup::Miss) && self.load(kind, key).await {
            lookup = self.lookup(kind, key);
        }
        match lookup {
            Lookup::Fresh(body) => {
                self.used(key);
                tell(Outcome::Hit);
                return Ok(body);
            }
            Lookup::Stale { body, refresh } => {
                self.used(key);
                tell(Outcome::Stale);
                if refresh {
                    let (cache, key, newer) = (self.clone(), key.to_owned(), fetch());
                    tokio::spawn(async move {
                        let _one_at_a_time = cache.refreshing.clone().lock_owned().await;
                        match newer.await {
                            Ok(body) => {
                                tell(Outcome::Refreshed);
                                cache.store(key, body);
                            }
                            Err(_) => cache.refresh_failed(&key),
                        }
                    });
                }
                return Ok(body);
            }
            Lookup::Miss => {}
        }
        let flight = self.flight(key);
        let _first = flight.lock.lock().await;
        if let Some(body) = self.fresh(kind, key) {
            self.used(key);
            tell(Outcome::Hit);
            return Ok(body);
        }
        match fetch().await {
            Ok(body) => {
                tell(Outcome::Miss);
                self.store(key.to_owned(), body.clone());
                self.used(key);
                Ok(body)
            }
            Err(reason) => {
                tell(Outcome::Failed);
                Err(reason)
            }
        }
    }

    /// An answer that itself says how long it is good for is kept no longer than that after it was read, and never
    /// longer than without it. Whether it may still be used.
    pub fn good_for(&self, key: &str, most: Duration) -> bool {
        let Ok(mut inner) = self.inner.lock() else {
            return true;
        };
        let Some(entry) = inner.entries.get_mut(key) else {
            return true;
        };
        entry.most = Some(entry.most.map_or(most, |before| before.min(most)));
        if !entry.gone(age(entry.fetched, SystemTime::now())) {
            return true;
        }
        inner.remove(key);
        false
    }

    /// Keeps a new answer, and notes whether it says anything the last one didn't.
    pub fn store(&self, key: String, body: Bytes) {
        let fetched = SystemTime::now();
        let same = {
            let Ok(mut inner) = self.inner.lock() else {
                return;
            };
            if body.len() > self.limits.entry_bytes {
                inner.remove(&key);
                return;
            }
            let same = inner
                .entries
                .get(&key)
                .filter(|old| old.body == body)
                .map_or(0, |old| (old.same + 1).min(MAX_STRETCH));
            if let Some(popular) = inner.popular.get_mut(&key) {
                (popular.fetched, popular.same) = (unix(fetched), same);
                inner.popular_changed = true;
            }
            same
        };
        if let (Some(disk), Ok(runtime)) =
            (self.disk.clone(), tokio::runtime::Handle::try_current())
        {
            let (cache, key, body) = (self.clone(), key.clone(), body.clone());
            runtime.spawn_blocking(move || {
                if let Err(reason) = disk.write(&key, &body, fetched, same) {
                    eprintln!("cache: write failed: {reason}");
                }
                if disk.stores.fetch_add(1, Ordering::Relaxed) % PRUNE_EVERY == PRUNE_EVERY - 1 {
                    let popular = cache
                        .inner
                        .lock()
                        .map(|inner| inner.popular.clone())
                        .unwrap_or_default();
                    disk.prune(MAX_KEEP, cache.limits.disk_bytes, &popular);
                }
            });
        }
        self.insert(key, body, fetched, same);
    }

    /// Somebody asked for this. Background jobs don't count.
    pub fn used(&self, key: &str) {
        let Ok(mut inner) = self.inner.lock() else {
            return;
        };
        let now = unix(SystemTime::now());
        let (fetched, same) = inner
            .entries
            .get(key)
            .map_or((now, 0), |entry| (unix(entry.fetched), entry.same));
        if inner.popular.len() >= MAX_POPULAR && !inner.popular.contains_key(key) {
            // Forget the less used half at once, rather than one by one on every new key.
            let mut scores: Vec<f64> = inner
                .popular
                .values()
                .map(|popular| popular.now(now))
                .collect();
            let middle = scores.len() / 2;
            let (_, bar, _) = scores.select_nth_unstable_by(middle, f64::total_cmp);
            let bar = *bar;
            let mut left = MAX_POPULAR / 2;
            inner.popular.retain(|_, popular| {
                popular.now(now) > bar && {
                    left = left.saturating_sub(1);
                    left > 0
                }
            });
        }
        let popular = inner.popular.entry(key.to_owned()).or_insert(Popular {
            score: 0.0,
            at: now,
            fetched,
            same,
        });
        *popular = Popular {
            score: popular.now(now) + 1.0,
            at: now,
            fetched,
            same,
        };
        inner.popular_changed = true;
    }

    /// What people use and has grown old, most wanted first. `kind` says what a key is, or that it isn't
    /// refreshed by itself.
    pub fn due(&self, kind: impl Fn(&str) -> Option<&'static Kind>, most: usize) -> Vec<String> {
        let Ok(inner) = self.inner.lock() else {
            return Vec::new();
        };
        let now = unix(SystemTime::now());
        let mut due: Vec<(f64, &String)> = inner
            .popular
            .iter()
            .filter_map(|(key, popular)| {
                let score = popular.now(now);
                let age = Duration::from_secs(now.saturating_sub(popular.fetched));
                (score >= POPULAR && age >= kind(key)?.fresh(popular.same)).then_some((score, key))
            })
            .collect();
        due.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(b.1)));
        due.into_iter()
            .take(most)
            .map(|(_, key)| key.clone())
            .collect()
    }

    /// A key that can't be refreshed any more, such as an artist that is gone, waits for its next visitor.
    pub fn give_up(&self, key: &str) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.popular_changed |= inner.popular.remove(key).is_some();
        }
    }

    /// Writes down what people use, if that changed. Blocking.
    pub fn save_popular(&self) -> io::Result<()> {
        let Some(disk) = &self.disk else {
            return Ok(());
        };
        let popular = {
            let Ok(mut inner) = self.inner.lock() else {
                return Ok(());
            };
            if !std::mem::take(&mut inner.popular_changed) {
                return Ok(());
            }
            inner.popular.clone()
        };
        disk.write_popular(&popular)
    }

    fn insert(&self, key: String, body: Bytes, fetched: SystemTime, same: u8) {
        let Ok(mut inner) = self.inner.lock() else {
            return;
        };
        inner.remove(&key);
        if body.len() > self.limits.entry_bytes {
            return;
        }
        while !inner.entries.is_empty()
            && (inner.entries.len() >= self.limits.entries
                || inner.bytes + body.len() > self.limits.bytes)
        {
            let Some(oldest) = inner
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.used)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            inner.remove(&oldest);
        }
        inner.bytes += body.len();
        inner.entries.insert(
            key,
            Entry {
                body,
                fetched,
                same,
                used: Instant::now(),
                refreshing: false,
                most: None,
            },
        );
    }

    /// Lets a later request retry a refresh that could not run or failed.
    pub fn refresh_failed(&self, key: &str) {
        if let Ok(mut inner) = self.inner.lock() {
            if let Some(entry) = inner.entries.get_mut(key) {
                entry.refreshing = false;
            }
        }
    }

    /// The lock serializing reads of `key`, forgotten once its last holder is done or cancelled.
    pub fn flight(&self, key: &str) -> Flight {
        Flight {
            lock: match self.inner.lock() {
                Ok(mut inner) => inner.flights.entry(key.to_owned()).or_default().clone(),
                Err(_) => Arc::default(),
            },
            pages: self.clone(),
            key: key.to_owned(),
        }
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.inner
            .lock()
            .map(|inner| inner.entries.len())
            .unwrap_or(0)
    }
}

impl Inner {
    fn remove(&mut self, key: &str) {
        if let Some(entry) = self.entries.remove(key) {
            self.bytes -= entry.body.len();
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Header {
    v: u8,
    key: String,
    fetched: u64,
    #[serde(default)]
    same: u8,
}

fn file_name(key: &str) -> String {
    let name: String = Sha256::digest(key.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("{name}{PAGE_SUFFIX}")
}

struct Disk {
    dir: PathBuf,
    entry_bytes: usize,
    stores: AtomicUsize,
}

impl Disk {
    fn open(dir: PathBuf, entry_bytes: usize) -> io::Result<Self> {
        fs::create_dir_all(&dir)?;
        let probe = dir.join(format!("probe{TEMP_MARKER}{}", uuid::Uuid::new_v4()));
        fs::write(&probe, b"")?;
        fs::remove_file(&probe)?;
        Ok(Self {
            dir,
            entry_bytes,
            stores: AtomicUsize::new(0),
        })
    }

    fn path(&self, key: &str) -> PathBuf {
        self.dir.join(file_name(key))
    }

    fn read_popular(&self) -> HashMap<String, Popular> {
        fs::read(self.dir.join(POPULAR_FILE))
            .ok()
            .and_then(|raw| serde_json::from_slice(&raw).ok())
            .unwrap_or_default()
    }

    fn write_popular(&self, popular: &HashMap<String, Popular>) -> io::Result<()> {
        let temp = self.dir.join(format!(
            "{POPULAR_FILE}{TEMP_MARKER}{}",
            uuid::Uuid::new_v4()
        ));
        let written = fs::write(&temp, serde_json::to_vec(popular)?)
            .and_then(|()| fs::rename(&temp, self.dir.join(POPULAR_FILE)));
        if written.is_err() {
            let _ = fs::remove_file(&temp);
        }
        written
    }

    fn read(&self, key: &str, max_age: Duration) -> Option<(Bytes, SystemTime, u8)> {
        let path = self.path(key);
        let file = fs::File::open(&path).ok()?;
        let mut raw = Vec::new();
        file.take((MAX_HEADER_BYTES + self.entry_bytes + 1) as u64)
            .read_to_end(&mut raw)
            .ok()?;
        let split = raw
            .iter()
            .take(MAX_HEADER_BYTES)
            .position(|&byte| byte == b'\n');
        let parsed = split.and_then(|split| {
            let header: Header = serde_json::from_slice(&raw[..split]).ok()?;
            let body = &raw[split + 1..];
            (header.v == 1 && header.key == key && body.len() <= self.entry_bytes).then(|| {
                (
                    UNIX_EPOCH + Duration::from_secs(header.fetched),
                    header.same,
                    split + 1,
                )
            })
        });
        let Some((fetched, same, start)) = parsed else {
            // Unreadable or from another key/format: drop it so it is rebuilt.
            let _ = fs::remove_file(&path);
            return None;
        };
        if age(fetched, SystemTime::now()) >= max_age {
            let _ = fs::remove_file(&path);
            return None;
        }
        raw.drain(..start);
        Some((Bytes::from(raw), fetched, same))
    }

    fn write(&self, key: &str, body: &[u8], fetched: SystemTime, same: u8) -> io::Result<()> {
        let header = serde_json::to_vec(&Header {
            v: 1,
            key: key.to_owned(),
            fetched: unix(fetched),
            same,
        })?;
        let path = self.path(key);
        let temp = path.with_extension(format!("page{TEMP_MARKER}{}", uuid::Uuid::new_v4()));
        let mut contents = Vec::with_capacity(header.len() + 1 + body.len());
        contents.extend_from_slice(&header);
        contents.push(b'\n');
        contents.extend_from_slice(body);
        let written = fs::write(&temp, &contents).and_then(|()| fs::rename(&temp, &path));
        if written.is_err() {
            let _ = fs::remove_file(&temp);
        }
        written
    }

    /// Drops what is past `max_age`, then what people use least until the rest fits.
    fn prune(&self, max_age: Duration, max_bytes: u64, popular: &HashMap<String, Popular>) {
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return;
        };
        let now = SystemTime::now();
        let mut pages = Vec::new();
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            let modified = meta.modified().unwrap_or(now);
            if name.contains(TEMP_MARKER) {
                // Leftovers from interrupted writes.
                if age(modified, now) > Duration::from_secs(60 * 60) {
                    let _ = fs::remove_file(entry.path());
                }
            } else if name.ends_with(PAGE_SUFFIX) {
                if age(modified, now) >= max_age {
                    let _ = fs::remove_file(entry.path());
                } else {
                    pages.push((modified, meta.len(), entry.path()));
                }
            }
        }
        let mut total: u64 = pages.iter().map(|(_, len, _)| len).sum();
        if total <= max_bytes {
            return;
        }
        let at = unix(now);
        let scores: HashMap<String, f64> = popular
            .iter()
            .map(|(key, popular)| (file_name(key), popular.now(at)))
            .collect();
        let score = |path: &Path| {
            path.file_name()
                .and_then(|name| scores.get(name.to_str()?))
                .copied()
                .unwrap_or_default()
        };
        pages.sort_by(|a, b| score(&a.2).total_cmp(&score(&b.2)).then(a.0.cmp(&b.0)));
        for (_, len, path) in pages {
            if total <= max_bytes {
                break;
            }
            if fs::remove_file(path).is_ok() {
                total -= len;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: Kind = Kind::hours("Pages", 6, 7, 3);
    const fn kind(fresh: u64, keep: u64) -> Kind {
        Kind {
            name: "Test",
            fresh: Duration::from_millis(fresh),
            keep: Duration::from_millis(keep),
            stretch: 2,
        }
    }

    #[test]
    fn entries_go_fresh_then_stale_with_one_refresher_then_expire() {
        let cache = Cache::default();
        let short = kind(30, 80);
        assert!(matches!(cache.lookup(&short, "a"), Lookup::Miss));
        cache.store("a".into(), Bytes::from_static(b"1"));
        assert!(matches!(cache.lookup(&short, "a"), Lookup::Fresh(body) if body == "1"));
        std::thread::sleep(Duration::from_millis(40));
        assert!(cache.fresh(&short, "a").is_none());
        assert!(matches!(
            cache.lookup(&short, "a"),
            Lookup::Stale { refresh: true, .. }
        ));
        assert!(matches!(
            cache.lookup(&short, "a"),
            Lookup::Stale { refresh: false, .. }
        ));
        cache.refresh_failed("a");
        assert!(
            matches!(cache.lookup(&short, "a"), Lookup::Stale { body, refresh: true } if body == "1")
        );
        cache.store("a".into(), Bytes::from_static(b"2"));
        assert!(matches!(cache.lookup(&short, "a"), Lookup::Fresh(body) if body == "2"));
        std::thread::sleep(Duration::from_millis(90));
        assert!(matches!(cache.lookup(&short, "a"), Lookup::Miss));
        assert_eq!(cache.len(), 0);
    }

    #[test]
    fn an_answer_may_be_good_for_a_shorter_time() {
        let (long, cache) = (kind(3600, 86_400), Cache::new(Limits::default()));
        cache.store("a".into(), "{}".into());
        assert!(cache.good_for("a", Duration::from_millis(80)));
        assert!(matches!(cache.lookup(&long, "a"), Lookup::Fresh(_)));
        assert!(cache.good_for("a", Duration::from_secs(60)), "it never gets longer");
        std::thread::sleep(Duration::from_millis(90));
        assert!(cache.fresh(&long, "a").is_none());
        assert!(matches!(cache.lookup(&long, "a"), Lookup::Miss), "not even stale");
        cache.store("a".into(), "{}".into());
        assert!(!cache.good_for("a", Duration::ZERO), "not kept at all");
        assert_eq!(cache.len(), 0);
        cache.store("a".into(), "{}".into());
        assert!(cache.good_for("a", Duration::from_secs(7200)));
        let short = kind(50, 86_400);
        std::thread::sleep(Duration::from_millis(60));
        assert!(matches!(cache.lookup(&short, "a"), Lookup::Stale { .. }), "never longer than without it");
    }

    #[test]
    fn evicts_least_recently_used_and_skips_oversized_bodies() {
        let cache = Cache::default();
        let most = Limits::default().entries;
        for index in 0..most {
            cache.store(format!("k{index}"), Bytes::from_static(b"x"));
        }
        assert!(matches!(cache.lookup(&PAGE, "k0"), Lookup::Fresh(_)));
        cache.store("new".into(), Bytes::from_static(b"y"));
        assert_eq!(cache.len(), most);
        assert!(matches!(cache.lookup(&PAGE, "k0"), Lookup::Fresh(_)));
        assert!(matches!(cache.lookup(&PAGE, "new"), Lookup::Fresh(_)));
        let evicted = (1..most)
            .filter(|index| matches!(cache.lookup(&PAGE, &format!("k{index}")), Lookup::Miss))
            .count();
        assert_eq!(evicted, 1);
        cache.store(
            "big".into(),
            Bytes::from(vec![0; Limits::default().entry_bytes + 1]),
        );
        assert!(matches!(cache.lookup(&PAGE, "big"), Lookup::Miss));
    }

    pub struct TestDir(pub PathBuf);

    impl TestDir {
        pub fn new() -> Self {
            Self(
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("target/test-page-cache")
                    .join(uuid::Uuid::new_v4().to_string()),
            )
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn pages(dir: &TestDir) -> Vec<PathBuf> {
        let mut pages: Vec<_> = fs::read_dir(&dir.0)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        pages.sort();
        pages
    }

    #[tokio::test]
    async fn disk_pages_survive_a_restart_and_keep_their_age() {
        let dir = TestDir::new();
        let cache = Cache::default().with_disk(dir.0.clone()).unwrap();
        cache.store("artist:a".into(), Bytes::from_static(b"{\"name\":\"A\"}"));
        for _ in 0..100 {
            if pages(&dir)
                .iter()
                .any(|path| path.extension().unwrap() == "page")
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let files = pages(&dir);
        assert_eq!(files.len(), 1, "{files:?}");
        let raw = fs::read(&files[0]).unwrap();
        assert!(raw.starts_with(b"{\"v\":1,\"key\":\"artist:a\",\"fetched\":"));
        assert!(raw.ends_with(b"\n{\"name\":\"A\"}"));

        let restarted = Cache::default().with_disk(dir.0.clone()).unwrap();
        assert!(matches!(restarted.lookup(&PAGE, "artist:a"), Lookup::Miss));
        assert!(restarted.load(&PAGE, "artist:a").await);
        assert!(
            matches!(restarted.lookup(&PAGE, "artist:a"), Lookup::Fresh(body) if body == "{\"name\":\"A\"}")
        );
        assert!(!restarted.load(&PAGE, "artist:b").await);

        // A restart after the fresh window serves the page as stale (and refreshes it).
        let later = Cache::default().with_disk(dir.0.clone()).unwrap();
        assert!(later.load(&kind(0, 60_000), "artist:a").await);
        assert!(matches!(
            later.lookup(&kind(0, 60_000), "artist:a"),
            Lookup::Stale { refresh: true, .. }
        ));
    }

    #[tokio::test]
    async fn expired_corrupt_and_foreign_disk_pages_are_dropped() {
        let dir = TestDir::new();
        let cache = Cache::default().with_disk(dir.0.clone()).unwrap();
        let disk = cache.disk.clone().unwrap();
        let old = SystemTime::now() - PAGE.keep - Duration::from_secs(1);
        disk.write("artist:old", b"{}", old, 0).unwrap();
        assert!(!cache.load(&PAGE, "artist:old").await);
        assert!(!disk.path("artist:old").exists());

        fs::write(disk.path("artist:bad"), b"not a header").unwrap();
        assert!(!cache.load(&PAGE, "artist:bad").await);
        assert!(!disk.path("artist:bad").exists());

        disk.write("artist:other", b"{}", SystemTime::now(), 0)
            .unwrap();
        fs::rename(disk.path("artist:other"), disk.path("artist:mine")).unwrap();
        assert!(
            !cache.load(&PAGE, "artist:mine").await,
            "header key must match"
        );
    }

    #[test]
    fn prune_drops_expired_then_oldest_pages_past_the_size_bound() {
        let dir = TestDir::new();
        let disk = Disk::open(dir.0.clone(), 1024).unwrap();
        for (index, key) in ["a", "b", "c"].iter().enumerate() {
            disk.write(key, &[b'x'; 100], SystemTime::now(), 0).unwrap();
            let file = fs::File::options()
                .write(true)
                .open(disk.path(key))
                .unwrap();
            file.set_modified(SystemTime::now() - Duration::from_secs(60 * (3 - index as u64)))
                .unwrap();
        }
        fs::write(dir.0.join(format!("x.page{TEMP_MARKER}1")), b"").unwrap();
        let file = fs::File::options()
            .write(true)
            .open(dir.0.join(format!("x.page{TEMP_MARKER}1")))
            .unwrap();
        file.set_modified(SystemTime::now() - Duration::from_secs(2 * 60 * 60))
            .unwrap();
        let size = fs::metadata(disk.path("a")).unwrap().len();
        disk.prune(PAGE.keep, size * 2, &HashMap::new());
        assert_eq!(pages(&dir), {
            let mut kept = vec![disk.path("b"), disk.path("c")];
            kept.sort();
            kept
        });
        disk.prune(Duration::from_secs(90), u64::MAX, &HashMap::new());
        assert_eq!(pages(&dir), vec![disk.path("c")]);
    }

    #[test]
    fn what_stays_the_same_is_asked_for_less_often_until_it_changes() {
        let cache = Cache::default();
        let page = kind(40, 60_000);
        for _ in 0..3 {
            cache.store("a".into(), Bytes::from_static(b"1"));
        }
        std::thread::sleep(Duration::from_millis(60));
        assert!(
            matches!(cache.lookup(&page, "a"), Lookup::Fresh(_)),
            "four times as long"
        );
        cache.store("a".into(), Bytes::from_static(b"2"));
        std::thread::sleep(Duration::from_millis(60));
        assert!(matches!(cache.lookup(&page, "a"), Lookup::Stale { .. }));
        // Never so long that it would run out before it is read again.
        assert_eq!(
            Kind::hours("Short", 24, 2, 3).fresh(3),
            Duration::from_secs(DAY)
        );
    }

    #[tokio::test]
    async fn popular_pages_are_refreshed_first_remembered_and_dropped_last() {
        static OLD: Kind = Kind {
            name: "Old",
            fresh: Duration::ZERO,
            keep: PAGE.keep,
            stretch: 0,
        };
        let dir = TestDir::new();
        let cache = Cache::default().with_disk(dir.0.clone()).unwrap();
        for (key, uses) in [
            ("artist:loved", 5),
            ("artist:liked", 3),
            ("artist:once", 1),
            ("search:x", 9),
        ] {
            cache.store(key.into(), Bytes::from_static(b"{}"));
            for _ in 0..uses {
                cache.used(key);
            }
        }
        let artists = |key: &str| key.starts_with("artist:").then_some(&OLD);
        assert_eq!(cache.due(artists, 5), ["artist:loved", "artist:liked"]);
        assert!(cache.due(|_| Some(&PAGE), 5).is_empty(), "still fresh");
        cache.give_up("artist:liked");
        cache.save_popular().unwrap();
        let restarted = Cache::default().with_disk(dir.0.clone()).unwrap();
        assert_eq!(restarted.due(artists, 5), ["artist:loved"]);

        let disk = Disk::open(dir.0.join("full"), 1024).unwrap();
        for key in ["artist:loved", "artist:new"] {
            disk.write(key, b"{}", SystemTime::now(), 0).unwrap();
        }
        fs::File::options()
            .write(true)
            .open(disk.path("artist:loved"))
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(60))
            .unwrap();
        let popular = cache.inner.lock().unwrap().popular.clone();
        disk.prune(PAGE.keep, 100, &popular);
        assert!(disk.path("artist:loved").exists() && !disk.path("artist:new").exists());
        // Interest fades.
        let was = popular["artist:loved"];
        assert!((was.now(was.at + 14 * DAY) - was.score / 2.0).abs() < 1e-9);
    }

    #[test]
    fn the_list_of_what_is_popular_stays_bounded() {
        let cache = Cache::default();
        for key in 0..MAX_POPULAR {
            cache.used(&format!("k{key}"));
        }
        cache.used("k7");
        cache.used("new");
        let inner = cache.inner.lock().unwrap();
        assert!(inner.popular.len() <= MAX_POPULAR / 2 + 1);
        assert!(inner.popular.contains_key("new") && inner.popular.contains_key("k7"));
    }

    #[tokio::test]
    async fn get_fetches_once_serves_the_old_and_keeps_it_when_a_refresh_fails() {
        use std::sync::atomic::AtomicUsize;
        static NEW: Kind = Kind::hours("New", 1, 2, 0);
        static OLD: Kind = Kind {
            name: "Gets",
            fresh: Duration::ZERO,
            keep: Duration::from_secs(60),
            stretch: 0,
        };
        let (cache, calls) = (Cache::default(), Arc::new(AtomicUsize::new(0)));
        let ask = |kind: &'static Kind, answer: Result<&'static str, ()>| {
            let calls = calls.clone();
            cache.get(kind, "a", move || async move {
                calls.fetch_add(1, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(5)).await;
                answer.map(|text| Bytes::from_static(text.as_bytes()))
            })
        };
        assert_eq!(ask(&NEW, Err(())).await, Err(()));
        let (first, second) = tokio::join!(ask(&NEW, Ok("1")), ask(&NEW, Ok("2")));
        assert_eq!((first.unwrap(), second.unwrap()), ("1".into(), "1".into()));
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert_eq!(ask(&OLD, Err(())).await.unwrap(), "1");
        tokio::time::sleep(Duration::from_millis(40)).await;
        assert_eq!(ask(&OLD, Ok("3")).await.unwrap(), "1");
        tokio::time::sleep(Duration::from_millis(40)).await;
        assert_eq!(ask(&NEW, Err(())).await.unwrap(), "3");
        let counted = stats::take();
        assert_eq!(
            counted["Gets"],
            stats::Counts {
                stale: 2,
                refreshed: 1,
                ..Default::default()
            }
        );
        assert_eq!(
            counted["New"],
            stats::Counts {
                hits: 2,
                misses: 1,
                failed: 1,
                ..Default::default()
            }
        );
    }

    #[test]
    fn flights_are_shared_and_released() {
        let cache = Cache::default();
        let first = cache.flight("a");
        let second = cache.flight("a");
        assert!(Arc::ptr_eq(&first.lock, &second.lock));
        drop(second);
        assert_eq!(cache.inner.lock().unwrap().flights.len(), 1);
        drop(first);
        assert!(cache.inner.lock().unwrap().flights.is_empty());
    }
}
