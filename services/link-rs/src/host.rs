use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::{Notify, Semaphore};
use tokio::task::JoinHandle;

use crate::keep::{self, Begin, Waiting, Work};
use crate::{App, Ask, Asks, Call, Code, Done, Event, Events, Hello, Offers, Outcomes, Refusal, Welcome, Who, LINK, MAX_ANSWER, MAX_BODY};

/// How often the app is asked which plugins there are.
const LOOK: Duration = Duration::from_secs(2);
const ANSWER: Duration = Duration::from_secs(15);
/// How long the plugin may hold the question for calls, in seconds.
const HOLD: u64 = 25;
/// A question for calls that is held this long is held on purpose, so the plugin is well.
const HELD: Duration = Duration::from_secs(3);
/// How long the app may take for one call.
const ACT: Duration = Duration::from_secs(60);
/// Calls of one plugin that are done at the same time.
const AT_ONCE: usize = 4;
const BATCH: usize = 50;
/// How many events are held until the app said for the first time which plugins there are.
const EARLY: usize = 1_000;
/// How often the files of plugins that are gone are looked for.
const SWEEP: Duration = Duration::from_secs(60 * 60);

tokio::task_local! {
    /// The call that is being done.
    static CAUSE: String;
}

pub type Answer = Pin<Box<dyn Future<Output = Result<Value, Refusal>> + Send>>;
pub type Programs = Pin<Box<dyn Future<Output = Vec<Program>> + Send>>;

/// What the app brings along.
pub trait Host: Send + Sync + 'static {
    /// The plugins that are installed, switched on and have `link`. Asked every two seconds, so it has to be cheap.
    /// [`Program::read`] reads them from the launcher's file.
    fn programs(&self) -> Programs;

    /// Does something. The input was checked against the act's fields already, and `person` is there if the act
    /// needs one. The app still decides whether that person exists and may do it, by the same rules as everywhere.
    fn act(&self, call: Call) -> Answer;
}

/// A plugin that runs next to the app.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Program {
    pub id: String,
    /// What people call it. Left out, the id has to do.
    pub name: String,
    /// Below which it answers: `http://127.0.0.1:4100/v1/`.
    pub url: String,
    pub token: String,
    /// From the signed `plugin.json` that somebody agreed to.
    pub asks: Asks,
}

impl Program {
    /// Reads the file in which the launcher tells the server what runs: entries with `id`, `name`, `url`, `token` and `link`.
    /// An address without a path gets `/v1/`. Entries without `link` aren't meant.
    pub fn read(file: &Path) -> Vec<Self> {
        #[derive(Deserialize)]
        struct Entry {
            id: String,
            #[serde(default)]
            name: String,
            url: String,
            token: String,
            #[serde(default)]
            link: Option<Asks>,
        }
        let entries: Vec<Value> = std::fs::read(file).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
        let entries = entries.into_iter().filter_map(|entry| serde_json::from_value::<Entry>(entry).ok());
        entries.filter_map(|entry| Some(Self { id: entry.id, name: entry.name, url: base(&entry.url), token: entry.token, asks: entry.link? })).collect()
    }
}

fn base(url: &str) -> String {
    let bare = url.trim_end_matches('/');
    match bare.split_once("://").is_some_and(|(_, rest)| rest.contains('/')) {
        true => format!("{bare}/"),
        false => format!("{bare}/v1/"),
    }
}

pub struct Options {
    pub app: App,
    pub offers: Offers,
    /// A folder of its own that stays, such as `run/link` beside the launcher's file. It is made if it isn't there.
    pub folder: PathBuf,
    /// The app's header for its plugin protocol and its value: `("x-nettle-plugin-protocol", "1")`.
    pub header: (&'static str, &'static str),
}

/// How it goes with one plugin, for its card.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Status {
    pub id: String,
    /// It is there, and every question to it was answered the last time.
    pub up: bool,
    /// Events that haven't arrived.
    pub waiting: usize,
    pub trouble: Option<String>,
}

/// Where the app says what happened. Cheap to clone; clones share everything. It ends with the last of them, or with
/// [`Link::stop`]: an app whose [`Host`] holds a clone has to say so itself.
#[derive(Clone, Default)]
pub struct Link(Option<Arc<Running>>);

struct Running {
    inner: Arc<Inner>,
    look: JoinHandle<()>,
}

impl Running {
    fn stop(&self) {
        self.look.abort();
        let mut rooms = lock(&self.inner.rooms);
        // Also for a look that is just ending: it can't open any more.
        rooms.stopped = true;
        rooms.early = None;
        rooms.open.clear();
        rooms.shut.clear();
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop();
    }
}

