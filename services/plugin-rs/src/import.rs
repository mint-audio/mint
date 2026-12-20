//! Music that people bring over from another service: the plugin reads the service, Mint does everything after that.
//! The plugin remembers nothing. What it wants to have again, a sign-in or how far it got, Mint keeps for it and hands
//! back. `docs/writing-plugins.md` has the addresses and answers.

use crate::local::{bytes, Plugin, Unreachable};
use reqwest::StatusCode;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{fmt, time::Duration};
use tokio::time::timeout;

/// What a plugin can do, as written in `does`.
pub const IMPORT: &str = "import";
/// Songs in one answer, and bytes.
pub const MAX_SONGS: usize = 10_000;
const MAX_ANSWER: usize = 8 << 20;
/// What Mint keeps for the plugin.
pub const MAX_TOKEN: usize = 8_000;
pub const MAX_KEEP: usize = 4_000;
const MAX_AFTER: usize = 1_000;
const LONGEST: usize = 300;
/// Phones give up on a request soon after this.
const LIMIT: Duration = Duration::from_secs(22);

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Song {
    pub title: String,
    pub artists: Vec<String>,
    pub album: Option<String>,
    pub duration_ms: Option<i32>,
    pub isrc: Option<String>,
    /// Why this one can't be brought over.
    pub unavailable: Option<String>,
}

/// What is behind a link.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Found {
    /// Names the list across imports, so bringing it over again tops up the same playlist.
    pub key: String,
    pub title: String,
    pub songs: Vec<Song>,
    pub note: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Liked,
    Album,
    Playlist,
}

impl Kind {
    pub fn word(self) -> &'static str {
        match self {
            Self::Liked => "liked",
            Self::Album => "album",
            Self::Playlist => "playlist",
        }
    }

    pub fn of(word: &str) -> Option<Self> {
        [Self::Liked, Self::Album, Self::Playlist].into_iter().find(|kind| kind.word() == word)
    }
}

/// One thing in somebody's library.
#[derive(Clone, Debug, PartialEq)]
pub struct List {
    pub kind: Kind,
    pub id: String,
    pub title: String,
    pub owner: Option<String>,
    /// Of an album.
    pub artists: Vec<String>,
    pub total: i32,
}

/// Part of an answer. `next` goes back to the plugin for the part after it.
#[derive(Clone, Debug, PartialEq)]
pub struct Part<T> {
    pub entries: Vec<T>,
    pub next: Option<String>,
    /// Something people should know about what is missing.
    pub warning: Option<String>,
}

/// Where somebody signs in, and what the plugin needs when they come back.
#[derive(Clone, Debug, PartialEq)]
pub struct SignIn {
    pub url: String,
    pub keep: String,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Why {
    RateLimited,
    Denied,
    Expired,
    /// Only this one thing can't be read.
    Missing,
    #[default]
    #[serde(other)]
    Unavailable,
}

impl Why {
    pub fn word(self) -> &'static str {
        match self {
            Self::RateLimited => "rate_limited",
            Self::Denied => "denied",
            Self::Expired => "expired",
            Self::Missing | Self::Unavailable => "unavailable",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Refusal {
    /// Something for the person who asked.
    Said { error: String, why: Why },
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
            Self::Said { error, .. } => f.write_str(error),
            Self::Trouble(reason) => reason.fmt(f),
        }
    }
}

/// One line of at most `max` bytes, without control characters.
pub fn line(value: &str, max: usize) -> String {
    let words: String = value.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut end = words.len().min(max);
    while !words.is_char_boundary(end) {
        end -= 1;
    }
    words[..end].trim().to_owned()
}

fn text(given: &Value, max: usize) -> Option<String> {
    Some(line(given.as_str()?, max)).filter(|text| !text.is_empty())
}

/// What goes back to the plugin as it came.
fn opaque(given: &Value, max: usize) -> Option<String> {
    given.as_str().filter(|text| !text.is_empty() && text.len() <= max && !text.contains('\0')).map(str::to_owned)
}

fn names(given: &Value) -> Vec<String> {
    given.as_array().into_iter().flatten().filter_map(|name| text(name, 500)).take(16).collect()
}

impl Song {
    /// One without a title is left out.
    fn read(given: &Value) -> Option<Self> {
        Some(Self {
            title: text(&given["title"], 500)?,
            artists: names(&given["artists"]),
            album: text(&given["album"], 500),
            duration_ms: given["durationMs"].as_i64().filter(|ms| (1_000..=86_400_000).contains(ms)).map(|ms| ms as i32),
            isrc: given["isrc"].as_str().filter(|code| (5..=32).contains(&code.len()) && code.bytes().all(|b| b.is_ascii_alphanumeric())).map(str::to_owned),
            unavailable: text(&given["unavailable"], LONGEST),
        })
    }
}

impl List {
    fn read(given: &Value) -> Option<Self> {
        Some(Self {
            kind: Kind::of(given["kind"].as_str()?)?,
            id: opaque(&given["id"], 200)?,
            title: text(&given["title"], 500)?,
            owner: text(&given["owner"], 500),
            artists: names(&given["artists"]),
            total: given["total"].as_i64().unwrap_or(0).clamp(0, 1_000_000) as i32,
        })
    }
}

fn part<T>(answer: &Value, name: &str, read: fn(&Value) -> Option<T>) -> Result<Part<T>, Refusal> {
    let given = answer[name].as_array().filter(|given| given.len() <= MAX_SONGS).ok_or(Unreachable::InvalidResponse)?;
    let next = match &answer["next"] {
        Value::Null => None,
        next => Some(opaque(next, MAX_AFTER).ok_or(Unreachable::InvalidResponse)?),
    };
    Ok(Part { entries: given.iter().filter_map(read).collect(), next, warning: text(&answer["warning"], LONGEST) })
}

/// Asks a plugin that does `import`. `server` are its settings of this server.
impl Plugin {
    async fn import_ask(&self, what: &str, mut question: Value, server: &Value) -> Result<Value, Refusal> {
        question["server"] = server.clone();
        let ask = async {
            let response = self.post_any(&format!("import/{what}"), &question, Duration::from_secs(3)).await?;
            let status = response.status();
            if status != StatusCode::OK && status != StatusCode::UNPROCESSABLE_ENTITY {
                return Err(Unreachable::Transport.into());
            }
            let answer: Value = serde_json::from_slice(&bytes(response, MAX_ANSWER).await?).map_err(|_| Unreachable::InvalidResponse)?;
            if status == StatusCode::OK {
                return Ok(answer);
            }
            let why = serde_json::from_value(answer["why"].clone()).unwrap_or_default();
            let error = text(&answer["error"], LONGEST).ok_or(Unreachable::InvalidResponse)?;
            Err(Refusal::Said { error, why })
        };
        timeout(LIMIT, ask).await.unwrap_or(Err(Unreachable::Timeout.into()))
    }

