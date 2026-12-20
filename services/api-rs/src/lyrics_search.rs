//! Finds library songs by a line of their lyrics.
//!
//! Lyrics are kept when a listener opens them, and collected slowly in the background for the rest
//! of the library.
use super::lyrics_provider::{self, ChainOutcome, LyricsQuery};
use super::*;
use serde_json::{json, Value};
use std::collections::HashSet;
use unicode_normalization::UnicodeNormalization;

const FIRST_RUN: Duration = Duration::from_secs(120);
const IDLE: Duration = Duration::from_secs(600);
/// Between two songs, so that the lyrics sites and the catalog hardly notice.
const PAUSE: Duration = Duration::from_secs(10);
const BATCH: i64 = 50;
/// Shorter searches are names, not remembered lines.
const MIN_WORDS: usize = 3;
const MAX_WORDS: usize = 16;
const RESULTS: usize = 5;
/// Playback starts a little early, so the first word is heard.
const LEAD_MS: i64 = 400;

pub(super) fn spawn(state: State) {
    if !lyrics_provider::enabled() {
        return;
    }
    tokio::spawn(async move {
        tokio::time::sleep(FIRST_RUN).await;
        loop {
            let catalog = plugins::catalog_name(&state);
            let video = plugins::mixed::video(&plugins::mixed::counting(&state).await);
            let songs = missing(&state.db, &video, catalog).await.unwrap_or_default();
            if songs.is_empty() {
                tokio::time::sleep(IDLE).await;
            }
            for (id, query) in songs {
                let outcome =
                    browser_catalog_search::in_background(lyrics_provider::look_up(&query)).await;
                store(&state.db, id, &outcome).await;
                tokio::time::sleep(PAUSE).await;
            }
        }
    });
}

/// `video` is SQL for a song's id at the catalog, as `mixed::video` writes it.
async fn missing(db: &PgPool, video: &str, catalog: Option<String>) -> Result<Vec<(Uuid, LyricsQuery)>, sqlx::Error> {
    type Song = (Uuid, String, String, Option<String>, Option<i32>, Option<String>);
    let songs: Vec<Song> = sqlx::query_as(&format!(
        "SELECT t.id,left(t.title,512),left(t.artist,512),left(t.album,512),t.duration_sec,left({},32) \
         FROM tracks t LEFT JOIN track_lyrics l ON l.track_id=t.id \
         WHERE t.stage IN ('ready','analyzing') AND t.source IS DISTINCT FROM 'upload' \
           AND (t.file_path IS NOT NULL OR t.existing_file_path IS NOT NULL) \
           AND btrim(t.title)<>'' AND btrim(t.artist)<>'' AND (l.track_id IS NULL OR l.retry_at<now()) \
         ORDER BY l.retry_at NULLS FIRST,t.ready_at DESC NULLS LAST LIMIT $1",
        video,
    ))
    .bind(BATCH)
    .fetch_all(db)
    .await?;
    Ok(songs
        .into_iter()
        .map(|(id, title, artist, album, duration, video_id)| {
            let duration_sec = duration
                .and_then(|seconds| u32::try_from(seconds).ok())
                .filter(|seconds| *seconds > 0);
            (id, LyricsQuery { video_id, title, artist, album, duration_sec, catalog: catalog.clone() })
        })
        .collect())
}

