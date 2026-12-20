//! The orders Liked Songs and playlists can be listed and played in.
use serde::Deserialize;

/// How Liked Songs or a playlist may be ordered instead of its usual order.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum SongSort {
    Recent,
    Title,
    Artist,
    Album,
}

impl SongSort {
    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "recent" => Self::Recent,
            "title" => Self::Title,
            "artist" => Self::Artist,
            "album" => Self::Album,
            _ => return None,
        })
    }

    /// `ORDER BY` terms for `tracks t`; `recent` is the list's own newest-first order.
    /// Lists that may repeat a song must add their entry id, so pages never overlap.
    pub fn order(self, recent: &str) -> String {
        match self {
            Self::Recent => recent.to_owned(),
            Self::Title => "lower(t.title),lower(t.artist),t.id".to_owned(),
            Self::Artist => {
                "lower(t.artist),lower(coalesce(t.album,'')),lower(t.title),t.id".to_owned()
            }
            Self::Album => {
                "coalesce(t.album,'')='',lower(t.album),lower(t.artist),lower(t.title),t.id"
                    .to_owned()
            }
        }
    }
}

/// The order of a fixed playlist's `music_entries e JOIN tracks t`.
pub fn entry_order(sort: Option<SongSort>) -> String {
    sort.map_or_else(
        || "e.position,e.id".to_owned(),
        |sort| format!("{},e.id", sort.order("e.created_at DESC,e.position DESC")),
    )
}
