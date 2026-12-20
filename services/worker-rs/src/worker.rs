use crate::analysis;
use crate::api::{valid_id, AnalysisJob, Api, ApiError, Capabilities, FetchJob, Heartbeat, HeartbeatReply, Job, ToolVersions, Waited, PROTOCOL, RESULT_LIMIT};
use crate::host::Host;
use crate::job::{human_bytes, Ctx, JobErr};
use crate::limits::Gate;
use crate::offers::{self, Question};
use crate::plugins::{self, Dirs};
use crate::songs;
use crate::tools::{self, Tools};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use mint_plugin::{CATALOG, DOWNLOAD};
use std::collections::VecDeque;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Songs fetched at the same time. Analysis goes on beside them, one at a time.
const FETCHERS: u32 = 2;
/// Between two songs of a source that is asked by `download`, which such sources are sensitive to.
const DOWNLOAD_GAP: Duration = Duration::from_secs(15);
const QUESTIONS: u32 = 12;
const AUDIO_DOWNLOAD_LIMIT: u64 = 2 << 30;

#[macro_export]
macro_rules! say {
    ($($arg:tt)*) => {{ println!($($arg)*); }};
}

struct Worker {
    api: Api,
    host: Host,
    gate: Arc<Gate>,
    tools: Tools,
    tmp: PathBuf,
    shutdown: Arc<AtomicBool>,
    reply: Mutex<HeartbeatReply>,
    last_error: Mutex<Option<String>>,
    /// Jobs of all kinds, songs on their way, and questions being answered.
    active: AtomicU32,
    fetching: AtomicU32,
    answering: AtomicU32,
    fatal: Mutex<Option<String>>,
    disabled: AtomicBool,
    /// The server should hear of something before the next heartbeat is due.
    news: AtomicBool,
    last_download: Mutex<Option<Instant>>,
    /// How often the server has said that there is a job, for those who wait for one.
    called: Mutex<u64>,
    bell: Condvar,
}

/// Counts for as long as it lives.
struct Counted<'a>(&'a AtomicU32);

impl<'a> Counted<'a> {
    fn new(count: &'a AtomicU32) -> Self {
        count.fetch_add(1, Ordering::Relaxed);
        Self(count)
    }
}

impl Drop for Counted<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

pub fn backoff(attempt: u32, base_ms: u64, cap_ms: u64) -> Duration {
    let ceiling = base_ms.saturating_mul(1u64 << attempt.min(16)).min(cap_ms);
    Duration::from_millis(ceiling / 2 + fastrand::u64(0..=ceiling / 2))
}

pub fn jittered(ms: u64) -> Duration {
    Duration::from_millis(ms.saturating_mul(80 + fastrand::u64(0..=40)) / 100)
}

fn display_name(artist: &str, title: &str) -> String {
    match (artist.trim(), title.trim()) {
        ("", "") => "Untitled".into(),
        ("", t) => t.into(),
        (a, "") => a.into(),
        (a, t) => format!("{a} – {t}"),
    }
}

