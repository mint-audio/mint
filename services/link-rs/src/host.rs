use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::{Notify, Semaphore};
use tokio::task::JoinHandle;

use crate::keep::{Begin, Waiting, Work};
use crate::{App, Ask, Asks, Call, Calls, Code, Done, Event, Events, Hello, Offers, Outcomes, Refusal, Welcome, Who, LINK, MAX_BODY};

/// How often the app is asked which plugins there are.
const LOOK: Duration = Duration::from_secs(2);
const ANSWER: Duration = Duration::from_secs(15);
/// How long the plugin may hold the question for calls, in seconds.
const HOLD: u64 = 25;
/// How long the app may take for one call.
const ACT: Duration = Duration::from_secs(60);
/// Calls of one plugin that are done at the same time.
const AT_ONCE: usize = 4;
const BATCH: usize = 50;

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
    /// Below which it answers: `http://127.0.0.1:4100/v1/`.
    pub url: String,
    pub token: String,
    /// From the signed `plugin.json` that somebody agreed to.
    pub asks: Asks,
}

impl Program {
    /// Reads the file in which the launcher tells the server what runs: entries with `id`, `url`, `token` and `link`.
    /// An address without a path gets `/v1/`. Entries without `link` aren't meant.
    pub fn read(file: &Path) -> Vec<Self> {
        #[derive(Deserialize)]
        struct Entry {
            id: String,
            url: String,
            token: String,
            #[serde(default)]
            link: Option<Asks>,
        }
        let entries: Vec<Value> = std::fs::read(file).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
        let entries = entries.into_iter().filter_map(|entry| serde_json::from_value::<Entry>(entry).ok());
        entries.filter_map(|entry| Some(Self { id: entry.id, url: base(&entry.url), token: entry.token, asks: entry.link? })).collect()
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
    /// It answered the last time.
    pub up: bool,
    /// Events that haven't arrived.
    pub waiting: usize,
    pub trouble: Option<String>,
}

/// Where the app says what happened. Cheap to clone; clones share everything.
#[derive(Clone, Default)]
pub struct Link(Option<Arc<Inner>>);

struct Inner {
    options: Options,
    host: Box<dyn Host>,
    http: reqwest::Client,
    rooms: Mutex<HashMap<String, Room>>,
    /// By plugin. It outlives a restart of the plugin, since something it asked for may still be going on.
    kept: Mutex<HashMap<String, Arc<Kept>>>,
}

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
    trouble: Option<String>,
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

    /// Begins to talk to the plugins, for as long as the app runs. Call it once, within Tokio.
    pub fn start(options: Options, host: impl Host) -> std::io::Result<Self> {
        options.offers.check().map_err(std::io::Error::other)?;
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(&options.folder)?;
        let http = reqwest::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none()).connect_timeout(Duration::from_secs(3)).build().map_err(std::io::Error::other)?;
        let inner = Arc::new(Inner { options, host: Box::new(host), http, rooms: Mutex::default(), kept: Mutex::default() });
        let look = Arc::downgrade(&inner);
        tokio::spawn(async move {
            while let Some(inner) = look.upgrade() {
                inner.look().await;
                drop(inner);
                tokio::time::sleep(LOOK).await;
            }
        });
        Ok(Self(Some(inner)))
    }

    /// Whether any plugin wants to hear this. For events that cost something to put together.
    pub fn wanted(&self, event: &str) -> bool {
        self.0.as_ref().is_some_and(|inner| lock(&inner.rooms).values().any(|room| room.talk.program.asks.hears(event)))
    }

    /// Something happened. Say so **after** it is committed. It never waits and never fails.
    pub fn emit(&self, event: Event) {
        let Some(inner) = &self.0 else { return };
        let rooms = lock(&inner.rooms);
        let hear: Vec<_> = rooms.values().filter(|room| room.talk.program.asks.hears(&event.event)).collect();
        if hear.is_empty() {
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
            event.cause = CAUSE.try_with(Clone::clone).ok();
        }
        for room in hear {
            if let Err(error) = lock(&room.talk.kept.waiting).add(event.clone(), now()) {
                room.talk.trouble(format!("What happened can't be written down: {error}"));
            }
            room.talk.kept.event.notify_one();
        }
    }

    /// How it goes with every plugin that takes part.
    pub fn status(&self) -> Vec<Status> {
        let Some(inner) = &self.0 else { return Vec::new() };
        let mut all: Vec<_> = lock(&inner.rooms).values().map(|room| room.talk.status()).collect();
        all.sort_by(|a, b| a.id.cmp(&b.id));
        all
    }
}

