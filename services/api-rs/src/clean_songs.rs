//! Members an admin set to clean songs only. A song that `explicit_songs` has not looked up yet
//! counts as clean.
use super::catalog_pages::Picked;
use super::song_requests::{admit, Accepted, AdmissionError};
use super::*;
use sqlx::{Postgres, Transaction};

/// When this can't be read, explicit songs stay away.
pub(super) async fn only(db: &PgPool, user: Uuid) -> bool {
    sqlx::query_scalar("SELECT clean_only FROM users WHERE id=$1")
        .bind(user)
        .fetch_optional(db)
        .await
        .ok()
        .flatten()
        .unwrap_or(true)
}

/// Takes explicit songs off a catalog page for a member on clean songs only.
pub(super) async fn keep<T>(db: &PgPool, user: Uuid, rows: &mut Vec<T>, explicit: fn(&T) -> bool) {
    if rows.iter().any(explicit) && only(db, user).await {
        rows.retain(|row| !explicit(row));
    }
}

/// Adds a song and remembers whether it is explicit. Refused when the member may not hear it.
pub(super) async fn admit_picked(
    tx: &mut Transaction<'_, Postgres>,
    user: Uuid,
    picked: Picked,
) -> Result<Accepted, AdmissionError> {
    let Picked { source, artwork, explicit } = picked;
    let video = source.video_id.clone();
    let accepted = admit(tx, user, source, artwork).await?;
    if let Some(explicit) = explicit {
        sqlx::query(
            "UPDATE tracks SET explicit=$3 WHERE id=$1 AND youtube_video_id=$2 AND explicit IS DISTINCT FROM $3",
        )
        .bind(accepted.track_id)
        .bind(video)
        .bind(explicit)
        .execute(&mut **tx)
        .await?;
    }
    let heard: bool = sqlx::query_scalar(&format!("SELECT {} FROM tracks t WHERE t.id=$1", local_track::clean_access("=$2")))
        .bind(accepted.track_id)
        .bind(user)
        .fetch_one(&mut **tx)
        .await?;
    if heard {
        Ok(accepted)
    } else {
        Err(AdmissionError::Explicit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis_read::tests::{isolated_database, uuid};
    use crate::catalog_pages::{verify_and_pick, SongContext};
    use axum::routing::get;
    use serde_json::json;

    /// A catalog that has one song twice, explicit and clean, and "Only", which is explicit.
    async fn catalog() -> (url::Url, tokio::task::JoinHandle<()>) {
        let search = |RawQuery(query): RawQuery| async move {
            let row = |id: &str, title: &str, explicit: bool| {
                json!({"key":format!("ytmusic:global:song:{id}"),"source":"ytmusic","kind":"song","provider_id":id,
                    "title":title,"artist":"Artist","album":null,"music_video_type":"MUSIC_VIDEO_TYPE_ATV",
                    "duration_seconds":200,"artist_ids":["UCabcdefghijklmnopqrstuv"],"audio_verified":true,"explicit":explicit})
            };
            let rows = if query.unwrap_or_default().contains("Only") {
                vec![row("fixture_003", "Only", true)]
            } else {
                vec![row("fixture_001", "Song", true), row("fixture_002", "Song", false)]
            };
            Json(json!({"source_scope":"ytmusic","has_more":false,"results":rows}))
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = browser_catalog_search::origin(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        let app = axum::Router::new().route("/v1/search", get(search));
        (origin, tokio::spawn(async move { axum::serve(listener, app).await.unwrap() }))
    }

    #[tokio::test]
    async fn a_member_on_clean_songs_only_gets_clean_versions_or_nothing() -> anyhow::Result<()> {
        let (_scratch, _postgres, pool) = isolated_database().await?;
        let (origin, task) = catalog().await;
        let (child, adult) = (uuid(1), uuid(2));
        for (id, email) in [(child, "child@example.test"), (adult, "adult@example.test")] {
            sqlx::query("INSERT INTO users(id,email,name,password_hash,status,clean_only) VALUES($1,$2,'Fixture','unused','active',$3)")
                .bind(id).bind(email).bind(id == child).execute(&pool).await?;
        }
        let pick = |query: &'static str, video: &'static str, clean: bool| {
            let origin = &origin;
            async move {
                verify_and_pick(origin, &SongContext::Search(query.into()), video, clean)
                    .await
                    .map_err(|status| anyhow::anyhow!("{status}"))
            }
        };
        // The clean version is swapped in for one, the explicit one for the other.
        assert_eq!(pick("Song", "fixture_001", true).await?.source.video_id, "fixture_002");
        assert_eq!(pick("Song", "fixture_002", true).await?.source.video_id, "fixture_002");
        assert_eq!(pick("Song", "fixture_002", false).await?.source.video_id, "fixture_001");

        let mut tx = pool.begin().await?;
        let only = pick("Only", "fixture_003", true).await?;
        assert!(matches!(admit_picked(&mut tx, child, only).await, Err(AdmissionError::Explicit)));
        tx.rollback().await?;
        let mut tx = pool.begin().await?;
        let picked = pick("Only", "fixture_003", false).await?;
        assert!(admit_picked(&mut tx, adult, picked).await.is_ok());
        let picked = pick("Song", "fixture_001", true).await?;
        assert!(admit_picked(&mut tx, child, picked).await.is_ok());
        tx.commit().await?;

        let heard = |user: Uuid| {
            let pool = &pool;
            async move {
                sqlx::query_scalar::<_, String>(&format!(
                    "SELECT t.title FROM tracks t WHERE {} ORDER BY t.title",
                    local_track::upload_access("$1")
                ))
                .bind(user)
                .fetch_all(pool)
                .await
            }
        };
        assert_eq!(heard(child).await?, ["Song"]);
        assert_eq!(heard(adult).await?, ["Only", "Song"]);

        task.abort();
        pool.close().await;
        Ok(())
    }
}
