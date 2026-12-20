//! Plugins mixed: which song, album or artist of a source that describes music (artists, covers, lyrics, radio) is the
//! same as one of a source that has the files, so that the files get all of that. As strict as imports and choosing:
//! a song is the same only where `offers::same_or_single` says so, also a remaster of it where the file doesn't name
//! its print, and in doubt there is no link. Pure: the job that asks both sides and writes `plugin_links` is in the API.

use std::cmp::Reverse;

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::{
    import_match::{artist_set, artist_similarity, core_title, fold, same_title, version_flags},
    import_resolution::{credited, ImportMetadata},
    offers::{same_or_single_any_print, Found},
};

/// A song as either side says it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Song<'a> {
    pub title: &'a str,
    pub artist: Option<&'a str>,
    pub seconds: Option<i32>,
    pub isrc: Option<&'a str>,
    /// None where the source doesn't say.
    pub explicit: Option<bool>,
}

/// An album and its songs in order, the discs one after another.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Album<'a> {
    pub name: &'a str,
    pub artist: Option<&'a str>,
    pub songs: Vec<Song<'a>>,
    /// The music of a film, a series or a game. None where the source doesn't say.
    pub soundtrack: Option<bool>,
}

/// How sure a link is. Only `Likely` and `Sure` are made by themselves; `Unsure` is shown to administrators to decide.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Confidence {
    Unsure,
    Likely,
    Sure,
}

impl Confidence {
    pub fn name(self) -> &'static str {
        match self {
            Self::Unsure => "unsure",
            Self::Likely => "likely",
            Self::Sure => "sure",
        }
    }

    pub fn links(self) -> bool { self >= Self::Likely }
}

