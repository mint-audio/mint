//! Validated, revision-fenced MusicBrainz mirror occurrence snapshots.

use std::collections::HashSet;
use std::time::Duration;

use sha2::{Digest, Sha256};
use sqlx::{PgConnection, PgPool, Row};
use uuid::Uuid;

use crate::tracklist_evidence::{
    ArtistIdentity, MirrorMedium, MirrorRelease, MirrorTrack, ReleaseLease, MAX_TRACK_NUMBER_BYTES,
    MAX_TRACK_TEXT_BYTES,
};

const MAX_MEDIA: usize = 100;
pub(crate) const MAX_TRACKS: usize = 1000;
const PUBLISH_DEADLINE: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishedMirrorSnapshot {
    pub generation: Uuid,
    pub album_revision: i64,
    pub release: MirrorRelease,
}

fn valid_release(release: &MirrorRelease) -> bool {
    if release.release_id.is_nil()
        || release.release_group_id.is_nil()
        || release.replication_sequence < 0
        || release.media.is_empty()
        || release.media.len() > MAX_MEDIA
        || release
            .title
            .as_ref()
            .is_some_and(|title| title.len() > MAX_TRACK_TEXT_BYTES)
        || release.artist_identity.id().is_some_and(|id| id.is_nil())
    {
        return false;
    }
    let mut medium_ids = HashSet::new();
    let mut track_ids = HashSet::new();
    let mut total = 0usize;
    for (index, medium) in release.media.iter().enumerate() {
        if medium.position != index as i32 + 1
            || medium.medium_id.is_nil()
            || !medium_ids.insert(medium.medium_id)
            || medium.tracks.is_empty()
        {
            return false;
        }
        total = match total.checked_add(medium.tracks.len()) {
            Some(total) if total <= MAX_TRACKS => total,
            _ => return false,
        };
        let first = medium.tracks[0].position;
        if !matches!(first, 0 | 1) {
            return false;
        }
        for (index, track) in medium.tracks.iter().enumerate() {
            if track.position != first + index as i32
                || (track.position == 0 && track.is_data_track)
                || track.track_id.is_nil()
                || track.recording_id.is_nil()
                || track.title.len() > MAX_TRACK_TEXT_BYTES
                || track.artist_credit.len() > MAX_TRACK_TEXT_BYTES
                || track.number.len() > MAX_TRACK_NUMBER_BYTES
                || track.duration_ms.is_some_and(|duration| duration <= 0)
                || track.artist_identity.id().is_some_and(|id| id.is_nil())
                || !track_ids.insert(track.track_id)
            {
                return false;
            }
        }
    }
    true
}

fn album_key(group: Uuid) -> String {
    format!("musicbrainz:global:album:{group}")
}

fn job_key(group: Uuid, release: Uuid) -> String {
    format!("mb-release:{}:{release}:0", album_key(group))
}

fn invalid() -> sqlx::Error {
    sqlx::Error::Protocol("invalid mirror occurrence snapshot".into())
}

async fn load_generation(
    conn: &mut PgConnection,
    generation: Uuid,
) -> Result<PublishedMirrorSnapshot, sqlx::Error> {
    let row = sqlx::query(
        r#"SELECT release_group_id,release_id,album_revision,job_key,replication_sequence,
                  media_count,track_count,snapshot_version,release_title,release_artist_id,
                  release_artist_identity_status FROM catalog_rs_mirror_generations
           WHERE generation=$1"#,
    )
    .bind(generation)
    .fetch_optional(&mut *conn)
    .await?
    .ok_or_else(invalid)?;
    let group: Uuid = row.try_get("release_group_id")?;
    let release: Uuid = row.try_get("release_id")?;
    let revision: i64 = row.try_get("album_revision")?;
    let sequence: i32 = row.try_get("replication_sequence")?;
    let media_count: i32 = row.try_get("media_count")?;
    let track_count: i32 = row.try_get("track_count")?;
    if generation.is_nil()
        || revision <= 0
        || row.try_get::<i32, _>("snapshot_version")? != 2
        || row.try_get::<String, _>("job_key")? != job_key(group, release)
        || !(1..=MAX_MEDIA as i32).contains(&media_count)
        || !(1..=MAX_TRACKS as i32).contains(&track_count)
    {
        return Err(invalid());
    }
    let media_rows = sqlx::query(
        r#"SELECT position,medium_id,track_count FROM catalog_rs_mirror_media
           WHERE generation=$1 ORDER BY position LIMIT 101"#,
    )
    .bind(generation)
    .fetch_all(&mut *conn)
    .await?;
    let track_rows = sqlx::query(
        r#"SELECT disc,position,track_id,recording_id,is_data_track,
                  CASE WHEN octet_length(title)<=2000 THEN title END AS title,
                  CASE WHEN octet_length(artist_credit)<=2000 THEN artist_credit END AS artist_credit,
                  CASE WHEN octet_length(number)<=128 THEN number END AS number,duration_ms,
                  track_artist_id,track_artist_identity_status
           FROM catalog_rs_mirror_occurrences WHERE generation=$1
           ORDER BY disc,position LIMIT 1001"#,
    )
    .bind(generation)
    .fetch_all(&mut *conn)
    .await?;
    if media_rows.len() != media_count as usize || track_rows.len() != track_count as usize {
        return Err(invalid());
    }
    let mut tracks = track_rows.into_iter();
    let mut media = Vec::with_capacity(media_rows.len());
    for row in media_rows {
        let position: i32 = row.try_get("position")?;
        let count: i32 = row.try_get("track_count")?;
        if !(1..=MAX_TRACKS as i32).contains(&count) {
            return Err(invalid());
        }
        let mut occurrences = Vec::with_capacity(count as usize);
        for _ in 0..count {
            let track = tracks.next().ok_or_else(invalid)?;
            if track.try_get::<i32, _>("disc")? != position {
                return Err(invalid());
            }
            occurrences.push(MirrorTrack {
                track_id: track.try_get("track_id")?,
                recording_id: track.try_get("recording_id")?,
                position: track.try_get("position")?,
                is_data_track: track.try_get("is_data_track")?,
                title: track
                    .try_get::<Option<String>, _>("title")?
                    .ok_or_else(invalid)?,
                artist_credit: track
                    .try_get::<Option<String>, _>("artist_credit")?
                    .ok_or_else(invalid)?,
                artist_identity: ArtistIdentity::from_stored(
                    &track.try_get::<String, _>("track_artist_identity_status")?,
                    track.try_get("track_artist_id")?,
                )
                .ok_or_else(invalid)?,
                number: track
                    .try_get::<Option<String>, _>("number")?
                    .ok_or_else(invalid)?,
                duration_ms: track.try_get("duration_ms")?,
            });
        }
        media.push(MirrorMedium {
            medium_id: row.try_get("medium_id")?,
            position,
            tracks: occurrences,
        });
    }
    let release = MirrorRelease {
        release_id: release,
        release_group_id: group,
        replication_sequence: sequence,
        title: row.try_get("release_title")?,
        artist_identity: ArtistIdentity::from_stored(
            &row.try_get::<String, _>("release_artist_identity_status")?,
            row.try_get("release_artist_id")?,
        )
        .ok_or_else(invalid)?,
        media,
        lease_binding: None,
    };
    if tracks.next().is_some() || !valid_release(&release) {
        return Err(invalid());
    }
    Ok(PublishedMirrorSnapshot {
        generation,
        album_revision: revision,
        release,
    })
}

