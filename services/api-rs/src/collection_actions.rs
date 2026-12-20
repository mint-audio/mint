use sqlx::{Postgres, Transaction};
use uuid::Uuid;

pub(super) struct ActionError {
    pub status: u16,
    pub message: &'static str,
}

impl From<sqlx::Error> for ActionError {
    fn from(_: sqlx::Error) -> Self {
        Self {
            status: 503,
            message: "Playlist storage unavailable.",
        }
    }
}

fn missing(message: &'static str) -> ActionError {
    ActionError {
        status: 404,
        message,
    }
}

pub(super) async fn respond_invitation(
    tx: &mut Transaction<'_, Postgres>,
    user: Uuid,
    id: Uuid,
    accept: bool,
) -> Result<(), ActionError> {
    let sql = if accept {
        "UPDATE music_members SET accepted=true WHERE collection_id=$1 AND user_id=$2 AND accepted=false"
    } else {
        "DELETE FROM music_members WHERE collection_id=$1 AND user_id=$2 AND accepted=false"
    };
    let result = sqlx::query(sql)
        .bind(id)
        .bind(user)
        .execute(&mut **tx)
        .await?;
    if result.rows_affected() != 1 {
        return Err(missing("Invitation not found."));
    }
    Ok(())
}

pub(super) async fn organize_collection(
    tx: &mut Transaction<'_, Postgres>,
    user: Uuid,
    id: Uuid,
    pinned: bool,
    folder_id: Option<Uuid>,
) -> Result<(), ActionError> {
    let owner = sqlx::query_scalar::<_, Uuid>(
        "SELECT owner_id FROM music_collections WHERE id=$1 FOR SHARE",
    )
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or_else(|| missing("Playlist not found or invitation not accepted."))?;
    if owner != user {
        let member = sqlx::query_scalar::<_, Uuid>(
            "SELECT user_id FROM music_members WHERE collection_id=$1 AND user_id=$2 AND accepted=true FOR SHARE",
        )
        .bind(id)
        .bind(user)
        .fetch_optional(&mut **tx)
        .await?;
        if member.is_none() {
            return Err(missing("Playlist not found or invitation not accepted."));
        }
    }
    if let Some(folder) = folder_id {
        let owned = sqlx::query_scalar::<_, Uuid>(
            "SELECT id FROM music_folders WHERE id=$1 AND user_id=$2 FOR SHARE",
        )
        .bind(folder)
        .bind(user)
        .fetch_optional(&mut **tx)
        .await?;
        if owned.is_none() {
            return Err(missing("Folder not found."));
        }
    }
    sqlx::query("INSERT INTO music_organization(collection_id,user_id,pinned,folder_id) VALUES($1,$2,$3,$4) ON CONFLICT(collection_id,user_id) DO UPDATE SET pinned=excluded.pinned,folder_id=excluded.folder_id")
        .bind(id).bind(user).bind(pinned).bind(folder_id).execute(&mut **tx).await?;
    Ok(())
}