pub fn run(server: &str, token: &str, dirs: Dirs, shutdown: Arc<AtomicBool>) -> Result<(), String> {
    let api = Api::new(server, token)?;
    let data = dirs.data.clone();
    let tmp = data.join("tmp");
    fs::create_dir_all(&tmp).map_err(|e| format!("Cannot use data folder {}: {e}", data.display()))?;
    purge_tmp(&tmp);

    say!("Setting up tools (first run may take a minute)…");
    let tools = tools::ensure(&data);
    match (&tools.ffmpeg_version, tools.analysis_reason()) {
        (Some(v), None) => say!("  ffmpeg {v} · analysis ready"),
        (_, Some(reason)) => say!("  analysis off · {reason}"),
        _ => {}
    }
    if tools::forget_downloader(&data) {
        say!("Fetching songs has changed: this program no longer does it by itself, but with plugins that you choose. Until you add one, this computer only helps with analysis. Whoever runs your Mint server can tell you which plugin to use; `mint-worker plugins` shows what is here.");
    }
    let gate = Arc::new(Gate::new(dirs.limits(), dirs.used()));
    let worker = Worker {
        api,
        host: Host::new(dirs).map_err(|e| format!("{e:#}"))?,
        gate,
        tools,
        tmp,
        shutdown,
        reply: Mutex::default(),
        last_error: Mutex::default(),
        active: AtomicU32::new(0),
        fetching: AtomicU32::new(0),
        answering: AtomicU32::new(0),
        fatal: Mutex::default(),
        disabled: AtomicBool::new(false),
        news: AtomicBool::new(false),
        last_download: Mutex::default(),
        called: Mutex::new(0),
        bell: Condvar::new(),
    };

    worker.host.tick();
    match worker.heartbeat() {
        Ok(()) => {}
        Err(e) if e.unauthorized() => return Err("The server rejected this worker's token. Ask the admin for a new invite code and run `mint-worker join <code>`.".into()),
        Err(e) if e.disabled() => {
            worker.disabled.store(true, Ordering::Relaxed);
            say!("This worker is switched off by the admin; waiting for it to be enabled…");
        }
        Err(e) => return Err(format!("Could not connect to {server}: {e}")),
    }
    {
        let reply = worker.reply.lock().unwrap();
        say!("Connected to Mint ({}) · waiting for work", if reply.worker.name.is_empty() { server } else { &reply.worker.name });
        if let Some(latest) = reply.latest_version.as_deref().filter(|v| mint_sources::newer(v, VERSION)) {
            say!("Your server has a newer version of this program ({latest}); `mint-worker update` installs it.");
        }
    }
    std::thread::scope(|scope| {
        scope.spawn(|| worker.keep_in_touch());
        scope.spawn(|| worker.answer_questions(scope));
        for first in [true, false] {
            let worker = &worker;
            scope.spawn(move || worker.fetch_songs(first));
        }
        scope.spawn(|| worker.analyse_songs());
        scope.spawn(|| worker.look_for_updates());
        while !worker.stopping() {
            if worker.host.tick() {
                worker.news.store(true, Ordering::Relaxed);
            }
            worker.nap(Duration::from_secs(2));
        }
        worker.bell.notify_all();
    });
    worker.host.stop();
    worker.gate.flush();
    let fatal = worker.fatal.lock().unwrap().take();
    fatal.map_or(Ok(()), Err)
}

impl Worker {
    fn stopping(&self) -> bool {
        self.shutdown.load(Ordering::Relaxed)
    }

    fn nap(&self, total: Duration) {
        let end = Instant::now() + total;
        while Instant::now() < end && !self.stopping() {
            std::thread::sleep(Duration::from_millis(100).min(end.saturating_duration_since(Instant::now())));
        }
    }

    /// Sleeps until the server has a job, or at most this long.
    fn listen(&self, total: Duration) {
        let end = Instant::now() + total;
        let mut called = self.called.lock().unwrap();
        let before = *called;
        while *called == before && Instant::now() < end && !self.stopping() {
            called = self.bell.wait_timeout(called, Duration::from_millis(200).min(end.saturating_duration_since(Instant::now()))).unwrap().0;
        }
    }

    /// Whether the server knows of plugins.
    fn asks(&self) -> bool {
        self.reply.lock().unwrap().protocol >= PROTOCOL
    }

    fn heartbeat(&self) -> Result<(), ApiError> {
        let asks = self.asks();
        let plugins = self.host.states();
        // An older server only hands out downloads, so there it takes a plugin for those.
        let acquisition = match asks {
            true => plugins.iter().any(|plugin| plugin.ready),
            false => self.downloader().is_some(),
        };
        let beat = Heartbeat {
            version: VERSION.into(),
            protocol: PROTOCOL,
            os: std::env::consts::OS.into(),
            arch: std::env::consts::ARCH.into(),
            hostname: gethostname::gethostname().to_string_lossy().chars().take(100).collect(),
            active_jobs: self.active.load(Ordering::Relaxed),
            capabilities: Capabilities { acquisition, analysis: self.tools.analysis_ready(), concurrency: FETCHERS },
            tools: ToolVersions { ffmpeg: self.tools.ffmpeg_version.clone() },
            plugins,
            last_error: self.last_error.lock().unwrap().clone(),
        };
        let mut reply = self.api.heartbeat(&beat)?;
        // Plugins start again at once with what they may offer, before they answer anybody.
        if self.host.commercial.swap(reply.commercial, Ordering::Relaxed) != reply.commercial {
            self.host.tick();
            self.news.store(true, Ordering::Relaxed);
        }
        plugins::note_suggested(&self.host.dirs, std::mem::take(&mut reply.suggested));
        *self.reply.lock().unwrap() = reply;
        self.disabled.store(false, Ordering::Relaxed);
        // What it can do means something else to this server than was thought.
        if self.asks() != asks {
            self.news.store(true, Ordering::Relaxed);
        }
        Ok(())
    }

