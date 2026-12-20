use anyhow::{anyhow, Result};
use sqlx::{PgPool, Postgres, Row, Transaction};

use super::{
    import_match::{core_title, version_flags},
    Failure, FailureKind, Snapshot, PinnedSong,
};

/// Announced on commit whenever a job is queued, so an idle worker starts at once.
pub(super) const QUEUED: &str = "mint_acquisition";

const LEASE_SECONDS: i64 = 120;
const LIBRARY_LOCK: &str =
    "select pg_advisory_xact_lock(hashtextextended('mint-fs-library-index', 783))";

// Transactions touching both rows always lock the track before its job.
/// Request producers should lock the track first and call this in the same
/// transaction that creates the member's association and queues the track.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnqueueResult {
    Queued,
    AlreadyQueued,
    AlreadyReady,
    Unauthorized,
}

pub async fn enqueue_in(
    tx: &mut Transaction<'_, Postgres>,
    track_id: &str,
    requester: &str,
) -> Result<EnqueueResult> {
    queue_in(tx, track_id, requester, false).await
}

/// [`enqueue_in`] for one of many songs asked for together: it waits for songs asked for one by
/// one, and takes turns with other people's.
pub(crate) async fn enqueue_bulk_in(
    tx: &mut Transaction<'_, Postgres>,
    track_id: &str,
    requester: &str,
) -> Result<EnqueueResult> {
    queue_in(tx, track_id, requester, true).await
}

async fn queue_in(
    tx: &mut Transaction<'_, Postgres>,
    track_id: &str,
    requester: &str,
    bulk: bool,
) -> Result<EnqueueResult> {
    if !super::valid_uuid(track_id) || !super::valid_uuid(requester) {
        return Ok(EnqueueResult::Unauthorized);
    }
    let row = sqlx::query("select stage::text as stage from tracks where id=$1::uuid for update")
        .bind(track_id)
        .fetch_optional(&mut **tx)
        .await?;
    let Some(row) = row else {
        return Ok(EnqueueResult::Unauthorized);
    };
    let previous =
        sqlx::query("select state from acquisition_jobs where track_id=$1::uuid for update")
            .bind(track_id)
            .fetch_optional(&mut **tx)
            .await?;
    if !authorized(tx, track_id, requester).await? {
        return Ok(EnqueueResult::Unauthorized);
    }
    // Asking for a song moves it up from library growth or an import, never down.
    sqlx::query(
        "update acquisition_jobs set background=false,bulk=$2
         where track_id=$1::uuid and (background or (bulk and not $2))",
    )
    .bind(track_id)
    .bind(bulk)
    .execute(&mut **tx)
    .await?;
    let stage: String = row.try_get("stage")?;
    if matches!(stage.as_str(), "ready" | "analyzing") {
        return Ok(EnqueueResult::AlreadyReady);
    }
    if previous
        .as_ref()
        .is_some_and(|row| matches!(row.get::<&str, _>("state"), "queued" | "running"))
    {
        return Ok(EnqueueResult::AlreadyQueued);
    }
    if stage != "queued" {
        return Err(anyhow!(
            "The requested track must be queued before acquisition"
        ));
    }
    let inserted = sqlx::query(
        "insert into acquisition_jobs(track_id, requested_by, state, attempts, lease_token, lease_expires_at, next_attempt_at, updated_at, bulk)
         values ($1::uuid, $2::uuid, 'queued', 0, null, null, clock_timestamp(), clock_timestamp(), $3)
         on conflict(track_id) do update set requested_by=excluded.requested_by, state='queued', attempts=0, bulk=excluded.bulk,
           lease_token=null, lease_expires_at=null, retry_at=null, next_attempt_at=clock_timestamp(), updated_at=clock_timestamp()
         where acquisition_jobs.state in ('failed','cancelled','complete')",
    ).bind(track_id).bind(requester).bind(bulk).execute(&mut **tx).await?;
    Ok(if inserted.rows_affected() == 1 {
        sqlx::query("select pg_notify($1,'')")
            .bind(QUEUED)
            .execute(&mut **tx)
            .await?;
        EnqueueResult::Queued
    } else {
        EnqueueResult::AlreadyQueued
    })
}

/// The upload standing in for `source` once its own stopped playing, or `source` itself.
/// Requests for either then reach the same song.
pub async fn current_source_in(
    tx: &mut Transaction<'_, Postgres>,
    source: PinnedSong,
) -> Result<PinnedSong> {
    let stored: Option<serde_json::Value> = sqlx::query_scalar(
        "select j.source_snapshot from tracks t join acquisition_jobs j on j.track_id=t.id
         where t.blocked_video_ids @> array[$1] and t.youtube_video_id<>$1
           and t.source='cobalt' and j.source_snapshot is not null
         order by t.id limit 1",
    )
    .bind(&source.video_id)
    .fetch_optional(&mut **tx)
    .await?;
    Ok(stored
        .as_ref()
        .and_then(PinnedSong::from_snapshot)
        .unwrap_or(source))
}

/// Whether a different song already owns this upload.
async fn taken_in(
    tx: &mut Transaction<'_, Postgres>,
    track: &str,
    source: &PinnedSong,
) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "select exists(select 1 from tracks where id<>$1::uuid and
           (youtube_video_id=$2 or catalog_song_key=$3 or blocked_video_ids @> array[$2]))",
    )
    .bind(track)
    .bind(&source.video_id)
    .bind(source.catalog_key())
    .fetch_one(&mut **tx)
    .await?)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Picked {
    /// The new version is on its way.
    Coming,
    /// Another song in Mint already is that version.
    Taken,
    /// Not a song Mint downloaded, or one it is downloading right now.
    Unavailable,
}

