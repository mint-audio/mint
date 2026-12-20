//! Forgiving but safe song matching for metadata imports.
//!
//! Spotify and the music plugin spell the same recording differently (featured artists in the
//! title, remaster suffixes, accents, `&` vs `and`). Matching therefore scores a candidate
//! rather than demanding byte equality, while still refusing a different *version* (live,
//! karaoke, remix, sped up...) or a different artist.

use std::collections::BTreeSet;

use unicode_normalization::{char::is_combining_mark, UnicodeNormalization};

/// Words that make a recording a different thing from the studio original.
const VERSION_FLAGS: [&str; 17] = [
    "live", "acoustic", "remix", "instrumental", "karaoke", "demo", "sped up", "slowed",
    "reverb", "nightcore", "cover", "tribute", "8d", "a cappella", "stripped", "orchestral",
    "piano version",
];
/// Qualifiers that never change which recording this is.
const NOISE: [&str; 18] = [
    "remaster", "remastered", "version", "edit", "single", "mono", "stereo", "deluxe", "bonus",
    "explicit", "clean", "radio", "original", "anniversary", "expanded", "album", "mix", "track",
];

/// Lowercase, accent-free text where every run of non-alphanumerics is one space.
pub fn fold(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut gap = false;
    for c in value
        .replace('&', " and ")
        .nfkd()
        .filter(|c| !is_combining_mark(*c))
        .flat_map(char::to_lowercase)
    {
        if c.is_alphanumeric() {
            if gap && !out.is_empty() {
                out.push(' ');
            }
            gap = false;
            out.push(c);
        } else {
            gap = true;
        }
    }
    out
}

fn bracketed(value: &str) -> (String, Vec<String>) {
    let (mut main, mut notes, mut depth, mut note) = (String::new(), Vec::new(), 0_u32, String::new());
    for c in value.chars() {
        match c {
            '(' | '[' | '{' => {
                depth += 1;
            }
            ')' | ']' | '}' if depth > 0 => {
                depth -= 1;
                if depth == 0 {
                    notes.push(std::mem::take(&mut note));
                }
            }
            _ if depth > 0 => note.push(c),
            _ => main.push(c),
        }
    }
    if !note.is_empty() {
        notes.push(note);
    }
    (main, notes)
}

/// The song's own name: no bracketed notes, no ` - ...` suffix, no accents or punctuation.
pub fn core_title(title: &str) -> String {
    let (main, _) = bracketed(title);
    let main = main.split(" - ").next().unwrap_or(&main);
    let folded = fold(main);
    if folded.is_empty() { fold(title) } else { folded }
}

/// Version markers present in the full title (`live`, `remix`, `karaoke`...).
pub fn version_flags(title: &str) -> BTreeSet<&'static str> {
    let whole = format!(" {} ", fold(title));
    VERSION_FLAGS
        .iter()
        .copied()
        .filter(|flag| whole.contains(&format!(" {flag} ")))
        .filter(|flag| {
            // "Live" as the entire song name or a lone word of the artist's naming is not a marker.
            *flag != "live" || fold(title) != "live"
        })
        .collect()
}

/// A note that only says which print of the recording it is (`2011 Remaster`), or who sings along.
fn only_a_note(note: &str) -> bool {
    let folded = fold(note);
    let words: Vec<&str> = folded.split(' ').collect();
    let year = |word: &str| word.len() == 4 && word.bytes().all(|b| b.is_ascii_digit());
    matches!(words[0], "feat" | "ft" | "featuring")
        || words.iter().any(|word| NOISE.contains(word)) && words.iter().all(|word| NOISE.contains(word) || year(word))
}

/// The title without notes that only say which print it is or who sings along: "Dreams" for "Dreams (2004 Remaster)".
pub fn without_notes(title: &str) -> String {
    let (main, notes) = bracketed(title);
    let mut parts = main.split(" - ").map(str::trim).enumerate().filter(|(at, part)| *at == 0 || !only_a_note(part)).map(|(_, part)| part.to_owned()).collect::<Vec<_>>().join(" - ");
    for note in notes.iter().filter(|note| !only_a_note(note)) {
        parts.push_str(&format!(" ({note})"));
    }
    parts
}

/// Whether two titles say the same in full. `title_similarity` forgives a different movement, number or
/// key ("Sonata No. 8" and "No. 5"), which in classical music is a different piece.
pub fn same_title(a: &str, b: &str) -> bool {
    let full = |title: &str| {
        let (main, notes) = bracketed(title);
        let parts = main.split(" - ").map(str::to_owned).chain(notes);
        let kept: String = parts.enumerate().filter(|(at, part)| *at == 0 || !only_a_note(part)).map(|(_, part)| part + " ").collect();
        // Spaces don't count: "Don't" and "Dont".
        fold(&kept).replace(' ', "")
    };
    let (a, b) = (full(a), full(b));
    !a.is_empty() && a == b
}