    fn keep_in_touch(&self) {
        let mut failures = 0u32;
        let mut next = Instant::now() + Duration::from_secs(5);
        while !self.stopping() {
            if Instant::now() < next && !self.news.swap(false, Ordering::Relaxed) {
                self.nap(Duration::from_millis(200));
                continue;
            }
            let wait = match self.heartbeat() {
                Ok(()) => {
                    failures = 0;
                    jittered(self.reply.lock().unwrap().heartbeat_ms.unwrap_or(30_000).clamp(5_000, 120_000))
                }
                Err(e) if e.unauthorized() => {
                    *self.fatal.lock().unwrap() = Some("The server no longer accepts this worker's token.".into());
                    self.shutdown.store(true, Ordering::Relaxed);
                    return;
                }
                Err(e) if e.disabled() => {
                    if !self.disabled.swap(true, Ordering::Relaxed) {
                        say!("This worker is switched off by the admin. Waiting…");
                    }
                    Duration::from_secs(60)
                }
                Err(_) => {
                    failures += 1;
                    backoff(failures, 2_000, 60_000)
                }
            };
            next = Instant::now() + wait;
        }
    }

    fn look_for_updates(&self) {
        self.nap(Duration::from_secs(60));
        while !self.stopping() {
            if let Err(error) = plugins::look_for_updates(&self.host.dirs) {
                say!("Could not look for newer plugins: {error:#}");
            }
            self.nap(jittered(24 * 3_600_000));
        }
    }

    // ----- questions --------------------------------------------------------------------

    /// None when the program stops, which must not take until the server answers.
    fn wait(&self) -> Option<Result<Waited, ApiError>> {
        let (api, (done, waited)) = (self.api.clone(), mpsc::channel());
        std::thread::spawn(move || done.send(api.wait()));
        while !self.stopping() {
            match waited.recv_timeout(Duration::from_millis(200)) {
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                other => return other.ok(),
            }
        }
        None
    }

    fn answer_questions<'scope, 'env>(&'env self, scope: &'scope std::thread::Scope<'scope, 'env>) {
        let (mut failures, mut known) = (0u32, VecDeque::new());
        while !self.stopping() {
            if !self.asks() || self.disabled.load(Ordering::Relaxed) || self.host.states().is_empty() {
                self.nap(Duration::from_secs(1));
                continue;
            }
            let asked = Instant::now();
            let waited = match self.wait() {
                None => break,
                Some(Ok(waited)) => waited,
                Some(Err(e)) => {
                    failures += 1;
                    if e.disabled() {
                        self.news.store(true, Ordering::Relaxed);
                    }
                    self.nap(backoff(failures, 1_000, 60_000));
                    continue;
                }
            };
            failures = 0;
            if waited.job {
                *self.called.lock().unwrap() += 1;
                self.bell.notify_all();
            }
            let mut new = 0;
            for question in waited.questions {
                if known.contains(&question.id) {
                    continue;
                }
                known.push_back(question.id.clone());
                if known.len() > 200 {
                    known.pop_front();
                }
                let question = Arc::new(question);
                // Only so many at once, whatever the server asks.
                let plugins: Vec<String> = question.plugins().into_iter().take(20).map(str::to_owned).collect();
                for plugin in plugins {
                    if new >= QUESTIONS || self.answering.load(Ordering::Relaxed) >= 2 * QUESTIONS {
                        break;
                    }
                    new += 1;
                    let question = question.clone();
                    scope.spawn(move || self.answer(&question, &plugin));
                }
            }
            if new == 0 && asked.elapsed() < Duration::from_millis(500) {
                self.nap(Duration::from_millis(500));
            }
        }
    }

    fn answer(&self, question: &Question, plugin: &str) {
        let _answering = Counted::new(&self.answering);
        let answer = match self.not_now(plugin) {
            Some(seconds) if self.host.has(plugin) => question.later(plugin, seconds),
            _ => offers::answer(&self.host, question, plugin),
        };
        // The same song comes in and goes out again.
        let bytes = answer.offers.iter().filter_map(|offer| offer.quality.as_ref()?.bytes).min().unwrap_or(0);
        let answer = match self.gate.later(bytes * 2) {
            Some(seconds) if !answer.offers.is_empty() => question.later(plugin, seconds),
            _ => answer,
        };
        if let Err(error) = self.api.answer(&answer) {
            if error.status != 0 {
                say!("The server didn't take an answer: {error}");
            }
        }
    }