/// Replaces a song's audio with a version somebody picked, keeping its likes and playlists.
/// `source` must be fresh catalog evidence. A song that plays keeps doing so until
/// [`super::Worker::swap_one`] has the new file; one that never arrived is simply queued.
pub async fn pick_version_in(
    tx: &mut Transaction<'_, Postgres>,
    track_id: &str,
    requester: &str,
    source: &PinnedSong,
    artwork: Option<&str>,
) -> Result<Picked> {
    if !super::valid_uuid(track_id) {
        return Ok(Picked::Unavailable);
    }
    let found: Option<(String, String)> = sqlx::query_as(
        "select stage::text,youtube_video_id from tracks where id=$1::uuid and source='cobalt'
           and existing_file_path is null and remote_at is null and youtube_video_id is not null for update",
    )
    .bind(track_id)
    .fetch_optional(&mut **tx)
    .await?;
    let state: Option<String> =
        sqlx::query_scalar("select state from acquisition_jobs where track_id=$1::uuid for update")
            .bind(track_id)
            .fetch_optional(&mut **tx)
            .await?;
    let (Some((stage, old)), Some(state)) = (found, state) else {
        return Ok(Picked::Unavailable);
    };
    if old == source.video_id {
        return Ok(Picked::Unavailable);
    }
    match (stage.as_str(), state.as_str()) {
        ("ready", "complete") => {
            if taken_in(tx, track_id, source).await? {
                return Ok(Picked::Taken);
            }
            sqlx::query(
                "update acquisition_jobs set swap_source=$2,swap_error=null,swap_claimed_at=null where track_id=$1::uuid",
            )
            .bind(track_id)
            .bind(serde_json::json!({"source": source.snapshot(), "artwork": artwork}))
            .execute(&mut **tx)
            .await?;
            sqlx::query("select pg_notify($1,'')")
                .bind(QUEUED)
                .execute(&mut **tx)
                .await?;
            Ok(Picked::Coming)
        }
        ("failed", "failed" | "cancelled") => {
            let title: String = sqlx::query_scalar("select title from tracks where id=$1::uuid")
                .bind(track_id)
                .fetch_one(&mut **tx)
                .await?;
            if !repin_in(tx, track_id, source).await? {
                return Ok(Picked::Taken);
            }
            settle_pick_in(tx, track_id, &old, &title, source, artwork).await?;
            sqlx::query(
                "update tracks set stage='queued',progress=0,error=null,detail='Another version was picked' where id=$1::uuid",
            )
            .bind(track_id)
            .execute(&mut **tx)
            .await?;
            sqlx::query(
                "insert into user_tracks(user_id,track_id,origin) values($1::uuid,$2::uuid,'request') on conflict do nothing",
            )
            .bind(requester)
            .bind(track_id)
            .execute(&mut **tx)
            .await?;
            Ok(match enqueue_in(tx, track_id, requester).await? {
                EnqueueResult::Queued => Picked::Coming,
                _ => return Err(anyhow!("The picked version could not be queued")),
            })
        }
        _ => Ok(Picked::Unavailable),
    }
}

/// What [`repin_in`] leaves alone because it expects the same recording.
async fn settle_pick_in(
    tx: &mut Transaction<'_, Postgres>,
    track: &str,
    old_video: &str,
    old_title: &str,
    source: &PinnedSong,
    artwork: Option<&str>,
) -> Result<()> {
    // Somebody asking for the live take must not get the studio one that replaced it here.
    let other_version = version_flags(old_title) != version_flags(&source.title)
        || core_title(old_title) != core_title(&source.title);
    sqlx::query(
        "update tracks set artwork_url=coalesce($2,artwork_url),cover_checked_at=now(),
           blocked_video_ids=case when $3 then array_remove(blocked_video_ids,$4) else blocked_video_ids end
         where id=$1::uuid",
    )
    .bind(track)
    .bind(artwork)
    .bind(other_version)
    .bind(old_video)
    .execute(&mut **tx)
    .await?;
    // Lyrics people lined up by hand fit the old audio.
    sqlx::query("delete from lyric_matches where track_id=$1::uuid")
        .bind(track)
        .execute(&mut **tx)
        .await?;
    // The words are another version's too; they are looked up again.
    sqlx::query("delete from track_lyrics where track_id=$1::uuid")
        .bind(track)
        .execute(&mut **tx)
        .await?;
    sqlx::query(
        "update acquisition_jobs set swap_source=null,swap_error=null,swap_claimed_at=null where track_id=$1::uuid",
    )
    .bind(track)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Points a song at another verified upload of the same recording. False when a different song
/// already owns that upload. The caller holds the track and its job.
async fn repin_in(
    tx: &mut Transaction<'_, Postgres>,
    track: &str,
    source: &PinnedSong,
) -> Result<bool> {
    sqlx::query("select pg_advisory_xact_lock(hashtextextended($1,974123))")
        .bind(format!("cobalt:{}", source.video_id))
        .execute(&mut **tx)
        .await?;
    if taken_in(tx, track, source).await? {
        return Ok(false);
    }
    sqlx::query(
        "update tracks set blocked_video_ids=array_append(array_remove(array_remove(blocked_video_ids,youtube_video_id),$2),youtube_video_id),
           youtube_video_id=$2,catalog_song_key=$3,title=$4,artist=$5,album=$6,duration_sec=$7,explicit=null,
           updated_at=clock_timestamp() where id=$1::uuid",
    )
    .bind(track)
    .bind(&source.video_id)
    .bind(source.catalog_key())
    .bind(&source.title)
    .bind(&source.artist)
    .bind(&source.album)
    .bind(source.duration)
    .execute(&mut **tx)
    .await?;
    sqlx::query("update acquisition_jobs set source_snapshot=$2 where track_id=$1::uuid")
        .bind(track)
        .bind(source.snapshot())
        .execute(&mut **tx)
        .await?;
    Ok(true)
}

/// Moves a running job to the first of `sources` no other song uses, keeping its lease.
pub(crate) async fn repin(
    pool: &PgPool,
    claim: &mut Claim,
    sources: &[PinnedSong],
) -> Result<bool> {
    let mut tx = transaction(pool).await?;
    sqlx::query(LIBRARY_LOCK).execute(&mut *tx).await?;
    if locked(&mut tx, claim).await?.is_none() {
        return Ok(false);
    }
    for source in sources {
        // Only the audio changes: the song stays on its album, even when the other upload is on a compilation.
        let source = &PinnedSong { album: claim.snapshot.album.clone().or_else(|| source.album.clone()), ..source.clone() };
        if !repin_in(&mut tx, &claim.snapshot.track_id, source).await? {
            continue;
        }
        tx.commit().await?;
        let snapshot = &mut claim.snapshot;
        snapshot.video_id = Some(source.video_id.clone());
        snapshot.catalog_key = Some(source.catalog_key());
        snapshot.title = source.title.clone();
        snapshot.artist = source.artist.clone();
        snapshot.album = source.album.clone();
        snapshot.duration = Some(source.duration);
        snapshot.source_snapshot = Some(source.snapshot());
        return Ok(true);
    }
    Ok(false)
}

/// Whether somebody who only gets clean songs has this one, so it must not become explicit.
pub(crate) async fn keep_clean(pool: &PgPool, track: &str) -> bool {
    sqlx::query_scalar(
        "select exists(select 1 from user_tracks t join users u on u.id=t.user_id
           where t.track_id=$1::uuid and u.clean_only)",
    )
    .bind(track)
    .fetch_one(pool)
    .await
    .unwrap_or(false)
}

