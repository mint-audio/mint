use crate::proto::LibraryEntry;
use anyhow::{bail, Result};
use regex::Regex;
use std::{
    path::{Component, Path, PathBuf},
    sync::OnceLock,
};
use unicode_normalization::{char::is_combining_mark, UnicodeNormalization};

pub fn validate_id(id: &str) -> Result<()> {
    if id.is_empty()
        || id.len() > 4096
        || id.contains('\\')
        || id.chars().any(char::is_control)
        || id
            .split('/')
            .any(|p| p.is_empty() || p == "." || p == ".." || p.len() > 255)
    {
        bail!("Media service returned an invalid library identifier");
    }
    Ok(())
}

pub fn absolute_root(root: &Path) -> Result<PathBuf> {
    let path = if root.is_absolute() {
        root.to_path_buf()
    } else {
        std::env::current_dir()?.join(root)
    };
    let mut result = PathBuf::new();
    for component in path.components() {
        match component {
            Component::ParentDir => {
                result.pop();
            }
            Component::CurDir => {}
            other => result.push(other.as_os_str()),
        }
    }
    Ok(result)
}

fn tag_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?iu)\s*[(\[]\s*(?:official\s+)?(?:(?:music\s+|lyric\s+|lyrics\s+)?video|audio|visuali[sz]er|lyrics?)\s*(?:hd|hq|4k)?\s*[)\]]\s*$").unwrap())
}
fn normalize(s: &str, decompose: bool) -> String {
    let input: String = if decompose {
        s.nfkd().filter(|c| !is_combining_mark(*c)).collect()
    } else {
        s.nfkc().collect()
    };
    let lower = input.to_lowercase();
    static NON_WORD: OnceLock<Regex> = OnceLock::new();
    let re = NON_WORD.get_or_init(|| Regex::new(r"[^\p{L}\p{N}]+").unwrap());
    re.replace_all(&lower, " ").trim().to_owned()
}
pub fn match_key(artist: &str, title: &str) -> String {
    let mut title = title.to_owned();
    for _ in 0..2 {
        let next = tag_regex().replace(&title, "").to_string();
        if next == title || normalize(&next, true).is_empty() {
            break;
        }
        title = next;
    }
    format!("{}|{}", normalize(artist, false), normalize(&title, false))
}
fn trimmed(s: &str) -> Option<String> {
    let s = s.trim();
    if s.is_empty() {
        None
    } else {
        Some(s.to_owned())
    }
}
#[derive(Debug)]
pub struct Row {
    pub path: String,
    pub key: String,
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub year: Option<i32>,
    pub duration: Option<i32>,
    pub bytes: i64,
    pub codec: Option<String>,
    pub match_key: String,
}
impl Row {
    pub fn from_entry(e: &LibraryEntry, root: &Path) -> Result<Self> {
        validate_id(&e.id)?;
        if e.size_bytes > 9_007_199_254_740_991 {
            bail!("Media service returned an invalid file size");
        }
        let path = root
            .join(&e.id)
            .to_str()
            .ok_or_else(|| anyhow::anyhow!("Library root is not UTF-8"))?
            .to_owned();
        let md = e.metadata.as_ref();
        let name = e.id.rsplit('/').next().unwrap();
        // Node path.parse retains a leading dot when it is the entire extension.
        let fallback = match name.rfind('.') {
            Some(i) if i > 0 => &name[..i],
            _ => name,
        };
        let title = md
            .and_then(|m| trimmed(&m.title))
            .unwrap_or_else(|| fallback.to_owned());
        let artist = md
            .and_then(|m| trimmed(&m.artist))
            .unwrap_or_else(|| "Unknown Artist".into());
        let year = md.and_then(|m| {
            let y = m.year.trim().as_bytes();
            if y.len() >= 4 && y[..4].iter().all(u8::is_ascii_digit) {
                std::str::from_utf8(&y[..4]).ok()?.parse().ok()
            } else {
                None
            }
        });
        let duration = e
            .duration_ms
            .filter(|n| {
                *n > 0 && *n <= 9_007_199_254_740_991 && (*n as f64 / 1000.) <= i32::MAX as f64
            })
            .map(|n| ((n + 500) / 1000) as i32);
        let key = format!("mint-fs:{}", e.id);
        Ok(Self {
            path,
            key,
            match_key: match_key(&artist, &title),
            title,
            artist,
            album: md.and_then(|m| trimmed(&m.album)),
            year,
            duration,
            bytes: e.size_bytes as i64,
            codec: e.codec.as_deref().and_then(trimmed),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::AudioMetadata;
    #[test]
    fn identity_and_metadata() {
        for id in [
            "",
            "/etc/passwd",
            "../escape",
            "a/../b",
            "a//b",
            "a\\b",
            "a/.",
            "a/\u{85}",
        ] {
            assert!(validate_id(id).is_err(), "{id}");
        }
        assert!(validate_id(&"é".repeat(2050)).is_err());
        assert_eq!(
            match_key("HALCYON static", "Night—Ferry (Official Audio)"),
            "halcyon static|night ferry"
        );
        assert_eq!(
            match_key("Ａrtist", "Paradise [Lyric Video] (Audio)"),
            "artist|paradise"
        );
        assert_eq!(match_key("A", "(Audio)"), "a|audio");
        assert_eq!(match_key("A", "Song (Live)"), "a|song live");
        let entry = LibraryEntry {
            id: "A/Song.flac".into(),
            is_directory: false,
            size_bytes: 42,
            metadata: Some(AudioMetadata {
                title: " Track ".into(),
                artist: " Artist ".into(),
                album: " Album ".into(),
                track: String::new(),
                disc: String::new(),
                year: "2020-06-01".into(),
            }),
            duration_ms: Some(200500),
            codec: Some(" flac ".into()),
        };
        let row = Row::from_entry(&entry, Path::new("/music")).unwrap();
        assert_eq!(
            (
                row.title.as_str(),
                row.artist.as_str(),
                row.album.as_deref(),
                row.year,
                row.duration,
                row.bytes,
                row.codec.as_deref()
            ),
            (
                "Track",
                "Artist",
                Some("Album"),
                Some(2020),
                Some(201),
                42,
                Some("flac")
            )
        );
        assert_eq!(row.key, "mint-fs:A/Song.flac");
        let mut fallback = entry;
        fallback.id = "a/.hidden".into();
        fallback.metadata = None;
        fallback.duration_ms = Some(u64::MAX);
        let row = Row::from_entry(&fallback, Path::new("/music")).unwrap();
        assert_eq!(row.title, ".hidden");
        assert_eq!(row.artist, "Unknown Artist");
        assert_eq!(row.duration, None);
        fallback.size_bytes = 9_007_199_254_740_992;
        assert!(Row::from_entry(&fallback, Path::new("/music")).is_err());
    }
}