    /// In how many seconds a plugin can be asked for a song, if not now.
    fn not_now(&self, plugin: &str) -> Option<u64> {
        let limits = self.gate.later(0);
        let busy = self.fetching.load(Ordering::Relaxed) >= FETCHERS || self.answering.load(Ordering::Relaxed) > QUESTIONS;
        let gap = || self.host.ready(plugin).filter(|ready| ready.client.does(DOWNLOAD) && !ready.client.does(CATALOG)).and_then(|_| self.gap());
        limits.or(busy.then_some(20)).or_else(gap)
    }

    fn gap(&self) -> Option<u64> {
        let left = DOWNLOAD_GAP.saturating_sub(self.last_download.lock().unwrap().as_ref()?.elapsed());
        (!left.is_zero()).then(|| left.as_secs() + 1)
    }

    // ----- jobs ---------------------------------------------------------------------------

    /// What an older server's downloads go through.
    fn downloader(&self) -> Option<String> {
        self.host.all_ready().into_iter().find(|ready| ready.client.does(DOWNLOAD)).map(|ready| ready.client.id)
    }

    fn fetch_songs(&self, first: bool) {
        self.work(|| {
            let kinds = self.reply.lock().unwrap().worker.kinds;
            let able = match self.asks() {
                true => self.host.states().iter().any(|plugin| plugin.ready),
                // It gives one worker only one song at a time.
                false => first && self.downloader().is_some() && self.gap().is_none(),
            };
            (kinds.acquisition && able).then_some(if self.asks() { &["fetch", "acquisition"][..] } else { &["acquisition"] })
        });
    }

    fn analyse_songs(&self) {
        self.work(|| (self.reply.lock().unwrap().worker.kinds.analysis && self.tools.analysis_ready()).then_some(&["analysis"][..]));
    }