/// Publish one explicitly selected mirror observation under its live job lease.
///
/// The caller must obtain `release` with `read_mirror_release_for_lease` from
/// the trusted configured mirror after acquiring this exact lease. This function cannot authenticate a PgPool or
/// prove a caller's observation provenance. It never fetches a mirror, changes
/// legacy tables, acknowledges a job, or enables a worker.
///
/// A new generation with the same replication watermark is accepted only if
/// its occurrence data is identical to the current snapshot; a lower watermark
/// is rejected. This conservatively avoids replacing a newer same-packet
/// observation with an older one. The watermark is not a packet-boundary proof.
/// `false` means invalid input, lost eligibility/ownership, stale data or a
/// generation conflict. SQL failures roll back the entire publication. A timeout
/// during commit can leave its outcome unknown; retry the same lease and input.
pub async fn publish(
    pool: &PgPool,
    lease: &ReleaseLease,
    release: &MirrorRelease,
) -> Result<bool, sqlx::Error> {
    publish_with_deadline(pool, lease, release, PUBLISH_DEADLINE, false).await
}

pub(crate) async fn publish_selected(
    pool: &PgPool,
    lease: &ReleaseLease,
    release: &MirrorRelease,
) -> Result<bool, sqlx::Error> {
    publish_with_deadline(pool, lease, release, PUBLISH_DEADLINE, true).await
}

async fn publish_with_deadline(
    pool: &PgPool,
    lease: &ReleaseLease,
    release: &MirrorRelease,
    deadline: Duration,
    require_selection: bool,
) -> Result<bool, sqlx::Error> {
    tokio::time::timeout(
        deadline,
        publish_inner(pool, lease, release, require_selection),
    )
    .await
    .map_err(|_| sqlx::Error::Protocol("mirror publication deadline exceeded".into()))?
}