/// A playable song worth comparing with what its source offers now.
pub(crate) struct Recheck {
    pub track_id: String,
    pub file_path: String,
    pub codec: String,
    pub bytes: i64,
    pub duration: i32,
    pub source: PinnedSong,
    /// Uploads this song moved away from, so it never goes back to one.
    pub blocked: Vec<String>,
}

/// A version somebody picked for a song that plays.
pub(crate) struct Swap {
    pub old: Recheck,
    pub source: PinnedSong,
}

/// Takes the next picked version. A claim outlives any download, so only one interrupted by a
/// restart is taken up again.
pub(crate) async fn claim_swap(pool: &PgPool) -> Result<Option<Swap>> {
    let row = sqlx::query(
        "with next as (
           select j.track_id from acquisition_jobs j join tracks t on t.id=j.track_id
           where j.swap_source is not null and j.swap_error is null and j.state='complete'
             and (j.swap_claimed_at is null or j.swap_claimed_at<clock_timestamp()-interval '15 minutes')
             and t.stage='ready' and t.file_path is not null
           order by j.track_id limit 1 for update of j skip locked
         )
         update acquisition_jobs j set swap_claimed_at=clock_timestamp() from next join tracks t on t.id=next.track_id
         where j.track_id=next.track_id
         returning t.id::text as id,t.file_path,coalesce(t.codec,'') as codec,coalesce(t.bytes,0) as bytes,
           coalesce(t.duration_sec,0) as duration_sec,t.blocked_video_ids,j.source_snapshot as evidence,j.swap_source->'source' as picked",
    )
    .fetch_optional(pool)
    .await?;
    let Some(row) = row else { return Ok(None) };
    let picked: serde_json::Value = row.try_get("picked")?;
    let Some((old, source)) = recheck_row(&row)?.zip(PinnedSong::from_snapshot(&picked)) else {
        let id: String = row.try_get("id")?;
        fail_swap(pool, &id, None, "That version can't be used.").await?;
        return Ok(None);
    };
    Ok(Some(Swap { old, source }))
}

/// Records why a picked version did not work; the song keeps its old audio. With `video`, only
/// while that is still the pick.
pub(crate) async fn fail_swap(pool: &PgPool, track: &str, video: Option<&str>, reason: &str) -> Result<()> {
    sqlx::query(
        "update acquisition_jobs set swap_error=$3,swap_claimed_at=null where track_id=$1::uuid
           and swap_source is not null and ($2::text is null or swap_source->'source'->>'video_id'=$2)",
    )
    .bind(track)
    .bind(video)
    .bind(reason)
    .execute(pool)
    .await?;
    Ok(())
}

/// Hands a claimed pick back, to be taken up after a restart.
pub(crate) async fn release_swap(pool: &PgPool, track: &str) -> Result<()> {
    sqlx::query("update acquisition_jobs set swap_claimed_at=null where track_id=$1::uuid")
        .bind(track)
        .execute(pool)
        .await?;
    Ok(())
}

/// Takes the next song with thin audio or a music video's soundtrack, at most monthly, and only
/// while nobody is waiting for a download or listening to it. Songs Mint queued by itself can wait.
/// What another source than `source` supplied is compared elsewhere.
pub(crate) async fn recheck(pool: &PgPool, thin_bitrate: i64, source: &str) -> Result<Option<Recheck>> {
    let row = sqlx::query(
        "update tracks set quality_checked_at=clock_timestamp() where id=(
           select t.id from tracks t join acquisition_jobs j on j.track_id=t.id
           where t.stage='ready' and t.source='cobalt' and t.remote_at is null
             and t.existing_file_path is null and t.file_path is not null and t.codec is not null
             and t.bytes>0 and t.duration_sec>0 and j.state='complete'
             and (t.quality_checked_at is null or t.quality_checked_at<clock_timestamp()-interval '30 days')
             and (j.swap_source is null or j.swap_error is not null)
             and not exists(select 1 from song_choices c where c.track_id=t.id and c.source<>$2)
             and (t.bytes*8/t.duration_sec<$1 or j.source_snapshot->>'music_video_type'<>'MUSIC_VIDEO_TYPE_ATV')
             and not exists(select 1 from acquisition_jobs where state in ('queued','running') and not background)
             and not exists(select 1 from music_history h where h.track_id=t.id
               and h.created_at>clock_timestamp()-interval '2 hours')
           order by t.quality_checked_at nulls first,
             j.source_snapshot->>'music_video_type'='MUSIC_VIDEO_TYPE_ATV',t.bytes/t.duration_sec,t.id limit 1
           for update of t skip locked)
         returning id::text as id,file_path,codec,bytes,duration_sec,blocked_video_ids,
           (select source_snapshot from acquisition_jobs j where j.track_id=tracks.id) as evidence",
    )
    .bind(thin_bitrate)
    .bind(source)
    .fetch_optional(pool)
    .await?;
    let Some(row) = row else { return Ok(None) };
    recheck_row(&row)
}

fn recheck_row(row: &sqlx::postgres::PgRow) -> Result<Option<Recheck>> {
    let evidence: Option<serde_json::Value> = row.try_get("evidence")?;
    let Some(source) = evidence.as_ref().and_then(PinnedSong::from_snapshot) else {
        return Ok(None);
    };
    Ok(Some(Recheck {
        track_id: row.try_get("id")?,
        file_path: row.try_get("file_path")?,
        codec: row.try_get("codec")?,
        bytes: row.try_get("bytes")?,
        duration: row.try_get("duration_sec")?,
        source,
        blocked: row.try_get("blocked_video_ids")?,
    }))
}