fn tokens(value: &str) -> BTreeSet<String> {
    value
        .split(' ')
        .filter(|t| !t.is_empty() && !NOISE.contains(t))
        .map(str::to_owned)
        .collect()
}

/// 0.0 - 1.0 similarity of two song names.
pub fn title_similarity(a: &str, b: &str) -> f64 {
    let (a, b) = (core_title(a), core_title(b));
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    if a == b {
        return 1.0;
    }
    let (ta, tb) = (tokens(&a), tokens(&b));
    if ta.is_empty() || tb.is_empty() {
        return 0.0;
    }
    let shared = ta.intersection(&tb).count() as f64;
    let dice = 2.0 * shared / (ta.len() + tb.len()) as f64;
    // A subtitle on one side ("Song" vs "Song Pt 2 Reprise") is not the same name, but a bare
    // leading containment of a long name is a strong hint.
    let contained = (a.starts_with(&format!("{b} ")) || b.starts_with(&format!("{a} "))) && shared >= 2.0;
    if contained { dice.max(0.85) } else { dice }
}

/// Distinct performers in a `A, B & C feat. D` style credit.
pub fn artist_set(credit: &str) -> BTreeSet<String> {
    let mut text = format!(" {} ", credit.to_lowercase());
    for sep in [" feat. ", " feat ", " ft. ", " ft ", " featuring ", " with ", " vs. ", " vs ", " x ", " and ", " & ", " + ", ";", "/", ","] {
        text = text.replace(sep, "|");
    }
    text.split('|')
        .map(|part| strip_the(&fold(part)))
        .filter(|part| !part.is_empty())
        .collect()
}

fn strip_the(name: &str) -> String {
    name.strip_prefix("the ").unwrap_or(name).to_owned()
}

/// 0.0 (no shared performer) to 1.0 (the lead performer is credited).
pub fn artist_similarity(spotify: &[String], candidate: &str) -> f64 {
    let theirs = artist_set(candidate);
    if theirs.is_empty() || spotify.is_empty() {
        return 0.0;
    }
    let names: Vec<String> = spotify.iter().map(|a| strip_the(&fold(a))).filter(|a| !a.is_empty()).collect();
    let matches = |name: &String| {
        theirs.iter().any(|t| {
            t == name || (name.len() >= 5 && t.len() >= 5 && (t.starts_with(name.as_str()) || name.starts_with(t.as_str())))
                || t.replace(' ', "") == name.replace(' ', "")
        })
    };
    // Credits sometimes arrive as a single "A, B" artist, so also check the joined spelling.
    let joined = strip_the(&fold(&spotify.join(" ")));
    // A name that itself reads like several ("AC/DC", "Simon & Garfunkel") is split on their side.
    let lead = artist_set(&spotify[0]);
    let whole = !lead.is_empty() && lead.is_subset(&theirs);
    if names.first().is_some_and(matches) || theirs.contains(&joined) || whole {
        1.0
    } else if names.iter().any(matches) {
        0.75
    } else {
        0.0
    }
}

/// 0.0 - 1.0 from the length difference. `None` when either side has no length.
pub fn duration_similarity(spotify_ms: Option<i32>, seconds: Option<i64>) -> Option<f64> {
    let (ms, secs) = (i64::from(spotify_ms?), seconds?);
    let diff = (ms / 1000 - secs).unsigned_abs();
    Some(match diff {
        0..=3 => 1.0,
        4..=6 => 0.85,
        7..=12 => 0.6,
        13..=20 => 0.3,
        _ => 0.0,
    })
}

pub fn album_bonus(spotify: Option<&str>, candidate: Option<&str>) -> f64 {
    let (Some(a), Some(b)) = (spotify, candidate) else { return 0.0 };
    if fold(a).is_empty() || fold(b).is_empty() {
        0.0
    } else if core_title(a) == core_title(b) {
        0.1
    } else {
        0.0
    }
}

/// Whether two album names mean the same album; another edition of it counts too.
pub fn same_album(a: Option<&str>, b: Option<&str>) -> bool {
    album_bonus(a, b) > 0.0
}

pub struct Wanted<'a> {
    pub title: &'a str,
    pub artists: &'a [String],
    pub album: Option<&'a str>,
    pub duration_ms: Option<i32>,
}

pub struct Offered<'a> {
    pub title: &'a str,
    pub artist: &'a str,
    pub album: Option<&'a str>,
    pub seconds: Option<i64>,
    pub official_audio: bool,
}