async fn publish_inner(
    pool: &PgPool,
    lease: &ReleaseLease,
    release: &MirrorRelease,
    require_selection: bool,
) -> Result<bool, sqlx::Error> {
    if lease.token.is_nil()
        || lease.album_revision <= 0
        || lease.release_id != release.release_id
        || lease.release_group_id != release.release_group_id
        || !release.bound_to(lease)
        || !valid_release(release)
    {
        return Ok(false);
    }
    let key = album_key(lease.release_group_id);
    let job = job_key(lease.release_group_id, lease.release_id);
    let mut tx = pool.begin().await?;
    sqlx::query("SET LOCAL statement_timeout = '5000ms'")
        .execute(&mut *tx)
        .await?;
    sqlx::query("SET LOCAL idle_in_transaction_session_timeout = '12000ms'")
        .execute(&mut *tx)
        .await?;
    let enabled: Option<bool> = sqlx::query_scalar(
        r#"SELECT NOT paused FROM source_controls
           WHERE source COLLATE "C"='musicbrainz' FOR SHARE"#,
    )
    .fetch_optional(&mut *tx)
    .await?;
    if enabled != Some(true) {
        return Ok(false);
    }
    let owned: Option<i64> = sqlx::query_scalar(
        r#"SELECT e.revision FROM jobs j JOIN entities e ON e.key=j.entity_key
           WHERE j.key COLLATE "C"=$1 COLLATE "C"
             AND j.entity_key COLLATE "C"=$2 COLLATE "C"
             AND j.provider_id COLLATE "C"=$3 COLLATE "C"
             AND j.source COLLATE "C"='musicbrainz' AND j.host COLLATE "C"='musicbrainz.org'
             AND j.country COLLATE "C"='global' AND j.kind COLLATE "C"='album'
             AND j.task COLLATE "C"='mb-release' AND j.page=0 AND NOT j.dead
             AND j.lease_token=$4 AND j.lease_until>clock_timestamp()
             AND e.key COLLATE "C"=$2 COLLATE "C"
             AND e.source COLLATE "C"='musicbrainz' AND e.origin COLLATE "C"='musicbrainz'
             AND e.country COLLATE "C"='global' AND e.kind COLLATE "C"='album'
             AND e.provider_id COLLATE "C"=$5 COLLATE "C" AND e.revision=$6
           FOR UPDATE OF j,e"#,
    )
    .bind(&job)
    .bind(&key)
    .bind(lease.release_id.to_string())
    .bind(lease.token)
    .bind(lease.release_group_id.to_string())
    .bind(lease.album_revision)
    .fetch_optional(&mut *tx)
    .await?;
    if owned.is_none() {
        return Ok(false);
    }
    let has_selection_table: bool =
        sqlx::query_scalar("SELECT to_regclass('catalog_rs_tracklist_selection') IS NOT NULL")
            .fetch_one(&mut *tx)
            .await?;
    if require_selection && !has_selection_table {
        return Ok(false);
    }
    if has_selection_table {
        sqlx::query(
            "SELECT pg_advisory_xact_lock(hashtextextended('catalog-tracklist:'||$1::text,0))",
        )
        .bind(lease.release_group_id)
        .execute(&mut *tx)
        .await?;
        let selected: Option<bool> = sqlx::query_scalar(
            r#"SELECT release_id=$2 AND album_revision=$3
               FROM catalog_rs_tracklist_selection WHERE release_group_id=$1 FOR SHARE"#,
        )
        .bind(lease.release_group_id)
        .bind(lease.release_id)
        .bind(lease.album_revision)
        .fetch_optional(&mut *tx)
        .await?;
        if selected == Some(false) || (require_selection && selected != Some(true)) {
            return Ok(false);
        }
    }
    let current = sqlx::query(
        r#"SELECT c.generation,g.snapshot_version,g.replication_sequence
           FROM catalog_rs_mirror_current c
           JOIN catalog_rs_mirror_generations g ON g.generation=c.generation
           WHERE c.release_group_id=$1 FOR UPDATE OF c"#,
    )
    .bind(lease.release_group_id)
    .fetch_optional(&mut *tx)
    .await?;
    let (previous, legacy_watermark) = match current {
        Some(row) => {
            let version: i32 = row.try_get("snapshot_version")?;
            match version {
                1 => (None, Some(row.try_get::<i32, _>("replication_sequence")?)),
                2 => (
                    Some(load_generation(&mut tx, row.try_get("generation")?).await?),
                    None,
                ),
                _ => return Err(invalid()),
            }
        }
        None => (None, None),
    };
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM catalog_rs_mirror_generations WHERE generation=$1)",
    )
    .bind(lease.token)
    .fetch_one(&mut *tx)
    .await?;
    if exists {
        let matches = previous.as_ref().is_some_and(|snapshot| {
            snapshot.generation == lease.token
                && snapshot.album_revision == lease.album_revision
                && snapshot.release == *release
        });
        if !matches {
            return Ok(false);
        }
    } else {
        if legacy_watermark.is_some_and(|old| release.replication_sequence <= old)
            || previous.as_ref().is_some_and(|old| {
                release.replication_sequence < old.release.replication_sequence
                    || (release.replication_sequence == old.release.replication_sequence
                        && *release != old.release)
            })
        {
            return Ok(false);
        }
        let track_count: usize = release.media.iter().map(|medium| medium.tracks.len()).sum();
        let inserted = sqlx::query(
            r#"INSERT INTO catalog_rs_mirror_generations
               (generation,release_group_id,release_id,album_revision,job_key,
                replication_sequence,media_count,track_count,snapshot_version,
                release_title,release_artist_id,release_artist_identity_status)
               VALUES ($1,$2,$3,$4,$5,$6,$7,$8,2,$9,$10,$11)
               ON CONFLICT (generation) DO NOTHING"#,
        )
        .bind(lease.token)
        .bind(lease.release_group_id)
        .bind(lease.release_id)
        .bind(lease.album_revision)
        .bind(&job)
        .bind(release.replication_sequence)
        .bind(release.media.len() as i32)
        .bind(track_count as i32)
        .bind(&release.title)
        .bind(release.artist_identity.id())
        .bind(release.artist_identity.status())
        .execute(&mut *tx)
        .await?;
        if inserted.rows_affected() != 1 {
            return Ok(false);
        }
        let positions: Vec<i32> = release.media.iter().map(|m| m.position).collect();
        let medium_ids: Vec<Uuid> = release.media.iter().map(|m| m.medium_id).collect();
        let counts: Vec<i32> = release
            .media
            .iter()
            .map(|m| m.tracks.len() as i32)
            .collect();
        sqlx::query(
            r#"INSERT INTO catalog_rs_mirror_media (generation,position,medium_id,track_count)
               SELECT $1,position,medium_id,track_count
               FROM unnest($2::int4[],$3::uuid[],$4::int4[]) AS m(position,medium_id,track_count)"#,
        )
        .bind(lease.token)
        .bind(&positions)
        .bind(&medium_ids)
        .bind(&counts)
        .execute(&mut *tx)
        .await?;
        let tracks: Vec<_> = release
            .media
            .iter()
            .flat_map(|medium| {
                medium
                    .tracks
                    .iter()
                    .map(move |track| (medium.position, track))
            })
            .collect();
        let discs: Vec<i32> = tracks.iter().map(|(disc, _)| *disc).collect();
        let positions: Vec<i32> = tracks.iter().map(|(_, track)| track.position).collect();
        let track_ids: Vec<Uuid> = tracks.iter().map(|(_, track)| track.track_id).collect();
        let recording_ids: Vec<Uuid> = tracks.iter().map(|(_, track)| track.recording_id).collect();
        let data_flags: Vec<bool> = tracks
            .iter()
            .map(|(_, track)| track.is_data_track)
            .collect();
        let titles: Vec<&str> = tracks
            .iter()
            .map(|(_, track)| track.title.as_str())
            .collect();
        let credits: Vec<&str> = tracks
            .iter()
            .map(|(_, track)| track.artist_credit.as_str())
            .collect();
        let numbers: Vec<&str> = tracks
            .iter()
            .map(|(_, track)| track.number.as_str())
            .collect();
        let lengths: Vec<Option<i32>> = tracks.iter().map(|(_, track)| track.duration_ms).collect();
        let artist_ids: Vec<Option<Uuid>> = tracks
            .iter()
            .map(|(_, track)| track.artist_identity.id())
            .collect();
        let artist_statuses: Vec<&str> = tracks
            .iter()
            .map(|(_, track)| track.artist_identity.status())
            .collect();
        sqlx::query(
            r#"INSERT INTO catalog_rs_mirror_occurrences
               (generation,disc,position,track_id,recording_id,is_data_track,
                title,artist_credit,number,duration_ms,track_artist_id,track_artist_identity_status)
               SELECT $1,disc,position,track_id,recording_id,is_data_track,title,artist_credit,number,duration_ms,artist_id,artist_status
               FROM unnest($2::int4[],$3::int4[],$4::uuid[],$5::uuid[],$6::bool[],
                           $7::text[],$8::text[],$9::text[],$10::int4[],$11::uuid[],$12::text[])
               AS t(disc,position,track_id,recording_id,is_data_track,title,artist_credit,number,duration_ms,artist_id,artist_status)"#,
        )
        .bind(lease.token)
        .bind(&discs)
        .bind(&positions)
        .bind(&track_ids)
        .bind(&recording_ids)
        .bind(&data_flags)
        .bind(&titles)
        .bind(&credits)
        .bind(&numbers)
        .bind(&lengths)
        .bind(&artist_ids)
        .bind(&artist_statuses)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            r#"INSERT INTO catalog_rs_mirror_current (release_group_id,generation) VALUES ($1,$2)
               ON CONFLICT (release_group_id) DO UPDATE SET generation=EXCLUDED.generation"#,
        )
        .bind(lease.release_group_id)
        .bind(lease.token)
        .execute(&mut *tx)
        .await?;
    }
    let still_owned: bool = sqlx::query_scalar(
        r#"SELECT EXISTS (
           SELECT 1 FROM jobs j JOIN entities e ON e.key=j.entity_key
           JOIN source_controls s ON s.source COLLATE "C"='musicbrainz'
           WHERE NOT s.paused
             AND j.key COLLATE "C"=$1 COLLATE "C"
             AND j.entity_key COLLATE "C"=$2 COLLATE "C"
             AND j.provider_id COLLATE "C"=$3 COLLATE "C"
             AND j.source COLLATE "C"='musicbrainz' AND j.host COLLATE "C"='musicbrainz.org'
             AND j.country COLLATE "C"='global' AND j.kind COLLATE "C"='album'
             AND j.task COLLATE "C"='mb-release' AND j.page=0 AND NOT j.dead
             AND j.lease_token=$4 AND j.lease_until>clock_timestamp()
             AND e.key COLLATE "C"=$2 COLLATE "C"
             AND e.source COLLATE "C"='musicbrainz' AND e.origin COLLATE "C"='musicbrainz'
             AND e.country COLLATE "C"='global' AND e.kind COLLATE "C"='album'
             AND e.provider_id COLLATE "C"=$5 COLLATE "C" AND e.revision=$6)"#,
    )
    .bind(&job)
    .bind(&key)
    .bind(lease.release_id.to_string())
    .bind(lease.token)
    .bind(lease.release_group_id.to_string())
    .bind(lease.album_revision)
    .fetch_one(&mut *tx)
    .await?;
    if !still_owned {
        return Ok(false);
    }
    tx.commit().await?;
    Ok(true)
}

