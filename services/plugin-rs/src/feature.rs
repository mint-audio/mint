//! A plugin that is a whole feature of Mint: what Mint asks it and what it tells Mint. What its pages
//! are made of is in `README.md`; Mint reads those piece by piece in `api-rs/src/plugins/feature/screen.rs`.

use crate::local::{bytes, Plugin, Unreachable};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::VecDeque,
    fmt,
    path::Path,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    sync::watch,
    time::{timeout, timeout_at, Instant},
};

/// Upper bounds for one question and one answer.
pub const MAX_QUESTION: usize = 64 << 10;
pub const MAX_ANSWER: usize = 512 << 10;
/// How long one question for news is held, in seconds.
pub const WAIT: u64 = 25;
/// News a plugin keeps for a Mint that comes back.
const KEPT: usize = 500;
/// What a plugin may tell people who filled something in wrong.
const LONGEST: usize = 200;

/// What Mint asks; the word is the end of its address.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Question {
    Screen,
    Home,
    Panel,
    /// What it shows on the page of an artist.
    Artist,
    /// The small creature beside the player.
    Companion,
    Act,
    Events,
    Tick,
    /// A copy of a song with the singer apart.
    Voice,
    /// The next set of a plugin that hosts the music, its line, and how the songs went down.
    Host,
    /// Work for another part of Mint or another plugin.
    Give,
}

impl Question {
    pub fn word(self) -> &'static str {
        match self {
            Self::Screen => "screen",
            Self::Home => "home",
            Self::Panel => "panel",
            Self::Artist => "artist",
            Self::Companion => "companion",
            Self::Act => "act",
            Self::Events => "events",
            Self::Tick => "tick",
            Self::Voice => "voice",
            Self::Host => "host",
            Self::Give => "give",
        }
    }

    fn limit(self) -> Duration {
        Duration::from_millis(match self {
            Self::Screen | Self::Artist => 8_000,
            Self::Home => 2_500,
            Self::Panel | Self::Companion => 4_000,
            Self::Voice => 5_000,
            Self::Act | Self::Events => 15_000,
            Self::Host => 20_000,
            Self::Tick | Self::Give => 60_000,
        })
    }

    /// Somebody waits for these, so a plugin that is just restarting gets a moment to come back.
    fn patience(self) -> Duration {
        match self {
            Self::Events | Self::Tick => Duration::ZERO,
            _ => Duration::from_secs(3),
        }
    }
}

/// A song as plugins know it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Song {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub seconds: Option<i32>,
    /// The strongest colour of its cover, if Mint has that at hand.
    pub color: Option<String>,
}

/// The states of a copy with the singer apart.
pub const VOICE_STATES: [&str; 5] = ["none", "available", "working", "ready", "failed"];

/// Why there is no answer to a question.
#[derive(Clone, Debug, PartialEq)]
pub enum Refusal {
    /// What was asked for isn't there any more.
    Missing,
    /// Something for the person who asked, under a field if there is one.
    Said { error: String, field: Option<String> },
    /// The plugin has a problem.
    Trouble(Unreachable),
}

impl From<Unreachable> for Refusal {
    fn from(reason: Unreachable) -> Self {
        Self::Trouble(reason)
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing => f.write_str("the plugin doesn't have that"),
            Self::Said { error, .. } => f.write_str(error),
            Self::Trouble(reason) => reason.fmt(f),
        }
    }
}

/// How a program of the plugin's own is doing, in `about`.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct Service {
    pub id: String,
    /// `starting`, `running` or `stopped`.
    pub state: String,
    #[serde(default)]
    pub since: Option<u64>,
    #[serde(default)]
    pub note: String,
}

/// What happened in the plugin, oldest first.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct News {
    /// New with every start of the plugin.
    pub epoch: String,
    pub entries: Vec<Entry>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
    pub n: i64,
    /// A member's id, `everyone` or `admins`.
    pub to: String,
    /// Pages (`garden`, `plant/p42`), `home` and `panel`.
    pub changed: Vec<String>,
    pub notice: Option<Value>,
}