/// Swaps in better audio, or with `picked` the version somebody chose, for a song that hasn't
/// changed since it was looked at.
pub(crate) async fn upgrade(
    pool: &PgPool,
    old: &Recheck,
    source: &PinnedSong,
    media: &super::media::Prepared,
    picked: bool,
) -> Result<bool> {
    let mut tx = transaction(pool).await?;
    sqlx::query(LIBRARY_LOCK).execute(&mut *tx).await?;
    let same: Option<bool> = sqlx::query_scalar(
        "select stage='ready' and file_path is not distinct from $2 and youtube_video_id=$3
         from tracks where id=$1::uuid for update",
    )
    .bind(&old.track_id)
    .bind(&old.file_path)
    .bind(&old.source.video_id)
    .fetch_optional(&mut *tx)
    .await?;
    let job: Option<(String, Option<serde_json::Value>)> = sqlx::query_as(
        "select state,swap_source from acquisition_jobs where track_id=$1::uuid for update",
    )
    .bind(&old.track_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((state, pick)) = job else {
        return Ok(false);
    };
    let pick = pick.unwrap_or_default();
    let moved = source.video_id != old.source.video_id;
    // Only a version somebody picked brings its own album along.
    let album = if picked { None } else { old.source.album.clone() };
    let source = &PinnedSong { album: album.or_else(|| source.album.clone()), ..source.clone() };
    if same != Some(true)
        || state != "complete"
        // Somebody may have picked yet another version meanwhile.
        || (picked && pick["source"]["video_id"] != source.video_id)
        || (moved && !repin_in(&mut tx, &old.track_id, source).await?)
    {
        return Ok(false);
    }
    sqlx::query(
        "update tracks set file_path=$2,bytes=$3,codec=$4,duration_sec=$5,updated_at=clock_timestamp()
         where id=$1::uuid",
    )
    .bind(&old.track_id)
    .bind(&media.path)
    .bind(media.bytes)
    .bind(&media.codec)
    .bind(media.duration)
    .execute(&mut *tx)
    .await?;
    if picked {
        let artwork = pick["artwork"].as_str();
        settle_pick_in(&mut tx, &old.track_id, &old.source.video_id, &old.source.title, source, artwork).await?;
    }
    if moved {
        // Beats and cues belong to the upload they were measured on.
        sqlx::query(
            "update track_analysis set status='pending',attempts=0,error=null,lease_id=null,
             lease_expires_at=null,updated_at=clock_timestamp()
             where track_id=$1::uuid",
        )
        .bind(&old.track_id)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(true)
}

/// Puts a better file of the same recording under a song, if it still plays from `old`. False when
/// the song changed or somebody picked another version meanwhile.
pub async fn replace_file(pool: &PgPool, track: &str, old: &str, new: &super::Kept) -> Result<bool> {
    let mut tx = transaction(pool).await?;
    sqlx::query(LIBRARY_LOCK).execute(&mut *tx).await?;
    let changed = sqlx::query(
        "update tracks t set file_path=$3,bytes=$4,codec=$5,duration_sec=$6,updated_at=clock_timestamp()
         where id=$1::uuid and stage='ready' and file_path=$2 and existing_file_path is null and remote_at is null
           and not exists(select 1 from acquisition_jobs j where j.track_id=t.id
             and (j.state in ('queued','running') or j.swap_source is not null and j.swap_error is null))",
    )
    .bind(track)
    .bind(old)
    .bind(&new.path)
    .bind(new.bytes)
    .bind(&new.codec)
    .bind(new.seconds)
    .execute(&mut *tx)
    .await?;
    if changed.rows_affected() != 1 {
        return Ok(false);
    }
    // Beats and cues belong to the file they were measured on.
    sqlx::query(
        "update track_analysis set status='pending',attempts=0,error=null,lease_id=null,
         lease_expires_at=null,updated_at=clock_timestamp() where track_id=$1::uuid",
    )
    .bind(track)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(true)
}

/// A song that plays from a file, and whether Mint downloaded it and so could again.
pub(crate) struct Acquired {
    pub id: String,
    pub path: String,
    pub again: bool,
}

pub(crate) async fn acquired(pool: &PgPool) -> Result<Vec<Acquired>> {
    Ok(sqlx::query_as::<_, (String, String, bool)>(
        "select t.id::text,t.file_path,coalesce(t.source='cobalt' and t.existing_file_path is null
           and t.remote_at is null and t.stage in ('ready','analyzing')
           and j.source_snapshot->>'video_id'=t.youtube_video_id,false)
         from tracks t left join acquisition_jobs j on j.track_id=t.id
         where t.file_path is not null",
    )
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(|(id, path, again)| Acquired { id, path, again })
    .collect())
}

pub(crate) async fn saved_videos(pool: &PgPool) -> Result<Vec<(String, String)>> {
    Ok(sqlx::query_as(
        "select track_id::text,file_path from music_videos where file_path is not null",
    )
    .fetch_all(pool)
    .await?)
}

/// A video whose file has gone is offered again and fetched when someone wants it.
pub(crate) async fn forget_video(pool: &PgPool, track: &str, path: &str) -> Result<()> {
    sqlx::query(
        "update music_videos set state='available',file_path=null
         where track_id=$1::uuid and state='ready' and file_path=$2",
    )
    .bind(track)
    .bind(path)
    .execute(pool)
    .await?;
    Ok(())
}

/// Queues a song whose file has gone, behind everything somebody is waiting for. False when it
/// changed since it was looked at, or its source can't be read.
pub(crate) async fn fetch_again(pool: &PgPool, track: &str, path: &str) -> Result<bool> {
    const DETAIL: &str = "Downloading again: the file was missing";
    let mut tx = transaction(pool).await?;
    let evidence: Option<serde_json::Value> = sqlx::query_scalar(
        "select j.source_snapshot from tracks t join acquisition_jobs j on j.track_id=t.id
         where t.id=$1::uuid for update of t",
    )
    .bind(track)
    .fetch_optional(&mut *tx)
    .await?
    .flatten();
    let Some(source) = evidence.as_ref().and_then(PinnedSong::from_snapshot) else {
        return Ok(false);
    };
    // The stored length is the old file's; a claim compares it with the source's.
    let freed = sqlx::query(
        "update tracks set stage='queued',progress=0,detail=$4,error=null,file_path=null,bytes=null,
           codec=null,duration_sec=$5,updated_at=clock_timestamp()
         where id=$1::uuid and file_path=$2 and youtube_video_id=$3 and stage in ('ready','analyzing')",
    )
    .bind(track)
    .bind(path)
    .bind(&source.video_id)
    .bind(DETAIL)
    .bind(source.duration)
    .execute(&mut *tx)
    .await?;
    let queued = sqlx::query(
        "update acquisition_jobs j set state='queued',background=true,bulk=false,attempts=0,lease_token=null,
           lease_expires_at=null,retry_at=null,next_attempt_at=clock_timestamp(),updated_at=clock_timestamp(),
           requested_by=coalesce((select ut.user_id from user_tracks ut join users u on u.id=ut.user_id
             where ut.track_id=j.track_id and u.status='active'
             order by ut.user_id=j.requested_by desc,ut.liked_at,ut.user_id limit 1),j.requested_by)
         where j.track_id=$1::uuid and j.state not in ('queued','running')",
    )
    .bind(track)
    .execute(&mut *tx)
    .await?;
    if freed.rows_affected() != 1 || queued.rows_affected() != 1 {
        return Ok(false);
    }
    event(&mut tx, track, "queued", DETAIL).await?;
    sqlx::query("select pg_notify($1,'')")
        .bind(QUEUED)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(true)
}

/// Cancels only the requesting member's current job and invalidates its lease.
pub async fn cancel_in(
    tx: &mut Transaction<'_, Postgres>,
    track_id: &str,
    requester: &str,
) -> Result<bool> {
    if !super::valid_uuid(track_id) || !super::valid_uuid(requester) {
        return Ok(false);
    }
    let track = sqlx::query("select stage::text as stage from tracks where id=$1::uuid for update")
        .bind(track_id)
        .fetch_optional(&mut **tx)
        .await?;
    let Some(track) = track else { return Ok(false) };
    let row = sqlx::query(
        "select state from acquisition_jobs
         where track_id=$1::uuid and requested_by=$2::uuid for update",
    )
    .bind(track_id)
    .bind(requester)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(row) = row else { return Ok(false) };
    if !authorized(tx, track_id, requester).await?
        || !matches!(row.get::<&str, _>("state"), "queued" | "running")
    {
        return Ok(false);
    }
    sqlx::query(
        "update acquisition_jobs set state='cancelled', lease_token=null, lease_expires_at=null,
         updated_at=clock_timestamp() where track_id=$1::uuid",
    )
    .bind(track_id)
    .execute(&mut **tx)
    .await?;
    let old: String = track.try_get("stage")?;
    if !matches!(old.as_str(), "ready" | "analyzing") {
        sqlx::query(
            "update tracks set stage='failed', progress=0, detail='Request cancelled',
             error='Acquisition was cancelled.', updated_at=clock_timestamp() where id=$1::uuid",
        )
        .bind(track_id)
        .execute(&mut **tx)
        .await?;
        if old != "failed" {
            event(tx, track_id, "failed", "Acquisition was cancelled.").await?;
        }
    }
    Ok(true)
}

async fn transaction(pool: &PgPool) -> Result<Transaction<'_, Postgres>> {
    let mut tx = pool.begin().await?;
    sqlx::query("set local lock_timeout='5s'")
        .execute(&mut *tx)
        .await?;
    sqlx::query("set local statement_timeout='30s'")
        .execute(&mut *tx)
        .await?;
    Ok(tx)
}

