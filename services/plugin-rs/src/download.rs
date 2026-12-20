//! Downloading audio and video: what a plugin answers, and how Mint asks it.

use crate::{
    catalog::Quality,
    files::FileExt,
    frames::{Frames, Kind},
    local::{Plugin, Unreachable},
    wire::{Video, WireError},
};
use bytes::Bytes;
use serde::{Deserialize, Serialize};
use std::{fmt, fs::File, sync::Arc, time::Duration};
use tokio::time::timeout;

pub use crate::valid_video_id;

/// Upper bound for one audio file, and for each half of a video.
pub const MAX_BYTES: u64 = 512 * 1024 * 1024;
/// Longer than any download may take; callers have shorter limits of their own.
const LIMIT: Duration = Duration::from_secs(900);
/// How long a working plugin may say nothing at all.
const SILENCE: Duration = Duration::from_secs(60);
/// A song has few attempts, so a plugin that is just restarting must not cost it one.
const PATIENCE: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Container {
    WebM,
    Mp4,
}

/// How a plugin got the audio: by itself, or with a helper program (`ytdlp`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Strategy {
    #[default]
    Native,
    YtDlp,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Download {
    pub bytes: u64,
    #[serde(default)]
    pub strategy: Strategy,
    /// Who the source was asked as.
    #[serde(default)]
    pub client: String,
    pub itag: Option<u32>,
    pub container: Option<Container>,
    #[serde(default, rename = "elapsed_ms", with = "milliseconds")]
    pub elapsed: Duration,
}

mod milliseconds {
    use serde::{Deserialize, Deserializer, Serializer};
    use std::time::Duration;

    pub fn serialize<S: Serializer>(value: &Duration, to: S) -> Result<S::Ok, S::Error> {
        to.serialize_u64(value.as_millis() as u64)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<Duration, D::Error> {
        u64::deserialize(from).map(Duration::from_millis)
    }
}

/// What a download would fetch, without fetching it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioOffer {
    pub codec: String,
    pub content_length: Option<u64>,
    /// What Mint compares with other sources.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quality: Option<Quality>,
}

