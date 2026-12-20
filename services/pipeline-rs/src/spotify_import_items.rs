//! Fenced processing for confirmed Spotify import items.

use anyhow::{anyhow, Result};
use serde_json::Value;
use sqlx::{PgPool, Postgres, Row, Transaction};

use crate::acquisition::import_match;
use crate::acquisition::import_resolution::{
    admit_import_in, ImportAdmission, ImportMetadata, ImportResolution, Sources, VerifiedImport,
};
use crate::spotify_album::{
    admit_album_in, resolve_album, AlbumAdmission, AlbumMetadata, AlbumResolution,
    AlbumTrackMetadata, VerifiedAlbum,
};

struct Claim {
    id: String,
    lease: String,
    owner: String,
    kind: String,
    metadata: ImportMetadata,
    uploaded: Option<String>,
    video: Option<String>,
    album_tracks: Option<Value>,
    /// From a listening history.
    played: bool,
    /// One of its most played songs, worth downloading and keeping in the library.
    favourite: bool,
}

/// For a row of `spotify_import_items`: among the 200 most played songs of a history, and heard more than in passing.
const FAVOURITE: &str = "position<200 and coalesce(jsonb_array_length(plays)>=3,false)";

fn metadata(row: &sqlx::postgres::PgRow) -> Result<ImportMetadata> {
    let artists: Value = row.try_get("artists")?;
    Ok(ImportMetadata {
        title: row.try_get("title")?,
        artists: serde_json::from_value(artists)?,
        album: row.try_get("album")?,
        duration_ms: row.try_get("duration_ms")?,
        isrc: row.try_get("isrc")?,
    })
}

async fn claim(pool: &PgPool) -> Result<Option<Claim>> {
    // Old plays go last: they may belong to songs the same person is bringing over as well.
    let row = sqlx::query(&format!(
        "update spotify_import_items set claimed_until=clock_timestamp()+interval '3 minutes'
         where id=(select i.id from spotify_import_items i
           join spotify_imports p on p.id=i.import_id
           join spotify_import_sources s on s.id=i.source_id and s.import_id=p.id
           join users u on u.id=p.user_id
           where p.status='running' and p.confirmed_at is not null and s.selected and s.state='fetched' and u.status='active'
             and i.status='pending' and i.next_attempt_at<=clock_timestamp()
             and (i.claimed_until is null or i.claimed_until<clock_timestamp())
           order by s.kind='plays',i.next_attempt_at,i.position,i.id limit 1 for update of i skip locked)
         returning id::text,claimed_until::text as lease,
           (select p.user_id::text from spotify_imports p where p.id=spotify_import_items.import_id) as owner,
           kind,title,artists,album,duration_ms,isrc,
           user_track_id::text as uploaded,user_youtube_video_id as video,album_tracks,{FAVOURITE} as favourite,
           (select s.kind='plays' from spotify_import_sources s where s.id=spotify_import_items.source_id) as played",
    )).fetch_optional(pool).await?;
    row.map(|row| {
        Ok(Claim {
            id: row.try_get("id")?,
            lease: row.try_get("lease")?,
            owner: row.try_get("owner")?,
            kind: row.try_get("kind")?,
            metadata: metadata(&row)?,
            uploaded: row.try_get("uploaded")?,
            video: row.try_get("video")?,
            album_tracks: row.try_get("album_tracks")?,
            played: row.try_get("played")?,
            favourite: row.try_get("favourite")?,
        })
    })
    .transpose()
}

enum Local {
    Matched(String),
    Missing,
}

fn local_score(row: &sqlx::postgres::PgRow, item: &ImportMetadata) -> Result<Option<f64>> {
    let title: String = row.try_get("title")?;
    let artist: String = row.try_get("artist")?;
    let album: Option<String> = row.try_get("album")?;
    let duration: Option<i32> = row.try_get("duration_sec")?;
    Ok(import_match::score(
        &import_match::Wanted {
            title: &item.title,
            artists: &item.artists,
            album: item.album.as_deref(),
            duration_ms: item.duration_ms,
        },
        &import_match::Offered {
            title: &title,
            artist: &artist,
            album: album.as_deref(),
            seconds: duration.map(i64::from),
            official_audio: true,
        },
    ))
}