    /// Claims and does one job after the other, of those `kinds` says it can do now.
    fn work(&self, kinds: impl Fn() -> Option<&'static [&'static str]>) {
        let mut failures = 0u32;
        while !self.stopping() {
            let poll = self.reply.lock().unwrap().poll_ms.unwrap_or(5_000).clamp(2_000, 15_000);
            let kinds = kinds().filter(|_| !self.disabled.load(Ordering::Relaxed) && self.gate.later(0).is_none());
            let Some(kinds) = kinds else {
                self.listen(Duration::from_secs(1));
                continue;
            };
            match self.api.claim(kinds) {
                Ok(Some(job)) => {
                    failures = 0;
                    let _active = Counted::new(&self.active);
                    let error = match job {
                        Job::Fetch(job) => self.fetch(&job),
                        Job::Acquisition(job) => self.fetch(&FetchJob {
                            plugin: self.downloader().unwrap_or_default(),
                            item: job.video_id,
                            job_id: job.job_id,
                            lease_id: job.lease_id,
                            title: job.title,
                            artist: job.artist,
                            max_bytes: job.max_bytes,
                        }),
                        Job::Analysis(job) => self.analyse(&job),
                    };
                    if let Some(error) = error {
                        *self.last_error.lock().unwrap() = Some(error);
                    }
                    self.gate.flush();
                }
                Ok(None) => {
                    failures = 0;
                    self.listen(jittered(poll));
                }
                Err(e) => {
                    failures += 1;
                    if failures == 1 || failures % 10 == 0 {
                        say!("Can't reach Mint right now ({e}); retrying…");
                    }
                    self.nap(backoff(failures, 2_000, 60_000));
                }
            }
        }
    }

    fn fetch(&self, job: &FetchJob) -> Option<String> {
        let _fetching = Counted::new(&self.fetching);
        let name = display_name(&job.artist, &job.title);
        if !valid_id(&job.job_id) {
            let _ = self.api.fail(&job.job_id, &job.lease_id, "worker rejected malformed job", "failed", false, false);
            return Some("malformed job".into());
        }
        let dir = TempDir(self.tmp.join(&job.job_id));
        let ctx = Arc::new(Ctx::new());
        let result = with_reporter(&self.api, &job.job_id, &job.lease_id, &ctx, &self.shutdown, || -> Result<String, JobErr> {
            let ready = self.host.ready(&job.plugin).ok_or_else(|| JobErr::retry("the plugin isn't running right now").coded("later"))?;
            say!("Fetching with {}: {name}", ready.client.name);
            if ready.client.does(DOWNLOAD) {
                *self.last_download.lock().unwrap() = Some(Instant::now());
            }
            fs::create_dir_all(&dir.0).map_err(|e| JobErr::retry(format!("cannot create temp dir: {e}")))?;
            let file = dir.0.join("song");
            let place = songs::Place { host: &self.host, gate: &self.gate, file: &file, max_bytes: job.max_bytes.min(mint_plugin::catalog::MAX_AUDIO), ctx: &ctx };
            let size = songs::fetch(&ready, &job.item, &place)?;
            if ctx.cancelled() {
                return Err(JobErr::Cancelled);
            }
            ctx.set_phase("uploading");
            ctx.total.store(size, Ordering::Relaxed);
            say!("Uploading: {name} ({})", human_bytes(size));
            let meta = serde_json::json!({ "plugin": ready.client.id, "version": ready.version });
            let meta = URL_SAFE_NO_PAD.encode(meta.to_string());
            let file = fs::File::open(&file).map_err(|e| JobErr::retry(format!("cannot read download: {e}")))?;
            let reader = CountingReader { inner: file, ctx: ctx.clone(), gate: self.gate.clone() };
            self.api.upload(&job.job_id, &job.lease_id, &meta, reader, size).map_err(|e| api_failure(&ctx, e, "upload rejected"))?;
            Ok(format!("{} sent", human_bytes(size)))
        });
        finish(&self.api, &job.job_id, &job.lease_id, &ctx, result)
    }

    fn analyse(&self, job: &AnalysisJob) -> Option<String> {
        let api = &self.api;
        let name = display_name(&job.artist, &job.title);
        if !valid_id(&job.job_id) {
            let _ = api.fail(&job.job_id, &job.lease_id, "worker rejected malformed job", "failed", false, false);
            return Some("malformed job".into());
        }
        say!("Analysing: {name}");
        let dir = TempDir(self.tmp.join(&job.job_id));
        let ctx = Arc::new(Ctx::new());
        let started = Instant::now();
        let result = with_reporter(api, &job.job_id, &job.lease_id, &ctx, &self.shutdown, || -> Result<String, JobErr> {
            fs::create_dir_all(&dir.0).map_err(|e| JobErr::retry(format!("cannot create temp dir: {e}")))?;
            let file = dir.0.join("track.audio");
            fetch_audio(api, job, &file, &ctx, &self.gate)?;
            ctx.set_phase("analyzing");
            let analysed = analysis::analyse(&self.tools, &file, &job.controls, &ctx)?;
            if ctx.cancelled() {
                return Err(JobErr::Cancelled);
            }
            if serde_json::to_vec(&analysed.result).map_or(true, |b| b.len() > RESULT_LIMIT) {
                return Err(JobErr::permanent("analysis result is too large"));
            }
            let elapsed = started.elapsed();
            api.result(&job.job_id, &job.lease_id, elapsed.as_millis() as u64, &analysed.engine_version, &analysed.result)
                .map_err(|e| api_failure(&ctx, e, "result rejected"))?;
            Ok(format!("analysed in {:.1}s", elapsed.as_secs_f64()))
        });
        finish(api, &job.job_id, &job.lease_id, &ctx, result)
    }
}

fn purge_tmp(tmp: &Path) {
    if let Ok(entries) = fs::read_dir(tmp) {
        for entry in entries.flatten() {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn with_reporter<T>(api: &Api, job_id: &str, lease_id: &str, ctx: &Arc<Ctx>, shutdown: &AtomicBool, work: impl FnOnce() -> T) -> T {
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let mut next = Instant::now() + Duration::from_secs(1);
            while !ctx.done.load(Ordering::Relaxed) {
                if shutdown.load(Ordering::Relaxed) {
                    ctx.cancel.store(true, Ordering::Relaxed);
                }
                if Instant::now() >= next {
                    next = Instant::now() + Duration::from_secs(5);
                    let phase = *ctx.phase.lock().unwrap();
                    if let Err(e) = api.progress(job_id, lease_id, phase, ctx.progress(), ctx.bytes.load(Ordering::Relaxed)) {
                        if e.lease_lost() {
                            ctx.lost.store(true, Ordering::Relaxed);
                            ctx.cancel.store(true, Ordering::Relaxed);
                        }
                    }
                }
                std::thread::sleep(Duration::from_millis(200));
            }
        });
        let result = work();
        ctx.done.store(true, Ordering::Relaxed);
        result
    })
}

