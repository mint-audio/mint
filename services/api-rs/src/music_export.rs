//! A member's likes, playlists and plays as one spreadsheet file, which Mint's own import reads back.
use super::*;
use futures_util::TryStreamExt;
use sqlx::Row;

const EXPORT_TIMEOUT: Duration = Duration::from_secs(22);
/// The newest plays; older ones are left out.
const MAX_PLAYS: i64 = 200_000;
/// Each holds one whole file in memory.
static SLOTS: Semaphore = Semaphore::const_new(2);

pub(super) async fn export(AxumState(state): AxumState<State>, request: Request) -> Response {
    let session = match music_state_routes::browser_authorize(&state, request.headers(), request.method()).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    let Some(_slot) = soon(SLOTS.acquire()).await else {
        return unavailable();
    };
    let built = music_state_routes::checked(&state, &session, async {
        match timeout(EXPORT_TIMEOUT, build(&state.db, session.user_id)).await {
            Ok(Ok(file)) => Ok(file),
            _ => Err(unavailable()),
        }
    });
    match built.await {
        Ok(file) => (
            [
                (header::CONTENT_TYPE, "text/csv; charset=utf-8"),
                (header::CONTENT_DISPOSITION, "attachment; filename=\"mint-music.csv\""),
            ],
            file,
        )
            .into_response(),
        Err(response) => response,
    }
}

pub(super) async fn build(db: &PgPool, user: Uuid) -> sqlx::Result<String> {
    let mut tx = db.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY").execute(&mut *tx).await?;
    sqlx::query("SET LOCAL statement_timeout='20s'").execute(&mut *tx).await?;
    const COLUMNS: &str =
        "t.title,t.artist,t.album,coalesce(t.duration_sec,t.existing_duration_sec)::bigint*1000 AS ms";
    let visible = local_track::upload_access("$1");
    // Spreadsheets only read accents right with this mark in front.
    let mut file = String::from("\u{feff}Playlist Name,Track Name,Artist Name(s),Album Name,Track Duration (ms),Played At\r\n");
    {
        let sql = format!(
            "SELECT {COLUMNS} FROM music_likes l JOIN tracks t ON t.id=l.track_id WHERE l.user_id=$1 AND {visible} ORDER BY l.created_at DESC,t.id"
        );
        let mut rows = sqlx::query(&sql).bind(user).fetch(&mut *tx);
        while let Some(row) = rows.try_next().await? {
            line(&mut file, "Liked Songs", &row, "")?;
        }
    }
    let lists = sqlx::query(
        "SELECT c.id,c.title,c.rules FROM music_collections c WHERE c.owner_id=$1
           OR c.id IN (SELECT collection_id FROM music_members WHERE user_id=$1 AND accepted) ORDER BY c.title,c.id",
    )
    .bind(user)
    .fetch_all(&mut *tx)
    .await?;
    for list in lists {
        let (id, title): (Uuid, String) = (list.try_get("id")?, list.try_get("title")?);
        let rules = list.try_get::<Option<serde_json::Value>, _>("rules")?.filter(|rules| !rules.is_null());
        let smart = match &rules {
            Some(rules) => match playback_queue::smart_selection(rules.clone()) {
                Ok(smart) => Some(smart),
                // Rules this Mint can't read show no songs in the app either.
                Err(_) => continue,
            },
            None => None,
        };
        let (from, order) = match &smart {
            Some(smart) => (
                smart.source().replace("$5", "$1").replace("$6", "$2").replace("$7", "$3").replace("$8", "$4"),
                "t.smart_position",
            ),
            None => (
                "(SELECT track_id,position,id AS entry_id FROM music_entries WHERE collection_id=$2 AND $3::jsonb IS NULL AND $4::jsonb IS NULL) e
                 JOIN tracks t ON t.id=e.track_id"
                    .to_owned(),
                "e.position,e.entry_id",
            ),
        };
        let sql = format!("SELECT {COLUMNS} FROM {from} WHERE {visible} ORDER BY {order}");
        let mut rows = sqlx::query(&sql)
            .bind(user)
            .bind(id)
            .bind(smart.as_ref().map(|smart| &smart.filters))
            .bind(&rules)
            .fetch(&mut *tx);
        while let Some(row) = rows.try_next().await? {
            line(&mut file, &title, &row, "")?;
        }
    }
    {
        let sql = format!(
            "SELECT {COLUMNS},h.created_at FROM music_history h JOIN tracks t ON t.id=h.track_id
             WHERE h.user_id=$1 AND {visible} ORDER BY h.created_at DESC LIMIT {MAX_PLAYS}"
        );
        let mut rows = sqlx::query(&sql).bind(user).fetch(&mut *tx);
        while let Some(row) = rows.try_next().await? {
            let at: DateTime<Utc> = row.try_get("created_at")?;
            line(&mut file, "Listening history", &row, &at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))?;
        }
    }
    tx.commit().await?;
    Ok(file)
}

fn line(file: &mut String, list: &str, row: &sqlx::postgres::PgRow, played: &str) -> sqlx::Result<()> {
    let ms = row.try_get::<Option<i64>, _>("ms")?.map(|ms| ms.to_string()).unwrap_or_default();
    let cells = [
        list,
        row.try_get("title")?,
        row.try_get("artist")?,
        row.try_get::<Option<&str>, _>("album")?.unwrap_or_default(),
        &ms,
        played,
    ];
    for (i, cell) in cells.into_iter().enumerate() {
        if i > 0 {
            file.push(',');
        }
        // A spreadsheet would run this as a formula, and others choose titles. The import takes the mark off again.
        let guard = if cell.trim_start_matches('\'').starts_with(['=', '+', '-', '@']) { "'" } else { "" };
        if cell.contains(['"', ',', ';', '\t', '\r', '\n']) {
            file.push('"');
            file.push_str(guard);
            file.push_str(&cell.replace('"', "\"\""));
            file.push('"');
        } else {
            file.push_str(guard);
            file.push_str(cell);
        }
    }
    file.push_str("\r\n");
    Ok(())
}
