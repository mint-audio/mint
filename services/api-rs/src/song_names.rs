//! Which song somebody means who writes a title and an artist. It doesn't matter how they are written: capitals, accents,
//! signs and "(feat. …)" make no difference.
use super::*;
use std::collections::{HashMap, HashSet};
use unicode_normalization::UnicodeNormalization;

/// The most songs Mint compares with.
const MOST: i64 = 100_000;

/// Titles and artists that differ in signs, accents or capitals only are the same.
fn plain(text: &str) -> String { text.nfkd().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect() }

/// Without "(feat. …)" and the like.
fn bare(title: &str) -> &str {
    let at = ["(", "["].iter().filter_map(|sign| title.find(sign)).min().unwrap_or(title.len());
    if title[..at].trim().is_empty() { title } else { &title[..at] }
}

#[derive(Clone, Debug)]
pub(super) struct Song { pub id: Uuid, pub title: String, pub artist: String, plain: String, bare: String, by: String, first: String }

impl Song {
    pub fn new(id: Uuid, title: String, artist: String) -> Self {
        let first = plain(artist.split([',', '&']).next().unwrap_or_default());
        Self { id, plain: plain(&title), bare: plain(bare(&title)), by: plain(&artist), first, title, artist }
    }
}

/// The songs to look among.
pub(super) struct Songs {
    all: Vec<Song>,
    /// By title, whole and without what stands in brackets.
    named: HashMap<String, Vec<usize>>,
    /// Which copy somebody means who has more than one.
    prefer: HashSet<Uuid>,
}

impl Songs {
    pub fn new(all: Vec<Song>, prefer: HashSet<Uuid>) -> Self {
        let mut named: HashMap<String, Vec<usize>> = HashMap::new();
        for (at, song) in all.iter().enumerate() {
            named.entry(song.bare.clone()).or_default().push(at);
            if song.plain != song.bare { named.entry(song.plain.clone()).or_default().push(at); }
        }
        Self { all, named, prefer }
    }

    /// What `user` can open, as far as `more` lets it through; a condition about `t` with no values of its own.
    pub async fn of(db: &PgPool, user: Uuid, more: &str, prefer: HashSet<Uuid>) -> sqlx::Result<Self> {
        let sql = format!("SELECT t.id,left(t.title,300),left(t.artist,300) FROM tracks t WHERE t.stage IN ('ready','analyzing') AND {more} AND {} ORDER BY t.created_at,t.id LIMIT {MOST}", local_track::upload_access("$1"));
        let rows: Vec<(Uuid, String, String)> = sqlx::query_as(&sql).bind(user).fetch_all(db).await?;
        let made = tokio::task::spawn_blocking(move || Self::new(rows.into_iter().map(|(id, title, artist)| Song::new(id, title, artist)).collect(), prefer));
        made.await.map_err(|_| sqlx::Error::WorkerCrashed)
    }

    /// Those with this title, each with how well it fits; the same title with something else in brackets comes after.
    fn titled(&self, title: &str) -> impl Iterator<Item = (u8, &Song, usize)> {
        let (whole, short) = (plain(title), plain(bare(title)));
        let mut keys = vec![whole.clone(), short.clone()];
        keys.dedup();
        keys.into_iter().filter(|key| !key.is_empty()).filter_map(|key| self.named.get(&key)).flatten().filter_map(move |at| {
            let song = &self.all[*at];
            if song.plain == whole { Some((0, song, *at)) } else if song.bare == short { Some((2, song, *at)) } else { None }
        })
    }

    pub fn find(&self, title: &str, artist: &str) -> Option<&Song> {
        let wanted = Song::new(Uuid::nil(), String::new(), artist.into());
        let fits = |song: &Song| if song.by == wanted.by { Some(0) } else if !wanted.first.is_empty() && !song.first.is_empty() && (song.by.contains(&wanted.first) || wanted.by.contains(&song.first)) { Some(1) } else { None };
        self.titled(title).filter_map(|(name, song, at)| Some((name + fits(song)?, !self.prefer.contains(&song.id), at))).min().map(|(.., at)| &self.all[at])
    }