fn matches_local(row: &sqlx::postgres::PgRow, item: &ImportMetadata) -> Result<bool> {
    Ok(local_score(row, item)?.is_some())
}

fn local_access_allowed(source: Option<&str>, owned: bool) -> bool {
    source != Some("upload") || owned
}

/// `coming`: a song still being downloaded is good enough.
async fn local(pool: &PgPool, item: &ImportMetadata, owner: &str, coming: bool) -> Result<Local> {
    let core = import_match::core_title(&item.title);
    let Some(word) = core.split(' ').max_by_key(|w| w.len()).filter(|w| w.len() >= 2) else {
        return Ok(Local::Missing);
    };
    let rows = sqlx::query(
        "select id::text,title,artist,album,duration_sec from tracks
         where title ilike '%' || $1 || '%' and (($3 and stage<>'failed')
           or (stage='ready' and (file_path is not null or existing_file_path is not null)))
         and (source is distinct from 'upload' or exists
           (select 1 from user_tracks ut where ut.track_id=tracks.id and ut.user_id=$2::uuid))
         and not (explicit is true and (select clean_only from users where id=$2::uuid))
         order by explicit is false
         limit 300",
    )
    .bind(word.replace(['%', '_', '\\'], ""))
    .bind(owner)
    .bind(coming)
    .fetch_all(pool)
    .await?;
    let mut best: Option<(f64, String)> = None;
    for row in rows {
        if let Some(score) = local_score(&row, item)? {
            if best.as_ref().is_none_or(|(top, _)| score > *top) {
                best = Some((score, row.try_get::<String, _>("id")?));
            }
        }
    }
    Ok(best.map_or(Local::Missing, |(_, id)| Local::Matched(id)))
}