async fn authorized(tx: &mut Transaction<'_, Postgres>, track: &str, user: &str) -> Result<bool> {
    let row = sqlx::query(
        "select u.id from users u join user_tracks ut on ut.user_id=u.id
         where u.id=$1::uuid and u.status='active' and ut.track_id=$2::uuid
         for share of u,ut",
    )
    .bind(user)
    .bind(track)
    .fetch_optional(&mut **tx)
    .await?;
    Ok(row.is_some())
}

async fn event(
    tx: &mut Transaction<'_, Postgres>,
    id: &str,
    stage: &str,
    message: &str,
) -> Result<()> {
    sqlx::query("insert into track_events(track_id,stage,message) values ($1::uuid,$2::stage,$3)")
        .bind(id)
        .bind(stage)
        .bind(message)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// How many hours to wait before trying a song that failed for a passing reason again, or None
/// once it has had about a week. `tries` counts the later tries it has already had.
fn later(tries: i32) -> Option<i64> {
    match tries {
        ..=0 => Some(1),
        1 => Some(6),
        2..=7 => Some(24),
        _ => None,
    }
}

/// Queues failed songs again if somebody still wants them: those whose later try is due, or
/// `all` of them with a fresh set of attempts.
pub async fn requeue_failed_in(tx: &mut Transaction<'_, Postgres>, all: bool) -> Result<u64> {
    let result = sqlx::query(
        "with picked as materialized (
           select t.id from tracks t join acquisition_jobs j on j.track_id=t.id
           where j.state='failed' and t.stage='failed' and t.remote_at is null
             and ($1 or j.retry_at<=clock_timestamp())
             and exists(select 1 from users u join user_tracks ut on ut.user_id=u.id
               where u.id=j.requested_by and u.status='active' and ut.track_id=t.id)
           order by j.retry_at,t.id limit $2 for update of t skip locked
         ), songs as (
           update tracks t set stage='queued',progress=0,error=null,detail='Trying again',
             updated_at=clock_timestamp() from picked where t.id=picked.id
         ), events as (
           insert into track_events(track_id,stage,message) select id,'queued','Trying again' from picked
         )
         update acquisition_jobs j set state='queued',bulk=true,retry_at=null,
           attempts=case when $1 then 0 else j.attempts end,
           next_attempt_at=clock_timestamp(),updated_at=clock_timestamp()
         from picked where j.track_id=picked.id and j.state='failed'",
    )
    .bind(all)
    .bind(if all { 10_000_i64 } else { 10 })
    .execute(&mut **tx)
    .await?;
    if all && result.rows_affected() > 0 {
        sqlx::query("select pg_notify($1,'')")
            .bind(QUEUED)
            .execute(&mut **tx)
            .await?;
    }
    Ok(result.rows_affected())
}

/// Recovers explicit preexisting member requests even if the old queue write
/// was lost, and failed songs whose later try is due. Automatic admission is restricted to
/// `origin=request`.
pub(crate) async fn admit(pool: &PgPool) -> Result<u64> {
    let mut tx = transaction(pool).await?;
    let result = sqlx::query(
        "with candidates as (
           select t.id, owner.user_id
           from tracks t
           join lateral (
             select ut.user_id from user_tracks ut join users u on u.id=ut.user_id
             where ut.track_id=t.id and ut.origin='request' and u.status='active'
             order by ut.liked_at, ut.user_id limit 1
           ) owner on true
           left join acquisition_jobs j on j.track_id=t.id
           where t.stage='queued' and t.remote_at is null
             and (j.track_id is null or j.state in ('failed','cancelled','complete'))
           order by t.id limit 10 for update of t skip locked
         )
         insert into acquisition_jobs(track_id,requested_by,state,attempts,lease_token,lease_expires_at,next_attempt_at,updated_at)
         select id,user_id,'queued',0,null,null,clock_timestamp(),clock_timestamp() from candidates
         on conflict(track_id) do update set requested_by=excluded.requested_by,state='queued',attempts=0,
           lease_token=null,lease_expires_at=null,retry_at=null,next_attempt_at=clock_timestamp(),updated_at=clock_timestamp()
         where acquisition_jobs.state in ('failed','cancelled','complete')",
    ).execute(&mut *tx).await?;
    let retried = requeue_failed_in(&mut tx, false).await?;
    tx.commit().await?;
    Ok(result.rows_affected() + retried)
}