/// Quality of `offered` as a stand-in for `wanted`; `None` when it is plainly something else.
pub fn score(wanted: &Wanted<'_>, offered: &Offered<'_>) -> Option<f64> {
    if version_flags(wanted.title) != version_flags(offered.title) {
        return None;
    }
    let title = title_similarity(wanted.title, offered.title);
    let artist = artist_similarity(wanted.artists, offered.artist);
    let duration = duration_similarity(wanted.duration_ms, offered.seconds);
    if title < 0.7 || artist == 0.0 || duration.is_some_and(|d| d == 0.0) {
        return None;
    }
    let total = 0.5 * title
        + 0.3 * artist
        + 0.2 * duration.unwrap_or(0.7)
        + album_bonus(wanted.album, offered.album)
        + if offered.official_audio { 0.05 } else { 0.0 };
    (total >= 0.72).then_some(total)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wanted<'a>(title: &'a str, artists: &'a [String], album: Option<&'a str>, ms: i32) -> Wanted<'a> {
        Wanted { title, artists, album, duration_ms: Some(ms) }
    }

    #[test]
    fn one_name_that_reads_like_several_still_matches() {
        for (name, credit) in [("AC/DC", "AC/DC"), ("Simon & Garfunkel", "Simon & Garfunkel"), ("Earth, Wind & Fire", "Earth, Wind & Fire")] {
            assert_eq!(artist_similarity(&[name.to_owned()], credit), 1.0, "{name}");
        }
        assert_eq!(artist_similarity(&["AC/DC".to_owned()], "DC Talk"), 0.0);
    }

    #[test]
    fn spelling_differences_still_match() {
        let artists = vec!["Beyoncé".to_owned(), "Jay-Z".to_owned()];
        for (title, artist, secs) in [
            ("Crazy In Love (feat. Jay-Z)", "Beyoncé, JAY-Z", 236),
            ("Crazy in Love - Remastered 2011", "Beyonce & Jay Z", 238),
        ] {
            let offered = Offered { title, artist, album: None, seconds: Some(secs), official_audio: true };
            assert!(score(&wanted("Crazy in Love", &artists, Some("Dangerously in Love"), 236_000), &offered).is_some(), "{title}");
        }
    }

    #[test]
    fn the_same_title_is_the_same_piece() {
        let moonlight = "Piano Sonata No. 14 in C-Sharp Minor, Op. 27 No. 2";
        for (a, b) in [
            ("Symphony No. 5 in C minor, Op. 67 - II. Andante con moto".to_owned(), "Symphony No. 5 in C Minor, Op. 67: II. Andante con moto".to_owned()),
            (format!("{moonlight}: III. Presto agitato"), format!("{moonlight} - III. Presto agitato")),
            ("Don\u{2019}t Go (feat. Bo) - 2011 Remaster".into(), "Dont Go".into()),
            ("Calm".into(), "Calm (Original Mix)".into()),
        ] {
            assert!(same_title(&a, &b), "{a} | {b}");
        }
        for (a, b) in [
            ("Symphony No. 5 in C minor, Op. 67 - II. Andante con moto", "Symphony No. 5 in C minor, Op. 67 - I. Allegro con brio"),
            ("Symphony No. 5 in C minor, Op. 67 - II. Andante con moto", "Symphony No. 5 in C minor, Op. 67: I. Allegro con brio"),
            ("Piano Sonata No. 14 in C-Sharp Minor: III. Presto agitato", "Piano Sonata No. 14 in C-Sharp Minor: I. Adagio sostenuto"),
            ("Piano Sonata No. 8 in C minor", "Piano Sonata No. 5 in C minor"),
            ("Nocturne in E minor", "Nocturne in E major"),
            ("Symphony No. 5 - II. Andante", "Symphony No. 5"),
            ("Calm (Part 1)", "Calm (Part 2)"),
            ("Calm - Track 2", "Calm"),
            ("", ""),
        ] {
            assert!(!same_title(a, b), "{a} | {b}");
        }
    }

    #[test]
    fn different_versions_and_artists_are_refused() {
        let artists = vec!["The Weeknd".to_owned()];
        let w = wanted("Blinding Lights", &artists, None, 202_000);
        let mk = |title: &'static str, artist: &'static str, secs| Offered { title, artist, album: None, seconds: Some(secs), official_audio: true };
        assert!(score(&w, &mk("Blinding Lights (Karaoke Version)", "The Weeknd", 202)).is_none());
        assert!(score(&w, &mk("Blinding Lights (instrumental)", "Party Tyme", 202)).is_none());
        assert!(score(&w, &mk("Blinding Lights", "Party Tyme", 202)).is_none());
        assert!(score(&w, &mk("Blinding Lights", "Weeknd", 260)).is_none());
        assert!(score(&w, &mk("Blinding Lights", "Weeknd", 202)).is_some());
        let live = wanted("Blinding Lights - Live", &artists, None, 210_000);
        assert!(score(&live, &mk("Blinding Lights", "The Weeknd", 210)).is_none());
    }

    #[test]
    fn the_better_candidate_scores_higher() {
        let artists = vec!["Adele".to_owned()];
        let w = wanted("Hello", &artists, Some("25"), 295_000);
        let good = Offered { title: "Hello", artist: "Adele", album: Some("25"), seconds: Some(295), official_audio: true };
        let loose = Offered { title: "Hello", artist: "Adele", album: Some("Greatest Hits"), seconds: Some(301), official_audio: false };
        assert!(score(&w, &good).unwrap() > score(&w, &loose).unwrap());
    }
}