    /// The songs behind a link to one of its websites.
    pub async fn import_link(&self, link: &str, server: &Value) -> Result<Found, Refusal> {
        let answer = self.import_ask("link", json!({"link": link}), server).await?;
        let songs = part(&answer, "songs", Song::read)?.entries;
        let key = opaque(&answer["key"], 200).ok_or(Unreachable::InvalidResponse)?;
        Ok(Found { key, title: text(&answer["title"], 200).unwrap_or_else(|| "Playlist".into()), songs, note: text(&answer["note"], LONGEST) })
    }

    /// Where somebody signs in. The service sends them back to `callback` with `state`.
    pub async fn import_sign_in(&self, callback: &str, state: &str, server: &Value) -> Result<SignIn, Refusal> {
        let answer = self.import_ask("sign-in", json!({"callback": callback, "state": state}), server).await?;
        let url = opaque(&answer["url"], 4_000).ok_or(Unreachable::InvalidResponse)?;
        Ok(SignIn { url, keep: answer["keep"].as_str().filter(|keep| keep.len() <= MAX_KEEP).unwrap_or_default().to_owned() })
    }

    /// They came back with `code`. The answer opens their library for this one import.
    pub async fn import_signed_in(&self, callback: &str, code: &str, keep: &str, server: &Value) -> Result<String, Refusal> {
        let answer = self.import_ask("signed-in", json!({"callback": callback, "code": code, "keep": keep}), server).await?;
        Ok(opaque(&answer["token"], MAX_TOKEN).ok_or(Unreachable::InvalidResponse)?)
    }

    /// What somebody can choose from.
    pub async fn import_lists(&self, token: &str, after: Option<&str>, server: &Value) -> Result<Part<List>, Refusal> {
        part(&self.import_ask("lists", json!({"token": token, "after": after}), server).await?, "lists", List::read)
    }

    /// The songs of one thing they chose.
    pub async fn import_songs(&self, token: &str, kind: Kind, id: &str, after: Option<&str>, server: &Value) -> Result<Part<Song>, Refusal> {
        let question = json!({"token": token, "kind": kind.word(), "id": id, "after": after});
        part(&self.import_ask("songs", question, server).await?, "songs", Song::read)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_are_tidied_and_wrong_ones_are_refused() {
        let song = Song::read(&json!({"title": " A\u{0}\n title ", "artists": [" ", "Artist", 5], "album": "", "durationMs": 5, "isrc": "not a code"})).unwrap();
        assert_eq!(song, Song { title: "A title".into(), artists: vec!["Artist".into()], ..Song::default() });
        assert!(Song::read(&json!({"title": " "})).is_none());
        let page = part(&json!({"songs": [{"title": "One"}, {}], "next": "50", "warning": "Some are missing."}), "songs", Song::read).unwrap();
        assert_eq!((page.entries.len(), page.next.as_deref(), page.warning.as_deref()), (1, Some("50"), Some("Some are missing.")));
        for wrong in [json!({}), json!({"songs": {}}), json!({"songs": [], "next": 5}), json!({"songs": [], "next": ""})] {
            assert!(part(&wrong, "songs", Song::read).is_err(), "{wrong}");
        }
        assert!(List::read(&json!({"kind": "podcast", "id": "x", "title": "y"})).is_none());
        assert_eq!(serde_json::from_value::<Why>(json!("rate_limited")).unwrap(), Why::RateLimited);
        assert_eq!(serde_json::from_value::<Why>(json!("new word")).unwrap(), Why::Unavailable);
        assert_eq!(line(&"é".repeat(10), 5), "éé");
    }
}