fn api_failure(ctx: &Ctx, error: ApiError, what: &str) -> JobErr {
    if error.lease_lost() {
        ctx.lost.store(true, Ordering::Relaxed);
        return JobErr::Cancelled;
    }
    match error.status {
        413 | 422 => JobErr::permanent(format!("{what}: {error}")),
        _ => JobErr::retry(format!("{what}: {error}")),
    }
}

fn finish(api: &Api, job_id: &str, lease_id: &str, ctx: &Ctx, result: Result<String, JobErr>) -> Option<String> {
    let result = match result {
        Err(JobErr::Failed { .. }) if ctx.cancelled() => Err(JobErr::Cancelled),
        other => other,
    };
    match result {
        Ok(summary) => {
            say!("Done · {summary}");
            None
        }
        Err(JobErr::Cancelled) if ctx.lost.load(Ordering::Relaxed) => {
            say!("The server took this job back; dropped it.");
            None
        }
        Err(JobErr::Cancelled) => {
            let _ = api.fail(job_id, lease_id, "worker shutting down", "later", true, true);
            say!("Stopped · job handed back to the queue");
            None
        }
        Err(JobErr::Failed { message, retryable, code }) => {
            say!("Failed · {message}");
            if let Err(e) = api.fail(job_id, lease_id, &message, code, false, retryable) {
                if !e.lease_lost() {
                    say!("(could not report the failure: {e})");
                }
            }
            Some(message)
        }
    }
}

struct CountingReader {
    inner: fs::File,
    ctx: Arc<Ctx>,
    gate: Arc<Gate>,
}

impl Read for CountingReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.ctx.cancelled() {
            return Err(std::io::Error::new(std::io::ErrorKind::ConnectionAborted, "cancelled"));
        }
        let n = self.inner.read(buf)?;
        self.ctx.bytes.fetch_add(n as u64, Ordering::Relaxed);
        self.gate.pass(n as u64);
        Ok(n)
    }
}

fn fetch_audio(api: &Api, job: &AnalysisJob, dest: &Path, ctx: &Arc<Ctx>, gate: &Gate) -> Result<(), JobErr> {
    let response = api.download_audio(&job.job_id, &job.lease_id).map_err(|e| api_failure(ctx, e, "could not fetch track"))?;
    ctx.set_phase("downloading");
    if let Some(len) = response.content_length() {
        if len > AUDIO_DOWNLOAD_LIMIT {
            return Err(JobErr::permanent("track is too large to analyse"));
        }
        ctx.total.store(len, Ordering::Relaxed);
    }
    let mut out = fs::File::create(dest).map_err(|e| JobErr::retry(format!("cannot write temp file: {e}")))?;
    let mut input = response.take(AUDIO_DOWNLOAD_LIMIT + 1);
    let mut buf = vec![0u8; 64 << 10];
    let mut total = 0u64;
    loop {
        if ctx.cancelled() {
            return Err(JobErr::Cancelled);
        }
        let n = input.read(&mut buf).map_err(|e| JobErr::retry(format!("download interrupted: {e}")))?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > AUDIO_DOWNLOAD_LIMIT {
            return Err(JobErr::permanent("track is too large to analyse"));
        }
        out.write_all(&buf[..n]).map_err(|e| JobErr::retry(format!("cannot write temp file: {e}")))?;
        ctx.bytes.store(total, Ordering::Relaxed);
        gate.pass(n as u64);
    }
    out.flush().map_err(|e| JobErr::retry(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_is_bounded_and_grows() {
        for attempt in 0..30 {
            let d = backoff(attempt, 2_000, 60_000);
            assert!(d <= Duration::from_millis(60_000));
            assert!(d >= Duration::from_millis((2_000u64 << attempt.min(16)).min(60_000) / 2));
        }
        assert!(backoff(10, 2_000, 60_000) >= Duration::from_secs(30));
    }

    #[test]
    fn jitter_stays_near_base() {
        for _ in 0..100 {
            let d = jittered(10_000);
            assert!(d >= Duration::from_millis(8_000) && d <= Duration::from_millis(12_000));
        }
    }

    #[test]
    fn names() {
        assert_eq!(display_name("A", "T"), "A – T");
        assert_eq!(display_name("", "T"), "T");
    }
}