impl News {
    /// Entries that make no sense still count as seen.
    fn read(given: &Value) -> Option<Self> {
        let epoch = given["epoch"].as_str().filter(|epoch| (1..=100).contains(&epoch.len()) && !epoch.contains('\0'))?;
        let entry = |entry: &Value| {
            let changed = entry["changed"].as_array().into_iter().flatten().filter_map(Value::as_str);
            let changed = changed.filter(|place| place.len() <= 141 && place.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-/".contains(&b)));
            Some(Entry {
                n: entry["n"].as_i64().filter(|n| *n > 0)?,
                to: entry["to"].as_str().unwrap_or_default().into(),
                changed: changed.take(20).map(str::to_owned).collect(),
                notice: Some(entry["notice"].clone()).filter(Value::is_object),
            })
        };
        let mut entries: Vec<Entry> = given["news"].as_array()?.iter().take(KEPT).filter_map(entry).collect();
        entries.sort_by_key(|entry| entry.n);
        Some(Self { epoch: epoch.into(), entries })
    }
}

impl Plugin {
    /// Asks a feature. Only a connection that fails is tried again: what the plugin has received, it
    /// never gets twice.
    pub async fn feature_ask(&self, what: Question, question: &Value) -> Result<Value, Refusal> {
        let ask = async {
            let path = format!("feature/{}", what.word());
            let response = self.post_any(&path, question, what.patience()).await?;
            let status = response.status();
            if status == StatusCode::NOT_FOUND {
                return Err(Refusal::Missing);
            }
            if status != StatusCode::OK && status != StatusCode::UNPROCESSABLE_ENTITY {
                return Err(Unreachable::Transport.into());
            }
            let body = bytes(response, MAX_ANSWER).await?;
            let answer: Value = serde_json::from_slice(&body).map_err(|_| Unreachable::InvalidResponse)?;
            if !answer.is_object() {
                return Err(Unreachable::InvalidResponse.into());
            }
            if status == StatusCode::OK {
                return Ok(answer);
            }
            let error: String = answer["error"].as_str().unwrap_or_default().trim().chars().filter(|c| !c.is_control()).take(LONGEST).collect();
            if error.is_empty() {
                return Err(Unreachable::InvalidResponse.into());
            }
            let field = answer["field"].as_str().filter(|field| field.len() <= 40).map(str::to_owned);
            Err(Refusal::Said { error, field })
        };
        timeout(what.limit(), ask).await.unwrap_or(Err(Unreachable::Timeout.into()))
    }

    /// What happened after `after` in the same `epoch`. The plugin holds the question up to `wait`
    /// seconds until there is something.
    pub async fn news(&self, epoch: Option<&str>, after: i64, wait: u64) -> Result<News, Unreachable> {
        let ask = async {
            let question = json!({"epoch": epoch, "after": after, "wait": wait});
            let response = self.post("feature/news", &question, Duration::ZERO).await?;
            let body = bytes(response, MAX_ANSWER).await?;
            serde_json::from_slice(&body).ok().and_then(|news| News::read(&news)).ok_or(Unreachable::InvalidResponse)
        };
        timeout(Duration::from_secs(wait + 10), ask).await.unwrap_or(Err(Unreachable::Timeout))
    }

    /// Its installed `plugin.json`, for a feature. An update changes what is there, not the path.
    pub fn manifest_path(&self) -> Option<&Path> {
        self.manifest.as_deref()
    }

    /// The key of the source it was installed from, if the launcher knows it.
    pub fn maker(&self) -> Option<&str> {
        self.maker.as_deref()
    }
}

// ----- the plugin's side --------------------------------------------------------------------

/// The plugin's news, with the questions that wait for some. Cheap to clone.
#[derive(Clone)]
pub struct Board(Arc<Mutex<Kept>>, watch::Sender<u64>);

struct Kept {
    epoch: String,
    last: u64,
    news: VecDeque<Value>,
}

impl Default for Board {
    fn default() -> Self {
        // Two starts are never in the same nanosecond.
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |now| now.as_nanos());
        Self(Arc::new(Mutex::new(Kept { epoch: format!("{now:x}"), last: 0, news: VecDeque::new() })), watch::channel(0).0)
    }
}

impl Board {
    fn kept(&self) -> std::sync::MutexGuard<'_, Kept> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// As if the plugin had stopped and started.
    #[cfg(feature = "fake")]
    pub(crate) fn start_again(&self) {
        let Self(anew, _) = Self::default();
        std::mem::swap(&mut *self.kept(), &mut *anew.lock().unwrap_or_else(PoisonError::into_inner));
        self.1.send_replace(0);
    }

    /// Tells Mint that places of somebody have changed.
    pub fn changed(&self, to: &str, places: &[&str]) {
        self.tell(json!({"to": to, "changed": places}));
    }

    /// Any entry but its number, such as one with a `notice`.
    pub fn tell(&self, mut entry: Value) {
        let last = {
            let mut kept = self.kept();
            kept.last += 1;
            entry["n"] = json!(kept.last);
            kept.news.push_back(entry);
            if kept.news.len() > KEPT {
                kept.news.pop_front();
            }
            kept.last
        };
        self.1.send_replace(last);
    }