struct Inner {
    options: Options,
    /// Of `options`, or what replaced them since.
    offers: Mutex<Arc<Offers>>,
    host: Box<dyn Host>,
    http: reqwest::Client,
    rooms: Mutex<Rooms>,
    /// By plugin. It outlives a restart of the plugin, since something it asked for may still be going on.
    kept: Mutex<HashMap<String, Arc<Kept>>>,
}

/// By folder and plugin, for as long as anything of it is still being done. Another [`Link`] on the same folder goes on
/// with it, instead of taking what the one before still does for interrupted.
static KEPT: LazyLock<Mutex<HashMap<PathBuf, Weak<Kept>>>> = LazyLock::new(Mutex::default);

/// What is written down for one plugin.
struct Kept {
    waiting: Mutex<Waiting>,
    work: Mutex<Work>,
    /// There is an event.
    event: Notify,
    /// A call ended.
    ended: Notify,
    slots: Arc<Semaphore>,
}

/// The plugins that take part.
struct Rooms {
    open: HashMap<String, Room>,
    /// Those whose files can't be used, with the reason.
    shut: HashMap<String, String>,
    /// What happened before the app said for the first time which plugins there are. None afterwards.
    early: Option<VecDeque<Event>>,
    stopped: bool,
}

impl Rooms {
    fn deliver(&self, event: &Event) {
        for room in self.open.values().filter(|room| room.talk.program.asks.hears(&event.event)) {
            let written = lock(&room.talk.kept.waiting).add(event.clone(), now());
            room.talk.wrote("What happened", written);
            room.talk.kept.event.notify_one();
        }
    }
}

/// One plugin, with the tasks that talk to it.
struct Room {
    talk: Arc<Talk>,
    tasks: Vec<JoinHandle<()>>,
}

impl Drop for Room {
    fn drop(&mut self) {
        self.tasks.iter().for_each(JoinHandle::abort);
    }
}

struct Talk {
    program: Program,
    kept: Arc<Kept>,
    state: Mutex<State>,
    /// The plugin welcomed the app.
    welcome: Notify,
    /// It has to be greeted again.
    lost: Notify,
}

#[derive(Default)]
struct State {
    /// Of the plugin's present start; None before it was greeted.
    epoch: Option<String>,
    after: u64,
    /// By [`On`]. Each stays until the same thing works again, or one that works would hide one that doesn't.
    trouble: [Option<String>; 5],
}

/// What can be out of order, the most telling first.
#[derive(Clone, Copy)]
enum On {
    Disk,
    Hello,
    Calls,
    Events,
    Done,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_millis() as i64)
}

impl Link {
    /// One that nobody listens to, for tests and tools that don't need any.
    pub fn quiet() -> Self {
        Self::default()
    }

