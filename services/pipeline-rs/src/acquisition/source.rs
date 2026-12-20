use serde_json::{json, Value};

/// Upstream official-audio classifications admitted for acquisition.
const OFFICIAL_MUSIC_VIDEO_TYPES: [&str; 2] = ["MUSIC_VIDEO_TYPE_ATV", "MUSIC_VIDEO_TYPE_OMV"];

/// A deliberately selected, source-scoped official recording, not a MusicBrainz match.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PinnedSong {
    pub video_id: String,
    /// One of [`OFFICIAL_MUSIC_VIDEO_TYPES`].
    pub music_video_type: String,
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub duration: i32,
    pub artist_ids: Vec<String>,
}

impl PinnedSong {
    pub fn from_snapshot(value: &Value) -> Option<Self> {
        let object = value.as_object()?;
        if object.len() != 9 || value["version"] != 1 || value["provider"] != "ytmusic" {
            return None;
        }
        let music_video_type = value["music_video_type"].as_str()?;
        if !OFFICIAL_MUSIC_VIDEO_TYPES.contains(&music_video_type) {
            return None;
        }
        let video_id = value["video_id"].as_str()?;
        let title = value["title"].as_str()?;
        let artist = value["artist"].as_str()?;
        let album = if value["album"].is_null() {
            None
        } else {
            Some(value["album"].as_str()?)
        };
        let duration = value["duration_seconds"].as_u64()?;
        let artist_ids = value["artist_ids"]
            .as_array()?
            .iter()
            .map(|id| id.as_str().map(str::to_owned))
            .collect::<Option<Vec<_>>>()?;
        if !valid_video_id(video_id)
            || !valid_text(title)
            || !valid_text(artist)
            || album.is_some_and(|album| !valid_text(album))
            || !(1..=3600).contains(&duration)
            || artist_ids.is_empty()
            || artist_ids.len() > 16
            || artist_ids.iter().any(|id| !valid_artist_id(id))
        {
            return None;
        }
        Some(Self {
            video_id: video_id.to_owned(),
            music_video_type: music_video_type.to_owned(),
            title: title.to_owned(),
            artist: artist.to_owned(),
            album: album.map(str::to_owned),
            duration: duration as i32,
            artist_ids,
        })
    }

    pub fn snapshot(&self) -> Value {
        json!({
            "version": 1, "provider": "ytmusic", "video_id": self.video_id,
            "music_video_type": self.music_video_type, "duration_seconds": self.duration,
            "title": self.title, "artist": self.artist, "album": self.album,
            "artist_ids": self.artist_ids
        })
    }

    /// The album's own audio track, rather than the soundtrack of a music video.
    pub fn is_album_audio(&self) -> bool {
        self.music_video_type == "MUSIC_VIDEO_TYPE_ATV"
    }

    pub fn catalog_key(&self) -> String {
        format!("ytmusic:global:song:{}", self.video_id)
    }
}

pub fn valid_video_id(value: &str) -> bool {
    value.len() == 11
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

fn valid_artist_id(value: &str) -> bool {
    let id = value.strip_prefix("MPLA").unwrap_or(value);
    id.len() == 24
        && id.starts_with("UC")
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

fn valid_text(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= 512 && !value.chars().any(char::is_control)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn evidence() -> Value {
        json!({
            "version": 1, "provider": "ytmusic", "video_id": "fixture_001",
            "music_video_type": "MUSIC_VIDEO_TYPE_ATV", "duration_seconds": 120,
            "title": "Fixture Song", "artist": "Fixture Artist", "album": null,
            "artist_ids": ["UC0000000000000000000000"]
        })
    }

    #[test]
    fn explicit_art_track_preserves_source_identity_without_musicbrainz() {
        let source = PinnedSong::from_snapshot(&evidence()).unwrap();
        assert_eq!(source.snapshot(), evidence());
        assert_eq!(source.catalog_key(), "ytmusic:global:song:fixture_001");
        let mut official_video = evidence();
        official_video["music_video_type"] = json!("MUSIC_VIDEO_TYPE_OMV");
        let source = PinnedSong::from_snapshot(&official_video).unwrap();
        assert_eq!(source.snapshot(), official_video);
    }

    #[test]
    fn missing_conflicting_or_unbounded_source_evidence_is_rejected() {
        for (key, invalid) in [
            ("music_video_type", json!("MUSIC_VIDEO_TYPE_UGC")),
            (
                "music_video_type",
                json!("MUSIC_VIDEO_TYPE_PODCAST_EPISODE"),
            ),
            ("music_video_type", json!("MUSIC_VIDEO_TYPE_ATV ")),
            ("music_video_type", Value::Null),
            ("video_id", json!("../../file")),
            ("duration_seconds", json!(0)),
            ("duration_seconds", json!(3601)),
            ("artist_ids", json!([])),
            ("artist_ids", json!(["UCunknown"])),
            ("title", json!("Wrong\nTitle")),
        ] {
            let mut value = evidence();
            value[key] = invalid;
            assert!(PinnedSong::from_snapshot(&value).is_none(), "{key}");
        }
    }
}