    /// Answers `news`, at once if there is something Mint hasn't seen.
    pub async fn answer(&self, question: &Value) -> Value {
        let wait = question["wait"].as_u64().unwrap_or_default().min(60);
        let until = Instant::now() + Duration::from_secs(wait);
        let mut more = self.1.subscribe();
        loop {
            more.borrow_and_update();
            let (epoch, news) = {
                let kept = self.kept();
                let seen = if question["epoch"] == kept.epoch { question["after"].as_u64().unwrap_or_default() } else { 0 };
                let news: Vec<Value> = kept.news.iter().filter(|entry| entry["n"].as_u64() > Some(seen)).cloned().collect();
                (kept.epoch.clone(), news)
            };
            let over = question["epoch"] != epoch.as_str() || !news.is_empty();
            if over || timeout_at(until, more.changed()).await.is_err() {
                return json!({"epoch": epoch, "news": news});
            }
        }
    }
}

/// What [`crate::About`] tells of programs, leaving out what can't be read.
pub(crate) fn services<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Vec<Service>, D::Error> {
    let given = Value::deserialize(from)?;
    Ok(given.as_array().into_iter().flatten().take(4).filter_map(|service| serde_json::from_value(service.clone()).ok()).collect())
}

#[cfg(all(test, feature = "fake"))]
mod tests {
    use super::*;
    use crate::{
        fake::{Fake, Told},
        wire::About,
    };

    async fn feature() -> Fake {
        Fake::feature("garden", "Garden", &[], Path::new("/nowhere/plugin.json")).await
    }

    #[tokio::test]
    async fn every_question_reaches_the_plugin_at_its_address() {
        let fake = feature().await;
        fake.on_feature(|what, question| Told::Json(json!({"what": what, "given": question})));
        let plugin = fake.plugin();
        assert!(plugin.does(crate::FEATURE) && !plugin.does(crate::CATALOG));
        assert_eq!(plugin.manifest_path(), Some(Path::new("/nowhere/plugin.json")));
        for what in [Question::Screen, Question::Home, Question::Panel, Question::Artist, Question::Companion, Question::Act, Question::Events, Question::Tick] {
            let answer = plugin.feature_ask(what, &json!({"a": [1]})).await.unwrap();
            assert_eq!(answer, json!({"what": what.word(), "given": {"a": [1]}}));
        }
        assert_eq!(fake.calls().len(), 8);
        // Somebody else on this computer gets nothing.
        let stranger = fake.plugin_with("guessed");
        assert_eq!(stranger.feature_ask(Question::Home, &json!({})).await, Err(Refusal::Trouble(Unreachable::Transport)));
        assert_eq!(fake.calls().len(), 8);
    }

    #[tokio::test]
    async fn refusals_and_troubles_are_told_apart() {
        let fake = feature().await;
        let plugin = fake.plugin();
        let question = json!({});
        let ask = || plugin.feature_ask(Question::Act, &question);
        assert_eq!(ask().await, Err(Refusal::Trouble(Unreachable::Transport)), "it has nothing to say yet");
        fake.on_feature(|_, _| Told::Missing);
        assert_eq!(ask().await, Err(Refusal::Missing));
        fake.on_feature(|_, _| Told::Refused(json!({"error": format!("Too\u{7} long {}", "x".repeat(300)), "field": "name"})));
        let Err(Refusal::Said { error, field }) = ask().await else { panic!("a refusal") };
        assert!(error.starts_with("Too long x") && error.len() == LONGEST && field.as_deref() == Some("name"));
        fake.on_feature(|_, _| Told::Refused(json!({"detail": "x"})));
        assert_eq!(ask().await, Err(Refusal::Trouble(Unreachable::InvalidResponse)));
        fake.on_feature(|_, _| Told::Json(json!([])));
        assert_eq!(ask().await, Err(Refusal::Trouble(Unreachable::InvalidResponse)));
        fake.on_feature(|_, _| Told::File("application/json", b"{\"a\":".to_vec()));
        assert_eq!(ask().await, Err(Refusal::Trouble(Unreachable::InvalidResponse)));
        fake.on_feature(|_, _| Told::Stream("application/json", format!("{{\"a\":\"{}\"}}", "x".repeat(MAX_ANSWER)).into()));
        assert_eq!(ask().await, Err(Refusal::Trouble(Unreachable::ResponseTooLarge)));
    }