/// One reason for a link, or for doubt about it, as administrators see it.
#[derive(Clone, Debug, PartialEq)]
pub enum Clue {
    /// The same recording number.
    Isrc,
    /// The same title, with the same version words.
    Title,
    /// 1.0 for the lead artist, 0.75 for one of the others.
    Artist { share: f64 },
    /// Seconds apart.
    Length { off: u32 },
    /// The same album name.
    Album,
    /// Songs of the folder that match songs of the album in the same order, of how many on each side.
    Tracks { matched: usize, of: usize, theirs: usize },
    /// The same place on the album, from 1.
    Place { at: usize },
    /// Of an artist's linked songs, how many are by the described artist.
    Songs { linked: usize, of: usize },
    /// What each side says about it, where either says something.
    Explicit { file: Option<bool>, described: Option<bool> },
    Doubt(&'static str),
}

impl Clue {
    pub fn json(&self) -> Value {
        match self {
            Self::Isrc => json!({"clue": "isrc"}),
            Self::Title => json!({"clue": "title"}),
            Self::Artist { share } => json!({"clue": "artist", "share": share}),
            Self::Length { off } => json!({"clue": "length", "off": off}),
            Self::Album => json!({"clue": "album"}),
            Self::Tracks { matched, of, theirs } => json!({"clue": "tracks", "matched": matched, "of": of, "theirs": theirs}),
            Self::Place { at } => json!({"clue": "place", "at": at}),
            Self::Songs { linked, of } => json!({"clue": "songs", "linked": linked, "of": of}),
            Self::Explicit { file, described } => json!({"clue": "explicit", "file": file, "described": described}),
            Self::Doubt(why) => json!({"clue": "doubt", "why": why}),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Fit {
    pub confidence: Confidence,
    pub score: f64,
    pub clues: Vec<Clue>,
    /// The file doesn't say whether it is explicit and the described song is clean: it may stand in for a member who
    /// hears only clean songs only if the song has a single version, as `same_or_single` says.
    pub single: bool,
}

impl Fit {
    /// For `plugin_links.evidence`.
    pub fn evidence(&self) -> Value { Value::Array(self.clues.iter().map(Clue::json).collect()) }

    fn doubt(mut self, why: &'static str) -> Self {
        self.confidence = Confidence::Unsure;
        self.clues.push(Clue::Doubt(why));
        self
    }
}

/// An album that fits, and which of its songs are which file: (file, described, fit), in order.
#[derive(Clone, Debug, PartialEq)]
pub struct AlbumFit {
    pub fit: Fit,
    pub songs: Vec<(usize, usize, Fit)>,
}

/// The rules' own version: another one makes Mint decide again what it decided before, except what was done by hand.
pub const RULES: u32 = 2;
/// Seconds that the same recording may differ by on two sources, as when choosing.
const SAME_LENGTH: u32 = 5;
/// Words that only say which edition of an album it is.
const EDITION: [&str; 16] = [
    "deluxe", "edition", "expanded", "remaster", "remastered", "anniversary", "version", "special", "super", "bonus",
    "tracks", "collectors", "collector", "legacy", "disc", "cd",
];

/// Words in an album's name that say it is the music of a film, a series or a game.
const SOUNDTRACK: [&str; 5] = ["soundtrack", "soundtracks", "score", "ost", "o s t"];

/// Whether an album is a soundtrack: its source says so, or its name does, as in "Dune (Original Motion Picture
/// Soundtrack)" or "Arrival OST". None where neither says anything.
fn soundtrack(album: &Album<'_>) -> Option<bool> {
    let name = format!(" {} ", fold(album.name));
    if SOUNDTRACK.iter().any(|word| name.contains(&format!(" {word} "))) { Some(true) } else { album.soundtrack }
}

/// "Various Artists" and its short forms: an album of many artists.
pub fn various(artist: Option<&str>) -> bool {
    artist.is_some_and(|artist| matches!(fold(artist).as_str(), "various" | "various artists" | "va" | "multiple artists"))
}

/// Whether two album names are the same album, whichever edition. A live album is another one.
pub fn same_album(a: &str, b: &str) -> bool {
    let name = |name: &str| {
        let core = core_title(name);
        let mut words: Vec<&str> = core.split(' ').collect();
        // "Deluxe Edition", "Disc 2": never the whole name, as in "1989".
        while words.len() > 1 {
            let last = words[words.len() - 1];
            let numbered = last.bytes().all(|b| b.is_ascii_digit()) && words.len() > 2 && EDITION.contains(&words[words.len() - 2]);
            if numbered { words.truncate(words.len() - 2) } else if EDITION.contains(&last) { words.pop(); } else { break }
        }
        words.join(" ")
    };
    let (one, other) = (name(a), name(b));
    !one.is_empty() && one == other && version_flags(a) == version_flags(b)
}

/// Whether `file` is the recording `described`, by title, version, artist, length, ISRC and explicit marks. On its own,
/// only the same ISRC makes it sure: the same song is also on singles and compilations, with other covers.
pub fn song_fit(file: &Song<'_>, described: &Song<'_>) -> Option<Fit> {
    let (seconds, artist) = (file.seconds?, file.artist.filter(|artist| !artist.trim().is_empty())?);
    let off = seconds.abs_diff(described.seconds?);
    let (theirs, ours) = (isrc(described.isrc), isrc(file.isrc));
    if off > SAME_LENGTH || ours.zip(theirs).is_some_and(|(ours, theirs)| !ours.eq_ignore_ascii_case(theirs)) {
        return None;
    }
    let artists = credited(described.artist?);
    let wanted = ImportMetadata { title: described.title.to_owned(), artists: artists.clone(), album: None, duration_ms: described.seconds?.checked_mul(1000), isrc: theirs.map(str::to_owned) };
    let found = Found { title: file.title, artist, album: None, seconds, isrc: ours, explicit: file.explicit };
    let (score, single) = same_or_single_any_print(&wanted, described.explicit, &found)?;
    let same_isrc = ours.is_some() && theirs.is_some();
    let mut clues = Vec::new();
    if same_isrc { clues.push(Clue::Isrc); }
    if same_title(file.title, described.title) { clues.push(Clue::Title); }
    let share = artist_similarity(&artists, artist);
    if share > 0.0 { clues.push(Clue::Artist { share }); }
    clues.push(Clue::Length { off });
    if file.explicit.is_some() || described.explicit.is_some() { clues.push(Clue::Explicit { file: file.explicit, described: described.explicit }); }
    let confidence = if same_isrc { Confidence::Sure } else { Confidence::Unsure };
    Some(Fit { confidence, score, clues, single })
}

fn isrc(isrc: Option<&str>) -> Option<&str> { isrc.map(str::trim).filter(|isrc| !isrc.is_empty()) }

/// A song without the album around it, such as a loose file: also the same album name makes it likely.
pub fn song_alone(file: &Song<'_>, file_album: Option<&str>, described: &Song<'_>, described_album: Option<&str>) -> Option<Fit> {
    let mut fit = song_fit(file, described)?;
    if fit.confidence == Confidence::Sure { return Some(fit); }
    if file_album.zip(described_album).is_some_and(|(one, other)| same_album(one, other)) {
        fit.clues.push(Clue::Album);
        let lead = fit.clues.iter().any(|clue| matches!(clue, Clue::Artist { share } if *share >= 1.0));
        let close = fit.clues.iter().any(|clue| matches!(clue, Clue::Length { off } if *off <= 2));
        if lead && close && fit.clues.contains(&Clue::Title) { fit.confidence = Confidence::Likely; }
    }
    Some(fit)
}

/// The best of what a describer found for a loose song: (song, its album).
pub fn best_song(file: &Song<'_>, file_album: Option<&str>, found: &[(Song<'_>, Option<&str>)]) -> Option<(usize, Fit)> {
    let mut fits: Vec<(usize, Fit)> = found.iter().enumerate().filter_map(|(at, (song, album))| Some((at, song_alone(file, file_album, song, *album)?))).collect();
    // The describer's own order counts last: it lists what it thinks best first.
    fits.sort_by(|(a, one), (b, other)| other.confidence.cmp(&one.confidence).then(one.single.cmp(&other.single)).then(other.score.total_cmp(&one.score)).then(a.cmp(b)));
    fits.into_iter().next()
}

/// Whether a folder of files is a described album: most of its songs are songs of the album, in the same order and
/// length, by the same artist. Bonus tracks on either side may stay alone; a song that doesn't fit (a hidden track at
/// the end of a file, another version) stays unlinked.
pub fn album_fit(file: &Album<'_>, described: &Album<'_>) -> Option<AlbumFit> {
    let (n, m) = (file.songs.len(), described.songs.len());
    if n == 0 || m == 0 || !same_artist(file.artist, described.artist) {
        return None;
    }
    let pairs = in_order(file, described);
    let k = pairs.len();
    let named = same_album(file.name, described.name);
    let by_isrc = pairs.iter().filter(|(.., fit)| fit.clues.contains(&Clue::Isrc)).count();
    // A name in another script still fits where the recordings' own numbers say so.
    if k == 0 || !named && !(k >= 2 && by_isrc * 5 >= k * 4) {
        return None;
    }
    let most = |part: usize, whole: usize| part * 5 >= whole * 4;
    let half = |part: usize, whole: usize| part * 2 >= whole;
    let mut confidence = if k >= 3 && most(k, n) && most(k, m) {
        Confidence::Sure
    } else if k >= 2 && (most(k, n) && half(k, m) || k * 10 >= m * 9 && half(k, n)) || k == n && k == m {
        Confidence::Likely
    } else {
        Confidence::Unsure
    };
    let mut clues = Vec::new();
    // A soundtrack in the files only stands for a soundtrack: the songs of a film are often songs of other albums.
    // Where the describer doesn't say what its album is, only a sure fit links by itself.
    if file.soundtrack == Some(true) {
        match soundtrack(described) {
            Some(true) => {}
            Some(false) => return None,
            None if confidence == Confidence::Sure => {}
            None => {
                confidence = Confidence::Unsure;
                clues.push(Clue::Doubt("A soundtrack, and the other side doesn't say whether its album is one."));
            }
        }
    }
    if named { clues.push(Clue::Album); }
    if let (Some(artist), Some(theirs)) = (file.artist.filter(|a| !various(Some(a))), described.artist.filter(|a| !various(Some(a)))) {
        clues.push(Clue::Artist { share: artist_similarity(&credited(theirs), artist) });
    }
    clues.push(Clue::Tracks { matched: k, of: n, theirs: m });
    // Songs that one side marks explicit and the other clean never pair: say so where whole albums are marked.
    let marked = |songs: &[Song<'_>]| {
        let marks: Vec<bool> = songs.iter().filter_map(|song| song.explicit).collect();
        (marks.len() * 2 > songs.len()).then(|| marks.contains(&true))
    };
    if let (Some(ours), Some(theirs)) = (marked(&file.songs), marked(&described.songs)) {
        if ours != theirs { clues.push(Clue::Explicit { file: Some(ours), described: Some(theirs) }); }
    }
    let score = pairs.iter().map(|(.., fit)| fit.score.min(1.0)).sum::<f64>() / n.max(m) as f64;
    let single = pairs.iter().any(|(.., fit)| fit.single);
    let songs = pairs.into_iter().map(|(at, theirs, mut fit)| {
        if confidence.links() { fit.confidence = fit.confidence.max(confidence); }
        if at == theirs { fit.clues.push(Clue::Place { at: at + 1 }); }
        fit.clues.push(Clue::Album);
        (at, theirs, fit)
    }).collect();
    Some(AlbumFit { fit: Fit { confidence, score, clues, single }, songs })
}

/// Album artists that can be the same: both named alike, both compilations, or one side doesn't say.
fn same_artist(file: Option<&str>, described: Option<&str>) -> bool {
    match (file.filter(|artist| !artist.trim().is_empty()), described.filter(|artist| !artist.trim().is_empty())) {
        (Some(file), Some(described)) if various(Some(file)) || various(Some(described)) => various(Some(file)) == various(Some(described)),
        (Some(file), Some(described)) => artist_similarity(&credited(described), file) > 0.0,
        _ => true,
    }
}

/// A song's own artist, or else the album's unless that is "Various Artists".
fn artist<'a>(song: &Song<'a>, album: &Album<'a>) -> Option<&'a str> { song.artist.or(album.artist).filter(|artist| !various(Some(artist))) }

/// The most songs that fit in the same order on both sides.
fn in_order(file: &Album<'_>, described: &Album<'_>) -> Vec<(usize, usize, Fit)> {
    let (n, m) = (file.songs.len(), described.songs.len());
    let near = |a: &Song<'_>, b: &Song<'_>| a.seconds.zip(b.seconds).is_some_and(|(a, b)| a.abs_diff(b) <= SAME_LENGTH);
    // The songs of a live album often say so only at the describer: then the folder's of that very album are live too.
    let live = same_album(file.name, described.name) && described.songs.iter().filter(|song| version_flags(song.title).contains("live")).count() * 5 >= m * 4;
    let titles: Vec<String> = file.songs.iter().map(|song| if live && version_flags(song.title).is_empty() { format!("{} (Live)", song.title) } else { song.title.to_owned() }).collect();
    let fits: Vec<Vec<Option<Fit>>> = file.songs.iter().zip(&titles).map(|(ours, title)| described.songs.iter().map(|theirs| {
        if !near(ours, theirs) { return None; }
        song_fit(&Song { title, artist: artist(ours, file), ..*ours }, &Song { artist: artist(theirs, described), ..*theirs })
    }).collect()).collect();
    let mut most = vec![vec![0usize; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            let with = if fits[i][j].is_some() { most[i + 1][j + 1] + 1 } else { 0 };
            most[i][j] = with.max(most[i + 1][j]).max(most[i][j + 1]);
        }
    }
    let (mut pairs, mut i, mut j) = (Vec::new(), 0, 0);
    while i < n && j < m {
        match &fits[i][j] {
            Some(fit) if most[i][j] == most[i + 1][j + 1] + 1 => {
                pairs.push((i, j, fit.clone()));
                i += 1;
                j += 1;
            }
            _ if most[i + 1][j] >= most[i][j + 1] => i += 1,
            _ => j += 1,
        }
    }
    pairs
}

/// The described album that a folder is, among what the describer found. Of two that fit equally, such as an album
/// and its remaster with the same songs, the one with the folder's very name wins; otherwise nobody can tell.
pub fn best_album(file: &Album<'_>, found: &[Album<'_>]) -> Option<(usize, AlbumFit)> {
    let fits = found.iter().enumerate().filter_map(|(at, album)| Some((at, album_fit(file, album)?)));
    let off = |fit: &AlbumFit| fit.songs.iter().flat_map(|(.., fit)| &fit.clues).map(|clue| match clue { Clue::Length { off } => *off, _ => 0 }).sum::<u32>();
    let singles = |fit: &AlbumFit| fit.songs.iter().filter(|(.., fit)| fit.single).count();
    let exact = |at: usize| fold(found[at].name) == fold(file.name);
    // Where the files don't say whether they are explicit, the explicit edition is the careful choice: a member who
    // hears only clean songs never sees it.
    let mut ranked: Vec<_> = fits.into_iter().map(|(at, fit)| ((fit.fit.confidence, fit.songs.len(), Reverse(singles(&fit)), Reverse(off(&fit)), exact(at)), at, fit)).collect();
    ranked.sort_by(|(one, a, _), (other, b, _)| other.cmp(one).then(a.cmp(b)));
    let tied = ranked.get(1).is_some_and(|(second, ..)| *second == ranked[0].0);
    let (_, at, mut best) = ranked.into_iter().next()?;
    if tied && best.fit.confidence.links() {
        best.fit = best.fit.doubt("Two albums fit equally well.");
        for (.., song) in &mut best.songs {
            if !song.clues.contains(&Clue::Isrc) { song.confidence = Confidence::Unsure; }
        }
    }
    Some((at, best))
}

/// Whether an artist of the files is a described artist: their linked songs and albums nearly all lead there, and the
/// names are the same. `votes` of `of` linked ones lead to this artist.
pub fn artist_fit(name: &str, described: &str, votes: usize, of: usize) -> Option<Fit> {
    if artist_set(name).is_empty() || artist_set(name) != artist_set(described) || votes < 2 || votes * 5 < of * 4 {
        return None;
    }
    let confidence = if votes >= 5 && votes == of { Confidence::Sure } else { Confidence::Likely };
    Some(Fit { confidence, score: votes as f64 / of as f64, clues: vec![Clue::Artist { share: 1.0 }, Clue::Songs { linked: votes, of }], single: false })
}

/// What the files said when a link was decided, to see whether they changed since.
pub fn fingerprint(album: &Album<'_>) -> String {
    let mut hash = Sha256::new();
    for part in [album.name, album.artist.unwrap_or_default()] { hash.update(part.as_bytes()); hash.update([0]); }
    // Only where it says so, so that what was decided before stays decided.
    if album.soundtrack == Some(true) { hash.update(b"soundtrack\0"); }
    for song in &album.songs {
        let said = format!("{}\0{}\0{:?}\0{}\0{:?}\0", song.title, song.artist.unwrap_or_default(), song.seconds, song.isrc.unwrap_or_default(), song.explicit);
        hash.update(said.as_bytes());
    }
    hash.finalize().iter().take(12).map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(title: &'static str, seconds: i32) -> Song<'static> {
        Song { title, artist: Some("Paper Lanterns"), seconds: Some(seconds), isrc: None, explicit: None }
    }

    fn album(name: &'static str, artist: Option<&'static str>, songs: &[Song<'static>]) -> Album<'static> {
        Album { name, artist, songs: songs.to_vec(), soundtrack: None }
    }

    const TEN: [(&str, i32); 10] = [
        ("Night Bus", 201), ("Small Hours", 187), ("Harbour Lights", 240), ("Paper Moon", 199), ("Lanterns", 305),
        ("Tidewater", 222), ("Old Station", 178), ("Fog Horn", 263), ("Last Ferry", 214), ("Home Again", 251),
    ];

    fn ten() -> Vec<Song<'static>> { TEN.iter().map(|(title, seconds)| song(title, *seconds)).collect() }

    fn clean(songs: &[Song<'static>]) -> Vec<Song<'static>> { songs.iter().map(|song| Song { explicit: Some(false), ..*song }).collect() }

    #[test]
    fn one_song_is_the_same_only_as_strictly_as_when_choosing() {
        let night = song("Night Bus", 201);
        let fit = |file: Song<'static>, described: Song<'static>| song_fit(&file, &described);
        let same = fit(night, Song { explicit: Some(false), ..night }).expect("the same song");
        assert_eq!(same.confidence, Confidence::Unsure, "without its album it could be the single or a compilation");
        assert!(same.clues.contains(&Clue::Title) && same.clues.contains(&Clue::Length { off: 0 }));
        // (file, described, fits)
        let cases: &[(Song<'static>, Song<'static>, bool, &str)] = &[
            (song("night bus", 203), night, true, "case and two seconds"),
            (song("Café", 200), song("Cafe", 200), true, "accents"),
            (Song { artist: Some("Paper Lanterns feat. Bo"), ..song("Night Bus (feat. Bo)", 201) }, night, true, "feat."),
            (song("Night Bus (Live)", 201), night, false, "live"),
            (song("Night Bus (Remix)", 201), night, false, "remix"),
            (song("Night Bus - 2011 Remaster", 201), night, false, "remaster"),
            (night, song("Night Bus (2004 Remaster)", 202), true, "a file that doesn't say which print, as imports take it"),
            (song("Night Bus - Mono", 201), song("Night Bus (2004 Remaster)", 201), false, "a file of another print"),
            (song("Night Bus (Live)", 201), song("Night Bus (Live) [2004 Remaster]", 201), true, "the same live recording, remastered"),
            (song("Night Bus (Live)", 201), song("Night Bus (2004 Remaster)", 201), false, "live, and a remaster of the studio recording"),
            (song("Night Bus (Radio Edit)", 201), night, false, "edit"),
            (night, song("Night Bus (Radio Edit)", 200), false, "a file that doesn't say which print, and an edit"),
            (night, song("Night Bus (Edit)", 200), false, "an edit"),
            (night, song("Night Bus (Mono)", 200), false, "the mono print"),
            (night, song("Night Bus - Mono", 200), false, "the mono print, after a dash"),
            (night, song("Night Bus (2022 Mix)", 200), false, "a new mix"),
            (night, song("Night Bus - Single Mix", 200), false, "the single mix"),
            (night, song("Night Bus (Clean)", 200), false, "the clean print"),
            (night, song("Night Bus (Remastered 2009)", 200), true, "a remaster with its year"),
            (song("Night Bus (Acoustic)", 201), night, false, "acoustic"),
            (song("Night Bus (Live)", 201), song("Night Bus (Live)", 202), true, "both live"),
            (Song { artist: Some("Somebody Else"), ..night }, night, false, "same title, other artist"),
            (song("Night Bus", 207), night, false, "six seconds longer"),
            (Song { seconds: None, ..night }, night, false, "a file whose tags aren't read has no length"),
            (Song { artist: None, ..night }, night, false, "a file without an artist"),
            (song("夜行バス", 201), song("Yakou Bus", 201), false, "another script"),
            (Song { isrc: Some("JPABC2400001"), ..song("夜行バス", 201) }, Song { isrc: Some("jpabc2400001"), ..song("Yakou Bus", 201) }, true, "another script with the same ISRC"),
            (Song { isrc: Some("USABC2400001"), ..night }, Song { isrc: Some("USABC1100001"), ..night }, false, "other ISRC: another master"),
            (song("Symphony No. 5 in C minor, Op. 67: I. Allegro con brio", 450), song("Symphony No. 5 in C minor, Op. 67: II. Andante con moto", 450), false, "another movement"),
            (song("Symphony No. 5 in C minor, Op. 67: II. Andante con moto", 600), song("Symphony No. 5 in C Minor, Op. 67 - II. Andante con moto", 601), true, "the same movement"),
        ];
        for (file, described, fits, what) in cases {
            assert_eq!(fit(*file, *described).is_some(), *fits, "{what}");
        }
        let isrc = fit(Song { isrc: Some("USABC2400001"), ..night }, Song { isrc: Some("USABC2400001"), ..night }).expect("ISRC");
        assert_eq!(isrc.confidence, Confidence::Sure);
    }

    #[test]
    fn a_clean_member_never_gets_an_explicit_file_through_a_link() {
        let night = song("Night Bus", 201);
        let fit = |file: Option<bool>, described: Option<bool>| song_fit(&Song { explicit: file, ..night }, &Song { explicit: described, ..night }).map(|fit| fit.single);
        assert_eq!(fit(Some(true), Some(false)), None, "the explicit file isn't the clean song");
        assert_eq!(fit(Some(false), Some(true)), None, "nor the other way round");
        assert_eq!(fit(Some(true), Some(true)), Some(false));
        assert_eq!(fit(None, Some(true)), Some(false));
        assert_eq!(fit(Some(false), Some(false)), Some(false));
        assert_eq!(fit(None, Some(false)), Some(true), "it may be the explicit version: only for a song that has one");
        assert_eq!(fit(Some(true), None), None, "a describer that doesn't say may mean the clean one");

        let clean: Vec<Song<'static>> = ten().into_iter().map(|song| Song { explicit: Some(false), ..song }).collect();
        let mut explicit: Vec<Song<'static>> = ten().into_iter().map(|song| Song { explicit: Some(true), ..song }).collect();
        explicit[9].explicit = Some(false);
        let fit = album_fit(&album("Small Hours", Some("Paper Lanterns"), &clean), &album("Small Hours", Some("Paper Lanterns"), &explicit)).expect("one clean song fits");
        assert_eq!((fit.fit.confidence, fit.songs.len()), (Confidence::Unsure, 1), "the clean album isn't the explicit one");
        assert!(fit.fit.clues.contains(&Clue::Explicit { file: Some(false), described: Some(true) }), "and the admin is told why");
    }

    #[test]
    fn a_loose_song_needs_its_album_or_its_isrc() {
        let night = song("Night Bus", 201);
        let confidence = |file_album, described_album, described: Song<'static>| song_alone(&night, file_album, &described, described_album).map(|fit| fit.confidence);
        assert_eq!(confidence(Some("Small Hours"), Some("Small Hours (Deluxe Edition)"), night), Some(Confidence::Likely));
        assert_eq!(confidence(Some("Small Hours"), Some("Greatest Hits"), night), Some(Confidence::Unsure), "a compilation has another cover");
        assert_eq!(confidence(None, Some("Small Hours"), night), Some(Confidence::Unsure));
        assert_eq!(confidence(Some("Small Hours"), Some("Small Hours"), song("Night Bus", 204)), Some(Confidence::Unsure), "three seconds is close, not near enough alone");
        assert_eq!(confidence(Some("Small Hours"), Some("Small Hours Live"), night), Some(Confidence::Unsure), "the live album");
        let found = [(night, Some("Greatest Hits")), (song("Night Bus", 201), Some("Small Hours")), (song("Night Bus (Live)", 201), Some("Small Hours"))];
        let (at, fit) = best_song(&night, Some("Small Hours"), &found).expect("found");
        assert_eq!((at, fit.confidence), (1, Confidence::Likely));
        assert!(best_song(&night, None, &[(song("Night Train", 201), None)]).is_none());
    }

    #[test]
    fn album_names_ignore_the_edition() {
        for (a, b, same) in [
            ("Small Hours", "Small Hours (Deluxe Edition)", true),
            ("Small Hours", "Small Hours - 2011 Remaster", true),
            ("Small Hours [Disc 1]", "Small Hours", true),
            ("Small Hours (Super Deluxe)", "small hours", true),
            ("Small Hours", "Small Hours Live", false),
            ("Small Hours", "Smaller Hours", false),
            ("1989", "1989 (Deluxe)", true),
            ("", "", false),
        ] {
            assert_eq!(same_album(a, b), same, "{a} | {b}");
        }
    }

    #[test]
    fn a_folder_is_an_album_when_most_songs_fit_in_order() {
        let small = album("Small Hours", Some("Paper Lanterns"), &ten());
        let confidence = |file: &Album<'static>, described: &Album<'static>| album_fit(file, described).map(|fit| (fit.fit.confidence, fit.songs.len()));
        assert_eq!(confidence(&small, &small), Some((Confidence::Sure, 10)));

        let mut longer = ten();
        longer.extend([song("Bonus One", 190), song("Bonus Two", 210), song("Demo Tape", 150), song("Night Bus (Live)", 230)]);
        let deluxe = album("Small Hours (Deluxe)", Some("Paper Lanterns"), &longer);
        assert_eq!(confidence(&deluxe, &small), Some((Confidence::Likely, 10)), "a folder with bonus tracks");
        assert_eq!(confidence(&small, &deluxe), Some((Confidence::Likely, 10)), "the standard edition of a deluxe album");

        let mut hidden = ten();
        hidden[9].seconds = Some(1200);
        let fit = album_fit(&album("Small Hours", Some("Paper Lanterns"), &hidden), &small).expect("fits");
        assert_eq!((fit.fit.confidence, fit.songs.len()), (Confidence::Sure, 9), "a hidden track after the last song");
        assert!(fit.songs.iter().all(|(at, ..)| *at != 9), "that file stays as it is");
        assert!(fit.songs.iter().all(|(.., song)| song.confidence == Confidence::Sure && song.clues.contains(&Clue::Album)));

        let mut shuffled = ten();
        shuffled.reverse();
        assert_eq!(confidence(&album("Small Hours", Some("Paper Lanterns"), &shuffled), &small), Some((Confidence::Unsure, 1)), "another order is a playlist");

        let other = album("Small Hours", Some("Somebody Else"), &ten());
        assert_eq!(confidence(&other, &small), None, "same name, other artist");
        assert_eq!(confidence(&album("Small Hours Live", Some("Paper Lanterns"), &ten()), &small), None, "the live album");
        let untagged: Vec<Song<'static>> = ten().into_iter().map(|song| Song { seconds: None, ..song }).collect();
        assert_eq!(confidence(&album("Small Hours", Some("Paper Lanterns"), &untagged), &small), None, "files whose tags aren't read yet");

        let one = [song("Night Bus", 201)];
        assert_eq!(confidence(&album("Night Bus", Some("Paper Lanterns"), &one), &album("Night Bus", Some("Paper Lanterns"), &one)), Some((Confidence::Likely, 1)), "a single");
        let downloads = album("Downloads", None, &ten()[..4]);
        assert_eq!(confidence(&downloads, &small), None, "a folder of loose songs");
    }

    #[test]
    fn the_songs_of_a_live_album_are_live() {
        let theirs: Vec<Song<'static>> = TEN.iter().map(|(title, seconds)| song(String::leak(format!("{title} (Live)")), seconds + 30)).collect();
        let files: Vec<Song<'static>> = TEN.iter().map(|(title, seconds)| song(title, seconds + 30)).collect();
        let confidence = |file: &'static str, described: &'static str| album_fit(&album(file, Some("Paper Lanterns"), &files), &album(described, Some("Paper Lanterns"), &theirs)).map(|fit| fit.fit.confidence);
        assert_eq!(confidence("Unplugged in Lisbon", "Unplugged in Lisbon"), Some(Confidence::Sure), "files of the live album that don't say so");
        assert_eq!(confidence("Small Hours", "Unplugged in Lisbon"), None, "nor does the folder's name");
        assert_eq!(album_fit(&album("Unplugged in Lisbon", Some("Paper Lanterns"), &files), &album("Unplugged in Lisbon", Some("Paper Lanterns"), &ten())).map(|fit| fit.songs.len()), None, "the studio songs are another length");
    }

    #[test]
    fn a_soundtrack_only_stands_for_a_soundtrack() {
        let file = |songs: &[Song<'static>]| Album { soundtrack: Some(true), ..album("Small Hours", Some("Paper Lanterns"), songs) };
        let theirs = |name: &'static str, soundtrack: Option<bool>, songs: &[Song<'static>]| Album { soundtrack, ..album(name, Some("Paper Lanterns"), songs) };
        let confidence = |file: &Album<'static>, described: &Album<'static>| album_fit(file, described).map(|fit| fit.fit.confidence);
        let (all, two) = (ten(), &ten()[..2]);
        assert_eq!(confidence(&file(&all), &theirs("Small Hours", Some(true), &all)), Some(Confidence::Sure), "both say so");
        assert_eq!(confidence(&file(&all), &theirs("Small Hours", Some(false), &all)), None, "the describer says it is no soundtrack");
        assert_eq!(confidence(&file(&all), &theirs("Small Hours", None, &all)), Some(Confidence::Sure), "it doesn't say, and every song fits");
        let doubt = album_fit(&file(two), &theirs("Small Hours", None, two)).expect("fits");
        assert_eq!(doubt.fit.confidence, Confidence::Unsure, "it doesn't say, and the fit is only likely");
        assert!(doubt.fit.clues.iter().any(|clue| matches!(clue, Clue::Doubt(_))) && doubt.songs.iter().all(|(.., song)| !song.confidence.links()));
        assert_eq!(confidence(&file(two), &theirs("Small Hours", Some(true), two)), Some(Confidence::Likely));
        for name in ["Small Hours (Original Motion Picture Soundtrack)", "Small Hours OST", "Small Hours (Original Score)", "Small Hours - O.S.T."] {
            assert_eq!(soundtrack(&theirs(name, Some(false), two)), Some(true), "{name}");
        }
        assert_eq!(soundtrack(&theirs("Scoreboard", None, two)), None, "a word that only starts like one");
        assert_eq!(confidence(&album("Small Hours", Some("Paper Lanterns"), two), &theirs("Small Hours", Some(true), two)), Some(Confidence::Likely), "files that say nothing");
    }

    #[test]
    fn discs_follow_each_other() {
        let mut both: Vec<Song<'static>> = ten();
        both.extend(TEN.iter().map(|(title, seconds)| Song { title: match *title { "Night Bus" => "Night Bus Reprise", other => other }, seconds: Some(seconds + 31), ..song(title, *seconds) }));
        let two = album("Small Hours", Some("Paper Lanterns"), &both);
        let fit = album_fit(&album("Small Hours [CD1]", Some("Paper Lanterns"), &both), &two).expect("fits");
        assert_eq!((fit.fit.confidence, fit.songs.len()), (Confidence::Sure, 20));
        assert!(fit.songs.iter().all(|(at, theirs, _)| at == theirs));
    }

    #[test]
    fn compilations_go_by_each_songs_artist() {
        let artists = ["Ada", "Bo", "Cy", "Di"];
        let songs: Vec<Song<'static>> = TEN[..4].iter().zip(artists).map(|((title, seconds), artist)| Song { artist: Some(artist), ..song(title, *seconds) }).collect();
        let mix = album("Summer Mix", Some("Various Artists"), &songs);
        assert_eq!(album_fit(&mix, &album("Summer Mix", Some("VA"), &songs)).map(|fit| fit.fit.confidence), Some(Confidence::Sure));
        assert!(album_fit(&mix, &album("Summer Mix", Some("Ada"), &songs)).is_none(), "an album of one of them");
        let wrong: Vec<Song<'static>> = songs.iter().map(|song| Song { artist: Some("Party Tyme"), ..*song }).collect();
        assert!(album_fit(&mix, &album("Summer Mix", Some("Various Artists"), &wrong)).is_none_or(|fit| !fit.fit.confidence.links()), "the same songs by somebody else");
        // A soundtrack whose files say "Various Artists" and whose describer names the composer: nobody can tell.
        assert!(album_fit(&album("Harbour (Original Score)", Some("Various Artists"), &songs), &album("Harbour (Original Score)", Some("Hans Zimmer"), &songs)).is_none());
    }

    #[test]
    fn classical_movements_are_each_their_own() {
        let movements = [
            ("Symphony No. 5 in C minor, Op. 67: I. Allegro con brio", 450), ("Symphony No. 5 in C minor, Op. 67: II. Andante con moto", 600),
            ("Symphony No. 5 in C minor, Op. 67: III. Scherzo. Allegro", 300), ("Symphony No. 5 in C minor, Op. 67: IV. Allegro", 640),
        ];
        let songs: Vec<Song<'static>> = movements.iter().map(|(title, seconds)| Song { artist: Some("Harbour Orchestra"), ..song(title, *seconds) }).collect();
        let theirs: Vec<Song<'static>> = movements.iter().map(|(title, seconds)| Song { artist: Some("Harbour Orchestra"), ..song(title, *seconds) })
            .map(|song| Song { title: match song.title { t if t.contains("III.") => "Symphony No. 5 in C Minor, Op. 67 - III. Scherzo: Allegro", t => t }, ..song }).collect();
        let fit = album_fit(&album("Beethoven: Symphony No. 5", Some("Harbour Orchestra"), &songs), &album("Beethoven: Symphony No. 5", Some("Harbour Orchestra"), &theirs)).expect("fits");
        assert_eq!(fit.songs.len(), 4);
        let swapped = [songs[1], songs[0], songs[2], songs[3]];
        let fit = album_fit(&album("Beethoven: Symphony No. 5", Some("Harbour Orchestra"), &swapped), &album("Beethoven: Symphony No. 5", Some("Harbour Orchestra"), &theirs)).expect("fits");
        assert!(fit.songs.iter().all(|(at, theirs, _)| swapped[*at].title == movements[*theirs].0), "a movement never becomes another");
    }

    #[test]
    fn an_album_in_another_script_fits_by_isrc() {
        let isrcs = ["JPABC2400001", "JPABC2400002", "JPABC2400003"];
        let ours: Vec<Song<'static>> = ["夜行バス", "小さな時間", "港の灯"].iter().zip(isrcs).zip([201, 187, 240]).map(|((title, isrc), seconds)| Song { isrc: Some(isrc), ..song(title, seconds) }).collect();
        let theirs: Vec<Song<'static>> = ["Yakou Bus", "Chiisana Jikan", "Minato no Hi"].iter().zip(isrcs).zip([201, 187, 240]).map(|((title, isrc), seconds)| Song { isrc: Some(isrc), ..song(title, seconds) }).collect();
        let fit = album_fit(&album("小さな時間", Some("Paper Lanterns"), &ours), &album("Chiisana Jikan", Some("Paper Lanterns"), &theirs)).expect("fits");
        assert_eq!(fit.fit.confidence, Confidence::Sure);
        let without: Vec<Song<'static>> = ours.iter().map(|song| Song { isrc: None, ..*song }).collect();
        assert!(album_fit(&album("小さな時間", Some("Paper Lanterns"), &without), &album("Chiisana Jikan", Some("Paper Lanterns"), &theirs)).is_none());
    }

    #[test]
    fn of_two_equal_albums_only_the_folders_name_decides() {
        let files = album("Small Hours", Some("Paper Lanterns"), &ten());
        let first = album("Small Hours", Some("Paper Lanterns"), &ten());
        let remaster = album("Small Hours (2021 Remaster)", Some("Paper Lanterns"), &ten());
        let (at, fit) = best_album(&files, &[remaster.clone(), first.clone()]).expect("found");
        assert_eq!((at, fit.fit.confidence), (1, Confidence::Sure));
        let (_, fit) = best_album(&files, &[first.clone(), first.clone()]).expect("found");
        assert_eq!(fit.fit.confidence, Confidence::Unsure, "two the same: nobody can tell");
        assert!(fit.fit.clues.contains(&Clue::Doubt("Two albums fit equally well.")));
        assert!(fit.songs.iter().all(|(.., song)| !song.confidence.links()));
        let closer: Vec<Song<'static>> = ten().into_iter().map(|song| Song { seconds: song.seconds.map(|s| s + 3), ..song }).collect();
        let (at, fit) = best_album(&files, &[album("Small Hours", Some("Paper Lanterns"), &closer), first]).expect("found");
        assert_eq!((at, fit.fit.confidence), (1, Confidence::Sure), "the lengths decide");
    }

    #[test]
    fn the_explicit_edition_is_the_careful_choice() {
        let explicit: Vec<Song<'static>> = ten().into_iter().map(|song| Song { explicit: Some(true), ..song }).collect();
        let dirty = album("Small Hours", Some("Paper Lanterns"), &explicit);
        let tame = album("Small Hours", Some("Paper Lanterns"), &clean(&ten()));
        let (at, fit) = best_album(&album("Small Hours", Some("Paper Lanterns"), &ten()), &[tame.clone(), dirty.clone()]).expect("found");
        assert_eq!((at, fit.fit.confidence, fit.fit.single), (1, Confidence::Sure, false), "files that don't say");
        let (at, fit) = best_album(&album("Small Hours", Some("Paper Lanterns"), &clean(&ten())), &[dirty.clone(), tame.clone()]).expect("found");
        assert_eq!((at, fit.fit.single), (1, false), "files that say they are clean");
        let (at, fit) = best_album(&album("Small Hours", Some("Paper Lanterns"), &ten()), &[tame]).expect("found");
        assert_eq!((at, fit.fit.single), (0, true), "only the clean edition: a clean member gets the file only if it has a single version");
        assert!(best_album(&album("Small Hours", Some("Paper Lanterns"), &clean(&ten())), &[dirty]).is_none_or(|(_, fit)| !fit.fit.confidence.links()));
    }

    #[test]
    fn an_artist_follows_their_songs() {
        assert_eq!(artist_fit("Paper Lanterns", "Paper Lanterns", 6, 6).map(|fit| fit.confidence), Some(Confidence::Sure));
        assert_eq!(artist_fit("The Paper Lanterns", "Paper Lanterns", 4, 5).map(|fit| fit.confidence), Some(Confidence::Likely));
        assert!(artist_fit("Paper Lanterns", "Paper Lanterns", 3, 5).is_none(), "too many lead elsewhere");
        assert!(artist_fit("Paper Lanterns", "Paper Lanterns", 1, 1).is_none(), "one song says little");
        assert!(artist_fit("Paper Lanterns", "Paper Lanterns & Bo", 6, 6).is_none(), "a duo is somebody else");
        assert!(artist_fit("Ada", "Ada Lovelace Band", 6, 6).is_none());
    }

    #[test]
    fn the_fingerprint_changes_with_what_matters() {
        let small = album("Small Hours", Some("Paper Lanterns"), &ten());
        assert_eq!(fingerprint(&small), fingerprint(&small.clone()));
        let mut read = small.clone();
        read.songs[3].seconds = Some(200);
        assert_ne!(fingerprint(&small), fingerprint(&read));
        let mut marked = small.clone();
        marked.songs[0].explicit = Some(true);
        assert_ne!(fingerprint(&small), fingerprint(&marked));
    }

    #[test]
    fn evidence_is_plain_json() {
        let fit = song_fit(&Song { isrc: Some("USABC2400001"), ..song("Night Bus", 201) }, &Song { isrc: Some("USABC2400001"), explicit: Some(false), ..song("Night Bus", 202) }).expect("fits");
        assert_eq!(fit.evidence(), json!([{"clue": "isrc"}, {"clue": "title"}, {"clue": "artist", "share": 1.0}, {"clue": "length", "off": 1}, {"clue": "explicit", "file": null, "described": false}]));
        assert_eq!(Clue::Tracks { matched: 9, of: 10, theirs: 12 }.json(), json!({"clue": "tracks", "matched": 9, "of": 10, "theirs": 12}));
    }
}
