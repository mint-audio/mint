//! Looking up music: what a plugin answers, and how Mint asks it.
//! The types began as those of one music service, which is why some names still say so.

use crate::{
    local::Plugin,
    wire::{Browse, Mixed, More, Search, Songs, Token, Video, WireError},
};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{fmt, future::Future, time::Duration};

pub use crate::valid_video_id;

/// Upper bound for one artist "all songs" read.
pub const MAX_PLAYLIST_SONGS: usize = 500;
const MAX_CONTINUATION_LEN: usize = 4096;

/// More than the slowest lookup takes: ten requests that each wait their turn, their spacing and
/// their answer for ten seconds. Callers have shorter limits of their own.
const LIMIT: Duration = Duration::from_secs(300);
/// People wait for these, so a plugin that stays away is reported soon.
const PATIENCE: Duration = Duration::from_secs(2);

tokio::task_local! {
    static BACKGROUND: ();
}

/// Runs `work` so that its lookups let every waiting listener's lookup go first.
pub async fn in_background<F: Future>(work: F) -> F::Output {
    BACKGROUND.scope((), work).await
}

/// Whether nobody is waiting for what runs now.
pub fn is_background() -> bool {
    BACKGROUND.try_with(|_| ()).is_ok()
}

/// Errors deliberately omit URLs, credentials, query text and upstream response bodies.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(into = "WireError")]
pub enum Error {
    InvalidInput(&'static str),
    Transport,
    Timeout,
    Http {
        status: u16,
        retry_after_seconds: Option<u64>,
    },
    ResponseTooLarge,
    InvalidResponse,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidInput(field) => write!(f, "invalid {field}"),
            Self::Transport => f.write_str("the source could not be reached"),
            Self::Timeout => f.write_str("the source timed out"),
            Self::Http { status, .. } => write!(f, "the source answered with HTTP status {status}"),
            Self::ResponseTooLarge => f.write_str("the answer of the source exceeded the limit"),
            Self::InvalidResponse => f.write_str("invalid answer from the source"),
        }
    }
}

impl std::error::Error for Error {}

/// Asks a plugin. Cheap to clone; dropping a call cancels it in the plugin too.
#[derive(Clone, Debug)]
pub struct Music(Plugin);

impl Music {
    pub fn new(plugin: Plugin) -> Self {
        Self(plugin)
    }

    async fn ask<T: DeserializeOwned>(&self, what: &str, question: impl Serialize) -> Result<T, Error> {
        self.0
            .ask(&format!("music/{what}"), &question, PATIENCE, LIMIT)
            .await
    }

    /// One filtered search page.
    pub async fn search_page(&self, query: &str, kind: MusicKind) -> Result<MusicPage, Error> {
        let query = search_query(query)?.to_owned();
        self.ask("search_page", Search { query, kind }).await
    }

    /// The page after the one that returned `token`.
    pub async fn search_more(&self, token: &str, kind: MusicKind) -> Result<MusicPage, Error> {
        let token = checked(token, continuation_token, "continuation")?;
        self.ask("search_more", More { token, kind }).await
    }

    /// The artists and albums of one unfiltered search, best match first.
    pub async fn search_mixed(&self, query: &str) -> Result<MusicPage, Error> {
        let query = search_query(query)?.to_owned();
        self.ask("search_mixed", Mixed { query }).await
    }

    pub async fn get_artist(&self, browse_id: &str) -> Result<Artist, Error> {
        let browse_id = checked(browse_id, artist_page_id, "artist ID")?;
        self.ask("artist", Browse { browse_id }).await
    }

    pub async fn get_album(&self, browse_id: &str) -> Result<Album, Error> {
        let browse_id = checked(browse_id, album_page_id, "album ID")?;
        self.ask("album", Browse { browse_id }).await
    }

    /// One page of a playlist, such as an artist's full songs list.
    pub async fn get_playlist_page(&self, browse_id: &str) -> Result<PlaylistPage, Error> {
        let browse_id = checked(browse_id, playlist_browse_id, "playlist ID")?;
        self.ask("playlist_page", Browse { browse_id }).await
    }

    /// The next page of a playlist, from a token returned by a previous page.
    pub async fn get_playlist_continuation(&self, token: &str) -> Result<PlaylistPage, Error> {
        let token = checked(token, continuation_token, "continuation")?;
        self.ask("playlist_continuation", Token { token }).await
    }