/// Read the published generation only while its album identity and revision match.
/// Missing, stale, and metadata-less v1 snapshots return `None`; malformed v2
/// snapshots return an error. V1 rows are left intact.
pub async fn read(
    pool: &PgPool,
    release_group_id: Uuid,
) -> Result<Option<PublishedMirrorSnapshot>, sqlx::Error> {
    if release_group_id.is_nil() {
        return Ok(None);
    }
    let mut tx = pool.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .execute(&mut *tx)
        .await?;
    sqlx::query("SET LOCAL statement_timeout = '5000ms'")
        .execute(&mut *tx)
        .await?;
    let result = read_in_transaction(&mut tx, release_group_id).await?;
    tx.commit().await?;
    Ok(result)
}

/// Read under the caller's repeatable-read transaction, without opening a second
/// connection or mixing album revisions and occurrence generations.
pub(crate) async fn read_in_transaction(
    conn: &mut PgConnection,
    release_group_id: Uuid,
) -> Result<Option<PublishedMirrorSnapshot>, sqlx::Error> {
    if release_group_id.is_nil() {
        return Ok(None);
    }
    let has_selection_table: bool =
        sqlx::query_scalar("SELECT to_regclass('catalog_rs_tracklist_selection') IS NOT NULL")
            .fetch_one(&mut *conn)
            .await?;
    let selection_filter = if has_selection_table {
        r#"AND NOT EXISTS (
            SELECT 1 FROM catalog_rs_tracklist_selection s WHERE s.release_group_id=$1
            AND (s.release_id<>g.release_id OR s.album_revision<>g.album_revision)
        )"#
    } else {
        ""
    };
    let query = format!(
        r#"SELECT c.generation FROM catalog_rs_mirror_current c
           JOIN catalog_rs_mirror_generations g ON g.generation=c.generation
           JOIN entities e ON e.key COLLATE "C"=$2 COLLATE "C"
           WHERE c.release_group_id=$1 AND g.release_group_id=$1 AND g.snapshot_version=2
             AND e.source COLLATE "C"='musicbrainz' AND e.origin COLLATE "C"='musicbrainz'
             AND e.country COLLATE "C"='global' AND e.kind COLLATE "C"='album'
             AND e.provider_id COLLATE "C"=$3 COLLATE "C" AND e.revision=g.album_revision
             {selection_filter}"#
    );
    let generation: Option<Uuid> = sqlx::query_scalar(&query)
        .bind(release_group_id)
        .bind(album_key(release_group_id))
        .bind(release_group_id.to_string())
        .fetch_optional(&mut *conn)
        .await?;
    let Some(generation) = generation else {
        return Ok(None);
    };
    Ok(Some(load_generation(conn, generation).await?))
}

