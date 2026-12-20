//! Gives songs the cover of their album. Songs brought over from elsewhere used to arrive without one, or
//! with the name and cover of a compilation the same recording is on; those are put right one by one.

use std::time::Duration;

use anyhow::Result;
use sqlx::{PgPool, Row};
use tokio::{sync::watch, time::sleep};

use super::{
    database, import_match,
    import_resolution::{self, ImportMetadata},
    stopped, PinnedSong, Worker,
};

/// Between two questions to the catalog.
const PAUSE: Duration = Duration::from_secs(2);
/// When there is nothing to do, or the catalog doesn't answer.
const IDLE: Duration = Duration::from_secs(10 * 60);

#[derive(Debug, PartialEq, Eq)]
pub enum Looked {
    Nothing,
    /// Settled without asking.
    Known,
    Asked,
    Unavailable,
}

impl Worker {
    pub(super) async fn covers(&self, pool: &PgPool, mut stop: watch::Receiver<bool>) {
        if self.catalog.is_none() {
            return;
        }
        loop {
            let pause = match self.cover_one(pool).await {
                Ok(Looked::Known) => Duration::ZERO,
                Ok(Looked::Asked) => PAUSE,
                Ok(Looked::Nothing | Looked::Unavailable) => IDLE,
                Err(error) => {
                    eprintln!("A cover could not be looked up: {error}");
                    IDLE
                }
            };
            tokio::select! {
                _ = stopped(&mut stop) => return,
                _ = sleep(pause) => {}
            }
        }
    }

    /// Looks at one song whose cover nobody has checked yet.
    pub async fn cover_one(&self, pool: &PgPool) -> Result<Looked> {
        let Some(origin) = &self.catalog else {
            return Ok(Looked::Nothing);
        };
        let row = database(async {
            Ok(sqlx::query(
                "select t.id::text as id,coalesce(t.artwork_url,'')<>'' as covered,cardinality(t.blocked_video_ids)>0 as moved,
                   j.source_snapshot,w.title,w.artists,w.album,w.duration_ms
                 from tracks t join acquisition_jobs j on j.track_id=t.id
                 left join lateral (select i.title,i.artists,i.album,i.duration_ms from spotify_import_items i
                   join spotify_imports p on p.id=i.import_id and p.created_at<=t.created_at
                   where i.track_id=t.id and i.kind='song' and coalesce(i.album,'')<>''
                   order by (lower(i.album)=lower(t.album)) desc nulls last,i.id limit 1) w on true
                 where t.cover_checked_at is null and t.source='cobalt' and t.stage in ('ready','analyzing')
                   and j.source_snapshot is not null
                 order by t.created_at desc,t.id limit 1",
            )
            .fetch_optional(pool)
            .await?)
        })
        .await?;
        let Some(row) = row else {
            return Ok(Looked::Nothing);
        };
        let (id, covered, moved): (String, bool, bool) = (row.try_get("id")?, row.try_get("covered")?, row.try_get("moved")?);
        let Some(source) = PinnedSong::from_snapshot(&row.try_get("source_snapshot")?) else {
            checked(pool, &id).await?;
            return Ok(Looked::Known);
        };
        let wanted = match row.try_get::<Option<String>, _>("title")? {
            // Somebody may have picked that other version since.
            Some(title) if !(covered && moved) => Some(ImportMetadata {
                title,
                artists: serde_json::from_value(row.try_get("artists")?).unwrap_or_default(),
                album: row.try_get("album")?,
                duration_ms: row.try_get("duration_ms")?,
                isrc: None,
            }),
            _ => None,
        }
        .filter(|wanted| {
            !wanted.artists.is_empty() && !import_match::same_album(wanted.album.as_deref(), source.album.as_deref())
        });
        if covered && wanted.is_none() {
            checked(pool, &id).await?;
            return Ok(Looked::Known);
        }
        let Ok(found) = import_resolution::cover(origin, &source, wanted.as_ref()).await else {
            return Ok(Looked::Unavailable);
        };
        let Some(found) = found else {
            checked(pool, &id).await?;
            return Ok(Looked::Asked);
        };
        let other_album = found.album != source.album;
        database(async {
            let mut tx = pool.begin().await?;
            // The album is part of what says where the audio came from, so both change together or not at all.
            let kept: Option<String> = sqlx::query_scalar(
                "select t.youtube_video_id from tracks t join acquisition_jobs j on j.track_id=t.id
                 where t.id=$1::uuid and t.stage in ('ready','analyzing') and j.source_snapshot=$2 for update of t,j",
            )
            .bind(&id)
            .bind(source.snapshot())
            .fetch_optional(&mut *tx)
            .await?;
            if kept.is_none() {
                return Ok(());
            }
            sqlx::query(
                "update tracks set cover_checked_at=now(),updated_at=clock_timestamp(),
                   artwork_url=case when $3 or coalesce(artwork_url,'')='' then $2 else artwork_url end,
                   album=case when $3 then $4 else album end where id=$1::uuid",
            )
            .bind(&id)
            .bind(&found.artwork)
            .bind(other_album)
            .bind(&found.album)
            .execute(&mut *tx)
            .await?;
            if other_album {
                let corrected = PinnedSong { album: found.album.clone(), ..source.clone() };
                sqlx::query("update acquisition_jobs set source_snapshot=$2 where track_id=$1::uuid")
                    .bind(&id)
                    .bind(corrected.snapshot())
                    .execute(&mut *tx)
                    .await?;
            }
            // The rest of the album need not ask again.
            sqlx::query(
                "update tracks set artwork_url=$1 where coalesce(artwork_url,'')='' and source='cobalt'
                   and cover_checked_at is null and album=$2 and artist=$3",
            )
            .bind(&found.artwork)
            .bind(&found.album)
            .bind(&source.artist)
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
            Ok(())
        })
        .await?;
        Ok(Looked::Asked)
    }
}

async fn checked(pool: &PgPool, id: &str) -> Result<()> {
    database(async {
        sqlx::query("update tracks set cover_checked_at=now() where id=$1::uuid").bind(id).execute(pool).await?;
        Ok(())
    })
    .await
}