    /// Begins to talk to the plugins. Call it once, within Tokio. An error means that the folder can't be used, so
    /// that plugins would hear and do nothing.
    pub fn start(options: Options, host: impl Host) -> std::io::Result<Self> {
        options.offers.check().map_err(std::io::Error::other)?;
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(&options.folder)?;
        keep::writable(&options.folder)?;
        let http = reqwest::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none()).connect_timeout(Duration::from_secs(3)).build().map_err(std::io::Error::other)?;
        let offers = Mutex::new(Arc::new(options.offers.clone()));
        let rooms = Mutex::new(Rooms { open: HashMap::new(), shut: HashMap::new(), early: Some(VecDeque::new()), stopped: false });
        let inner = Arc::new(Inner { options, offers, host: Box::new(host), http, rooms, kept: Mutex::default() });
        let looking = inner.clone();
        let look = tokio::spawn(async move {
            let mut swept: Option<Instant> = None;
            loop {
                looking.look().await;
                if swept.is_none_or(|last| last.elapsed() > SWEEP) {
                    swept = Some(Instant::now());
                    looking.sweep();
                }
                tokio::time::sleep(LOOK).await;
            }
        });
        Ok(Self(Some(Arc::new(Running { inner, look }))))
    }

    fn inner(&self) -> Option<&Arc<Inner>> {
        self.0.as_ref().map(|running| &running.inner)
    }

    /// Ends every talk, for all clones. What was begun is still done, and told after the next start, as are events that
    /// didn't arrive.
    pub fn stop(&self) {
        if let Some(running) = &self.0 {
            running.stop();
        }
    }

    /// Whether any plugin wants to hear this. For events that cost something to put together.
    pub fn wanted(&self, event: &str) -> bool {
        self.inner().is_some_and(|inner| {
            let rooms = lock(&inner.rooms);
            rooms.early.is_some() || rooms.open.values().any(|room| room.talk.program.asks.hears(event))
        })
    }

    /// Something happened. Say so **after** it is committed. It never waits and never fails.
    pub fn emit(&self, event: Event) {
        let Some(inner) = self.inner() else { return };
        let mut rooms = lock(&inner.rooms);
        if rooms.early.is_none() && !rooms.open.values().any(|room| room.talk.program.asks.hears(&event.event)) {
            return;
        }
        let mut event = event.tidy();
        if event.id.is_empty() {
            event.id = uuid::Uuid::new_v4().to_string();
        }
        if event.at == 0 {
            event.at = now();
        }
        if event.cause.is_none() {
            event.cause = Self::cause();
        }
        match &mut rooms.early {
            Some(early) => {
                early.push_back(event);
                if early.len() > EARLY {
                    early.pop_front();
                }
            }
            None => rooms.deliver(&event),
        }
    }

    /// The id of the call that is being done right now, within [`Host::act`]. [`Link::emit`] takes it from here. It
    /// doesn't reach other tasks: keep it with work that is done later, and set [`Event::cause`] or use [`Link::caused`].
    pub fn cause() -> Option<String> {
        CAUSE.try_with(Clone::clone).ok()
    }

    /// Does something as part of a call, in another task than the call's own.
    pub async fn caused<T>(cause: Option<String>, work: impl Future<Output = T>) -> T {
        match cause {
            Some(cause) => CAUSE.scope(cause, work).await,
            None => work.await,
        }
    }

    /// The app offers something else from now on, so it says hello to every plugin again. Most apps never need this.
    pub fn offer(&self, offers: Offers) {
        let Some(inner) = self.inner() else { return };
        let mut now = lock(&inner.offers);
        if **now == offers {
            return;
        }
        *now = Arc::new(offers);
        drop(now);
        for room in lock(&inner.rooms).open.values() {
            room.talk.again();
        }
    }

    /// How it goes with every plugin that takes part.
    pub fn status(&self) -> Vec<Status> {
        let Some(inner) = self.inner() else { return Vec::new() };
        let rooms = lock(&inner.rooms);
        let shut = rooms.shut.iter().map(|(id, why)| Status { id: id.clone(), up: false, waiting: 0, trouble: Some(why.clone()) });
        let mut all: Vec<_> = rooms.open.values().map(|room| room.talk.status()).chain(shut).collect();
        all.sort_by(|a, b| a.id.cmp(&b.id));
        all
    }
}

impl Inner {
    /// Begins with plugins that are new, and ends with those that are gone or were started again.
    async fn look(self: &Arc<Self>) {
        let programs = self.host.programs().await;
        let mut rooms = lock(&self.rooms);
        if rooms.stopped {
            return;
        }
        rooms.open.retain(|_, room| programs.contains(&room.talk.program));
        rooms.shut.clear();
        for program in programs {
            if rooms.open.contains_key(&program.id) || !crate::is_id(&program.id) {
                continue;
            }
            let kept = match self.kept(&program) {
                Ok(kept) => kept,
                Err(error) => {
                    rooms.shut.insert(program.id, format!("Its files in {} can’t be used: {error}", self.options.app.name));
                    continue;
                }
            };
            let talk = Arc::new(Talk { program: program.clone(), kept, state: Mutex::default(), welcome: Notify::new(), lost: Notify::new() });
            let tasks = vec![
                tokio::spawn(self.clone().greet(talk.clone())),
                tokio::spawn(self.clone().tell(talk.clone())),
                tokio::spawn(self.clone().listen(talk.clone())),
                tokio::spawn(self.clone().report(talk.clone())),
            ];
            rooms.open.insert(program.id, Room { talk, tasks });
        }
        for event in rooms.early.take().unwrap_or_default() {
            rooms.deliver(&event);
        }
    }

    /// Names and addresses don't stay for ever after a plugin is gone.
    fn sweep(&self) {
        let rooms = lock(&self.rooms);
        keep::sweep(&self.options.folder, |id| rooms.open.contains_key(id));
    }

