//! The JSON and headers both sides share.

use crate::{download, music, music::MusicKind};
use serde::{Deserialize, Deserializer, Serialize};

pub const PROTOCOL: u32 = 2;
pub(crate) const PROTOCOL_HEADER: &str = "x-mint-plugin-protocol";
/// `background` when nobody is waiting for the answer; left out otherwise.
pub(crate) const PRIORITY_HEADER: &str = "x-mint-priority";
pub(crate) const BACKGROUND: &str = "background";
/// Upper bound for one JSON answer.
pub(crate) const MAX_ANSWER: usize = 16 * 1024 * 1024;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct About {
    pub id: String,
    pub name: String,
    pub version: String,
    pub protocol: u32,
    pub does: Vec<String>,
    /// What went wrong lately without failing a request, oldest first.
    #[serde(default)]
    pub troubles: Vec<Trouble>,
    /// Programs of its own that a feature runs.
    #[serde(default, skip_serializing_if = "Vec::is_empty", deserialize_with = "crate::feature::services")]
    pub services: Vec<crate::feature::Service>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Trouble {
    /// Unix time in milliseconds. Always later than that of the trouble before, so whoever
    /// remembers the last one it saw knows which are new.
    pub at: u64,
    pub message: String,
}

/// Every JSON answer says which of the two it is, so that an empty one can't pass for a result.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Answer<T, E> {
    Ok(T),
    Error(E),
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Search {
    pub query: String,
    pub kind: MusicKind,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Mixed {
    pub query: String,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct More {
    pub token: String,
    pub kind: MusicKind,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Token {
    pub token: String,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Browse {
    pub browse_id: String,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Songs {
    pub browse_id: String,
    pub limit: usize,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Video {
    pub video_id: String,
}

/// An error on the wire. A code this version doesn't know becomes `InvalidResponse`, which is
/// always worth another try.
#[derive(Default, Serialize, Deserialize)]
pub(crate) struct WireError {
    code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    status: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    retry_after_seconds: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    field: Option<String>,
}

impl WireError {
    fn new(code: &str) -> Self {
        Self {
            code: code.into(),
            ..Self::default()
        }
    }

    fn field(&self, known: &[&'static str], other: &'static str) -> &'static str {
        let field = self.field.as_deref();
        known
            .iter()
            .find(|known| Some(**known) == field)
            .unwrap_or(&other)
    }
}

impl From<music::Error> for WireError {
    fn from(error: music::Error) -> Self {
        use music::Error::*;
        match error {
            InvalidInput(field) => Self {
                field: Some(field.into()),
                ..Self::new("invalid_input")
            },
            Transport => Self::new("transport"),
            Timeout => Self::new("timeout"),
            Http {
                status,
                retry_after_seconds,
            } => Self {
                status: Some(status),
                retry_after_seconds,
                ..Self::new("http")
            },
            ResponseTooLarge => Self::new("response_too_large"),
            InvalidResponse => Self::new("invalid_response"),
        }
    }
}

impl From<WireError> for music::Error {
    fn from(error: WireError) -> Self {
        const FIELDS: [&str; 10] = [
            "query",
            "continuation",
            "artist ID",
            "album ID",
            "playlist ID",
            "video ID",
            "channel ID",
            "limit",
            "page token",
            "API key",
        ];
        match (error.code.as_str(), error.status) {
            ("invalid_input", _) => Self::InvalidInput(error.field(&FIELDS, "request")),
            ("transport", _) => Self::Transport,
            ("timeout", _) => Self::Timeout,
            ("http", Some(status)) => Self::Http {
                status,
                retry_after_seconds: error.retry_after_seconds,
            },
            ("response_too_large", _) => Self::ResponseTooLarge,
            _ => Self::InvalidResponse,
        }
    }
}

// Not derived: serde would take the field names, which are static, from the input.
impl<'de> Deserialize<'de> for music::Error {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        WireError::deserialize(from).map(Into::into)
    }
}

impl<'de> Deserialize<'de> for download::Error {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        WireError::deserialize(from).map(Into::into)
    }
}

/// The codes of the download errors that say nothing but their name.
const PLAIN: [(&str, download::Error); 17] = {
    use download::Error::*;
    [
        ("invalid_video_id", InvalidVideoId),
        ("unavailable", Unavailable),
        ("age_restricted", AgeRestricted),
        ("unplayable", Unplayable),
        ("live", Live),
        ("bot_check", BotCheck),
        ("no_audio_format", NoAudioFormat),
        ("forbidden", Forbidden),
        ("rate_limited", RateLimited),
        ("transport", Transport),
        ("timeout", Timeout),
        ("invalid_response", InvalidResponse),
        ("too_large", TooLarge),
        ("length_mismatch", LengthMismatch),
        ("io", Io),
        ("ytdlp_missing", YtDlpMissing),
        ("ytdlp_failed", YtDlpFailed),
    ]
};

impl From<download::Error> for WireError {
    fn from(error: download::Error) -> Self {
        match error {
            download::Error::InvalidConfig(field) => Self {
                field: Some(field.into()),
                ..Self::new("invalid_config")
            },
            download::Error::Http(status) => Self {
                status: Some(status),
                ..Self::new("http")
            },
            plain => Self::new(
                PLAIN
                    .iter()
                    .find(|(_, error)| *error == plain)
                    .map_or("invalid_response", |(code, _)| code),
            ),
        }
    }
}

impl From<WireError> for download::Error {
    fn from(error: WireError) -> Self {
        const FIELDS: [&str; 7] = [
            "concurrency",
            "chunk size",
            "byte limit",
            "retries",
            "client list",
            "yt-dlp binary",
            "yt-dlp JS runtime",
        ];
        match (error.code.as_str(), error.status) {
            ("invalid_config", _) => Self::InvalidConfig(error.field(&FIELDS, "setting")),
            ("http", Some(status)) => Self::Http(status),
            (code, _) => PLAIN
                .iter()
                .find(|(known, _)| *known == code)
                .map_or(Self::InvalidResponse, |(_, error)| *error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::de::DeserializeOwned;
    use std::fmt::Debug;

    fn same<T: Serialize + DeserializeOwned + PartialEq + Debug>(value: T) {
        let json = serde_json::to_string(&value).unwrap();
        assert_eq!(serde_json::from_str::<T>(&json).unwrap(), value, "{json}");
    }

    #[test]
    fn every_error_arrives_as_itself() {
        use music::Error as M;
        for error in [
            M::InvalidInput("query"),
            M::InvalidInput("video ID"),
            M::Transport,
            M::Timeout,
            M::Http { status: 429, retry_after_seconds: Some(3600) },
            M::Http { status: 500, retry_after_seconds: None },
            M::ResponseTooLarge,
            M::InvalidResponse,
        ] {
            same(error);
        }
        for (_, error) in PLAIN {
            same(error);
        }
        same(download::Error::Http(503));
        same(download::Error::InvalidConfig("yt-dlp binary"));
        assert_eq!(
            serde_json::to_string(&M::Http { status: 429, retry_after_seconds: Some(60) }).unwrap(),
            r#"{"code":"http","status":429,"retry_after_seconds":60}"#
        );
    }

    #[test]
    fn an_unknown_error_is_never_final() {
        for json in [r#"{"code":"new"}"#, r#"{"code":"http"}"#, r#"{"code":""}"#] {
            assert_eq!(serde_json::from_str::<music::Error>(json).unwrap(), music::Error::InvalidResponse);
            let error: download::Error = serde_json::from_str(json).unwrap();
            assert_eq!(error, download::Error::InvalidResponse);
            assert!(!error.is_permanent());
        }
        assert_eq!(
            serde_json::from_str::<music::Error>(r#"{"code":"invalid_input","field":"x"}"#).unwrap(),
            music::Error::InvalidInput("request")
        );
    }

    #[test]
    fn about_round_trips_and_troubles_may_be_left_out() {
        let about = About {
            id: "youtube".into(),
            name: "YouTube".into(),
            version: "1".into(),
            protocol: PROTOCOL,
            does: vec!["music".into()],
            troubles: vec![Trouble { at: 1, message: "late".into() }],
            services: vec![crate::feature::Service { id: "painter".into(), state: "running".into(), since: Some(1), note: "fine".into() }],
        };
        same(about);
        let short = r#"{"id":"a","name":"A","version":"1","protocol":2,"does":[]}"#;
        assert!(serde_json::from_str::<About>(short).unwrap().troubles.is_empty());
    }
}