pub(crate) struct Claim {
    pub token: String,
    pub requester: String,
    pub attempt: i32,
    pub snapshot: Snapshot,
}

pub(crate) enum Claimed {
    Job(Box<Claim>),
    Cancelled(String),
    None,
}

/// Takes the next song: one somebody asked for by itself, then one of a batch from whoever has
/// waited longest for a turn, then library growth.
pub(crate) async fn claim(pool: &PgPool) -> Result<Claimed> {
    let mut tx = transaction(pool).await?;
    let id: Option<String> = sqlx::query_scalar(
        "with turns as materialized (
           select u.id,(select max(j.updated_at) from acquisition_jobs j
             where j.requested_by=u.id and j.state in ('running','complete','failed')) as last
           from users u
         )
         select t.id::text from tracks t join acquisition_jobs j on j.track_id=t.id
         left join turns on turns.id=j.requested_by
         where t.remote_at is null and (
           (j.state='queued' and j.next_attempt_at<=clock_timestamp()) or
           (j.state='running' and j.lease_expires_at<=clock_timestamp())
         )
         order by (j.state='queued' and j.background),(j.state='queued' and j.bulk),
           case when j.state='queued' and j.bulk then turns.last end nulls first,
           case when j.state='queued' then j.next_attempt_at else j.lease_expires_at end,j.track_id
         limit 1 for update of t skip locked",
    )
    .fetch_optional(&mut *tx)
    .await?;
    let Some(id) = id else {
        tx.commit().await?;
        return Ok(Claimed::None);
    };
    // The job may have changed since candidate selection.
    let row = sqlx::query(
        "select j.track_id::text as track_id,j.requested_by::text as requester,
            j.state as job_state,t.stage::text as stage,t.title,t.artist,t.album,t.duration_sec,
            t.mb_recording_id,t.mb_release_group_id,t.mb_artist_id,t.youtube_video_id,
            t.existing_file_path,t.file_path,t.catalog_song_key,t.source::text as source,j.source_snapshot
         from acquisition_jobs j join tracks t on t.id=j.track_id
         where j.track_id=$1::uuid and t.remote_at is null and (
           (j.state='queued' and j.next_attempt_at<=clock_timestamp()) or
           (j.state='running' and j.lease_expires_at<=clock_timestamp())
         )
         for update of j skip locked",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(row) = row else {
        tx.commit().await?;
        return Ok(Claimed::None);
    };
    let id: String = row.try_get("track_id")?;
    let requester: String = row.try_get("requester")?;
    let stage: String = row.try_get("stage")?;
    if !authorized(&mut tx, &id, &requester).await? {
        sqlx::query(
            "update acquisition_jobs set state='cancelled',lease_token=null,lease_expires_at=null,
             updated_at=clock_timestamp() where track_id=$1::uuid",
        )
        .bind(&id)
        .execute(&mut *tx)
        .await?;
        if !matches!(stage.as_str(), "ready" | "analyzing") {
            sqlx::query(
                "update tracks set stage='failed',progress=0,detail='Request cancelled',
                 error='The requesting member is no longer authorized.',updated_at=clock_timestamp()
                 where id=$1::uuid",
            )
            .bind(&id)
            .execute(&mut *tx)
            .await?;
            if stage != "failed" {
                event(
                    &mut tx,
                    &id,
                    "failed",
                    "The requesting member is no longer authorized.",
                )
                .await?;
            }
        }
        tx.commit().await?;
        return Ok(Claimed::Cancelled(id));
    }
    if matches!(stage.as_str(), "ready" | "analyzing") {
        sqlx::query(
            "update acquisition_jobs set state='complete',lease_token=null,lease_expires_at=null,
             updated_at=clock_timestamp() where track_id=$1::uuid",
        )
        .bind(&id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        return Ok(Claimed::Cancelled(id));
    }
    if stage == "failed" {
        sqlx::query(
            "update acquisition_jobs set state='failed',lease_token=null,lease_expires_at=null,
             updated_at=clock_timestamp() where track_id=$1::uuid",
        )
        .bind(&id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        return Ok(Claimed::Cancelled(id));
    }
    let snapshot = Snapshot {
        track_id: id.clone(),
        title: row.try_get("title")?,
        artist: row.try_get("artist")?,
        album: row.try_get("album")?,
        duration: row.try_get("duration_sec")?,
        recording_id: row.try_get("mb_recording_id")?,
        release_group_id: row.try_get("mb_release_group_id")?,
        artist_id: row.try_get("mb_artist_id")?,
        video_id: row.try_get("youtube_video_id")?,
        original_path: row.try_get("existing_file_path")?,
        file_path: row.try_get("file_path")?,
        catalog_key: row.try_get("catalog_song_key")?,
        source: row.try_get("source")?,
        source_snapshot: row.try_get("source_snapshot")?,
    };
    let lease = sqlx::query(
        "update acquisition_jobs set state='running',attempts=attempts+1,lease_token=gen_random_uuid(),
         lease_expires_at=clock_timestamp()+$2::bigint*interval '1 second',updated_at=clock_timestamp()
         where track_id=$1::uuid returning lease_token::text as token,attempts",
    ).bind(&id).bind(LEASE_SECONDS).fetch_one(&mut *tx).await?;
    sqlx::query(
        "update tracks set stage='matching',progress=0,error=null,
         detail='Checking the authorized source',attempts=attempts+1,updated_at=clock_timestamp()
         where id=$1::uuid",
    )
    .bind(&id)
    .execute(&mut *tx)
    .await?;
    if stage != "matching" {
        event(&mut tx, &id, "matching", "Checking the authorized source").await?;
    }
    let claim = Claim {
        token: lease.try_get("token")?,
        attempt: lease.try_get("attempts")?,
        requester,
        snapshot,
    };
    tx.commit().await?;
    Ok(Claimed::Job(Box::new(claim)))
}

pub(crate) async fn renew(pool: &PgPool, claim: &Claim) -> Result<bool> {
    let result = sqlx::query(
        "update acquisition_jobs j set lease_expires_at=clock_timestamp()+$4::bigint*interval '1 second',
         updated_at=clock_timestamp()
         where j.track_id=$1::uuid and j.lease_token=$2::uuid and j.requested_by=$3::uuid
           and j.state='running' and j.lease_expires_at>clock_timestamp()
           and exists(select 1 from users u join user_tracks ut on ut.user_id=u.id
             where u.id=j.requested_by and u.status='active' and ut.track_id=j.track_id)
           and exists(select 1 from tracks t where t.id=j.track_id and t.remote_at is null
             and t.stage in ('matching','searching','importing','tagging'))",
    ).bind(&claim.snapshot.track_id).bind(&claim.token).bind(&claim.requester).bind(LEASE_SECONDS)
        .execute(pool).await?;
    Ok(result.rows_affected() == 1)
}

async fn locked(tx: &mut Transaction<'_, Postgres>, claim: &Claim) -> Result<Option<String>> {
    let track = sqlx::query("select id from tracks where id=$1::uuid for update")
        .bind(&claim.snapshot.track_id)
        .fetch_optional(&mut **tx)
        .await?;
    if track.is_none() {
        return Ok(None);
    }
    let row = sqlx::query(
        "select t.stage::text as stage,t.title,t.artist,t.album,t.duration_sec,t.mb_recording_id,
            t.mb_release_group_id,t.mb_artist_id,t.youtube_video_id,t.existing_file_path,t.file_path,
            t.catalog_song_key,t.source::text as source,j.source_snapshot
         from acquisition_jobs j join tracks t on t.id=j.track_id
         where j.track_id=$1::uuid and j.requested_by=$2::uuid and j.lease_token=$3::uuid
           and j.state='running' and j.lease_expires_at>clock_timestamp() and t.remote_at is null
         for update of j",
    )
    .bind(&claim.snapshot.track_id)
    .bind(&claim.requester)
    .bind(&claim.token)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(row) = row else { return Ok(None) };
    let s = &claim.snapshot;
    let stage: String = row.try_get("stage")?;
    if !matches!(
        stage.as_str(),
        "matching" | "searching" | "importing" | "tagging"
    ) || row.try_get::<String, _>("title")? != s.title
        || row.try_get::<String, _>("artist")? != s.artist
        || row.try_get::<Option<String>, _>("album")? != s.album
        || row.try_get::<Option<i32>, _>("duration_sec")? != s.duration
        || row.try_get::<Option<String>, _>("mb_recording_id")? != s.recording_id
        || row.try_get::<Option<String>, _>("mb_release_group_id")? != s.release_group_id
        || row.try_get::<Option<String>, _>("mb_artist_id")? != s.artist_id
        || row.try_get::<Option<String>, _>("youtube_video_id")? != s.video_id
        || row.try_get::<Option<String>, _>("existing_file_path")? != s.original_path
        || row.try_get::<Option<String>, _>("file_path")? != s.file_path
        || row.try_get::<Option<String>, _>("catalog_song_key")? != s.catalog_key
        || row.try_get::<Option<String>, _>("source")? != s.source
        || row.try_get::<Option<serde_json::Value>, _>("source_snapshot")? != s.source_snapshot
        || !authorized(tx, &s.track_id, &claim.requester).await?
    {
        return Ok(None);
    }
    sqlx::query(
        "update acquisition_jobs set lease_expires_at=clock_timestamp()+$2::bigint*interval '1 second',
         updated_at=clock_timestamp() where track_id=$1::uuid",
    ).bind(&s.track_id).bind(LEASE_SECONDS).execute(&mut **tx).await?;
    Ok(Some(stage))
}

pub(crate) async fn stage(
    pool: &PgPool,
    claim: &Claim,
    stage: &str,
    detail: &str,
    progress: f32,
) -> Result<bool> {
    let mut tx = transaction(pool).await?;
    let Some(old) = locked(&mut tx, claim).await? else {
        tx.rollback().await?;
        return Ok(false);
    };
    sqlx::query(
        "update tracks set stage=$2::stage,detail=$3,progress=$4,error=null,updated_at=clock_timestamp()
         where id=$1::uuid",
    ).bind(&claim.snapshot.track_id).bind(stage).bind(detail).bind(progress).execute(&mut *tx).await?;
    if old != stage {
        event(&mut tx, &claim.snapshot.track_id, stage, detail).await?;
    }
    tx.commit().await?;
    Ok(true)
}

pub(crate) enum Finish {
    Committed,
    Stale,
    ExistingConflict,
}

/// `from` names the plugin that sent the song.
pub(crate) async fn finish(
    pool: &PgPool,
    claim: &Claim,
    media: &super::media::Prepared,
    from: Option<&str>,
) -> Result<Finish> {
    let mut tx = transaction(pool).await?;
    sqlx::query(LIBRARY_LOCK).execute(&mut *tx).await?;
    let Some(old) = locked(&mut tx, claim).await? else {
        tx.rollback().await?;
        return Ok(Finish::Stale);
    };
    if claim.snapshot.original_path.is_none() {
        let conflict: bool = sqlx::query_scalar(
            "select exists(select 1 from tracks e where e.id<>$1::uuid
             and e.existing_library_key is not null and
             (($2::text is not null and e.mb_recording_id=$2) or
              (mint_search_text(e.artist)=mint_search_text($3) and
               (mint_search_text(e.title)=mint_search_text($4) or
                mint_search_text(e.title) like mint_search_text($4) || ' %'))))",
        )
        .bind(&claim.snapshot.track_id)
        .bind(&claim.snapshot.recording_id)
        .bind(&claim.snapshot.artist)
        .bind(&claim.snapshot.title)
        .fetch_one(&mut *tx)
        .await?;
        if conflict {
            tx.rollback().await?;
            return Ok(Finish::ExistingConflict);
        }
    }
    let detail = media
        .original
        .as_ref()
        .map(|_| "Lossless-format upgrade; source provenance is not established");
    sqlx::query(
        "update tracks set file_path=$2,bytes=$3,codec=$4,duration_sec=$5,source=$7::source,
         worker_id=null,stage='ready',progress=1,detail=$6,error=null,
         ready_at=coalesce(ready_at,clock_timestamp()),updated_at=clock_timestamp()
         where id=$1::uuid",
    )
    .bind(&claim.snapshot.track_id)
    .bind(&media.path)
    .bind(media.bytes)
    .bind(&media.codec)
    .bind(media.duration)
    .bind(detail)
    // `cobalt` is the persisted source value for songs from the music plugin, kept for
    // compatibility with existing rows and clients.
    .bind(if claim.snapshot.video_id.is_some() {
        "cobalt"
    } else {
        "lidarr"
    })
    .execute(&mut *tx)
    .await?;
    if let Some(from) = from {
        name_source(&mut *tx, Some(&claim.snapshot.track_id), from).await?;
    }
    sqlx::query(
        "update acquisition_jobs set state='complete',lease_token=null,lease_expires_at=null,
         updated_at=clock_timestamp() where track_id=$1::uuid",
    )
    .bind(&claim.snapshot.track_id)
    .execute(&mut *tx)
    .await?;
    if old != "ready" {
        event(&mut tx, &claim.snapshot.track_id, "ready", "Ready").await?;
    }
    tx.commit().await?;
    Ok(Finish::Committed)
}

