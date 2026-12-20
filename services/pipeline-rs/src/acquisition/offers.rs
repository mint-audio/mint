//! What other sources have for a song, between the worker that fetches it and whoever knows the
//! sources. `same_recording` is the only judge of whether an offer may stand in for a song.

use std::collections::BTreeSet;

use mint_plugin::catalog::Quality;

use super::{choose, import_match, import_resolution::{ImportMetadata, Version}};

/// Files of the same recording are this close in length, in seconds.
const SAME_LENGTH: i32 = 5;

/// A song to fetch, and the source that it was asked from.
#[derive(Clone, Debug)]
pub struct Wanted {
    pub track: String,
    /// The plugin's key, and its own id of the song.
    pub source: String,
    pub item: String,
    /// What that source says about its file.
    pub quality: Quality,
    pub song: ImportMetadata,
    pub explicit: Option<bool>,
}

/// What a source said, as `song_choices.offers` keeps it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Answer {
    pub source: String,
    pub name: String,
    pub worker: Option<String>,
    pub item: Option<String>,
    /// `yes`, `no`, `later`, `silent` or `failed`.
    pub answer: &'static str,
    pub quality: Quality,
    pub start_ms: Option<u32>,
}

/// Where a song can come from, and in which order to try.
#[derive(Clone, Debug, Default)]
pub struct Plan {
    pub offers: Vec<choose::Offer>,
    /// Places in `offers`. Empty when every source that has the song is switched off.
    pub order: Vec<usize>,
    /// The offer of the source that the song was asked from, on this server.
    pub own: Option<usize>,
    pub mode: choose::Mode,
    pub reason: String,
    /// A better one may replace it once it plays.
    pub later: bool,
    pub answers: Vec<Answer>,
}

/// What became of one attempt to fetch a song.
#[derive(Clone, Debug)]
pub struct Outcome<'a> {
    pub track: &'a str,
    pub plan: Option<&'a Plan>,
    /// Which of the plan's offers it was.
    pub at: Option<usize>,
    pub source: &'a str,
    /// The volunteer who fetched it.
    pub worker: Option<&'a str>,
    /// Until the first byte and from there to the last.
    pub start_ms: u64,
    pub fetch_ms: u64,
    /// What the file really is and its length; None when there is none.
    pub saved: Option<(&'a Quality, i32)>,
    /// Somebody picked this very version for a song that already played, so it stays.
    pub picked: bool,
}

/// What a source calls a song that may be the wanted one.
#[derive(Clone, Copy, Debug)]
pub struct Found<'a> {
    pub title: &'a str,
    pub artist: &'a str,
    pub album: Option<&'a str>,
    pub seconds: i32,
    pub isrc: Option<&'a str>,
    /// None when the source doesn't say, which is often.
    pub explicit: Option<bool>,
}

/// How surely `found` is the very recording; None in doubt.
pub fn same_recording(wanted: &ImportMetadata, explicit: Option<bool>, found: &Found<'_>) -> Option<f64> {
    let seconds = wanted.duration_ms? / 1000;
    let marked = match found.explicit {
        Some(true) => explicit == Some(true),
        Some(false) => explicit != Some(true),
        None => true,
    };
    if seconds <= 0 || seconds.abs_diff(found.seconds) > SAME_LENGTH.unsigned_abs() || !marked {
        return None;
    }
    if wanted.isrc.as_deref().zip(found.isrc).is_some_and(|(one, other)| one.eq_ignore_ascii_case(other)) {
        return Some(2.0);
    }
    // The explicit album version has the same name and length as the clean one.
    if explicit == Some(false) && found.explicit.is_none() {
        return None;
    }
    let live = |album: Option<&str>| album.map(import_match::version_flags).unwrap_or_default();
    if !import_match::same_title(&wanted.title, found.title)
        || print(&wanted.title) != print(found.title)
        || (wanted.album.is_some() && found.album.is_some() && live(wanted.album.as_deref()) != live(found.album))
    {
        return None;
    }
    import_match::score(
        &import_match::Wanted {
            title: &wanted.title,
            artists: &wanted.artists,
            album: wanted.album.as_deref(),
            duration_ms: wanted.duration_ms,
        },
        &import_match::Offered {
            title: found.title,
            artist: found.artist,
            album: found.album,
            seconds: Some(i64::from(found.seconds)),
            official_audio: false,
        },
    )
}