// Include the complete validated content as well as the private lease-backed
// generation, so even an out-of-band same-generation change invalidates a page.
pub(crate) fn generation_fingerprint(snapshot: &PublishedMirrorSnapshot) -> String {
    fn text(hash: &mut Sha256, value: &str) {
        hash.update((value.len() as u32).to_be_bytes());
        hash.update(value.as_bytes());
    }

    let release = &snapshot.release;
    let mut hash = Sha256::new();
    hash.update(b"mint-catalog-rs:occurrence-read-v2\0");
    hash.update(snapshot.generation.as_bytes());
    hash.update(snapshot.album_revision.to_be_bytes());
    hash.update(release.release_group_id().as_bytes());
    hash.update(release.release_id().as_bytes());
    hash.update(release.replication_sequence().to_be_bytes());
    match release.title() {
        Some(title) => {
            hash.update([1]);
            text(&mut hash, title);
        }
        None => hash.update([0]),
    }
    text(&mut hash, release.artist_identity().status());
    if let Some(id) = release.artist_identity().id() {
        hash.update(id.as_bytes());
    }
    hash.update((release.media().len() as u32).to_be_bytes());
    for medium in release.media() {
        hash.update(medium.medium_id.as_bytes());
        hash.update(medium.position.to_be_bytes());
        hash.update((medium.tracks.len() as u32).to_be_bytes());
        for track in &medium.tracks {
            hash.update(track.track_id.as_bytes());
            hash.update(track.recording_id.as_bytes());
            hash.update(track.position.to_be_bytes());
            hash.update([u8::from(track.is_data_track)]);
            text(&mut hash, &track.title);
            text(&mut hash, &track.artist_credit);
            text(&mut hash, track.artist_identity.status());
            if let Some(id) = track.artist_identity.id() {
                hash.update(id.as_bytes());
            }
            text(&mut hash, &track.number);
            match track.duration_ms {
                Some(duration) => {
                    hash.update([1]);
                    hash.update(duration.to_be_bytes());
                }
                None => hash.update([0]),
            }
        }
    }
    format!("{:x}", hash.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::postgres::PgPoolOptions;
    use std::time::Duration;

    fn lease(group: Uuid, release: Uuid, revision: i64, token: Uuid) -> ReleaseLease {
        ReleaseLease {
            release_group_id: group,
            release_id: release,
            album_revision: revision,
            token,
        }
    }

    fn occurrence(position: i32, recording_id: Uuid, label: &str) -> MirrorTrack {
        MirrorTrack {
            track_id: Uuid::new_v4(),
            recording_id,
            position,
            is_data_track: position == 2,
            title: format!(" {label} {position}\n"),
            artist_credit: "Artist feat. Gäst".into(),
            artist_identity: ArtistIdentity::Missing,
            number: format!("A{position}"),
            duration_ms: (position != 0).then_some(180_000 + position),
        }
    }

    fn release(group: Uuid, release_id: Uuid, token: Uuid, revision: i64) -> MirrorRelease {
        let repeated = Uuid::new_v4();
        let first = MirrorMedium {
            medium_id: Uuid::new_v4(),
            position: 1,
            tracks: (0..32)
                .map(|position| occurrence(position, repeated, "Disc one"))
                .collect(),
        };
        let second = MirrorMedium {
            medium_id: Uuid::new_v4(),
            position: 2,
            tracks: (1..=3)
                .map(|position| occurrence(position, repeated, "Disc two"))
                .collect(),
        };
        MirrorRelease {
            release_id,
            release_group_id: group,
            replication_sequence: 42,
            title: None,
            artist_identity: ArtistIdentity::Missing,
            media: vec![first, second],
            lease_binding: Some((token, revision)),
        }
    }

    #[test]
    fn fingerprint_pins_generation_and_all_exposed_snapshot_content() {
        let token = Uuid::new_v4();
        let original = PublishedMirrorSnapshot {
            generation: token,
            album_revision: 1,
            release: release(Uuid::new_v4(), Uuid::new_v4(), token, 1),
        };
        let fingerprint = generation_fingerprint(&original);
        type Mutation = fn(&mut PublishedMirrorSnapshot);
        let mutations: &[(&str, Mutation)] = &[
            ("generation", |s| s.generation = Uuid::new_v4()),
            ("revision", |s| s.album_revision += 1),
            ("group", |s| s.release.release_group_id = Uuid::new_v4()),
            ("release", |s| s.release.release_id = Uuid::new_v4()),
            ("watermark", |s| s.release.replication_sequence += 1),
            ("release title", |s| {
                s.release.title = Some("Release".into())
            }),
            ("release artist", |s| {
                s.release.artist_identity =
                    ArtistIdentity::Verified(Uuid::new_v4())
            }),
            ("media count", |s| {
                s.release.media.pop();
            }),
            ("medium identity", |s| {
                s.release.media[0].medium_id = Uuid::new_v4()
            }),
            ("medium position", |s| s.release.media[0].position += 1),
            ("track count", |s| {
                s.release.media[0].tracks.pop();
            }),
            ("track identity", |s| {
                s.release.media[0].tracks[1].track_id = Uuid::new_v4()
            }),
            ("recording identity", |s| {
                s.release.media[0].tracks[1].recording_id = Uuid::new_v4()
            }),
            ("track position", |s| {
                s.release.media[0].tracks[1].position += 1
            }),
            ("data flag", |s| {
                s.release.media[0].tracks[1].is_data_track = true
            }),
            ("title", |s| s.release.media[0].tracks[1].title.push('x')),
            ("artist credit", |s| {
                s.release.media[0].tracks[1].artist_credit.push('x')
            }),
            ("track artist", |s| {
                s.release.media[0].tracks[1].artist_identity =
                    ArtistIdentity::Verified(Uuid::new_v4())
            }),
            ("number", |s| s.release.media[0].tracks[1].number.push('x')),
            ("duration", |s| {
                s.release.media[0].tracks[1].duration_ms = None
            }),
        ];
        for (field, mutation) in mutations {
            let mut changed = original.clone();
            mutation(&mut changed);
            assert_ne!(generation_fingerprint(&changed), fingerprint, "{field}");
        }
    }

    #[tokio::test]
    #[ignore = "requires an isolated disposable PostgreSQL database"]
    async fn publisher_fences_lease_revision_and_atomic_snapshot() {
        let fixture = crate::real_schema_tests::IsolatedMirrorDatabase::create().await;
        let options = fixture.options.clone();
        let outcome = tokio::spawn(async move {
        let admin = PgPoolOptions::new()
            .max_connections(1)
            .connect_with(options.clone())
            .await
            .unwrap();
        let schema = format!("mint_catalog_rs_mirror_{}", Uuid::new_v4().simple());
        sqlx::query(&format!("CREATE SCHEMA {schema}"))
            .execute(&admin)
            .await
            .unwrap();
        let pool = PgPoolOptions::new()
            .max_connections(5)
            .connect_with(options.options([("search_path", schema.as_str())]))
            .await
            .unwrap();
        sqlx::raw_sql(crate::real_schema_tests::BASELINE).execute(&pool).await.unwrap();
        let group = Uuid::new_v4();
        let release_id = Uuid::new_v4();
        sqlx::raw_sql(
            r#"CREATE SCHEMA musicbrainz;
               CREATE TABLE musicbrainz.replication_control
                   (id int, current_schema_sequence int, current_replication_sequence int);
               CREATE TABLE musicbrainz.release_group (id int, gid uuid);
               CREATE TABLE musicbrainz.release (id int, gid uuid, release_group int);
               CREATE TABLE musicbrainz.medium
                   (id int, gid uuid, release int, position int, track_count int);
               CREATE TABLE musicbrainz.recording (id int, gid uuid);
               CREATE TABLE musicbrainz.track
                   (id int, gid uuid, medium int, recording int, position int, is_data_track bool);
               INSERT INTO musicbrainz.replication_control VALUES (1,31,42);
               INSERT INTO musicbrainz.medium VALUES
                   (10,'aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa',1,1,3),
                   (20,'bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb',1,2,1);
               INSERT INTO musicbrainz.recording VALUES
                   (1,'33333333-3333-4333-8333-333333333333'),
                   (2,'77777777-7777-4777-8777-777777777777');
               INSERT INTO musicbrainz.track VALUES
                   (1,'44444444-4444-4444-8444-444444444444',10,1,0,false),
                   (2,'55555555-5555-4555-8555-555555555555',10,1,1,false),
                   (3,'66666666-6666-4666-8666-666666666666',10,2,2,true),
                   (4,'88888888-8888-4888-8888-888888888888',20,1,1,false);
               CREATE TABLE musicbrainz.artist_credit (id int, name text);
               INSERT INTO musicbrainz.artist_credit VALUES (1,'Artist feat. Guest');
               ALTER TABLE musicbrainz.track ADD COLUMN name text DEFAULT 'Track title',
                   ADD COLUMN number text DEFAULT 'A1', ADD COLUMN artist_credit int DEFAULT 1,
                   ADD COLUMN length int;
               UPDATE musicbrainz.track SET length=181234 WHERE id=2;
               ALTER TABLE musicbrainz.release ADD COLUMN name text DEFAULT 'Release title',
                   ADD COLUMN artist_credit int DEFAULT 1;
               ALTER TABLE musicbrainz.artist_credit ADD COLUMN artist_count smallint DEFAULT 1;
               CREATE TABLE musicbrainz.artist(id int,gid uuid);
               CREATE TABLE musicbrainz.artist_credit_name(artist_credit int,position smallint,artist int);
               INSERT INTO musicbrainz.artist VALUES (1,'99999999-9999-4999-8999-999999999999');
               INSERT INTO musicbrainz.artist_credit_name VALUES (1,0,1);"#,
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO musicbrainz.release_group VALUES (1,$1)")
            .bind(group)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO musicbrainz.release VALUES (1,$1,1)")
            .bind(release_id)
            .execute(&pool)
            .await
            .unwrap();
        let key = album_key(group);
        let job = job_key(group, release_id);
        let revision: i64 = sqlx::query_scalar(
            r#"INSERT INTO entities
               (key,source,origin,quality,country,kind,provider_id,title,artist,album,genres,url,document)
               VALUES ($1,'musicbrainz','musicbrainz',1,'global','album',$2,'Album','Artist','Album',
                       ARRAY[]::text[],'','Album') RETURNING revision"#,
        )
        .bind(&key)
        .bind(group.to_string())
        .fetch_one(&pool)
        .await
        .unwrap();
        let token = Uuid::new_v4();
        sqlx::query(
            r#"INSERT INTO jobs
               (key,task,entity_key,country,kind,provider_id,source,host,lease_token,lease_until)
               VALUES ($1,'mb-release',$2,'global','album',$3,'musicbrainz','musicbrainz.org',$4,
                       clock_timestamp()+interval '10 minutes')"#,
        )
        .bind(&job)
        .bind(&key)
        .bind(release_id.to_string())
        .bind(token)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO album_tracklists(album_key,expected) VALUES ($1,7)")
            .bind(&key)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO album_tracks(album_key,song_key,disc,position) VALUES ($1,'legacy-song',1,1)")
            .bind(&key)
            .execute(&pool)
            .await
            .unwrap();
        let owner = lease(group, release_id, revision, token);
        let unbound = crate::tracklist_evidence::read_mirror_release(&pool, release_id, group)
            .await
            .unwrap()
            .unwrap();
        assert!(!publish(&pool, &owner, &unbound).await.unwrap());
        let release = crate::tracklist_evidence::read_mirror_release_for_lease(&pool, &owner)
            .await
            .unwrap()
            .unwrap();
        let (first, retry) = tokio::join!(
            publish(&pool, &owner, &release),
            publish(&pool, &owner, &release)
        );
        assert!(first.unwrap() && retry.unwrap());
        let original = read(&pool, group).await.unwrap().unwrap();
        assert_eq!(original.generation, token);
        assert_eq!(original.release, release);
        assert_eq!(original.release.media[0].tracks[0].position, 0);
        assert!(original.release.media[0].tracks[2].is_data_track);
        assert_eq!(original.release.media[0].tracks[1].title, "Track title");
        assert_eq!(
            original.release.media[0].tracks[1].artist_credit,
            "Artist feat. Guest"
        );
        assert_eq!(original.release.media[0].tracks[1].number, "A1");
        assert_eq!(
            original.release.media[0].tracks[1].duration_ms,
            Some(181234)
        );
        assert_eq!(original.release.media[0].tracks[0].duration_ms, None);
        assert_eq!(
            original.release.media[0].tracks[0].recording_id,
            original.release.media[1].tracks[0].recording_id
        );
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM catalog_rs_mirror_generations")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(count, 1);
        sqlx::query("UPDATE musicbrainz.track SET recording=2 WHERE id=2")
            .execute(&pool)
            .await
            .unwrap();
        let conflict = crate::tracklist_evidence::read_mirror_release_for_lease(&pool, &owner)
            .await
            .unwrap()
            .unwrap();
        assert!(!publish(&pool, &owner, &conflict).await.unwrap());
        sqlx::query("UPDATE musicbrainz.track SET recording=1 WHERE id=2")
            .execute(&pool)
            .await
            .unwrap();
        let mut gap = release.clone();
        gap.media[0].tracks[1].position = 3;
        assert!(!publish(&pool, &owner, &gap).await.unwrap());
        let other_release = Uuid::new_v4();
        let other_job = job_key(group, other_release);
        sqlx::query(
            r#"INSERT INTO jobs
               (key,task,entity_key,country,kind,provider_id,source,host,lease_token,lease_until)
               VALUES ($1,'mb-release',$2,'global','album',$3,'musicbrainz','musicbrainz.org',$4,
                       clock_timestamp()+interval '10 minutes')"#,
        )
        .bind(&other_job)
        .bind(&key)
        .bind(other_release.to_string())
        .bind(token)
        .execute(&pool)
        .await
        .unwrap();
        let mut other_snapshot = release.clone();
        other_snapshot.release_id = other_release;
        assert!(!publish(
            &pool,
            &lease(group, other_release, revision, token),
            &other_snapshot
        )
        .await
        .unwrap());
        sqlx::query("DELETE FROM jobs WHERE key=$1")
            .bind(other_job)
            .execute(&pool)
            .await
            .unwrap();

        sqlx::query("UPDATE source_controls SET paused=true WHERE source='musicbrainz'")
            .execute(&pool)
            .await
            .unwrap();
        assert!(!publish(&pool, &owner, &release).await.unwrap());
        sqlx::query("UPDATE source_controls SET paused=false WHERE source='musicbrainz'")
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(read(&pool, group).await.unwrap(), Some(original.clone()));

        let mut revision_update = pool.begin().await.unwrap();
        sqlx::query("UPDATE entities SET revision=revision+1 WHERE key=$1")
            .bind(&key)
            .execute(&mut *revision_update)
            .await
            .unwrap();
        let other_pool = pool.clone();
        let candidate = release.clone();
        let task = tokio::spawn(async move { publish(&other_pool, &owner, &candidate).await });
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(!task.is_finished());
        revision_update.commit().await.unwrap();
        assert!(!task.await.unwrap().unwrap());
        assert!(read(&pool, group).await.unwrap().is_none());
        sqlx::query("UPDATE entities SET revision=$2 WHERE key=$1")
            .bind(&key)
            .bind(revision)
            .execute(&pool)
            .await
            .unwrap();

        let replacement = Uuid::new_v4();
        let mut lease_update = pool.begin().await.unwrap();
        sqlx::query("UPDATE jobs SET lease_token=$2 WHERE key=$1")
            .bind(&job)
            .bind(replacement)
            .execute(&mut *lease_update)
            .await
            .unwrap();
        let other_pool = pool.clone();
        let candidate = release.clone();
        let old_owner = lease(group, release_id, revision, token);
        let task = tokio::spawn(async move { publish(&other_pool, &old_owner, &candidate).await });
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(!task.is_finished());
        lease_update.commit().await.unwrap();
        assert!(!task.await.unwrap().unwrap());
        assert_eq!(read(&pool, group).await.unwrap(), Some(original.clone()));

        let next = lease(group, release_id, revision, replacement);
        sqlx::query("UPDATE musicbrainz.track SET recording=2 WHERE id=2")
            .execute(&pool)
            .await
            .unwrap();
        let same_watermark = crate::tracklist_evidence::read_mirror_release_for_lease(&pool, &next)
            .await
            .unwrap()
            .unwrap();
        assert!(!publish(&pool, &next, &same_watermark).await.unwrap());
        sqlx::query("UPDATE musicbrainz.replication_control SET current_replication_sequence=43")
            .execute(&pool)
            .await
            .unwrap();
        let newer = crate::tracklist_evidence::read_mirror_release_for_lease(&pool, &next)
            .await
            .unwrap()
            .unwrap();
        sqlx::query("UPDATE jobs SET lease_until='-infinity' WHERE key=$1")
            .bind(&job)
            .execute(&pool)
            .await
            .unwrap();
        assert!(!publish(&pool, &next, &newer).await.unwrap());
        sqlx::query(
            "UPDATE jobs SET lease_until=clock_timestamp()+interval '10 minutes' WHERE key=$1",
        )
        .bind(&job)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::raw_sql(
            r#"CREATE FUNCTION delay_occurrence() RETURNS trigger LANGUAGE plpgsql AS $$
               BEGIN PERFORM pg_sleep(0.5); RETURN NULL; END $$;
               CREATE TRIGGER delay_occurrence BEFORE INSERT ON catalog_rs_mirror_occurrences
               FOR EACH STATEMENT EXECUTE FUNCTION delay_occurrence();"#,
        )
        .execute(&pool)
        .await
        .unwrap();
        assert!(publish_with_deadline(&pool, &next, &newer, Duration::from_millis(100), false)
            .await
            .is_err());
        tokio::time::sleep(Duration::from_millis(800)).await;
        assert_eq!(read(&pool, group).await.unwrap(), Some(original.clone()));
        sqlx::raw_sql(
            r#"DROP TRIGGER delay_occurrence ON catalog_rs_mirror_occurrences;
               DROP FUNCTION delay_occurrence();"#,
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::raw_sql(
            r#"CREATE FUNCTION fail_occurrence() RETURNS trigger LANGUAGE plpgsql AS $$
               BEGIN RAISE EXCEPTION 'injected failure'; END $$;
               CREATE TRIGGER fail_occurrence BEFORE INSERT ON catalog_rs_mirror_occurrences
               FOR EACH ROW EXECUTE FUNCTION fail_occurrence();"#,
        )
        .execute(&pool)
        .await
        .unwrap();
        assert!(publish(&pool, &next, &newer).await.is_err());
        assert_eq!(read(&pool, group).await.unwrap(), Some(original.clone()));
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM catalog_rs_mirror_generations")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(count, 1);
        sqlx::raw_sql(
            r#"DROP TRIGGER fail_occurrence ON catalog_rs_mirror_occurrences;
               DROP FUNCTION fail_occurrence();
               CREATE FUNCTION expire_lease() RETURNS trigger LANGUAGE plpgsql AS $$
               BEGIN UPDATE jobs SET lease_until='-infinity' WHERE lease_token=NEW.generation;
                     RETURN NEW; END $$;
               CREATE TRIGGER expire_lease BEFORE INSERT ON catalog_rs_mirror_occurrences
               FOR EACH ROW EXECUTE FUNCTION expire_lease();"#,
        )
        .execute(&pool)
        .await
        .unwrap();
        assert!(!publish(&pool, &next, &newer).await.unwrap());
        assert_eq!(read(&pool, group).await.unwrap(), Some(original.clone()));
        sqlx::raw_sql(
            r#"DROP TRIGGER expire_lease ON catalog_rs_mirror_occurrences;
               DROP FUNCTION expire_lease();"#,
        )
        .execute(&pool)
        .await
        .unwrap();
        for mutation in [
            "UPDATE entities SET revision=revision+1 WHERE key=(SELECT entity_key FROM jobs WHERE lease_token=NEW.generation)",
            "UPDATE source_controls SET paused=true WHERE source='musicbrainz'",
        ] {
            sqlx::raw_sql(&format!(
                r#"CREATE FUNCTION invalidate_publication() RETURNS trigger LANGUAGE plpgsql AS $$
                   BEGIN {mutation}; RETURN NEW; END $$;
                   CREATE TRIGGER invalidate_publication BEFORE INSERT ON catalog_rs_mirror_occurrences
                   FOR EACH ROW EXECUTE FUNCTION invalidate_publication();"#
            ))
            .execute(&pool)
            .await
            .unwrap();
            assert!(!publish(&pool, &next, &newer).await.unwrap());
            assert_eq!(read(&pool, group).await.unwrap(), Some(original.clone()));
            sqlx::raw_sql(
                r#"DROP TRIGGER invalidate_publication ON catalog_rs_mirror_occurrences;
                   DROP FUNCTION invalidate_publication();"#,
            )
            .execute(&pool)
            .await
            .unwrap();
        }
        assert!(publish(&pool, &next, &newer).await.unwrap());
        assert_eq!(read(&pool, group).await.unwrap().unwrap().release, newer);
        assert!(!publish(&pool, &next, &release).await.unwrap());
        sqlx::query(
            "UPDATE catalog_rs_mirror_media SET track_count=4 WHERE generation=$1 AND position=1",
        )
        .bind(replacement)
        .execute(&pool)
        .await
        .unwrap();
        assert!(read(&pool, group).await.is_err());
        sqlx::query(
            "UPDATE catalog_rs_mirror_media SET track_count=3 WHERE generation=$1 AND position=1",
        )
        .bind(replacement)
        .execute(&pool)
        .await
        .unwrap();
        assert_eq!(
            sqlx::query_scalar::<_, i32>(
                "SELECT expected FROM album_tracklists WHERE album_key=$1"
            )
            .bind(&key)
            .fetch_one(&pool)
            .await
            .unwrap(),
            7
        );
        assert_eq!(
            sqlx::query_scalar::<_, String>("SELECT song_key FROM album_tracks WHERE album_key=$1")
                .bind(&key)
                .fetch_one(&pool)
                .await
                .unwrap(),
            "legacy-song"
        );
        let saved = load_generation(&mut pool.acquire().await.unwrap(), token)
            .await
            .unwrap();
        assert_eq!(saved, original);
        let last_token = Uuid::new_v4();
        sqlx::query("UPDATE jobs SET lease_token=$2 WHERE key=$1")
            .bind(&job)
            .bind(last_token)
            .execute(&pool)
            .await
            .unwrap();
        let last = lease(group, release_id, revision, last_token);
        sqlx::query("UPDATE musicbrainz.track SET name='Changed title' WHERE id=2")
            .execute(&pool)
            .await
            .unwrap();
        let changed_metadata =
            crate::tracklist_evidence::read_mirror_release_for_lease(&pool, &last)
                .await
                .unwrap()
                .unwrap();
        assert!(!publish(&pool, &last, &changed_metadata).await.unwrap());
        sqlx::raw_sql(
            r#"BEGIN;
               UPDATE musicbrainz.replication_control SET current_replication_sequence=44;
               DELETE FROM musicbrainz.track;
               DELETE FROM musicbrainz.medium WHERE id=20;
               UPDATE musicbrainz.medium SET track_count=1000 WHERE id=10;
               INSERT INTO musicbrainz.track
                   (id,gid,medium,recording,position,is_data_track,name,number,artist_credit,length)
               SELECT n,md5('maximum-track-' || n::text)::uuid,10,1,n,false,
                      'Maximum track',n::text,1,CASE WHEN n=1 THEN NULL ELSE 1000 END
               FROM generate_series(1,1000) n;
               COMMIT;"#,
        )
        .execute(&pool)
        .await
        .unwrap();
        let maximum = crate::tracklist_evidence::read_mirror_release_for_lease(&pool, &last)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(maximum.media[0].tracks.len(), 1000);
        assert!(publish(&pool, &last, &maximum).await.unwrap());
        assert!(publish(&pool, &last, &maximum).await.unwrap());
        let published = read(&pool, group).await.unwrap().unwrap();
        assert_eq!(published.release, maximum);
        assert_eq!(published.release.media[0].tracks[999].position, 1000);
        assert_eq!(published.release.media[0].tracks[999].number, "1000");
        assert_eq!(published.release.media[0].tracks[0].duration_ms, None);
        assert_eq!(
            load_generation(&mut pool.acquire().await.unwrap(), token)
                .await
                .unwrap(),
            original
        );
        pool.close().await;
        sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
            .execute(&admin)
            .await
            .unwrap();
        })
        .await;
        fixture.cleanup().await;
        outcome.unwrap();
    }

    #[tokio::test]
    #[ignore = "requires an isolated disposable PostgreSQL database"]
    async fn incomplete_observation_is_not_published_or_given_invented_metadata() {
        let fixture = crate::real_schema_tests::IsolatedMirrorDatabase::create().await;
        let options = fixture.options.clone();
        let outcome = tokio::spawn(async move {
            let pool = PgPoolOptions::new()
                .max_connections(2)
                .connect_with(options)
                .await
                .unwrap();
            crate::bootstrap::migrate(&pool).await.unwrap();
            let group = Uuid::new_v4();
            let release = Uuid::new_v4();
            let old = Uuid::new_v4();
            let token = Uuid::new_v4();
            let key = album_key(group);
            let job = job_key(group, release);
            let revision: i64 = sqlx::query_scalar(
                r#"INSERT INTO entities
                   (key,source,origin,quality,country,kind,provider_id,title,artist,album,genres,url,document)
                   VALUES ($1,'musicbrainz','musicbrainz',1,'global','album',$2,'Album','Artist','Album',
                           ARRAY[]::text[],'','Album') RETURNING revision"#,
            )
            .bind(&key)
            .bind(group.to_string())
            .fetch_one(&pool)
            .await
            .unwrap();
            sqlx::query(
                r#"INSERT INTO catalog_rs_mirror_generations
                   (generation,release_group_id,release_id,album_revision,job_key,
                    replication_sequence,media_count,track_count) VALUES ($1,$2,$3,$4,$5,42,1,1)"#,
            )
            .bind(old)
            .bind(group)
            .bind(release)
            .bind(revision)
            .bind(&job)
            .execute(&pool)
            .await
            .unwrap();
            let medium_id = Uuid::new_v4();
            let track_id = Uuid::new_v4();
            let recording_id = Uuid::new_v4();
            sqlx::query(
                "INSERT INTO catalog_rs_mirror_media VALUES ($1,1,$2,1)",
            )
            .bind(old)
            .bind(medium_id)
            .execute(&pool)
            .await
            .unwrap();
            sqlx::query(
                "INSERT INTO catalog_rs_mirror_occurrences
                 (generation,disc,position,track_id,recording_id,is_data_track) VALUES ($1,1,1,$2,$3,false)",
            )
            .bind(old)
            .bind(track_id)
            .bind(recording_id)
            .execute(&pool)
            .await
            .unwrap();
            sqlx::query("INSERT INTO catalog_rs_mirror_current VALUES ($1,$2)")
                .bind(group)
                .bind(old)
                .execute(&pool)
                .await
                .unwrap();
            assert!(read(&pool, group).await.unwrap().is_none());
            assert!(sqlx::query_scalar::<_, bool>(
                "SELECT title IS NULL AND artist_credit IS NULL AND number IS NULL \
                 AND duration_ms IS NULL FROM catalog_rs_mirror_occurrences WHERE generation=$1",
            )
            .bind(old)
            .fetch_one(&pool)
            .await
            .unwrap());
            sqlx::query(
                r#"INSERT INTO jobs
                   (key,task,entity_key,country,kind,provider_id,source,host,lease_token,lease_until)
                   VALUES ($1,'mb-release',$2,'global','album',$3,'musicbrainz','musicbrainz.org',$4,
                           clock_timestamp()+interval '10 minutes')"#,
            )
            .bind(&job)
            .bind(&key)
            .bind(release.to_string())
            .bind(token)
            .execute(&pool)
            .await
            .unwrap();
            let owner = lease(group, release, revision, token);
            let mut observed = MirrorRelease {
                release_group_id: group,
                release_id: release,
                replication_sequence: 42,
                title: None,
                artist_identity: ArtistIdentity::Missing,
                lease_binding: Some((token, revision)),
                media: vec![MirrorMedium {
                    medium_id,
                    position: 1,
                    tracks: vec![MirrorTrack {
                        track_id,
                        recording_id,
                        position: 1,
                        is_data_track: false,
                        title: "Original title".into(),
                        artist_credit: "Credited artist".into(),
                        artist_identity: ArtistIdentity::Missing,
                        number: "A1".into(),
                        duration_ms: None,
                    }],
                }],
            };
            assert!(!publish(&pool, &owner, &observed).await.unwrap());
            observed.replication_sequence = 43;
            assert!(publish(&pool, &owner, &observed).await.unwrap());
            assert_eq!(read(&pool, group).await.unwrap().unwrap().release, observed);
            assert!(sqlx::query_scalar::<_, bool>(
                "SELECT title IS NULL AND artist_credit IS NULL AND number IS NULL \
                 AND duration_ms IS NULL FROM catalog_rs_mirror_occurrences WHERE generation=$1",
            )
            .bind(old)
            .fetch_one(&pool)
            .await
            .unwrap());
            pool.close().await;
        })
        .await;
        fixture.cleanup().await;
        outcome.unwrap();
    }
}