/// Keeps with a downloaded song the name of the plugin it came from, for the "From" line. One song,
/// or every saved one that has no name yet. A name once written stays.
pub(crate) async fn name_source(
    db: impl sqlx::PgExecutor<'_>,
    track: Option<&str>,
    from: &str,
) -> Result<u64> {
    Ok(sqlx::query(
        "update tracks set origin=jsonb_build_object('from',$2::text)
         where source='cobalt' and origin is null
           and case when $1::uuid is null then file_path is not null else id=$1::uuid end",
    )
    .bind(track)
    .bind(from)
    .execute(db)
    .await?
    .rows_affected())
}

pub(crate) async fn fail(
    pool: &PgPool,
    claim: &Claim,
    failure: Failure,
    max_attempts: i32,
    original: Option<&super::media::Original>,
) -> Result<bool> {
    let mut tx = transaction(pool).await?;
    let Some(old) = locked(&mut tx, claim).await? else {
        tx.rollback().await?;
        return Ok(false);
    };
    if matches!(failure.kind, FailureKind::Cancelled | FailureKind::Wait) {
        let delay = if failure.kind == FailureKind::Wait {
            30_i64
        } else {
            0_i64
        };
        let detail: &str = if failure.kind == FailureKind::Wait {
            &failure.message
        } else {
            "Acquisition paused"
        };
        sqlx::query(
            "update acquisition_jobs set state='queued',attempts=greatest(attempts-1,0),
             lease_token=null,lease_expires_at=null,next_attempt_at=clock_timestamp()+$2::bigint*interval '1 second',
             updated_at=clock_timestamp() where track_id=$1::uuid",
        ).bind(&claim.snapshot.track_id).bind(delay).execute(&mut *tx).await?;
        sqlx::query(
            "update tracks set stage='queued',progress=0,detail=$2,error=null,
             updated_at=clock_timestamp() where id=$1::uuid",
        )
        .bind(&claim.snapshot.track_id)
        .bind(detail)
        .execute(&mut *tx)
        .await?;
        if old != "queued" {
            event(&mut tx, &claim.snapshot.track_id, "queued", detail).await?;
        }
    } else if failure.kind == FailureKind::Retry && claim.attempt < max_attempts {
        let wait = 30_i64 * (1_i64 << (claim.attempt.saturating_sub(1).min(4) as u32));
        sqlx::query(
            "update acquisition_jobs set state='queued',lease_token=null,lease_expires_at=null,
             next_attempt_at=clock_timestamp()+$2::bigint*interval '1 second',updated_at=clock_timestamp()
             where track_id=$1::uuid",
        ).bind(&claim.snapshot.track_id).bind(wait).execute(&mut *tx).await?;
        sqlx::query(
            "update tracks set stage='queued',progress=0,detail=$2,error=null,updated_at=clock_timestamp()
             where id=$1::uuid",
        ).bind(&claim.snapshot.track_id).bind(format!("Retrying: {}", failure.message)).execute(&mut *tx).await?;
        if old != "queued" {
            event(&mut tx, &claim.snapshot.track_id, "queued", &failure.message).await?;
        }
    } else if let Some(original) = original {
        sqlx::query(
            "update acquisition_jobs set state='failed',lease_token=null,lease_expires_at=null,
             updated_at=clock_timestamp() where track_id=$1::uuid",
        )
        .bind(&claim.snapshot.track_id)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "update tracks set stage='ready',file_path=$2,bytes=$3,codec=$4,duration_sec=$5,source=null,
             worker_id=null,progress=1,error=null,detail=$6,ready_at=coalesce(ready_at,clock_timestamp()),
             updated_at=clock_timestamp() where id=$1::uuid",
        ).bind(&claim.snapshot.track_id).bind(&original.path).bind(original.bytes).bind(&original.codec)
            .bind(original.duration).bind(format!("Existing library kept: {}", failure.message))
            .execute(&mut *tx).await?;
        if old != "ready" {
            event(
                &mut tx,
                &claim.snapshot.track_id,
                "ready",
                "Existing library kept",
            )
            .await?;
        }
    } else {
        let hours = (failure.kind == FailureKind::Retry)
            .then(|| later(claim.attempt - max_attempts))
            .flatten();
        sqlx::query(
            "update acquisition_jobs set state='failed',lease_token=null,lease_expires_at=null,
             retry_at=clock_timestamp()+$2::bigint*interval '1 hour',
             updated_at=clock_timestamp() where track_id=$1::uuid",
        )
        .bind(&claim.snapshot.track_id)
        .bind(hours)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "update tracks set stage='failed',progress=0,detail=$3,error=$2,
             updated_at=clock_timestamp() where id=$1::uuid",
        )
        .bind(&claim.snapshot.track_id)
        .bind(failure.message.as_ref())
        .bind(if hours.is_some() {
            "Mint will try this song again later."
        } else {
            "Acquisition needs review"
        })
        .execute(&mut *tx)
        .await?;
        if old != "failed" {
            event(&mut tx, &claim.snapshot.track_id, "failed", &failure.message).await?;
        }
    }
    tx.commit().await?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::later;

    #[test]
    fn later_tries_last_about_a_week() {
        let waits: Vec<i64> = (0..).map_while(later).collect();
        assert_eq!(waits[..3], [1, 6, 24]);
        assert_eq!(waits.iter().sum::<i64>(), 151);
    }
}