    /// Up to `limit` (at most [`MAX_PLAYLIST_SONGS`]) distinct playlist songs in order.
    /// `complete` is false when more remain.
    pub async fn get_playlist_songs(&self, browse_id: &str, limit: usize) -> Result<PlaylistSongs, Error> {
        let browse_id = checked(browse_id, playlist_browse_id, "playlist ID")?;
        let limit = limit.clamp(1, MAX_PLAYLIST_SONGS);
        self.ask("playlist_songs", Songs { browse_id, limit }).await
    }

    /// Every album, single and EP of an artist, newest first.
    pub async fn get_artist_releases(&self, browse_id: &str) -> Result<ArtistReleases, Error> {
        let browse_id = checked(browse_id, artist_page_id, "artist ID")?;
        self.ask("artist_releases", Browse { browse_id }).await
    }

    /// Credits of one video; empty when there are none.
    pub async fn get_credits(&self, video_id: &str) -> Result<Vec<Credit>, Error> {
        let video_id = checked(video_id, valid_video_id, "video ID")?;
        self.ask("credits", Video { video_id }).await
    }

    /// Lyrics for one video, or `None` when there are none.
    pub async fn get_lyrics(&self, video_id: &str) -> Result<Option<Lyrics>, Error> {
        let video_id = checked(video_id, valid_video_id, "video ID")?;
        let lyrics: Option<Lyrics> = self.ask("lyrics", Video { video_id }).await?;
        match lyrics {
            // A plugin says `null` when there are none.
            Some(lyrics) if lyrics.plain.is_none() && lyrics.synced_lrc.is_none() => {
                Err(Error::InvalidResponse)
            }
            lyrics => Ok(lyrics),
        }
    }
}

