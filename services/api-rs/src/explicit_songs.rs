//! Finds out which library songs are explicit, so they can show an E.
use super::browser_catalog_search::{catalog_origin, in_background, Row};
use super::catalog_pages::{same_song, song_search};
use super::*;

/// Newest songs first, slowly: one search every few seconds must never get in a listener's way.
const PAUSE: Duration = Duration::from_secs(8);
const IDLE: Duration = Duration::from_secs(60);
const FAILED: Duration = Duration::from_secs(300);

pub(super) fn spawn(state: State) {
    let Some(origin) = catalog_origin() else {
        return;
    };
    tokio::spawn(async move {
        // Songs that could not be asked about step aside, so one of them can't hold up the rest.
        let mut skip = 0;
        loop {
            let pause = match in_background(check_next(&state.db, origin, skip)).await {
                Ok(true) => PAUSE,
                Ok(false) => {
                    skip = 0;
                    IDLE
                }
                Err(()) => {
                    skip += 1;
                    FAILED
                }
            };
            tokio::time::sleep(pause).await;
        }
    });
}

type Unknown = (Uuid, String, String, Option<i32>, Option<String>);

/// Someone's own uploads are never looked up.
async fn next_unknown(db: &PgPool, skip: i64) -> Result<Option<Unknown>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id,title,artist,coalesce(duration_sec,existing_duration_sec),youtube_video_id FROM tracks \
         WHERE explicit IS NULL AND source IS DISTINCT FROM 'upload' AND stage IN ('ready','analyzing') \
         ORDER BY created_at DESC LIMIT 1 OFFSET $1",
    )
    .bind(skip)
    .fetch_optional(db)
    .await
}

/// `Ok(false)` means every song is known.
async fn check_next(db: &PgPool, origin: &url::Url, skip: i64) -> Result<bool, ()> {
    let Some((id, title, artist, duration, video)) = next_unknown(db, skip).await.map_err(|_| ())? else {
        return Ok(false);
    };
    let page = song_search(origin, &artist, &title).await.map_err(|_| ())?;
    let explicit = judge(&page.results, video.as_deref(), &title, &artist, duration);
    sqlx::query("UPDATE tracks SET explicit=$2 WHERE id=$1 AND explicit IS NULL")
        .bind(id)
        .bind(explicit)
        .execute(db)
        .await
        .map_err(|_| ())?;
    let others: Vec<&str> =
        page.results.iter().filter(|row| row.explicit).map(|row| row.provider_id.as_str()).collect();
    mark(db, &others).await;
    Ok(true)
}

/// The song's own catalog row decides. Without it, every row of the same recording must agree.
fn judge(rows: &[Row], video: Option<&str>, title: &str, artist: &str, duration: Option<i32>) -> bool {
    if let Some(row) = rows.iter().find(|row| Some(row.provider_id.as_str()) == video) {
        return row.explicit;
    }
    let mut same = rows
        .iter()
        .filter(|row| {
            same_song(title, artist, &row.title, &row.artist)
                && duration.zip(row.duration_seconds).is_some_and(|(a, b)| i64::from(a).abs_diff(i64::from(b)) <= 2)
        })
        .peekable();
    same.peek().is_some() && same.all(|row| row.explicit)
}

/// Remembers songs the catalog just showed as explicit. Best effort: it only adds a mark.
pub(super) async fn mark(db: &PgPool, video_ids: &[&str]) {
    if video_ids.is_empty() {
        return;
    }
    let _ = sqlx::query("UPDATE tracks SET explicit=true WHERE youtube_video_id=ANY($1) AND explicit IS NOT TRUE")
        .bind(video_ids)
        .execute(db)
        .await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_songs_own_row_decides_before_look_alikes() {
        let row = |id: &str, seconds: u32, explicit: bool| Row::sample(id, "Song (feat. B)", "A", seconds, explicit);
        let rows = [row("clean", 200, false), row("dirty", 201, true)];
        assert!(judge(&rows, Some("dirty"), "Song", "A", Some(200)));
        assert!(!judge(&rows, Some("clean"), "Song", "A", Some(200)));
        // A clean and an explicit recording of the same length: nobody knows which one this file is.
        assert!(!judge(&rows, None, "Song", "A", Some(200)));
        assert!(judge(&rows[1..], None, "Song", "A", Some(200)));
        assert!(!judge(&rows[1..], None, "Song", "A", Some(260)));
        assert!(!judge(&rows[1..], None, "Song", "A", None));
        assert!(!judge(&rows[1..], None, "Other", "A", Some(200)));
    }

    #[tokio::test]
    async fn the_newest_unknown_song_is_next_and_marks_only_add() {
        let (_scratch, _postgres, db) = crate::analysis_read::tests::isolated_database().await.unwrap();
        sqlx::query(
            "INSERT INTO tracks(title,artist,youtube_video_id,source,stage,explicit,created_at) VALUES \
             ('Old','A','old',NULL,'ready',NULL,now()-interval '1 day'),('New','A','new','cobalt','ready',NULL,now()), \
             ('Mine','A','mine','upload','ready',NULL,now()),('Waiting','A','waiting','cobalt','queued',NULL,now()), \
             ('Known','A','known','cobalt','ready',false,now())",
        )
        .execute(&db)
        .await
        .unwrap();
        assert_eq!(next_unknown(&db, 0).await.unwrap().unwrap().1, "New");
        assert_eq!(next_unknown(&db, 1).await.unwrap().unwrap().1, "Old");
        assert!(next_unknown(&db, 2).await.unwrap().is_none());
        mark(&db, &["new", "known", "elsewhere"]).await;
        let marked: Vec<String> = sqlx::query_scalar("SELECT title FROM tracks WHERE explicit ORDER BY title")
            .fetch_all(&db)
            .await
            .unwrap();
        assert_eq!(marked, ["Known", "New"]);
        assert_eq!(next_unknown(&db, 0).await.unwrap().unwrap().1, "Old");
    }
}
