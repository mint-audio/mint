//! A made-up plugin for tests. It takes part in `link`, remembers what it hears and asks for what a test wants.
//!
//! ```ignore
//! let plugin = Fake::start().await;
//! // The app's `Host::programs` answers `vec![plugin.program(&["*"], &["*"])]`.
//! let event = plugin.hear("incident.opened").await;
//! let done = plugin.call("note.add", json!({ "text": "Hi" }), Some("ada@example.org")).await;
//! ```

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::post;
use axum::{Json, Router};
use serde_json::{json, Value};
use tokio::sync::Notify;
use tokio::task::JoinHandle;

use crate::{Ask, Asks, Call, Done, Event, Events, Hello, Outcomes, Person, Program, Welcome, LINK};

/// How long a test waits for something.
const PATIENCE: Duration = Duration::from_secs(10);

pub struct Fake {
    seen: Arc<Seen>,
    url: String,
    server: JoinHandle<()>,
}

#[derive(Default)]
struct Seen {
    token: String,
    epoch: Mutex<String>,
    hello: Mutex<Option<Hello>>,
    events: Mutex<Vec<Event>>,
    /// As they are given out, so that a test can give out nonsense.
    calls: Mutex<Vec<Value>>,
    /// How often the app asked for calls.
    asked: Mutex<usize>,
    done: Mutex<HashMap<String, Vec<Done>>>,
    /// Questions whose name begins like this are answered with 500.
    broken: Mutex<Option<String>>,
    news: Notify,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Drop for Fake {
    fn drop(&mut self) {
        self.server.abort();
    }
}

impl Fake {
    pub async fn start() -> Self {
        let seen = Arc::new(Seen { token: uuid::Uuid::new_v4().to_string(), epoch: Mutex::new(uuid::Uuid::new_v4().to_string()), ..Seen::default() });
        let routes = Router::new().route("/v1/link/hello", post(hello)).route("/v1/link/events", post(events)).route("/v1/link/calls", post(calls)).route("/v1/link/done", post(done)).with_state(seen.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("a free port");
        let url = format!("http://{}/v1/", listener.local_addr().expect("its port"));
        let server = tokio::spawn(async move { drop(axum::serve(listener, routes).await) });
        Self { seen, url, server }
    }

    /// As the app's `Host::programs` has to list it.
    pub fn program(&self, hears: &[&str], acts: &[&str]) -> Program {
        let all = |names: &[&str]| names.iter().map(|name| (*name).to_owned()).collect();
        Program { id: "fake".into(), name: "Fake".into(), url: self.url.clone(), token: self.seen.token.clone(), asks: Asks { version: LINK, hears: all(hears), acts: all(acts) } }
    }

    async fn until<T>(&self, what: &str, mut look: impl FnMut(&Seen) -> Option<T>) -> T {
        let wait = async {
            loop {
                let news = self.seen.news.notified();
                tokio::pin!(news);
                news.as_mut().enable();
                if let Some(found) = look(&self.seen) {
                    return found;
                }
                news.await;
            }
        };
        tokio::time::timeout(PATIENCE, wait).await.unwrap_or_else(|_| panic!("the plugin waited in vain for {what}"))
    }

    /// What the app said about itself.
    pub async fn hello(&self) -> Hello {
        self.until("a hello", |seen| lock(&seen.hello).clone()).await
    }

    /// The first event with this name; it is taken out.
    pub async fn hear(&self, event: &str) -> Event {
        self.until(event, |seen| {
            let mut events = lock(&seen.events);
            let at = events.iter().position(|heard| heard.event == event)?;
            Some(events.remove(at))
        })
        .await
    }

    /// Everything it heard and nobody took out.
    pub fn heard(&self) -> Vec<Event> {
        lock(&self.seen.events).clone()
    }

    /// Asks for something and waits for the end of it.
    pub async fn call(&self, act: &str, input: Value, person: Option<&str>) -> Done {
        let id = uuid::Uuid::new_v4().to_string();
        self.ask(&id, act, input, person.map(|email| Person { email: Some(email.into()), ..Person::default() }));
        self.done(&id).await
    }

    /// Asks for something without waiting.
    pub fn ask(&self, id: &str, act: &str, input: Value, person: Option<Person>) {
        let n = lock(&self.seen.calls).len() as u64 + 1;
        self.give(json!(Call { n, id: id.into(), act: act.into(), input, person, ..Call::default() }));
    }

    /// Gives out a call just as it is, right or wrong. Its `n` has to be one more than the calls before.
    pub fn give(&self, call: Value) {
        lock(&self.seen.calls).push(call);
        self.seen.news.notify_waiters();
    }

    /// How often the app asked for calls until now.
    pub fn asked(&self) -> usize {
        *lock(&self.seen.asked)
    }

    pub async fn done(&self, id: &str) -> Done {
        self.until("the end of a call", |seen| lock(&seen.done).get(id).and_then(|all| all.last().cloned())).await
    }

    /// How often it was told how this call ended.
    pub fn told(&self, id: &str) -> usize {
        lock(&self.seen.done).get(id).map_or(0, Vec::len)
    }

    /// As if the plugin was started again: another epoch, and nobody has said hello.
    pub fn restart(&self) {
        *lock(&self.seen.epoch) = uuid::Uuid::new_v4().to_string();
        *lock(&self.seen.hello) = None;
        self.seen.news.notify_waiters();
    }

    /// Whether it answers nothing but errors.
    pub fn broken(&self, broken: bool) {
        *lock(&self.seen.broken) = broken.then(String::new);
    }

    /// Whether it answers one question with nothing but errors: `hello`, `events`, `calls` or `done`.
    pub fn broken_at(&self, question: &str) {
        *lock(&self.seen.broken) = Some(question.into());
    }
}

type Refused = (StatusCode, Json<Value>);

fn admit(seen: &Seen, headers: &HeaderMap, question: &str) -> Result<(), Refused> {
    let token = headers.get("authorization").and_then(|value| value.to_str().ok()).unwrap_or_default();
    if token != format!("Bearer {}", seen.token) {
        return Err((StatusCode::UNAUTHORIZED, Json(json!({}))));
    }
    if lock(&seen.broken).as_ref().is_some_and(|broken| question.starts_with(broken.as_str())) {
        return Err((StatusCode::INTERNAL_SERVER_ERROR, Json(json!({}))));
    }
    Ok(())
}

async fn hello(State(seen): State<Arc<Seen>>, headers: HeaderMap, Json(hello): Json<Hello>) -> Result<Json<Welcome>, Refused> {
    admit(&seen, &headers, "hello")?;
    *lock(&seen.hello) = Some(hello);
    seen.news.notify_waiters();
    let epoch = lock(&seen.epoch).clone();
    Ok(Json(Welcome { link: LINK, epoch }))
}

async fn events(State(seen): State<Arc<Seen>>, headers: HeaderMap, Json(new): Json<Events>) -> Result<Json<Value>, Refused> {
    admit(&seen, &headers, "events")?;
    let mut events = lock(&seen.events);
    for event in new.events {
        if !events.iter().any(|known| known.id == event.id) {
            events.push(event);
        }
    }
    drop(events);
    seen.news.notify_waiters();
    Ok(Json(json!({})))
}

async fn calls(State(seen): State<Arc<Seen>>, headers: HeaderMap, Json(ask): Json<Ask>) -> Result<Json<Value>, Refused> {
    *lock(&seen.asked) += 1;
    admit(&seen, &headers, "calls")?;
    let wait = async {
        loop {
            let news = seen.news.notified();
            tokio::pin!(news);
            news.as_mut().enable();
            let epoch = lock(&seen.epoch).clone();
            let calls: Vec<_> = lock(&seen.calls).iter().filter(|call| call["n"].as_u64().is_none_or(|n| n > ask.after)).cloned().collect();
            if !calls.is_empty() || epoch != ask.epoch {
                return json!({ "epoch": epoch, "calls": calls });
            }
            news.await;
        }
    };
    let none = json!({ "epoch": ask.epoch, "calls": [] });
    Ok(Json(tokio::time::timeout(Duration::from_secs(ask.wait.min(25)), wait).await.unwrap_or(none)))
}

async fn done(State(seen): State<Arc<Seen>>, headers: HeaderMap, Json(outcomes): Json<Outcomes>) -> Result<Json<Value>, Refused> {
    admit(&seen, &headers, "done")?;
    let mut all = lock(&seen.done);
    for done in outcomes.done {
        all.entry(done.id.clone()).or_default().push(done);
    }
    drop(all);
    seen.news.notify_waiters();
    Ok(Json(json!({})))
}