    /// The song of a line that somebody wrote or copied: "Artist – Title", the other way round, "Title by Artist" or only
    /// the title.
    pub fn line(&self, line: &str) -> Option<&Song> {
        let line = cleaned(line);
        for sign in [" – ", " — ", " - "] {
            // Either name can have a dash of its own.
            for (at, _) in line.match_indices(sign) {
                let (one, other) = (&line[..at], &line[at + sign.len()..]);
                if let Some(song) = self.find(cleaned(other), one).or_else(|| self.find(cleaned(one), other)) { return Some(song); }
            }
        }
        if let Some(song) = line.rmatch_indices(" by ").find_map(|(at, sign)| self.find(cleaned(&line[..at]), &line[at + sign.len()..])) { return Some(song); }
        self.titled(line).map(|(name, song, at)| (name, !self.prefer.contains(&song.id), at)).min().map(|(.., at)| &self.all[at])
    }
}

/// Without what lists put before an entry, and without quotes around it.
fn cleaned(line: &str) -> &str {
    let line = line.trim();
    let line = line.strip_prefix(['•', '·', '*', '–', '-']).filter(|rest| rest.starts_with(' ')).unwrap_or(line).trim();
    let number = line.trim_start_matches(|c: char| c.is_ascii_digit());
    let line = if number.len() < line.len() { number.strip_prefix(['.', ')']).filter(|rest| rest.starts_with(' ')).unwrap_or(line) } else { line };
    line.trim().trim_matches(['"', '“', '”', '„', '«', '»']).trim()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn songs() -> Songs {
        let known = |n: u128, title: &str, artist: &str| Song::new(Uuid::from_u128(n), title.into(), artist.into());
        Songs::new(vec![known(1, "Bad and Boujee (feat. Lil Uzi Vert)", "Migos"), known(2, "Déjà Vu", "Beyoncé, JAY-Z"), known(3, "Déjà Vu", "Olivia Rodrigo"), known(4, "Déjà Vu", "Olivia Rodrigo"),
            known(5, "Don’t Stop", "Fleetwood Mac"), known(6, "Stand by Me", "Ben E. King"), known(7, "1979", "The Smashing Pumpkins"), known(8, "Hurt - Live", "Johnny Cash"), known(9, "One (More Time)", "Ada")], [Uuid::from_u128(4)].into())
    }

    #[test]
    fn songs_are_found_although_they_are_written_differently() {
        let songs = songs();
        let at = |title, artist| songs.find(title, artist).map(|song| song.id.as_u128());
        assert_eq!(at("Bad and Boujee", "Migos"), Some(1));
        assert_eq!(at("deja vu", "Beyonce"), Some(2));
        assert_eq!(at("Deja Vu", "Olivia Rodrigo"), Some(4), "the copy that is ready");
        assert_eq!(at("Don't Stop", "Fleetwood Mac"), Some(5));
        assert_eq!((at("One More Time", "Ada"), at("One", "Ada"), at("One (Remix)", "Ada")), (Some(9), Some(9), Some(9)));
        assert_eq!((at("Don't Stop", "Somebody Else"), at("", ""), at("!", "Migos")), (None, None, None));
    }

    #[test]
    fn a_line_is_read_however_somebody_wrote_it() {
        let songs = songs();
        let at = |line: &str| songs.line(line).map(|song| song.id.as_u128());
        for line in ["Beyoncé – Déjà Vu", "Déjà Vu - Beyoncé", "3. Beyonce — Deja vu", "• “Deja Vu” by Beyoncé", "- Beyoncé - Déjà Vu", "12) Beyoncé – “Déjà Vu”"] {
            assert_eq!(at(line), Some(2), "{line}");
        }
        assert_eq!((at("Déjà Vu"), at("stand by me"), at("Stand By Me by Ben E. King")), (Some(4), Some(6), Some(6)));
        assert_eq!((at("1979"), at("Johnny Cash - Hurt - Live"), at("Hurt - Live")), (Some(7), Some(8), Some(8)));
        assert_eq!((at("Nobody – Déjà Vu"), at("  "), at("-"), at("Something else")), (None, None, None, None));
    }
}