    fn kept(&self, program: &Program) -> std::io::Result<Arc<Kept>> {
        let mut all = lock(&self.kept);
        if let Some(kept) = all.get(&program.id) {
            lock(&kept.waiting).only(&program.asks)?;
            lock(&kept.work).look()?;
            return Ok(kept.clone());
        }
        let folder = &self.options.folder;
        let mut there = lock(&KEPT);
        if let Some(kept) = there.get(&folder.join(&program.id)).and_then(Weak::upgrade) {
            lock(&kept.waiting).only(&program.asks)?;
            lock(&kept.work).look()?;
            all.insert(program.id.clone(), kept.clone());
            return Ok(kept);
        }
        let mut waiting = Waiting::open(folder, &program.id)?;
        waiting.only(&program.asks)?;
        let kept = Arc::new(Kept {
            waiting: Mutex::new(waiting),
            work: Mutex::new(Work::open(folder, &program.id, &self.options.app.name)?),
            event: Notify::new(),
            ended: Notify::new(),
            slots: Arc::new(Semaphore::new(AT_ONCE)),
        });
        there.insert(folder.join(&program.id), Arc::downgrade(&kept));
        all.insert(program.id.clone(), kept.clone());
        Ok(kept)
    }

    async fn post<T: DeserializeOwned>(&self, talk: &Talk, path: &str, body: &impl Serialize, wait: Duration) -> Result<T, String> {
        let (name, version) = self.options.header;
        let ask = self.http.post(format!("{}{path}", talk.program.url)).bearer_auth(&talk.program.token).header(name, version).timeout(wait).json(body);
        // Without the address: errors are shown.
        let mut answer = ask.send().await.map_err(|error| match error.is_timeout() {
            true => "It didn’t answer in time".to_owned(),
            false => "It can’t be reached".to_owned(),
        })?;
        if !answer.status().is_success() {
            return Err(format!("It answered {} to “{path}”", answer.status().as_u16()));
        }
        let mut bytes = Vec::new();
        while let Some(more) = answer.chunk().await.map_err(|_| "Its answer broke off")? {
            bytes.extend_from_slice(&more);
            if bytes.len() > MAX_BODY {
                return Err("Its answer is too long".into());
            }
        }
        serde_json::from_slice(&bytes).map_err(|_| format!("Its answer to “{path}” makes no sense"))
    }

    /// Says hello whenever the plugin doesn't know the app yet.
    async fn greet(self: Arc<Self>, talk: Arc<Talk>) {
        let mut pause = Pause::default();
        loop {
            if lock(&talk.state).epoch.is_some() {
                talk.lost.notified().await;
                // Also if a welcome came in the meantime: it was for what isn't true any more.
                lock(&talk.state).epoch = None;
                continue;
            }
            let offers = lock(&self.offers).clone();
            let hello = Hello { link: LINK, app: self.options.app.clone(), offers: offers.within(&talk.program.asks) };
            match self.post::<Welcome>(&talk, "link/hello", &hello, ANSWER).await {
                Ok(welcome) if welcome.link == LINK && !welcome.epoch.is_empty() => {
                    pause = Pause::default();
                    let mut state = lock(&talk.state);
                    (state.epoch, state.after) = (Some(welcome.epoch), 0);
                    state.trouble[On::Hello as usize] = None;
                    drop(state);
                    talk.welcome.notify_waiters();
                }
                Ok(_) => {
                    talk.trouble(On::Hello, "It speaks another version of “link”");
                    pause.wait().await;
                }
                Err(why) => {
                    talk.trouble(On::Hello, why);
                    pause.wait().await;
                }
            }
        }
    }

    /// Brings events, in order.
    async fn tell(self: Arc<Self>, talk: Arc<Talk>) {
        let mut pause = Pause::default();
        loop {
            talk.welcomed().await;
            let events = {
                let mut waiting = lock(&talk.kept.waiting);
                waiting.tidy(now());
                waiting.first(BATCH, MAX_BODY / 2)
            };
            if events.is_empty() {
                talk.well(On::Events);
                let _ = tokio::time::timeout(Duration::from_secs(60), talk.kept.event.notified()).await;
                continue;
            }
            match self.post::<Value>(&talk, "link/events", &Events { events: events.clone() }, ANSWER).await {
                Ok(_) => {
                    pause = Pause::default();
                    talk.well(On::Events);
                    let written = lock(&talk.kept.waiting).arrived(&events);
                    talk.wrote("What arrived", written);
                }
                Err(why) => {
                    talk.lost(On::Events, why);
                    pause.wait().await;
                }
            }
        }
    }