/// Like `same_recording`, and also an offer that doesn't say whether it is explicit for a song that is clean: that one
/// may be the explicit version, so `true` says that it stands in only for a song that has a single version.
pub fn same_or_single(wanted: &ImportMetadata, explicit: Option<bool>, found: &Found<'_>) -> Option<(f64, bool)> {
    if let Some(score) = same_recording(wanted, explicit, found) {
        return Some((score, false));
    }
    if explicit != Some(false) || found.explicit.is_some() {
        return None;
    }
    same_recording(wanted, None, found).map(|score| (score, true))
}

/// Like `same_or_single`, for a file whose title doesn't say which print it is, such as "Dreams" for "Dreams (2004
/// Remaster)": a link, which rests on the album around the song too, takes any remaster of it. A mono, edit, mix,
/// radio or clean print stays another one, as when choosing.
pub fn same_or_single_any_print(wanted: &ImportMetadata, explicit: Option<bool>, found: &Found<'_>) -> Option<(f64, bool)> {
    let remaster = |word: &String| word == "remaster" || word.bytes().all(|b| b.is_ascii_digit());
    if !print(found.title).is_empty() || !print(&wanted.title).iter().all(remaster) {
        return same_or_single(wanted, explicit, found);
    }
    same_or_single(&ImportMetadata { title: import_match::without_notes(&wanted.title), ..wanted.clone() }, explicit, found)
}

/// Whether a clean song of the catalog is the only version of it, by what the catalog found for its title and artist:
/// the song itself among them, and no explicit one of the same kind. The catalog marks every explicit upload. In doubt,
/// such as when the song isn't among them, it is not.
pub fn only_version(item: &str, title: &str, versions: &[Version]) -> bool {
    let kind = import_match::version_flags(title);
    versions.iter().any(|version| version.source.video_id == item)
        && !versions.iter().any(|version| version.explicit && import_match::version_flags(&version.source.title) == kind)
}