/// What can't be looked up is refused here, whether or not the plugin runs.
fn checked(value: &str, valid: fn(&str) -> bool, what: &'static str) -> Result<String, Error> {
    if valid(value) {
        Ok(value.to_owned())
    } else {
        Err(Error::InvalidInput(what))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MusicKind {
    Artist,
    Album,
    Song,
    Video,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub enum MusicSource {
    #[default]
    #[serde(rename = "youtube_music")]
    YouTubeMusic,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct MusicItem {
    #[serde(default)]
    pub source: MusicSource,
    pub kind: MusicKind,
    pub id: String,
    pub title: String,
    pub artist: Option<String>,
    pub album: Option<String>,
    /// Canonical 11-character ID; absent if row playback identities disagree.
    pub video_id: Option<String>,
    /// Exact bounded upstream enum, never inferred from the search kind.
    /// Missing, malformed or conflicting markers remain absent.
    pub music_video_type: Option<String>,
    /// Explicit row timestamp in 1..=86400 seconds, not an admission policy.
    /// Missing, malformed or conflicting timestamps remain absent.
    pub duration_seconds: Option<u32>,
    /// At most 16 unique upstream UC channel or MPLAUC artist browse IDs.
    /// Names do not establish IDs. Source conflicts or overflow discard this evidence.
    pub artist_ids: Vec<String>,
    /// Largest allowlisted HTTPS row thumbnail; Google image sizes are normalized to 544px squares.
    pub thumbnail_url: Option<String>,
    /// Album rows only: one unambiguous four-digit release year from the row subtitle.
    pub year: Option<String>,
    /// Album rows only: `album`, `single` or `ep` from an explicit subtitle marker or, on artist
    /// pages, the "Albums"/"Singles" shelf the row came from.
    pub album_type: Option<String>,
    /// Row carries the source's explicit badge. Clean edits never do.
    pub explicit: bool,
}

impl MusicItem {
    /// See [`audio_verified`].
    pub fn is_audio_verified(&self) -> bool {
        audio_verified(
            self.video_id.as_deref(),
            self.music_video_type.as_deref(),
            self.duration_seconds,
            &self.artist_ids,
        )
    }
}

/// Upstream official-audio classification (art track `MUSIC_VIDEO_TYPE_ATV` or official
/// music video `MUSIC_VIDEO_TYPE_OMV`) with bounded duration and explicit artist browse IDs.
/// Not a rights, audio-content or recording-identity assertion.
pub fn audio_verified(
    video_id: Option<&str>,
    music_video_type: Option<&str>,
    duration_seconds: Option<u32>,
    artist_ids: &[String],
) -> bool {
    video_id.is_some_and(valid_video_id)
        && matches!(
            music_video_type,
            Some("MUSIC_VIDEO_TYPE_ATV" | "MUSIC_VIDEO_TYPE_OMV")
        )
        && duration_seconds.is_some_and(|seconds| (1..=3600).contains(&seconds))
        && !artist_ids.is_empty()
        && artist_ids.iter().all(|id| artist_browse_id(id))
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct MusicPage {
    pub items: Vec<MusicItem>,
    pub has_more: bool,
    /// What [`Music::search_more`] needs to read the next page.
    pub continuation: Option<String>,
    /// The upstream's spelling of a query it thinks is misspelled.
    pub corrected: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Artist {
    #[serde(default)]
    pub source: MusicSource,
    /// The requested browse ID, not a subscription-channel replacement.
    pub browse_id: String,
    pub name: String,
    pub radio_playlist_id: Option<String>,
    /// Largest allowlisted HTTPS artist header image, if any.
    pub thumbnail_url: Option<String>,
    /// Items in each supported shelf, in upstream order; unknown shelves are ignored.
    pub items: Vec<MusicItem>,
    /// The songs shelf's full-list playlist browse ID (`VL…`), when it is unambiguous.
    pub songs_browse_id: Option<String>,
    /// Where the releases that the page leaves out are listed.
    #[serde(default)]
    pub release_lists: Vec<ReleaseList>,
}

/// Link from an artist page to all of the artist's albums, or to all singles and EPs.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ReleaseList {
    pub release_type: String,
    pub browse_id: String,
    pub params: String,
}

/// An artist's albums, singles and EPs, newest first.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ArtistReleases {
    pub browse_id: String,
    pub name: String,
    pub items: Vec<MusicItem>,
    /// False when the artist has more than Mint reads.
    pub complete: bool,
}

/// One playlist browse response: playable song rows plus the next-page token, if any.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PlaylistPage {
    /// The playlist's own name; only its first page carries one.
    pub title: Option<String>,
    /// Rows parsed as songs with the same evidence rules as [`MusicItem`]; greyed-out or
    /// unidentifiable rows are skipped.
    pub items: Vec<MusicItem>,
    pub continuation: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PlaylistSongs {
    pub browse_id: String,
    pub title: Option<String>,
    pub items: Vec<MusicItem>,
    pub complete: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TrackOccurrence {
    /// One-based position in this response, even for repeated video IDs.
    pub position: usize,
    pub video_id: Option<String>,
    pub title: String,
    /// True only when the upstream marks this row as greyed out.
    pub unavailable: bool,
    /// Same evidence rules as [`MusicItem`]; absent unless `video_id` is canonical and
    /// every playback endpoint in the row agrees with it.
    pub music_video_type: Option<String>,
    pub duration_seconds: Option<u32>,
    /// Row artist credit, else the album header artist when the row names none.
    pub artist: Option<String>,
    /// Row artist browse IDs, else album header IDs when the row names no artist.
    /// Empty when the row playback evidence is absent.
    pub artist_ids: Vec<String>,
    /// Row carries the source's explicit badge.
    pub explicit: bool,
}

impl TrackOccurrence {
    /// See [`audio_verified`].
    pub fn is_audio_verified(&self) -> bool {
        audio_verified(
            self.video_id.as_deref(),
            self.music_video_type.as_deref(),
            self.duration_seconds,
            &self.artist_ids,
        )
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Album {
    #[serde(default)]
    pub source: MusicSource,
    pub browse_id: String,
    pub title: String,
    /// Largest allowlisted HTTPS album header cover, if any.
    pub thumbnail_url: Option<String>,
    /// Header strapline display text, e.g. "Artist A & Artist B".
    pub artist: Option<String>,
    /// At most 16 unique header strapline artist browse IDs; never inferred from names.
    pub artist_ids: Vec<String>,
    /// One unambiguous four-digit year from the header subtitle.
    pub year: Option<String>,
    /// Leading header subtitle label such as "Album", "Single" or "EP".
    pub album_type: Option<String>,
    pub tracks: Vec<TrackOccurrence>,
}

/// One heading such as "Written by" and the people under it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Credit {
    pub role: String,
    pub names: Vec<String>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct Lyrics {
    pub plain: Option<String>,
    /// LRC (`[mm:ss.xx] line`); only set when upstream supplies line timings.
    pub synced_lrc: Option<String>,
    /// Upstream licensor attribution such as `LyricFind` or `Musixmatch`.
    pub source: Option<String>,
}

/// The trimmed query, if it can be searched for.
pub fn search_query(query: &str) -> Result<&str, Error> {
    let query = query.trim();
    if query.is_empty() || query.len() > 256 || query.chars().any(char::is_control) {
        return Err(Error::InvalidInput("query"));
    }
    Ok(query)
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// `^VL[A-Za-z0-9_-]{10,80}$`: a playlist browse ID such as an artist's `VLOLAK5uy_…` songs list.
pub fn playlist_browse_id(id: &str) -> bool {
    id.strip_prefix("VL")
        .is_some_and(|rest| (10..=80).contains(&rest.len()) && valid_id(rest))
}

pub fn continuation_token(token: &str) -> bool {
    (1..=MAX_CONTINUATION_LEN).contains(&token.len())
        && token.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'%' | b'=' | b'+' | b'/' | b'.')
        })
}

/// `UC…`, or the same behind `MPLA`.
pub fn artist_page_id(id: &str) -> bool {
    let channel = id.strip_prefix("MPLA").unwrap_or(id);
    valid_id(channel) && channel.starts_with("UC")
}

/// `MPRE…`.
pub fn album_page_id(id: &str) -> bool {
    valid_id(id) && id.starts_with("MPRE")
}

/// A complete artist ID, as it is accepted for evidence.
pub fn artist_browse_id(id: &str) -> bool {
    let channel = id.strip_prefix("MPLA").unwrap_or(id);
    channel.len() == 24 && channel.starts_with("UC") && valid_id(channel)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_verified_requires_bounded_duration_and_valid_artist_ids() {
        let ids = |values: &[&str]| values.iter().map(|id| id.to_string()).collect::<Vec<_>>();
        let atv = Some("MUSIC_VIDEO_TYPE_ATV");
        let valid = ids(&["UCabcdefghijklmnopqrstuv", "MPLAUCabcdefghijklmnopqrstuv"]);
        assert!(audio_verified(Some("AbCdEfGhI_1"), atv, Some(1), &valid));
        assert!(audio_verified(Some("AbCdEfGhI_1"), atv, Some(3600), &valid));
        assert!(!audio_verified(
            Some("AbCdEfGhI_1"),
            atv,
            Some(3601),
            &valid
        ));
        assert!(!audio_verified(Some("AbCdEfGhI_1"), atv, Some(0), &valid));
        assert!(!audio_verified(Some("AbCdEfGhI_1"), atv, None, &valid));
        assert!(!audio_verified(Some("AbCdEfGhI_1"), atv, Some(200), &[]));
        assert!(!audio_verified(
            Some("AbCdEfGhI_1"),
            atv,
            Some(200),
            &ids(&["UCabcdefghijklmnopqrstuv", "UC_bad"])
        ));
        assert!(audio_verified(
            Some("AbCdEfGhI_1"),
            Some("MUSIC_VIDEO_TYPE_OMV"),
            Some(200),
            &valid
        ));
        for other in [
            "MUSIC_VIDEO_TYPE_UGC",
            "MUSIC_VIDEO_TYPE_PODCAST_EPISODE",
            "MUSIC_VIDEO_TYPE_OFFICIAL_SOURCE_MUSIC",
        ] {
            assert!(!audio_verified(
                Some("AbCdEfGhI_1"),
                Some(other),
                Some(200),
                &valid
            ));
        }
        assert!(!audio_verified(None, atv, Some(200), &valid));
        assert!(!audio_verified(Some("short"), atv, Some(200), &valid));
    }

    #[test]
    fn identifiers_are_checked_as_a_whole() {
        assert!(playlist_browse_id("VLPLabcdefghijkl"));
        assert!(!playlist_browse_id("PLabcdefghijkl"));
        assert!(!playlist_browse_id(&format!("VL{}", "a".repeat(81))));
        assert!(artist_page_id("MPLAUC_x") && !artist_page_id("MPLA") && !artist_page_id("UC/x"));
        assert!(album_page_id("MPREb_1") && !album_page_id("UCx"));
        assert!(continuation_token("a%3D") && !continuation_token("") && !continuation_token("a b"));
        assert!(!continuation_token(&"a".repeat(4097)));
    }

    #[tokio::test]
    async fn only_work_in_the_background_says_so() {
        assert!(!is_background());
        assert!(in_background(async { is_background() }).await);
    }
}