    /// Waits for calls and has them done.
    async fn listen(self: Arc<Self>, talk: Arc<Talk>) {
        let mut pause = Pause::default();
        loop {
            let (epoch, after) = talk.welcomed().await;
            let ask = Ask { epoch: epoch.clone(), after, wait: HOLD };
            let answer = self.post::<Row>(&talk, "link/calls", &ask, Duration::from_secs(HOLD + 10));
            tokio::pin!(answer);
            let answer = match tokio::time::timeout(HELD, &mut answer).await {
                Ok(answer) => answer,
                Err(_) => {
                    talk.well(On::Calls);
                    answer.await
                }
            };
            let why = match answer {
                Ok(row) if row.epoch == epoch => {
                    let mut calls: Vec<_> = row.calls.iter().map(|call| (call["n"].as_u64().unwrap_or(0), call)).collect();
                    let given = calls.len();
                    calls.retain(|(n, _)| *n > after);
                    // Without this it would give out the same again at once, and again.
                    let stuck = calls.len() < given;
                    calls.sort_by_key(|(n, _)| *n);
                    let mut unwritten = false;
                    for (n, call) in calls {
                        if !self.begin(&talk, call).await {
                            unwritten = true;
                            break;
                        }
                        let mut state = lock(&talk.state);
                        if state.epoch.as_ref() == Some(&epoch) {
                            state.after = state.after.max(n);
                        }
                    }
                    if unwritten {
                        pause.wait().await;
                        continue;
                    }
                    if !stuck {
                        pause = Pause::default();
                        talk.well(On::Calls);
                        continue;
                    }
                    talk.trouble(On::Calls, format!("It gave out a call whose “n” isn’t above {after}, which was asked for"));
                    pause.wait().await;
                    continue;
                }
                Ok(_) => "It was started again".into(),
                Err(why) => why,
            };
            talk.lost(On::Calls, why);
            pause.wait().await;
        }
    }

    /// False if it couldn't be written down. Then it isn't done, and comes again.
    async fn begin(self: &Arc<Self>, talk: &Arc<Talk>, call: &Value) -> bool {
        let id = call["id"].as_str().unwrap_or_default().to_owned();
        if id.is_empty() || id.len() > 100 {
            // Nobody could be told how it ended.
            return true;
        }
        let Program { id: plugin, name, .. } = &talk.program;
        let plugin_name = if name.trim().is_empty() { plugin } else { name };
        let call = Call::read(call).map(|call| Call { plugin: plugin.clone(), plugin_name: plugin_name.clone(), ..call });
        // Waits for one of the others to end, before anything is written down.
        let Ok(slot) = talk.kept.slots.clone().acquire_owned().await else { return true };
        let begun = lock(&talk.kept.work).begin(&id);
        match begun {
            Ok(Begin::New) => talk.wrote("What it asked for", Ok(())),
            Ok(Begin::Busy) => return true,
            Ok(Begin::Known) => {
                talk.kept.ended.notify_one();
                return true;
            }
            Err(error) => {
                talk.wrote("What it asked for", Err(error));
                return false;
            }
        }
        // A task of its own that outlives this one: a plugin that stops doesn't stop what it asked for.
        let (inner, talk) = (self.clone(), talk.clone());
        tokio::spawn(async move {
            let work = tokio::spawn(CAUSE.scope(id.clone(), inner.clone().act(talk.program.asks.clone(), call)));
            let stop = work.abort_handle();
            let ended = match tokio::time::timeout(ACT, work).await {
                Ok(Ok(ended)) => ended,
                Ok(Err(_)) => Err(Refusal::broken(format!("{} made a mistake", inner.options.app.name))),
                Err(_) => {
                    stop.abort();
                    Err(Refusal::new(Code::Unsure, format!("{} took too long. Look there whether it was done", inner.options.app.name)))
                }
            };
            let done = match ended {
                Ok(output) if serde_json::to_vec(&output).map_or(0, |bytes| bytes.len()) > MAX_ANSWER => Done { id, code: Some(Code::Broken), error: "There is more of it than fits into one answer. Ask for less".into(), ..Done::default() },
                Ok(output) => Done { id, ok: true, output, ..Done::default() },
                Err(refusal) => Done { id, code: Some(refusal.code), error: crate::wire::short(&refusal.error, 500), ..Done::default() },
            };
            let written = lock(&talk.kept.work).done(done);
            talk.wrote("What was done", written);
            drop(slot);
            talk.kept.ended.notify_one();
        });
        true
    }

