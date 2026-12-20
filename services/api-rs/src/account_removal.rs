//! Deleting an account for good. What belongs to other people too is handed on first; the database
//! then removes everything that points at the member.
use super::*;
use sqlx::PgConnection;

/// What is left to do once the deletion is committed.
pub(super) struct Removed {
    jams: Vec<Uuid>,
    files: Vec<String>,
}

/// The caller holds the member's row. `heir` takes over the bookkeeping of songs Mint downloaded.
pub(super) async fn remove(
    conn: &mut PgConnection,
    user: Uuid,
    heir: Option<Uuid>,
) -> sqlx::Result<Removed> {
    let storage = |()| sqlx::Error::WorkerCrashed;
    let jams = jams::leave_all(&mut *conn, user).await.map_err(storage)?;
    blends::leave_all(&mut *conn, user).await.map_err(storage)?;
    // Someone who may edit a shared playlist keeps it going, or else someone who listens to it.
    sqlx::query(
        "WITH next AS (
           SELECT DISTINCT ON (m.collection_id) m.collection_id,m.user_id FROM music_collections c
           JOIN music_members m ON m.collection_id=c.id AND m.accepted AND m.user_id<>$1
           JOIN users u ON u.id=m.user_id AND u.status='active'
           WHERE c.owner_id=$1 ORDER BY m.collection_id,m.can_edit DESC,u.created_at,m.user_id
         ), gone AS (
           DELETE FROM music_members m USING next n WHERE m.collection_id=n.collection_id AND m.user_id=n.user_id
         )
         UPDATE music_collections c SET owner_id=n.user_id,on_profile=false,revision=revision+1 FROM next n WHERE c.id=n.collection_id",
    )
    .bind(user)
    .execute(&mut *conn)
    .await?;
    // The record of a download goes with whoever asked for it, so someone else has to hold it.
    sqlx::query(
        "UPDATE acquisition_jobs j SET requested_by=coalesce((
           SELECT ut.user_id FROM user_tracks ut JOIN users u ON u.id=ut.user_id AND u.status='active'
           WHERE ut.track_id=j.track_id AND ut.user_id<>$1 ORDER BY ut.liked_at,ut.user_id LIMIT 1),$2)
         WHERE j.requested_by=$1 AND $2::uuid IS NOT NULL",
    )
    .bind(user)
    .bind(heir)
    .execute(&mut *conn)
    .await?;
    // Nobody else can play a personal upload.
    let uploads: Vec<Uuid> = sqlx::query_scalar(
        "SELECT t.id FROM tracks t WHERE t.source='upload' AND t.existing_file_path IS NULL AND t.id IN (
           SELECT track_id FROM user_tracks WHERE user_id=$1 AND origin='upload'
           UNION SELECT i.user_track_id FROM spotify_import_items i JOIN spotify_imports p ON p.id=i.import_id
           WHERE p.user_id=$1 AND i.user_track_id IS NOT NULL)
         AND NOT EXISTS(SELECT 1 FROM user_tracks x WHERE x.track_id=t.id AND x.user_id<>$1)
         AND NOT EXISTS(SELECT 1 FROM spotify_import_items i JOIN spotify_imports p ON p.id=i.import_id
           WHERE i.user_track_id=t.id AND p.user_id<>$1)",
    )
    .bind(user)
    .fetch_all(&mut *conn)
    .await?;
    // Features keep data of their own about members.
    heard::left(&mut *conn, user, None, "deleted").await?;
    sqlx::query("DELETE FROM users WHERE id=$1").bind(user).execute(&mut *conn).await?;
    let files: Vec<Option<String>> =
        sqlx::query_scalar("DELETE FROM tracks WHERE id=ANY($1) RETURNING file_path")
            .bind(&uploads)
            .fetch_all(&mut *conn)
            .await?;
    Ok(Removed { jams, files: files.into_iter().flatten().collect() })
}

impl Removed {
    pub(super) async fn finish(self, state: &State) {
        jams::wake(self.jams);
        song_admin::remove_files(state, self.files).await;
    }
}