/// Which print of a recording a title names. Imports take any of them; a song that somebody has
/// must not turn from a remaster into the first edition.
fn print(title: &str) -> BTreeSet<String> {
    const PRINTS: [&str; 8] = ["remaster", "mono", "stereo", "edit", "mix", "clean", "radio", "extended"];
    let folded = import_match::fold(title);
    let words: Vec<&str> = folded.split(' ').map(|word| if word == "remastered" { "remaster" } else { word }).collect();
    let remaster = words.contains(&"remaster");
    let year = |word: &str| word.len() == 4 && word.bytes().all(|b| b.is_ascii_digit());
    words.iter().filter(|word| PRINTS.contains(word) || remaster && year(word)).map(|word| (*word).to_owned()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wanted(title: &str) -> ImportMetadata {
        ImportMetadata {
            title: title.into(),
            artists: vec!["Paper Lanterns".into()],
            album: Some("Small Hours".into()),
            duration_ms: Some(200_000),
            isrc: Some("USABC2400001".into()),
        }
    }

    const FOUND: Found<'_> =
        Found { title: "Night Bus", artist: "Paper Lanterns", album: Some("Small Hours"), seconds: 201, isrc: None, explicit: Some(false) };

    #[test]
    fn only_the_same_recording_stands_in() {
        let same = |title: &str, found: Found<'_>| same_recording(&wanted(title), Some(false), &found).is_some();
        assert!(same("Night Bus", FOUND));
        assert!(same("Night Bus", Found { title: "night bus", artist: "Paper Lanterns & Guest", album: None, ..FOUND }));
        for title in ["Night Bus (Live)", "Night Bus (Remix)", "Night Bus - 2011 Remaster", "Night Bus (Acoustic)", "Night Bus (Radio Edit)", "Night Bus (Mono)", "Night Train"] {
            assert!(!same("Night Bus", Found { title, ..FOUND }), "{title}");
            assert!(!same(title, FOUND), "{title}");
            assert!(same(title, Found { title, ..FOUND }), "{title}");
        }
        assert!(same("Night Bus (Remastered 2011)", Found { title: "Night Bus - 2011 Remaster", ..FOUND }));
        assert!(!same("Night Bus (Remastered 2011)", Found { title: "Night Bus - 2019 Remaster", ..FOUND }));
        assert!(!same("Night Bus", Found { album: Some("Live at the Harbour"), ..FOUND }));
        assert!(!same("Night Bus", Found { artist: "Somebody Else", ..FOUND }));
        assert!(!same("Night Bus", Found { seconds: 206, ..FOUND }));
        assert!(!same("Night Bus", Found { explicit: Some(true), ..FOUND }));
    }

    #[test]
    fn a_clean_song_and_its_explicit_version_are_two() {
        let same = |explicit: Option<bool>, found: Found<'_>| same_recording(&wanted("Night Bus"), explicit, &found).is_some();
        // Who doesn't say may have the explicit one, unless the recording's own number says otherwise.
        assert!(!same(Some(false), Found { explicit: None, ..FOUND }));
        assert!(same(Some(false), Found { explicit: None, isrc: Some("USABC2400001"), ..FOUND }));
        assert!(!same(Some(true), Found { explicit: Some(false), ..FOUND }));
        assert!(!same(Some(true), Found { explicit: Some(false), isrc: Some("USABC2400001"), ..FOUND }));
        assert!(same(Some(true), Found { explicit: Some(true), ..FOUND }));
        assert!(same(Some(true), Found { explicit: None, ..FOUND }));
        assert!(same(None, Found { explicit: None, ..FOUND }));
        assert!(!same(None, Found { explicit: Some(true), ..FOUND }));
    }

    #[test]
    fn an_unmarked_offer_is_the_clean_song_only_if_there_is_no_other() {
        let fits = |explicit: Option<bool>, found: Found<'_>| same_or_single(&wanted("Night Bus"), explicit, &found).map(|(_, single)| single);
        assert_eq!(fits(Some(false), Found { explicit: None, ..FOUND }), Some(true));
        assert_eq!(fits(Some(false), Found { explicit: Some(false), ..FOUND }), Some(false));
        assert_eq!(fits(Some(false), Found { explicit: Some(true), ..FOUND }), None);
        assert_eq!(fits(Some(false), Found { explicit: None, title: "Night Bus (Live)", ..FOUND }), None);
        assert_eq!(fits(Some(false), Found { explicit: None, seconds: 230, ..FOUND }), None);
        assert_eq!(fits(None, Found { explicit: None, ..FOUND }), Some(false));
        assert_eq!(fits(Some(true), Found { explicit: Some(false), ..FOUND }), None);

        let version = |id: &str, title: &str, explicit: bool| Version {
            source: crate::acquisition::PinnedSong {
                video_id: id.into(),
                music_video_type: "MUSIC_VIDEO_TYPE_ATV".into(),
                title: title.into(),
                artist: "Paper Lanterns".into(),
                album: None,
                duration: 200,
                artist_ids: Vec::new(),
            },
            thumbnail_url: None,
            explicit,
        };
        let clean = version("clean", "Night Bus", false);
        assert!(only_version("clean", "Night Bus", &[clean.clone(), version("live", "Night Bus (Live)", true)]));
        assert!(!only_version("clean", "Night Bus", &[clean.clone(), version("dirty", "Night Bus", true)]));
        assert!(!only_version("clean", "Night Bus", &[version("dirty", "Night Bus (Explicit)", true), clean.clone()]));
        assert!(!only_version("clean", "Night Bus", &[version("other", "Night Bus", false)]), "the catalog didn't find the song itself");
        assert!(!only_version("clean", "Night Bus", &[]));
    }

    #[test]
    fn the_recordings_own_number_is_enough_with_the_right_length() {
        let found = Found { title: "Nachtbus", isrc: Some("usabc2400001"), ..FOUND };
        assert!(same_recording(&wanted("Night Bus"), None, &found).is_some());
        assert!(same_recording(&wanted("Night Bus"), None, &Found { seconds: 260, ..found }).is_none());
        assert!(same_recording(&ImportMetadata { duration_ms: None, ..wanted("Night Bus") }, None, &found).is_none(), "nobody can tell");
    }
}
