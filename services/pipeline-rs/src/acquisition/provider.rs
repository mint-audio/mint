use std::{path::PathBuf, time::Duration};

use anyhow::{anyhow, bail, Result};
use futures_util::StreamExt;
use reqwest::{header::HeaderValue, redirect::Policy, Client};
use serde_json::Value;
use unicode_normalization::UnicodeNormalization;
use url::Url;

use super::{Failure, Identity};

const BODY_LIMIT: usize = 1_000_000;
const ROW_LIMIT: usize = 2_000;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

/// A private, operator-configured Lidarr instance. This worker only reads its
/// already-imported files; it does not initiate a download or modify Lidarr.
#[derive(Clone)]
pub struct Lidarr {
    client: Client,
    api: Url,
    key: HeaderValue,
    pub(crate) source_root: PathBuf,
}

impl Lidarr {
    pub fn new(url: &str, api_key: &str, source_root: PathBuf) -> Result<Self> {
        let mut base = Url::parse(url).map_err(|_| anyhow!("Invalid Lidarr configuration"))?;
        if !matches!(base.scheme(), "http" | "https")
            || base.host_str().is_none()
            || !base.username().is_empty()
            || base.password().is_some()
            || base.query().is_some()
            || base.fragment().is_some()
            || base.path().contains('%')
            || base
                .path()
                .split('/')
                .any(|p| p == "." || p == ".." || p.chars().any(char::is_control))
            || api_key.is_empty()
            || api_key.len() > 1024
        {
            bail!("Invalid Lidarr configuration");
        }
        let key =
            HeaderValue::from_str(api_key).map_err(|_| anyhow!("Invalid Lidarr configuration"))?;
        let path = format!("{}/api/v1/", base.path().trim_end_matches('/'));
        base.set_path(&path);
        let client = Client::builder()
            .redirect(Policy::none())
            .no_proxy()
            .connect_timeout(Duration::from_secs(5))
            .timeout(REQUEST_TIMEOUT)
            .build()
            .map_err(|_| anyhow!("Invalid Lidarr configuration"))?;
        Ok(Self {
            client,
            api: base,
            key,
            source_root,
        })
    }

    async fn get(&self, path: &str, params: &[(&str, String)]) -> Result<Value, Failure> {
        let url = self
            .api
            .join(path)
            .map_err(|_| Failure::review("Invalid authorized provider request."))?;
        let response = self
            .client
            .get(url)
            .header("x-api-key", self.key.clone())
            .query(params)
            .send()
            .await
            .map_err(|_| Failure::retry("The authorized provider is unavailable."))?;
        let status = response.status();
        if status.as_u16() == 401 || status.as_u16() == 403 {
            return Err(Failure::review(
                "The authorized provider refused access; check its configuration.",
            ));
        }
        if !status.is_success() {
            return Err(Failure::retry("The authorized provider could not answer."));
        }
        if response
            .content_length()
            .is_some_and(|n| n > BODY_LIMIT as u64)
        {
            return Err(Failure::review(
                "The authorized provider response was too large.",
            ));
        }
        let mut bytes = Vec::new();
        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk =
                chunk.map_err(|_| Failure::retry("The authorized provider response failed."))?;
            if chunk.len() > BODY_LIMIT.saturating_sub(bytes.len()) {
                return Err(Failure::review(
                    "The authorized provider response was too large.",
                ));
            }
            bytes.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&bytes)
            .map_err(|_| Failure::review("The authorized provider returned invalid metadata."))
    }

    pub(super) async fn imported(&self, identity: &Identity) -> Result<Candidate, Failure> {
        let artists = self
            .get("artist", &[("mbId", identity.artist_id.clone())])
            .await?;
        let artists = rows(&artists)?;
        let artists: Vec<_> = artists
            .iter()
            .filter(|value| {
                id(value, "foreignArtistId")
                    .is_some_and(|id| id.eq_ignore_ascii_case(&identity.artist_id))
            })
            .collect();
        let artist = one(
            artists,
            "The requested artist is not available in the authorized provider.",
        )?;
        if !text(artist, "artistName").is_some_and(|name| same_text(name, &identity.artist)) {
            return Err(Failure::review(
                "The authorized provider returned conflicting artist metadata.",
            ));
        }
        let artist_id = number(artist, "id")?;

        let albums = self
            .get(
                "album",
                &[
                    ("foreignAlbumId", identity.release_group_id.clone()),
                    ("includeAllArtistAlbums", "true".into()),
                ],
            )
            .await?;
        let albums = rows(&albums)?;
        let albums: Vec<_> = albums
            .iter()
            .filter(|value| {
                id(value, "foreignAlbumId")
                    .is_some_and(|id| id.eq_ignore_ascii_case(&identity.release_group_id))
            })
            .collect();
        let album = one(
            albums,
            "The requested album is not available in the authorized provider.",
        )?;
        if !text(album, "title").is_some_and(|name| same_text(name, &identity.album))
            || album.get("artistId").and_then(Value::as_i64) != Some(artist_id)
        {
            return Err(Failure::review(
                "The authorized provider returned conflicting album metadata.",
            ));
        }
        let album_id = number(album, "id")?;

        let tracks = self
            .get("track", &[("albumId", album_id.to_string())])
            .await?;
        let tracks = rows(&tracks)?;
        let tracks: Vec<_> = tracks
            .iter()
            .filter(|value| {
                id(value, "foreignRecordingId")
                    .is_some_and(|id| id.eq_ignore_ascii_case(&identity.recording_id))
            })
            .collect();
        let track = one(
            tracks,
            "The requested recording is not available in the authorized provider.",
        )?;
        if !text(track, "title").is_some_and(|name| same_text(name, &identity.title))
            || track.get("artistId").and_then(Value::as_i64) != Some(artist_id)
            || track.get("albumId").and_then(Value::as_i64) != Some(album_id)
            || !track
                .get("duration")
                .and_then(Value::as_f64)
                .is_some_and(|ms| duration_matches(identity.duration as f64, ms / 1_000.0))
        {
            return Err(Failure::review(
                "The authorized provider returned conflicting recording metadata.",
            ));
        }
        if track.get("hasFile").and_then(Value::as_bool) != Some(true) {
            return Err(Failure::retry(
                "The requested recording has not been imported by the authorized provider.",
            ));
        }
        let file_id = number(track, "trackFileId")?;
        let file = self.get(&format!("trackfile/{file_id}"), &[]).await?;
        let path = text(&file, "path").ok_or_else(|| {
            Failure::review("The authorized provider returned an invalid source path.")
        })?;
        let size = file
            .get("size")
            .and_then(Value::as_u64)
            .filter(|n| *n > 0)
            .ok_or_else(|| {
                Failure::review("The authorized provider returned an invalid source size.")
            })?;
        Ok(Candidate {
            path: PathBuf::from(path),
            size,
        })
    }
}