impl AudioOffer {
    /// What it would be like. Older plugins only name the codec and the size.
    pub fn quality(&self) -> Quality {
        if let Some(quality) = &self.quality {
            return quality.clone();
        }
        let codec = self.codec.split('.').next().unwrap_or_default();
        let codec = if codec == "mp4a" { "aac" } else { codec };
        let known = matches!(codec, "aac" | "opus" | "vorbis" | "mp3");
        Quality { codec: known.then(|| codec.to_owned()), lossless: known.then_some(false), bytes: self.content_length, ..Quality::default() }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Progress {
    pub downloaded: u64,
    pub total: Option<u64>,
}

pub type ProgressFn = Arc<dyn Fn(Progress) + Send + Sync>;

/// The sizes of a video's two files, sent after them.
#[derive(Serialize, Deserialize)]
pub(crate) struct VideoSizes {
    pub picture: u64,
    pub soundtrack: u64,
}

/// How good `bitrate` sounds in `codec`, on AAC's scale. Opus needs about a third less for the
/// same result, so it wins at similar rates while a clearly better AAC stream still beats it.
pub fn effective_bitrate(codec: &str, bitrate: u64) -> u64 {
    if codec == "opus" {
        bitrate.saturating_mul(7) / 5
    } else {
        bitrate
    }
}

/// Errors never include URLs, video metadata or upstream bodies.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(into = "WireError")]
pub enum Error {
    InvalidVideoId,
    InvalidConfig(&'static str),
    /// Removed, private or otherwise permanently unavailable. Native
    /// clients report this only for a concrete cause (private, removed,
    /// deleted, terminated account); a generic player `ERROR` is
    /// [`Error::Unplayable`] because sources use it for per-client refusals.
    Unavailable,
    AgeRestricted,
    /// Region, rights or other upstream playback refusal.
    Unplayable,
    Live,
    /// The source asked for sign-in to prove the client is not a bot.
    BotCheck,
    NoAudioFormat,
    /// Media host refused the stream (commonly a PO-token requirement).
    Forbidden,
    RateLimited,
    Http(u16),
    Transport,
    Timeout,
    InvalidResponse,
    TooLarge,
    LengthMismatch,
    Io,
    YtDlpMissing,
    YtDlpFailed,
}

impl Error {
    /// True when retrying later with the same tools cannot help.
    pub fn is_permanent(self) -> bool {
        matches!(
            self,
            Self::InvalidVideoId
                | Self::Unavailable
                | Self::AgeRestricted
                | Self::Unplayable
                | Self::Live
                | Self::NoAudioFormat
                | Self::TooLarge
        )
    }

    /// True when no other client or strategy can succeed either. Other
    /// playability errors are client-specific often enough that every
    /// strategy is still tried.
    pub fn is_final(self) -> bool {
        matches!(
            self,
            Self::InvalidVideoId | Self::AgeRestricted | Self::Live | Self::TooLarge
        )
    }

    /// Ranking used to combine failures across clients and strategies.
    ///
    /// Content-level verdicts (removed/private, age, live, size) are
    /// authoritative for every strategy and always win. Transient failures
    /// (rate limits, bot checks, refused media, network, timeouts, helper
    /// crashes) outrank strategy-specific refusals such as `Unplayable` from
    /// one client or `NoAudioFormat`: when another strategy failed only
    /// transiently, the refusal is not evidence that the video is unobtainable,
    /// so the combined error stays retryable. Callers bound those retries.
    /// `Unplayable`/`NoAudioFormat` stay permanent when every strategy that
    /// ran agrees (or none failed transiently).
    ///
    /// `Unavailable` therefore needs concrete evidence: a native client
    /// naming a private/removed/terminated video, or the helper program (which runs its
    /// own multi-client extraction) reporting the video unavailable. A
    /// generic native `ERROR` is only `Unplayable`, so it is permanent only
    /// when nothing else failed transiently (e.g. native-only mode where
    /// every client returned it, or the helper also refused without a verdict).
    fn weight(self) -> u8 {
        match self {
            Self::AgeRestricted => 9,
            Self::Unavailable => 8,
            Self::InvalidVideoId | Self::Live | Self::TooLarge => 7,
            Self::BotCheck | Self::RateLimited => 6,
            Self::Forbidden => 5,
            Self::Http(_)
            | Self::Transport
            | Self::Timeout
            | Self::InvalidResponse
            | Self::LengthMismatch
            | Self::Io
            | Self::YtDlpFailed => 4,
            Self::Unplayable => 3,
            Self::NoAudioFormat => 2,
            Self::InvalidConfig(_) => 1,
            Self::YtDlpMissing => 0,
        }
    }

    /// Combine the errors of two failed attempts into the one to report.
    /// Ties keep `self`, the earlier attempt.
    pub fn combine(self, other: Self) -> Self {
        if other.weight() > self.weight() {
            other
        } else {
            self
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidVideoId => f.write_str("invalid song id"),
            Self::InvalidConfig(field) => write!(f, "invalid download {field}"),
            Self::Unavailable => f.write_str("the video is unavailable"),
            Self::AgeRestricted => f.write_str("the video is age-restricted"),
            Self::Unplayable => f.write_str("the video is not playable from this server"),
            Self::Live => f.write_str("live streams are not supported"),
            Self::BotCheck => f.write_str("the source asked for a bot check"),
            Self::NoAudioFormat => f.write_str("no directly playable audio format"),
            Self::Forbidden => f.write_str("the media host refused the stream"),
            Self::RateLimited => f.write_str("the source is limiting requests"),
            Self::Http(status) => write!(f, "the source answered with HTTP status {status}"),
            Self::Transport => f.write_str("the source could not be reached"),
            Self::Timeout => f.write_str("the source timed out"),
            Self::InvalidResponse => f.write_str("invalid answer from the source"),
            Self::TooLarge => f.write_str("audio exceeds the size limit"),
            Self::LengthMismatch => f.write_str("audio length mismatch"),
            Self::Io => f.write_str("audio file write failed"),
            Self::YtDlpMissing => f.write_str("the plugin’s downloader is missing"),
            Self::YtDlpFailed => f.write_str("the plugin’s downloader failed"),
        }
    }
}

impl std::error::Error for Error {}

/// Asks a plugin. Cheap to clone; dropping a call cancels it in the plugin too.
#[derive(Clone, Debug)]
pub struct Downloader(Plugin);

impl Downloader {
    pub fn new(plugin: Plugin) -> Self {
        Self(plugin)
    }

    /// The best audio there is, found and tried but not fetched.
    pub async fn resolve_audio(&self, video_id: &str) -> Result<AudioOffer, Error> {
        self.0
            .ask("download/resolve", &question(video_id)?, PATIENCE, LIMIT)
            .await
    }

    /// Download the best audio into `file`, which must be empty and writable. On failure the file
    /// may contain partial data; truncate it.
    pub async fn download(
        &self,
        video_id: &str,
        file: &File,
        progress: Option<ProgressFn>,
    ) -> Result<Download, Error> {
        let (end, [bytes, _]) = self
            .receive("download/audio", video_id, &[file], progress)
            .await?;
        let download: Download =
            serde_json::from_slice(&end).map_err(|_| Error::InvalidResponse)?;
        match bytes {
            // Nothing at all is a plugin that fails, not a song without audio.
            0 => Err(Error::InvalidResponse),
            _ if bytes != download.bytes => Err(Error::LengthMismatch),
            _ => Ok(download),
        }
    }

    /// Download a video's picture and its soundtrack into two empty files.
    pub async fn download_video(
        &self,
        video_id: &str,
        picture: &File,
        soundtrack: &File,
    ) -> Result<(), Error> {
        let (end, arrived) = self
            .receive("download/video", video_id, &[picture, soundtrack], None)
            .await?;
        let sizes: VideoSizes =
            serde_json::from_slice(&end).map_err(|_| Error::InvalidResponse)?;
        if arrived.contains(&0) {
            return Err(Error::InvalidResponse);
        }
        if arrived != [sizes.picture, sizes.soundtrack] {
            return Err(Error::LengthMismatch);
        }
        Ok(())
    }

    async fn receive(
        &self,
        path: &str,
        video_id: &str,
        files: &[&File],
        progress: Option<ProgressFn>,
    ) -> Result<(Bytes, [u64; 2]), Error> {
        let question = question(video_id)?;
        for file in files {
            file.set_len(0).map_err(|_| Error::Io)?;
        }
        let work = async {
            let mut response = timeout(SILENCE, self.0.post(path, &question, PATIENCE))
                .await
                .map_err(|_| Error::Timeout)??;
            let mut frames = Frames::default();
            let mut written = [0u64; 2];
            loop {
                let piece = timeout(SILENCE, response.chunk())
                    .await
                    .map_err(|_| Error::Timeout)?
                    .map_err(Unreachable::from)?
                    // It ended before saying how it went.
                    .ok_or(Error::Transport)?;
                frames.push(&piece);
                while let Some((kind, data)) =
                    frames.next().map_err(|_| Error::InvalidResponse)?
                {
                    match kind {
                        Kind::Alive => {}
                        Kind::Progress => {
                            let now = serde_json::from_slice(&data)
                                .map_err(|_| Error::InvalidResponse)?;
                            if let Some(progress) = &progress {
                                progress(now);
                            }
                        }
                        Kind::First | Kind::Second => {
                            let index = usize::from(kind == Kind::Second);
                            let file = files.get(index).ok_or(Error::InvalidResponse)?;
                            let at = written[index];
                            // Not `TooLarge`: a plugin says so itself, and that one is final.
                            if data.len() as u64 > MAX_BYTES - at {
                                return Err(Error::InvalidResponse);
                            }
                            file.write_all_at(&data, at).map_err(|_| Error::Io)?;
                            written[index] += data.len() as u64;
                        }
                        Kind::Done => return Ok((data, written)),
                        Kind::Failed => {
                            return Err(
                                serde_json::from_slice(&data).unwrap_or(Error::InvalidResponse)
                            )
                        }
                    }
                }
            }
        };
        timeout(LIMIT, work).await.unwrap_or(Err(Error::Timeout))
    }
}

fn question(video_id: &str) -> Result<Video, Error> {
    if !valid_video_id(video_id) {
        return Err(Error::InvalidVideoId);
    }
    Ok(Video {
        video_id: video_id.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transient_failures_outrank_strategy_specific_refusals() {
        use Error::*;
        let transient = [
            RateLimited,
            BotCheck,
            Forbidden,
            Timeout,
            Transport,
            Http(503),
            InvalidResponse,
            YtDlpFailed,
        ];
        for weak in [Unplayable, NoAudioFormat] {
            for t in transient {
                assert_eq!(weak.combine(t), t, "{weak:?} then {t:?}");
                assert_eq!(t.combine(weak), t, "{t:?} then {weak:?}");
                assert!(!weak.combine(t).is_permanent());
            }
            // Agreement between strategies stays permanent.
            assert_eq!(weak.combine(weak), weak);
            assert_eq!(weak.combine(YtDlpMissing), weak);
        }
        assert_eq!(NoAudioFormat.combine(Unplayable), Unplayable);
        for definitive in [Unavailable, AgeRestricted, Live, TooLarge] {
            for other in transient.into_iter().chain([Unplayable, NoAudioFormat]) {
                assert_eq!(definitive.combine(other), definitive);
                assert_eq!(other.combine(definitive), definitive);
            }
            assert!(definitive.is_permanent());
        }
    }

    #[test]
    fn opus_counts_for_more_than_aac_at_the_same_rate() {
        assert_eq!(effective_bitrate("opus", 100_000), 140_000);
        assert_eq!(effective_bitrate("mp4a.40.2", 100_000), 100_000);
        assert_eq!(effective_bitrate("opus", u64::MAX), u64::MAX / 5);
    }

    #[test]
    fn results_round_trip() {
        let download = Download {
            bytes: MAX_BYTES,
            strategy: Strategy::YtDlp,
            client: "account".into(),
            itag: Some(251),
            container: Some(Container::Mp4),
            elapsed: Duration::from_millis(1234),
        };
        let json = serde_json::to_string(&download).unwrap();
        assert_eq!(
            json,
            r#"{"bytes":536870912,"strategy":"ytdlp","client":"account","itag":251,"container":"mp4","elapsed_ms":1234}"#
        );
        assert_eq!(serde_json::from_str::<Download>(&json).unwrap(), download);
        // What older plugins and an older Mint say.
        let mut offer = AudioOffer { codec: "opus".into(), content_length: None, quality: None };
        let json = serde_json::to_string(&offer).unwrap();
        assert_eq!(json, r#"{"codec":"opus","content_length":null}"#);
        assert_eq!(serde_json::from_str::<AudioOffer>(&json).unwrap(), offer);
        assert_eq!(offer.quality(), Quality { codec: Some("opus".into()), lossless: Some(false), ..Quality::default() });
        offer.quality = Some(Quality { codec: Some("opus".into()), bitrate: Some(141), ..Quality::default() });
        let json = serde_json::to_string(&offer).unwrap();
        assert_eq!(serde_json::from_str::<AudioOffer>(&json).unwrap(), offer);
        assert_eq!(offer.quality().bitrate, Some(141), "what the plugin says comes first");
    }
}
