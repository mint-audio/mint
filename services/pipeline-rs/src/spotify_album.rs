//! Verified, account-owned Spotify album import.

use std::time::Duration;

use anyhow::Result;
use futures_util::{stream, StreamExt};
use sqlx::{Postgres, Transaction};

use crate::acquisition::import_resolution::{
    admit_import_in, ImportAdmission, ImportMetadata, ImportResolution, Sources, VerifiedImport,
};

const MAX_TRACKS: usize = 100;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AlbumMetadata {
    pub title: String,
    pub artists: Vec<String>,
    pub tracks: Option<Vec<AlbumTrackMetadata>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AlbumTrackMetadata {
    pub title: String,
    pub artists: Vec<String>,
    pub duration_ms: i32,
}

#[derive(Debug)]
pub struct VerifiedAlbum {
    metadata: AlbumMetadata,
    title: String,
    artist: String,
    tracks: Vec<(ImportMetadata, VerifiedImport)>,
}

impl VerifiedAlbum {
    pub fn matches(&self, metadata: &AlbumMetadata) -> bool {
        &self.metadata == metadata
    }
}

#[derive(Debug)]
pub enum AlbumResolution {
    Resolved(VerifiedAlbum),
    Pending,
    Review,
    ProviderUnavailable,
}

#[derive(Debug, PartialEq, Eq)]
pub enum AlbumAdmission {
    Admitted,
    Review,
    Unauthorized,
}
fn text(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= 512 && !value.chars().any(char::is_control)
}

/// Resolve every Spotify track independently. A track the catalog cannot place is skipped so
/// one missing song never blocks the rest of the album; only an album with nothing placeable
/// (or only still-searching tracks) waits or needs review.
pub async fn resolve_album(
    sources: Sources<'_>,
    item: &AlbumMetadata,
    clean: bool,
) -> AlbumResolution {
    if !text(&item.title)
        || item.artists.is_empty()
        || item.artists.len() > 16
        || !item.artists.iter().all(|a| text(a))
    {
        return AlbumResolution::Review;
    }
    let Some(spotify_tracks) = item.tracks.as_ref() else {
        return AlbumResolution::Pending;
    };
    if spotify_tracks.is_empty() || spotify_tracks.len() > MAX_TRACKS {
        return AlbumResolution::Review;
    }
    let metas: Vec<ImportMetadata> = spotify_tracks
        .iter()
        .filter(|t| text(&t.title))
        .map(|track| ImportMetadata {
            title: track.title.clone(),
            artists: if track.artists.is_empty() { item.artists.clone() } else { track.artists.clone() },
            album: Some(item.title.clone()),
            duration_ms: Some(track.duration_ms),
            isrc: None,
        })
        .collect();
    let results = tokio::time::timeout(
        Duration::from_secs(120),
        stream::iter(metas)
            .map(|metadata| async move {
                let result = sources.resolve(&metadata, clean).await;
                (metadata, result)
            })
            .buffered(4)
            .collect::<Vec<_>>(),
    )
    .await;
    let Ok(results) = results else {
        return AlbumResolution::ProviderUnavailable;
    };
    let (mut tracks, mut pending, mut outage) = (Vec::new(), false, false);
    for (metadata, result) in results {
        match result {
            ImportResolution::Resolved(verified) => tracks.push((metadata, *verified)),
            ImportResolution::Pending => pending = true,
            ImportResolution::ProviderUnavailable => outage = true,
            ImportResolution::Review => {}
        }
    }
    if tracks.is_empty() {
        return if outage {
            AlbumResolution::ProviderUnavailable
        } else if pending {
            AlbumResolution::Pending
        } else {
            AlbumResolution::Review
        };
    }
    AlbumResolution::Resolved(VerifiedAlbum {
        metadata: item.clone(),
        title: item.title.clone(),
        artist: item.artists.join(", "),
        tracks,
    })
}

fn album_id(artist: &str, title: &str) -> Result<String> {
    const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let bytes = serde_json::to_vec(&[artist, title])?;
    let mut result = String::from("al_");
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        result.push(BASE64[((n >> 18) & 63) as usize] as char);
        result.push(BASE64[((n >> 12) & 63) as usize] as char);
        if chunk.len() > 1 {
            result.push(BASE64[((n >> 6) & 63) as usize] as char);
        }
        if chunk.len() > 2 {
            result.push(BASE64[(n & 63) as usize] as char);
        }
    }
    Ok(result)
}

/// Caller fences confirmed selection, exact unexpired lease and active member, compares
/// `matches`, and completes the item in this same transaction. Roll back on any error.
pub async fn admit_album_in(
    tx: &mut Transaction<'_, Postgres>,
    member_id: &str,
    album: &VerifiedAlbum,
) -> Result<AlbumAdmission> {
    sqlx::query("SAVEPOINT spotify_album_admission")
        .execute(&mut **tx)
        .await?;
    let mut admitted = 0;
    for (metadata, verified) in &album.tracks {
        let outcome = if verified.matches(metadata) {
            admit_import_in(tx, member_id, verified).await?
        } else {
            ImportAdmission::Review
        };
        match outcome {
            ImportAdmission::Admitted { .. } => admitted += 1,
            ImportAdmission::Review => {}
            other => {
                sqlx::query("ROLLBACK TO SAVEPOINT spotify_album_admission")
                    .execute(&mut **tx)
                    .await?;
                sqlx::query("RELEASE SAVEPOINT spotify_album_admission")
                    .execute(&mut **tx)
                    .await?;
                return Ok(match other {
                    ImportAdmission::Unauthorized => AlbumAdmission::Unauthorized,
                    _ => AlbumAdmission::Review,
                });
            }
        }
    }
    if admitted == 0 {
        sqlx::query("ROLLBACK TO SAVEPOINT spotify_album_admission")
            .execute(&mut **tx)
            .await?;
        sqlx::query("RELEASE SAVEPOINT spotify_album_admission")
            .execute(&mut **tx)
            .await?;
        return Ok(AlbumAdmission::Review);
    }
    let cover = album.tracks.iter().find_map(|(_, verified)| verified.thumbnail_url());
    sqlx::query(
        "INSERT INTO music_saved_albums(user_id,album_id,title,artist,artwork_url) VALUES($1::uuid,$2,$3,$4,$5) \
         ON CONFLICT (user_id,album_id) DO UPDATE SET artwork_url=COALESCE(music_saved_albums.artwork_url,EXCLUDED.artwork_url)",
    )
    .bind(member_id).bind(album_id(&album.artist, &album.title)?)
    .bind(&album.title).bind(&album.artist).bind(cover).execute(&mut **tx).await?;
    sqlx::query("RELEASE SAVEPOINT spotify_album_admission")
        .execute(&mut **tx)
        .await?;
    Ok(AlbumAdmission::Admitted)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn album_id_matches_client_base64url_contract() {
        assert_eq!(
            album_id("Artist", "Record").unwrap(),
            "al_WyJBcnRpc3QiLCJSZWNvcmQiXQ"
        );
        assert_eq!(
            album_id("Björk", "Debut").unwrap(),
            "al_WyJCasO2cmsiLCJEZWJ1dCJd"
        );
    }
}