impl Inner {
    /// Begins with plugins that are new, and ends with those that are gone or were started again.
    async fn look(self: &Arc<Self>) {
        let programs = self.host.programs().await;
        let mut rooms = lock(&self.rooms);
        rooms.retain(|_, room| programs.contains(&room.talk.program));
        for program in programs {
            if rooms.contains_key(&program.id) || !crate::is_id(&program.id) {
                continue;
            }
            let Ok(kept) = self.kept(&program) else { continue };
            let talk = Arc::new(Talk { program: program.clone(), kept, state: Mutex::default(), welcome: Notify::new(), lost: Notify::new() });
            let tasks = vec![
                tokio::spawn(self.clone().greet(talk.clone())),
                tokio::spawn(self.clone().tell(talk.clone())),
                tokio::spawn(self.clone().listen(talk.clone())),
                tokio::spawn(self.clone().report(talk.clone())),
            ];
            rooms.insert(program.id, Room { talk, tasks });
        }
    }

    fn kept(&self, program: &Program) -> std::io::Result<Arc<Kept>> {
        let mut all = lock(&self.kept);
        if let Some(kept) = all.get(&program.id) {
            lock(&kept.waiting).only(&program.asks)?;
            return Ok(kept.clone());
        }
        let folder = &self.options.folder;
        let mut waiting = Waiting::open(folder, &program.id)?;
        waiting.only(&program.asks)?;
        let kept = Arc::new(Kept {
            waiting: Mutex::new(waiting),
            work: Mutex::new(Work::open(folder, &program.id, &self.options.app.name)?),
            event: Notify::new(),
            ended: Notify::new(),
            slots: Arc::new(Semaphore::new(AT_ONCE)),
        });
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
        let hello = Hello { link: LINK, app: self.options.app.clone(), offers: self.options.offers.within(&talk.program.asks) };
        let mut pause = Pause::default();
        loop {
            if lock(&talk.state).epoch.is_some() {
                talk.lost.notified().await;
                continue;
            }
            match self.post::<Welcome>(&talk, "link/hello", &hello, ANSWER).await {
                Ok(welcome) if welcome.link == LINK && !welcome.epoch.is_empty() => {
                    pause = Pause::default();
                    *lock(&talk.state) = State { epoch: Some(welcome.epoch), after: 0, trouble: None };
                    talk.welcome.notify_waiters();
                }
                Ok(_) => {
                    talk.trouble("It speaks another version of “link”");
                    pause.wait().await;
                }
                Err(why) => {
                    talk.trouble(why);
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
                let _ = tokio::time::timeout(Duration::from_secs(60), talk.kept.event.notified()).await;
                continue;
            }
            match self.post::<Value>(&talk, "link/events", &Events { events: events.clone() }, ANSWER).await {
                Ok(_) => {
                    pause = Pause::default();
                    if let Err(error) = lock(&talk.kept.waiting).arrived(&events) {
                        talk.trouble(format!("What arrived can't be written down: {error}"));
                    }
                }
                Err(why) => {
                    talk.lost(why);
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
            match self.post::<Calls>(&talk, "link/calls", &ask, Duration::from_secs(HOLD + 10)).await {
                Ok(calls) if calls.epoch == epoch => {
                    pause = Pause::default();
                    let mut calls = calls.calls;
                    calls.sort_by_key(|call| call.n);
                    for call in calls {
                        let n = call.n;
                        if !self.begin(&talk, call).await {
                            break;
                        }
                        let mut state = lock(&talk.state);
                        if state.epoch.as_ref() == Some(&epoch) {
                            state.after = state.after.max(n);
                        }
                    }
                }
                Ok(_) => talk.lost("It was started again"),
                Err(why) => {
                    talk.lost(why);
                    pause.wait().await;
                }
            }
        }
    }

    /// False if it couldn't be written down. Then it isn't done, and comes again.
    async fn begin(self: &Arc<Self>, talk: &Arc<Talk>, call: Call) -> bool {
        if call.id.is_empty() || call.id.len() > 100 {
            return true;
        }
        // Waits for one of the others to end, before anything is written down.
        let Ok(slot) = talk.kept.slots.clone().acquire_owned().await else { return true };
        match lock(&talk.kept.work).begin(&call.id) {
            Ok(Begin::New) => {}
            Ok(Begin::Busy) => return true,
            Ok(Begin::Known) => {
                talk.kept.ended.notify_one();
                return true;
            }
            Err(error) => {
                talk.trouble(format!("What it asked for can't be written down: {error}"));
                return false;
            }
        }
        // A task of its own that outlives this one: a plugin that stops doesn't stop what it asked for.
        let (inner, talk) = (self.clone(), talk.clone());
        tokio::spawn(async move {
            let id = call.id.clone();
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
                Ok(output) if serde_json::to_vec(&output).map_or(0, |bytes| bytes.len()) > MAX_BODY / 4 => Done { id, code: Some(Code::Broken), error: "There is more of it than fits into one answer. Ask for less".into(), ..Done::default() },
                Ok(output) => Done { id, ok: true, output, ..Done::default() },
                Err(refusal) => Done { id, code: Some(refusal.code), error: crate::wire::short(&refusal.error, 500), ..Done::default() },
            };
            if let Err(error) = lock(&talk.kept.work).done(done) {
                talk.trouble(format!("What was done can't be written down: {error}"));
            }
            drop(slot);
            talk.kept.ended.notify_one();
        });
        true
    }

    async fn act(self: Arc<Self>, asks: Asks, mut call: Call) -> Result<Value, Refusal> {
        let app = &self.options.app.name;
        if !asks.may(&call.act) {
            return Err(Refusal::new(Code::NotAsked, format!("The plugin didn't ask for “{}” when it was installed in {app}", call.act)));
        }
        let act = self.options.offers.act(&call.act).ok_or_else(|| Refusal::missing(format!("{app} can't do “{}”", call.act)))?;
        call.input = Value::Object(act.read(&call.input)?);
        call.person = call.person.as_ref().and_then(|person| crate::Person::read(&serde_json::json!(person)));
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
                let _ = tokio::time::timeout(Duration::from_secs(60), talk.kept.ended.notified()).await;
                continue;
            }
            match self.post::<Value>(&talk, "link/done", &Outcomes { done: done.clone() }, ANSWER).await {
                Ok(_) => {
                    pause = Pause::default();
                    if let Err(error) = lock(&talk.kept.work).told(&done) {
                        talk.trouble(format!("What was reported can't be written down: {error}"));
                    }
                }
                Err(why) => {
                    talk.lost(why);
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

    fn trouble(&self, why: impl Into<String>) {
        lock(&self.state).trouble = Some(why.into());
    }

    /// It doesn't answer, so it has to be greeted again: it may be another start of it.
    fn lost(&self, why: impl Into<String>) {
        let mut state = lock(&self.state);
        state.epoch = None;
        state.trouble = Some(why.into());
        self.lost.notify_one();
    }

    fn status(&self) -> Status {
        let (waiting, dropped) = {
            let waiting = lock(&self.kept.waiting);
            (waiting.len(), waiting.dropped)
        };
        let state = lock(&self.state);
        let given_up = (dropped > 0).then(|| format!("{dropped} events were given up, since it didn't take them for days"));
        Status { id: self.program.id.clone(), up: state.epoch.is_some(), waiting, trouble: state.trouble.clone().or(given_up) }
    }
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