/// Keeps what a lookup found. Lyrics already kept stay when a later lookup finds none.
pub(super) async fn store(db: &PgPool, track: Uuid, outcome: &ChainOutcome) {
    let (lyrics, retry_days) = match outcome {
        ChainOutcome::Found(found) => (found.synced_lrc.as_ref().or(found.plain.as_ref()), None),
        ChainOutcome::NotFound => (None, Some(60)),
        ChainOutcome::Failed => (None, Some(1)),
    };
    let text = lyrics.map(|lyrics| {
        let lines = lines(lyrics);
        lines.iter().map(|line| normalize(&line.text)).collect::<Vec<_>>().join(" ")
    });
    // Best effort: the song may be gone by now, and lyrics still show without this.
    let _ = timeout(
        IO_TIMEOUT,
        sqlx::query(
            "INSERT INTO track_lyrics(track_id,lyrics,words,retry_at) \
             VALUES($1,$2,to_tsvector('simple',$3),now()+make_interval(days=>$4)) \
             ON CONFLICT (track_id) DO UPDATE SET lyrics=excluded.lyrics,words=excluded.words,retry_at=excluded.retry_at \
             WHERE excluded.lyrics IS NOT NULL OR track_lyrics.lyrics IS NULL",
        )
        .bind(track)
        .bind(lyrics)
        .bind(text)
        .bind(retry_days)
        .execute(db),
    )
    .await;
}