pub(crate) struct Candidate {
    pub path: PathBuf,
    pub size: u64,
}

fn rows(value: &Value) -> Result<&Vec<Value>, Failure> {
    value
        .as_array()
        .filter(|rows| rows.len() <= ROW_LIMIT)
        .ok_or_else(|| Failure::review("The authorized provider returned invalid metadata."))
}

fn one<'a>(values: Vec<&'a Value>, missing: &'static str) -> Result<&'a Value, Failure> {
    match values.as_slice() {
        [] => Err(Failure::retry(missing)),
        [value] => Ok(value),
        _ => Err(Failure::review(
            "The authorized provider returned ambiguous recording metadata.",
        )),
    }
}

fn number(value: &Value, key: &str) -> Result<i64, Failure> {
    value
        .get(key)
        .and_then(Value::as_i64)
        .filter(|n| *n > 0 && *n <= i32::MAX as i64)
        .ok_or_else(|| Failure::review("The authorized provider returned invalid metadata."))
}

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value
        .get(key)?
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 4096 && !s.chars().any(char::is_control))
}

fn id<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    text(value, key).filter(|s| super::valid_uuid(s))
}

pub(crate) fn same_text(a: &str, b: &str) -> bool {
    fn normalize(value: &str) -> String {
        let value: String = value.nfkc().flat_map(char::to_lowercase).collect();
        value
            .split(|c: char| !c.is_alphanumeric())
            .filter(|word| !word.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    }
    let a = normalize(a);
    !a.is_empty() && a == normalize(b)
}

pub(crate) fn duration_matches(wanted: f64, actual: f64) -> bool {
    wanted.is_finite()
        && actual.is_finite()
        && wanted > 0.0
        && actual > 0.0
        && (wanted - actual).abs() <= 5.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strict_editions_and_duration() {
        assert!(same_text("A Song (Live)", "a song - live"));
        assert!(!same_text("A Song", "A Song (Live)"));
        assert!(!same_text("A Song", "A Song (Remastered)"));
        assert!(!same_text("Artist feat. Guest", "Artist"));
        assert!(duration_matches(200.0, 204.9));
        assert!(!duration_matches(200.0, 205.1));
        assert!(!duration_matches(200.0, f64::NAN));
    }
}