/// Puts an imported song where it belongs: the member's library, and their likes, the playlist or their history.
pub async fn attach(
    tx: &mut Transaction<'_, Postgres>,
    user: &str,
    source_kind: &str,
    collection: Option<&str>,
    track: &str,
    origin: &str,
    item: &str,
) -> Result<()> {
    if source_kind == "plays" {
        return add_plays(tx, user, track, origin, item).await;
    }
    sqlx::query("insert into user_tracks(user_id,track_id,origin) values($1::uuid,$2::uuid,$3) on conflict do nothing")
        .bind(user).bind(track).bind(origin).execute(&mut **tx).await?;
    match (source_kind, collection) {
        ("liked", _) => {
            // Spotify lists likes newest first: position 0 is the newest, and all of them sort above older likes.
            sqlx::query("insert into music_likes(user_id,track_id,created_at)
                 select $1::uuid,$2::uuid,p.created_at+(20000-least(i.position,20000))*interval '1 millisecond'
                 from spotify_import_items i join spotify_imports p on p.id=i.import_id where i.id=$3::uuid
                 on conflict do nothing")
                .bind(user).bind(track).bind(item).execute(&mut **tx).await?;
        }
        ("playlist", Some(collection)) => {
            sqlx::query("select pg_advisory_xact_lock(hashtextextended($1,784))")
                .bind(format!("collection:{collection}"))
                .execute(&mut **tx)
                .await?;
            let owned: Option<i32> = sqlx::query_scalar(
                "select 1 from music_collections where id=$1::uuid and owner_id=$2::uuid for update",
            ).bind(collection).bind(user).fetch_optional(&mut **tx).await?;
            if owned.is_none() {
                return Err(anyhow!("Import playlist is no longer available"));
            }
            sqlx::query(
                "insert into music_entries(collection_id,track_id,position)
                 select $1::uuid,$2::uuid,coalesce(max(position)+1,0) from music_entries
                 where collection_id=$1::uuid
                 having not exists(select 1 from music_entries where collection_id=$1::uuid and track_id=$2::uuid)",
            ).bind(collection).bind(track).execute(&mut **tx).await?;
            sqlx::query("update music_collections set updated_at=now() where id=$1::uuid")
                .bind(collection)
                .execute(&mut **tx)
                .await?;
        }
        _ => return Err(anyhow!("Invalid Spotify import source")),
    }
    Ok(())
}

/// Adds what was heard elsewhere to the member's history. The same play always gets the same ID, so
/// bringing a file over again adds nothing twice.
async fn add_plays(
    tx: &mut Transaction<'_, Postgres>,
    user: &str,
    track: &str,
    origin: &str,
    item: &str,
) -> Result<()> {
    sqlx::query(&format!(
        "insert into user_tracks(user_id,track_id,origin)
         select $1::uuid,$2::uuid,$3 from spotify_import_items where id=$4::uuid and {FAVOURITE} on conflict do nothing"
    ))
    .bind(user).bind(track).bind(origin).bind(item).execute(&mut **tx).await?;
    sqlx::query(
        "insert into music_history(id,user_id,track_id,listened_ms,completed,created_at)
         select md5($1||':'||(play->>0)||':'||lower(i.title)||':'||lower(i.artists::text))::uuid,$1::uuid,t.id,
           least((play->>1)::int,length.seconds)*1000,(play->>1)::int>=length.seconds*0.8,to_timestamp((play->>0)::bigint*60)
         from spotify_import_items i join tracks t on t.id=$2::uuid
         cross join lateral (select coalesce(nullif(coalesce(t.duration_sec,t.existing_duration_sec),0),86400) as seconds) length
         cross join lateral jsonb_array_elements(i.plays) play
         where i.id=$3::uuid on conflict do nothing",
    )
    .bind(user).bind(track).bind(item).execute(&mut **tx).await?;
    sqlx::query("update spotify_import_items set plays=null where id=$1::uuid")
        .bind(item)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

const NO_SOURCE: &str = "No plugin on this server can supply songs.";

enum Resolved {
    Track(String, &'static str),
    Source(Box<VerifiedImport>),
    Album(VerifiedAlbum),
    AlbumImported,
    Review(&'static str),
    Pending,
    Outage,
    /// A song that was only played now and then and isn't in Mint.
    Skipped,
}

fn album_metadata(item: &Claim) -> Option<AlbumMetadata> {
    let tracks = match &item.album_tracks {
        None => None,
        Some(value) => {
            let tracks = value
                .as_array()?
                .iter()
                .map(|track| {
                    Some(AlbumTrackMetadata {
                        title: track.get("title")?.as_str()?.to_owned(),
                        artists: serde_json::from_value(track.get("artists")?.clone()).ok()?,
                        duration_ms: i32::try_from(track.get("durationMs")?.as_i64()?).ok()?,
                    })
                })
                .collect::<Option<Vec<_>>>()?;
            Some(tracks)
        }
    };
    Some(AlbumMetadata {
        title: item.metadata.title.clone(),
        artists: item.metadata.artists.clone(),
        tracks,
    })
}

async fn resolve(
    pool: &PgPool,
    item: &Claim,
    sources: Sources<'_>,
) -> Result<Resolved> {
    let clean: bool = sqlx::query_scalar("select clean_only from users where id=$1::uuid")
        .bind(&item.owner)
        .fetch_optional(pool)
        .await?
        .unwrap_or_default();
    if item.kind == "album" {
        if item.album_tracks.is_none() {
            return Ok(Resolved::Review(
                "The Spotify album tracklist is missing. Start the import again.",
            ));
        }
        let Some(album) = album_metadata(item) else {
            return Ok(Resolved::Review(
                "The album tracklist needs review before import.",
            ));
        };
        if !sources.any().await {
            return Ok(Resolved::Review(NO_SOURCE));
        }
        return Ok(match resolve_album(sources, &album, clean).await {
            AlbumResolution::Resolved(album) => Resolved::Album(album),
            AlbumResolution::Pending => Resolved::Pending,
            AlbumResolution::Review => Resolved::Review(
                "The album or one or more tracks could not be verified; no tracks were imported.",
            ),
            AlbumResolution::ProviderUnavailable => Resolved::Outage,
        });
    }
    if item.kind != "song" {
        return Ok(Resolved::Review(
            "This item needs review before it can be imported.",
        ));
    }
    if let Some(track) = &item.uploaded {
        return Ok(Resolved::Track(track.clone(), "upload"));
    }
    match local(pool, &item.metadata, &item.owner, item.played).await? {
        Local::Matched(track) => return Ok(Resolved::Track(track, "request")),
        Local::Missing => {}
    }
    if item.played && !item.favourite {
        return Ok(Resolved::Skipped);
    }
    // Only the catalog has the video that somebody chose by its link.
    let sources = Sources {
        plugins: sources.plugins.filter(|_| item.video.is_none()),
        ..sources
    };
    if !sources.any().await {
        return Ok(if item.played { Resolved::Skipped } else { Resolved::Review(NO_SOURCE) });
    }
    Ok(match sources.resolve(&item.metadata, clean).await {
        ImportResolution::Resolved(source)
            if item
                .video
                .as_deref()
                .is_none_or(|video| source.matches_video_id(video)) =>
        {
            Resolved::Source(source)
        }
        ImportResolution::Resolved(_) => Resolved::Review(
            "The selected source could not be verified; no substitute was selected.",
        ),
        ImportResolution::Review => Resolved::Review(
            "Mint couldn’t find this song.",
        ),
        ImportResolution::Pending => Resolved::Pending,
        ImportResolution::ProviderUnavailable => Resolved::Outage,
    })
}

async fn process(
    pool: &PgPool,
    claim: Claim,
    sources: Sources<'_>,
) -> Result<()> {
    let result = resolve(pool, &claim, sources).await?;
    let mut tx = pool.begin().await?;
    let row = sqlx::query(
        "select p.user_id::text as owner,s.kind as source_kind,s.collection_id::text as collection,
           i.kind,i.title,i.artists,i.album,i.duration_ms,i.isrc,i.user_track_id::text as uploaded,
           i.user_youtube_video_id as video,i.album_tracks
         from spotify_import_items i join spotify_imports p on p.id=i.import_id
         join spotify_import_sources s on s.id=i.source_id and s.import_id=p.id
         join users u on u.id=p.user_id
         where i.id=$1::uuid and i.status='pending' and i.claimed_until=$2::timestamptz
           and i.claimed_until>clock_timestamp() and p.status='running' and p.confirmed_at is not null
           and s.selected and s.state='fetched' and u.status='active'
         for update of p,s,i,u",
    ).bind(&claim.id).bind(&claim.lease).fetch_optional(&mut *tx).await?;
    let Some(row) = row else {
        tx.rollback().await?;
        return Ok(());
    };
    if metadata(&row)? != claim.metadata
        || row.try_get::<String, _>("owner")? != claim.owner
        || row.try_get::<String, _>("kind")? != claim.kind
        || row.try_get::<Option<String>, _>("uploaded")? != claim.uploaded
        || row.try_get::<Option<String>, _>("video")? != claim.video
        || row.try_get::<Option<Value>, _>("album_tracks")? != claim.album_tracks
    {
        tx.rollback().await?;
        return Ok(());
    }
    let owner: String = row.try_get("owner")?;
    let kind: String = row.try_get("source_kind")?;
    let collection: Option<String> = row.try_get("collection")?;
    let destination_available = if kind == "playlist" {
        if let Some(id) = &collection {
            sqlx::query("select pg_advisory_xact_lock(hashtextextended($1,784))")
                .bind(format!("collection:{id}"))
                .execute(&mut *tx)
                .await?;
            sqlx::query_scalar::<_, i32>(
                "select 1 from music_collections where id=$1::uuid and owner_id=$2::uuid for update",
            )
            .bind(id)
            .bind(&owner)
            .fetch_optional(&mut *tx)
            .await?
            .is_some()
        } else {
            false
        }
    } else {
        true
    };
    let outcome = if !destination_available {
        Resolved::Review("The import playlist is no longer available.")
    } else {
        match result {
            Resolved::Track(track, origin) => {
                let candidate = sqlx::query(
                "select title,artist,album,duration_sec,source::text as source from tracks where id=$1::uuid and
                   (($2='upload' and source='upload' and stage='ready' and file_path is not null)
                    or ($2='request' and (stage='ready' and (file_path is not null or existing_file_path is not null) or ($3 and stage<>'failed')))) for update",
            ).bind(&track).bind(origin).bind(claim.played).fetch_optional(&mut *tx).await?;
                let valid = match candidate {
                    Some(row) if origin == "request" => {
                        let source: Option<String> = row.try_get("source")?;
                        let owned = if source.as_deref() == Some("upload") {
                            sqlx::query_scalar::<_, i32>(
                                "select 1 from user_tracks where user_id=$1::uuid and track_id=$2::uuid for key share",
                            )
                            .bind(&owner)
                            .bind(&track)
                            .fetch_optional(&mut *tx)
                            .await?
                            .is_some()
                        } else {
                            false
                        };
                        local_access_allowed(source.as_deref(), owned)
                            && matches_local(&row, &claim.metadata)?
                    }
                    Some(_) => true,
                    None => false,
                };
                if !valid {
                    Resolved::Review("The selected recording is no longer available.")
                } else {
                    attach(
                        &mut tx,
                        &owner,
                        &kind,
                        collection.as_deref(),
                        &track,
                        origin,
                        &claim.id,
                    )
                    .await?;
                    Resolved::Track(track, origin)
                }
            }
            Resolved::Source(source) => {
                if !source.matches(&claim.metadata) {
                    return Err(anyhow!("Spotify import metadata changed"));
                }
                match admit_import_in(&mut tx, &owner, &source).await? {
                    ImportAdmission::Admitted { track_id } => {
                        attach(
                            &mut tx,
                            &owner,
                            &kind,
                            collection.as_deref(),
                            &track_id,
                            "request",
                            &claim.id,
                        )
                        .await?;
                        Resolved::Track(track_id, "request")
                    }
                    ImportAdmission::Review | ImportAdmission::Unauthorized => {
                        Resolved::Review("The selected recording needs review before import.")
                    }
                }
            }
            Resolved::Album(album) => {
                let Some(metadata) = album_metadata(&claim) else {
                    return Err(anyhow!("Invalid Spotify album evidence"));
                };
                if !album.matches(&metadata) {
                    return Err(anyhow!("Spotify album metadata changed"));
                }
                match admit_album_in(&mut tx, &owner, &album).await? {
                AlbumAdmission::Admitted => Resolved::AlbumImported,
                AlbumAdmission::Review | AlbumAdmission::Unauthorized =>
                    Resolved::Review("The album or one or more tracks could not be verified; no tracks were imported."),
            }
            }
            other => other,
        }
    };
    match outcome {
        Resolved::Track(track, _) => {
            sqlx::query("update spotify_import_items set status='imported',track_id=$2::uuid,reason=null,claimed_until=null,first_attempt_at=coalesce(first_attempt_at,now()),updated_at=now() where id=$1::uuid")
                .bind(&claim.id).bind(track).execute(&mut *tx).await?;
        }
        Resolved::AlbumImported => {
            sqlx::query("update spotify_import_items set status='imported',track_id=null,reason=null,claimed_until=null,first_attempt_at=coalesce(first_attempt_at,now()),updated_at=now() where id=$1::uuid")
                .bind(&claim.id).execute(&mut *tx).await?;
        }
        Resolved::Skipped => {
            sqlx::query("delete from spotify_import_items where id=$1::uuid")
                .bind(&claim.id).execute(&mut *tx).await?;
        }
        Resolved::Review(reason) => {
            sqlx::query("update spotify_import_items set status='failed',reason=$2,claimed_until=null,first_attempt_at=coalesce(first_attempt_at,now()),updated_at=now() where id=$1::uuid")
                .bind(&claim.id).bind(reason).execute(&mut *tx).await?;
        }
        Resolved::Outage => {
            sqlx::query(
                "update spotify_import_items set
                   status=case when coalesce(first_attempt_at,now())<=now()-interval '24 hours' then 'failed' else 'pending' end,
                   reason=case when coalesce(first_attempt_at,now())<=now()-interval '24 hours'
                     then 'The music catalog is unavailable. Gave up after 24 hours.' else 'The music catalog is unavailable.' end,
                   first_attempt_at=coalesce(first_attempt_at,now()),next_attempt_at=now()+interval '5 minutes',
                   claimed_until=null,updated_at=now() where id=$1::uuid",
            ).bind(&claim.id).execute(&mut *tx).await?;
        }
        Resolved::Pending => {
            sqlx::query(
                "update spotify_import_items set attempts=attempts+1,
                   status=case when attempts+1>=6 or coalesce(first_attempt_at,now())<=now()-interval '24 hours' then 'failed' else 'pending' end,
                   reason=case when coalesce(first_attempt_at,now())<=now()-interval '24 hours' then 'The catalog has not found this item yet. Gave up after 24 hours.'
                     when attempts+1>=6 then 'The catalog has not found this item yet. Gave up after 6 attempts.'
                     else 'The catalog has not found this item yet.' end,
                   first_attempt_at=coalesce(first_attempt_at,now()),
                   next_attempt_at=now()+case least(attempts,4) when 0 then interval '1 minute' when 1 then interval '5 minutes'
                     when 2 then interval '30 minutes' when 3 then interval '2 hours' else interval '6 hours' end,
                   claimed_until=null,updated_at=now() where id=$1::uuid",
            ).bind(&claim.id).execute(&mut *tx).await?;
        }
        Resolved::Source(_) | Resolved::Album(_) => unreachable!(),
    }
    tx.commit().await?;
    Ok(())
}

/// Process at most ten due items and settle only fully terminal imports.
pub async fn tick(
    pool: &PgPool,
    sources: Sources<'_>,
    stop: &tokio::sync::watch::Receiver<bool>,
) -> Result<()> {
    for _ in 0..10 {
        if *stop.borrow() {
            return Ok(());
        }
        let Some(item) = claim(pool).await? else {
            break;
        };
        process(pool, item, sources).await?;
        if let Some(plugins) = sources.plugins {
            plugins.fetch();
        }
    }
    if !*stop.borrow() {
        sqlx::query("with completed as (
          select p.id from spotify_imports p join users u on u.id=p.user_id
          where p.status='running' and u.status='active'
            and not exists(select 1 from spotify_import_sources s where s.import_id=p.id and s.state='pending')
            and not exists(select 1 from spotify_import_items i where i.import_id=p.id and i.status='pending')
          for update of p,u skip locked
        ) update spotify_imports p set status='done',access_token_enc=null,updated_at=now()
          from completed where p.id=completed.id")
            .execute(pool).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn local_uploads_require_import_owner() {
        assert!(local_access_allowed(Some("upload"), true));
        assert!(!local_access_allowed(Some("upload"), false));
        assert!(local_access_allowed(Some("cobalt"), false));
        assert!(local_access_allowed(None, false));
    }

    #[test]
    fn album_snapshot_requires_well_formed_ordered_tracks() {
        let mut item = Claim {
            id: String::new(),
            lease: String::new(),
            owner: String::new(),
            kind: "album".into(),
            metadata: ImportMetadata {
                title: "Album".into(),
                artists: vec!["Artist".into()],
                album: None,
                duration_ms: None,
                isrc: None,
            },
            uploaded: None,
            video: None,
            album_tracks: Some(json!([{"title":"One","artists":["Artist"],"durationMs":123000}])),
            played: false,
            favourite: false,
        };
        let album = album_metadata(&item).unwrap();
        let tracks = album.tracks.unwrap();
        assert_eq!(tracks[0].title, "One");
        assert_eq!(tracks[0].duration_ms, 123000);
        item.album_tracks = Some(json!([{"title":"One","artists":["Artist"],"durationMs":"bad"}]));
        assert!(album_metadata(&item).is_none());
    }
}