/// Lowercase words without accents; an apostrophe joins, so “don’t” and “dont” are the same.
fn normalize(text: &str) -> String {
    let text: String = text
        .nfkd()
        .filter(|c| !matches!(c, '\'' | '’' | '‘' | '\u{300}'..='\u{36f}'))
        .flat_map(char::to_lowercase)
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect();
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

struct Line {
    ms: Option<i64>,
    text: String,
}

/// The lines as clients show them, with their first time when the lyrics are timed.
fn lines(lyrics: &str) -> Vec<Line> {
    static STAMP: std::sync::OnceLock<(regex::Regex, regex::Regex)> = std::sync::OnceLock::new();
    let (stamp, shift) = STAMP.get_or_init(|| {
        (
            regex::Regex::new(r"[\[<](\d{1,3}):(\d{2})(?:\.(\d{1,3}))?[\]>]").unwrap(),
            regex::Regex::new(r"(?i)\[offset:([+-]?\d{1,7})\]").unwrap(),
        )
    });
    let shift: i64 = shift.captures(lyrics).and_then(|found| found[1].parse().ok()).unwrap_or(0);
    let timed = stamp.is_match(lyrics);
    lyrics
        .lines()
        .filter_map(|line| {
            let ms = stamp.captures(line).map(|found| {
                let number = |at: usize| found.get(at).map_or(0, |part| part.as_str().parse::<i64>().unwrap_or(0));
                let fraction = found.get(3).map_or("", |part| part.as_str());
                let fraction = format!("{fraction:0<3}").parse::<i64>().unwrap_or(0);
                ((number(1) * 60 + number(2)) * 1000 + fraction + shift).max(0)
            });
            let text = stamp.replace_all(line, "").trim().to_owned();
            (!text.is_empty() && timed == ms.is_some()).then_some(Line { ms, text })
        })
        .collect()
}

/// Where the searched words start: the exact phrase, which may run over line ends, or else
/// (`loose`) the line that together with the next one has nearly all of the words.
fn find(lines: &[Line], query: &[&str], loose: bool) -> Option<usize> {
    let same = |at: usize, word: &str| {
        // The last word may still be being typed.
        word == query[at] || (at + 1 == query.len() && word.starts_with(query[at]))
    };
    let text: Vec<String> = lines.iter().map(|line| normalize(&line.text)).collect();
    if !loose {
        let words: Vec<(usize, &str)> =
            text.iter().enumerate().flat_map(|(line, text)| text.split(' ').map(move |word| (line, word))).collect();
        return words
            .windows(query.len())
            .find(|words| words.iter().enumerate().all(|(at, (_, word))| same(at, word)))
            .map(|words| words[0].0);
    }
    let count = |text: &[String]| {
        (0..query.len()).filter(|at| text.iter().flat_map(|line| line.split(' ')).any(|word| same(*at, word))).count()
    };
    (0..text.len())
        .map(|line| (count(&text[line..(line + 2).min(text.len())]), count(&text[line..=line]), line))
        .filter(|(near, here, _)| near * 4 >= query.len() * 3 && *here > 0)
        .max_by_key(|(near, here, line)| (*near, *here, std::cmp::Reverse(*line)))
        .map(|(_, _, line)| line)
}

async fn matches(db: &PgPool, user: Uuid, query: &[&str], loose: bool) -> Result<Vec<Value>, sqlx::Error> {
    let last = query.len() - 1;
    // Only letters and digits are left in the words, so they need no quoting.
    let search = query
        .iter()
        .enumerate()
        .map(|(at, word)| if at == last { format!("{word}:*") } else { (*word).to_owned() })
        .collect::<Vec<_>>()
        .join(if loose { " & " } else { " <-> " });
    let mut tx = db.begin().await?;
    sqlx::query("SET LOCAL statement_timeout = '3s'").execute(&mut *tx).await?;
    let sql = format!(
        "SELECT t.id,left(t.title,512) AS title,left(t.artist,512) AS artist,left(t.album,512) AS album,l.lyrics, \
           coalesce(t.duration_sec,t.existing_duration_sec,0) AS duration,coalesce(m.offset_ms,0) AS offset_ms, \
           (coalesce(t.existing_library_key,'')<>'' OR coalesce(t.artwork_url,'')<>'' OR \
            coalesce(t.youtube_video_id,'')<>'' OR coalesce(t.mb_release_group_id,'')<>'') AS has_artwork, \
           coalesce(t.explicit,false) AS explicit \
         FROM track_lyrics l JOIN tracks t ON t.id=l.track_id \
         LEFT JOIN lyric_matches m ON m.track_id=t.id AND m.user_id=$2 \
         WHERE l.words @@ to_tsquery('simple',$1) AND l.lyrics IS NOT NULL \
           AND t.stage IN ('ready','analyzing') AND t.source IS DISTINCT FROM 'upload' \
           AND (t.file_path IS NOT NULL OR t.existing_file_path IS NOT NULL) AND {} LIMIT 40",
        local_track::clean_access("=$2")
    );
    let rows = sqlx::query(&sql).bind(search).bind(user).fetch_all(&mut *tx).await?;
    tx.commit().await?;
    let mut seen = HashSet::new();
    let mut songs = Vec::new();
    for row in &rows {
        let lines = lines(row.try_get("lyrics")?);
        let Some(line) = find(&lines, query, loose).map(|at| &lines[at]) else { continue };
        let (title, artist): (String, String) = (row.try_get("title")?, row.try_get("artist")?);
        if !seen.insert((normalize(&title), normalize(&artist))) {
            continue;
        }
        let offset = i64::from(row.try_get::<i32, _>("offset_ms")?);
        let item = player_items::Item::new(
            row.try_get("id")?,
            title,
            artist,
            row.try_get("album")?,
            row.try_get("has_artwork")?,
            row.try_get("duration")?,
            row.try_get("explicit")?,
        );
        songs.push(json!({"item": item, "line": line.text,
            "positionMs": line.ms.map(|ms| (ms + offset - LEAD_MS).max(0))}));
        if songs.len() == RESULTS {
            break;
        }
    }
    Ok(songs)
}

#[derive(Deserialize)]
pub(super) struct Search {
    q: String,
}

/// `GET /api/player/lyrics/search?q=…`: up to five songs with these words, and where they are sung.
pub(super) async fn search(
    AxumState(state): AxumState<State>,
    axum::extract::Query(search): axum::extract::Query<Search>,
    headers: HeaderMap,
) -> Response {
    const AUTH: &str = "Approved membership required";
    let session = match browser_session(&state, &headers, AUTH).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    if search.q.len() > 1024 {
        return error(StatusCode::BAD_REQUEST, "Invalid search");
    }
    let text = normalize(&search.q);
    let query: Vec<&str> = text.split(' ').take(MAX_WORDS).collect();
    if query.len() < MIN_WORDS {
        return Json(json!({"songs": []})).into_response();
    }
    let found = async {
        let songs = matches(&state.db, session.user_id, &query, false).await?;
        // People remember lines almost right.
        if songs.is_empty() && query.len() > MIN_WORDS {
            return matches(&state.db, session.user_id, &query, true).await;
        }
        Ok(songs)
    };
    match checked_playback_operation(&state, &session, found, |_: sqlx::Error| unavailable(), AUTH).await {
        Ok(songs) => Json(json!({"songs": songs})).into_response(),
        Err(response) => response,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis_read::tests::isolated_database;
    use anyhow::{ensure, Result};

    const LRC: &str = "[ar:Somebody]\n[00:01.50]First words here\n[00:04.25]Don’t look <00:05.00>back at the\n[01:10]harbour lights, Élise\n";

    #[test]
    fn a_remembered_line_is_found_with_its_time() {
        let song = lines(LRC);
        assert_eq!(song.len(), 3);
        let find = |query: &str, loose| {
            let text = normalize(query);
            find(&song, &text.split(' ').collect::<Vec<_>>(), loose).map(|line| song[line].ms.unwrap())
        };
        assert_eq!(find("dont look back", false), Some(4250));
        assert_eq!(find("at the harbour li", false), Some(4250));
        assert_eq!(find("harbour lights elise", false), Some(70_000));
        assert_eq!(find("look at the harbour", false), None);
        assert_eq!(find("look at the harbour", true), Some(4250));
        assert_eq!(find("look at that river", true), None);
        assert_eq!(lines("[offset:-500]\n[00:02.0]Hey")[0].ms, Some(1500));
        assert_eq!(lines("Plain\n\nwords")[1].ms, None);
    }

    #[tokio::test]
    async fn songs_are_found_by_their_kept_lyrics() -> Result<()> {
        let (_scratch, _postgres, pool) = isolated_database().await?;
        let mut ids = Vec::new();
        for (title, source) in [("Harbour", "cobalt"), ("Private", "upload"), ("Silent", "cobalt")] {
            let id: Uuid = sqlx::query_scalar(
                "INSERT INTO tracks(title,artist,stage,source,file_path) VALUES($1,'Somebody','ready',$2::source,$1) RETURNING id",
            )
            .bind(title)
            .bind(source)
            .fetch_one(&pool)
            .await?;
            ids.push(id);
        }
        ensure!(missing(&pool, "t.youtube_video_id", None).await?.len() == 2, "uploads are private");
        let found = ChainOutcome::Found(lyrics_provider::ProviderLyrics {
            synced_lrc: Some(LRC.into()),
            ..Default::default()
        });
        store(&pool, ids[0], &found).await;
        store(&pool, ids[1], &found).await;
        store(&pool, ids[2], &ChainOutcome::NotFound).await;
        ensure!(missing(&pool, "t.youtube_video_id", None).await?.is_empty());
        // A later failure neither drops the words nor asks again.
        store(&pool, ids[0], &ChainOutcome::Failed).await;
        ensure!(missing(&pool, "t.youtube_video_id", None).await?.is_empty());
        let user = Uuid::new_v4();
        let songs = matches(&pool, user, &["back", "at", "the", "harb"], false).await?;
        ensure!(songs.len() == 1 && songs[0]["item"]["title"] == "Harbour", "{songs:?}");
        ensure!(songs[0]["positionMs"] == 3850 && songs[0]["item"]["type"] == "track", "{songs:?}");
        ensure!(matches(&pool, user, &["the", "at", "back", "harb"], false).await?.is_empty());
        ensure!(matches(&pool, user, &["the", "at", "back", "harb"], true).await?.len() == 1);
        sqlx::query("UPDATE track_lyrics SET retry_at=now()-interval '1 day' WHERE track_id=$1")
            .bind(ids[2]).execute(&pool).await?;
        ensure!(missing(&pool, "t.youtube_video_id", None).await?.len() == 1);
        pool.close().await;
        Ok(())
    }
}