    /// Whether the plugin may do this by what was agreed to a moment ago, after [`Inner::look`] looked.
    async fn may_by_now(&self, plugin: &str, act: &str) -> bool {
        self.host.programs().await.iter().any(|program| program.id == plugin && program.asks.may(act))
    }

    async fn act(self: Arc<Self>, asks: Asks, call: Result<Call, Refusal>) -> Result<Value, Refusal> {
        let app = &self.options.app.name;
        let mut call = call?;
        if !asks.may(&call.act) && !self.may_by_now(&call.plugin, &call.act).await {
            return Err(Refusal::new(Code::NotAsked, format!("The plugin didn't ask for “{}” when it was installed in {app}", call.act)));
        }
        let offers = lock(&self.offers).clone();
        let act = offers.act(&call.act).ok_or_else(|| Refusal::missing(format!("{app} can't do “{}”", call.act)))?;
        call.input = Value::Object(act.read(&call.input)?);
        match (act.who, &call.person) {
            (Who::Person, None) => return Err(Refusal::wrong(format!("“{}” has to be done in the name of somebody", act.name))),
            (Who::App, Some(_)) => call.person = None,
            _ => {}
        }
        self.host.act(call).await
    }

    /// Says how calls ended.
    async fn report(self: Arc<Self>, talk: Arc<Talk>) {
        let mut pause = Pause::default();
        loop {
            talk.welcomed().await;
            let done = lock(&talk.kept.work).untold(4);
            if done.is_empty() {
                talk.well(On::Done);
                let _ = tokio::time::timeout(Duration::from_secs(60), talk.kept.ended.notified()).await;
                continue;
            }
            match self.post::<Value>(&talk, "link/done", &Outcomes { done: done.clone() }, ANSWER).await {
                Ok(_) => {
                    pause = Pause::default();
                    talk.well(On::Done);
                    let written = lock(&talk.kept.work).told(&done);
                    talk.wrote("What was reported", written);
                }
                Err(why) => {
                    talk.lost(On::Done, why);
                    pause.wait().await;
                }
            }
        }
    }
}

impl Talk {
    /// Waits until the plugin was greeted.
    async fn welcomed(&self) -> (String, u64) {
        loop {
            let next = self.welcome.notified();
            tokio::pin!(next);
            // Registered before looking, or a welcome in between would be missed.
            next.as_mut().enable();
            {
                let state = lock(&self.state);
                if let Some(epoch) = &state.epoch {
                    return (epoch.clone(), state.after);
                }
            }
            next.await;
        }
    }

    fn trouble(&self, on: On, why: impl Into<String>) {
        lock(&self.state).trouble[on as usize] = Some(why.into());
    }

    /// This works.
    fn well(&self, on: On) {
        lock(&self.state).trouble[on as usize] = None;
    }

    fn wrote(&self, what: &str, written: std::io::Result<()>) {
        match written {
            Ok(()) => self.well(On::Disk),
            Err(error) => self.trouble(On::Disk, format!("{what} can’t be written down: {error}")),
        }
    }

    /// It doesn't answer, so it has to be greeted again: it may be another start of it.
    fn lost(&self, on: On, why: impl Into<String>) {
        let mut state = lock(&self.state);
        state.epoch = None;
        state.trouble[on as usize] = Some(why.into());
        self.lost.notify_one();
    }

    /// Greets it once more, though nothing is wrong with it.
    fn again(&self) {
        lock(&self.state).epoch = None;
        self.lost.notify_one();
    }

    fn status(&self) -> Status {
        let (waiting, dropped) = {
            let waiting = lock(&self.kept.waiting);
            (waiting.len(), waiting.dropped)
        };
        let state = lock(&self.state);
        let given_up = (dropped > 0).then(|| format!("{dropped} events were given up, since it didn't take them for days"));
        let trouble = state.trouble.iter().flatten().next().cloned();
        let up = state.epoch.is_some() && state.trouble[1..].iter().all(Option::is_none);
        Status { id: self.program.id.clone(), up, waiting, trouble: trouble.or(given_up) }
    }
}

/// [`crate::Calls`] as it is read: one call that makes no sense doesn't stop those after it.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Row {
    epoch: String,
    calls: Vec<Value>,
}

/// Longer every time, up to a minute.
struct Pause(Duration);

impl Default for Pause {
    fn default() -> Self {
        Self(Duration::from_millis(250))
    }
}

impl Pause {
    async fn wait(&mut self) {
        tokio::time::sleep(self.0).await;
        self.0 = (self.0 * 2).min(Duration::from_secs(60));
    }
}