    #[tokio::test]
    async fn an_act_the_plugin_received_is_never_sent_again() {
        let mut fake = feature().await;
        fake.on_feature(|_, _| Told::Broken);
        let plugin = fake.plugin();
        assert!(plugin.feature_ask(Question::Act, &json!({"press": "1"})).await.is_err());
        // It dies in the middle of one.
        fake.on_feature(|_, _| Told::Json(json!({"say": "x".repeat(100)}))).cut(crate::fake::Cut::Crash(10));
        assert!(plugin.feature_ask(Question::Act, &json!({"press": "2"})).await.is_err());
        assert_eq!(fake.calls().iter().map(|call| call.question["press"].as_str().unwrap().to_owned()).collect::<Vec<_>>(), ["1", "2"]);
        // One that is gone is waited for a moment, as nothing has reached it.
        fake.stop().await;
        let started = Instant::now();
        assert_eq!(plugin.feature_ask(Question::Events, &json!({})).await, Err(Refusal::Trouble(Unreachable::Transport)));
        assert!(started.elapsed() < Duration::from_secs(1));
        assert!(plugin.feature_ask(Question::Act, &json!({})).await.is_err());
        assert!(started.elapsed() >= Duration::from_secs(3));
        assert_eq!(fake.calls().len(), 2);
    }

    #[tokio::test]
    async fn a_slow_one_costs_no_more_than_its_time() {
        let fake = feature().await;
        fake.before(|_| std::future::pending());
        let started = Instant::now();
        assert_eq!(fake.plugin().feature_ask(Question::Home, &json!({})).await, Err(Refusal::Trouble(Unreachable::Timeout)));
        assert!((2..4).contains(&started.elapsed().as_secs()));
    }

    #[tokio::test]
    async fn news_is_held_until_there_is_some() {
        let fake = feature().await;
        let plugin = fake.plugin();
        let first = plugin.news(None, 0, 1).await.unwrap();
        assert!(!first.epoch.is_empty() && first.entries.is_empty(), "a new epoch is told at once");
        let waiting = {
            let (plugin, epoch) = (plugin.clone(), first.epoch.clone());
            tokio::spawn(async move { plugin.news(Some(&epoch), 0, 20).await.unwrap() })
        };
        while fake.count("news") < 2 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let started = Instant::now();
        fake.board().changed("everyone", &["garden", "plant/p42", "../x y"]);
        let news = waiting.await.unwrap();
        assert!(started.elapsed() < Duration::from_secs(5));
        assert_eq!(news.entries, [Entry { n: 1, to: "everyone".into(), changed: vec!["garden".into(), "plant/p42".into()], notice: None }]);
        fake.board().tell(json!({"to": "m_1", "notice": {"key": "a"}}));
        let next = plugin.news(Some(&first.epoch), 1, 1).await.unwrap().entries;
        assert_eq!((next.len(), next[0].n, next[0].notice.clone()), (1, 2, Some(json!({"key": "a"}))));
        assert!(plugin.news(Some(&first.epoch), 2, 0).await.unwrap().entries.is_empty());
        // Mint comes back after the plugin started again, and gets all there is.
        assert_eq!(plugin.news(Some("another"), 2, 20).await.unwrap().entries.len(), 2);
    }

    #[tokio::test]
    async fn one_program_can_bring_music_and_a_feature_and_pictures() {
        let fake = Fake::feature("garden", "Garden", &[crate::CATALOG], Path::new("/x")).await;
        fake.on_catalog(|path| match path {
            "manifest.json" => Told::Json(json!({"id": "garden"})),
            "art/bed/1.png" => Told::File("image/png", vec![1, 2]),
            _ => Told::Missing,
        });
        fake.on_feature(|_, _| Told::Json(json!({"card": null})));
        let plugin = fake.plugin();
        assert!(plugin.does(crate::CATALOG) && plugin.does(crate::FEATURE));
        assert!(plugin.feature_ask(Question::Home, &json!({})).await.is_ok());
        let at = |path: &str| crate::catalog::home().join(path).unwrap();
        assert_eq!(plugin.fetch(&at("art/bed/1.png"), 10).await.unwrap(), [1, 2]);
        assert!(plugin.fetch(&at("manifest.json"), 1000).await.is_ok());
        let only = feature().await;
        only.on_catalog(|_| Told::File("image/png", vec![3]));
        assert_eq!(only.plugin().fetch(&at("art/a.png"), 10).await.unwrap(), [3]);
        assert!(only.plugin().fetch(&at("manifest.json"), 10).await.is_err(), "it has no music");
    }

    #[test]
    fn about_tells_of_other_programs_and_nonsense_breaks_nothing() {
        let about = |services: Value| {
            let about = json!({"id": "a", "name": "A", "version": "1", "protocol": 2, "does": [], "services": services});
            serde_json::from_value::<About>(about).unwrap().services
        };
        assert_eq!(about(json!([{"id": "painter", "state": "running", "since": 5}, 7, {"id": 1}])), [Service {
            id: "painter".into(),
            state: "running".into(),
            since: Some(5),
            note: String::new()
        }]);
        assert!(about(json!("x")).is_empty());
        let old = serde_json::from_value::<About>(json!({"id": "a", "name": "A", "version": "1", "protocol": 2, "does": []})).unwrap();
        assert!(old.services.is_empty());
    }
}
