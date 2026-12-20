//! Reads what people bring over from another service, through the plugin that knows that service. The supervisor must
//! not start this separately from an item processor: a confirmed import remains running until it settles.

use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
use base64::{
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
    Engine,
};
use futures_util::future::BoxFuture;
use mint_plugin::import::{Kind, List, Part, Song, Why};
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM};
use serde_json::{json, Value};
use sqlx::{PgPool, Postgres, QueryBuilder, Row};
use tokio::sync::watch;

/// The services whose plugins are here. The API knows those and mintd introduces the two.
pub trait Services: Send + Sync {
    /// Part of what somebody has in their library there.
    fn lists<'a>(&'a self, service: &'a str, token: &'a str, after: Option<&'a str>) -> BoxFuture<'a, Result<Part<List>, Refused>>;

    /// Part of the songs of one thing they chose.
    fn songs<'a>(&'a self, service: &'a str, token: &'a str, kind: Kind, id: &'a str, after: Option<&'a str>) -> BoxFuture<'a, Result<Part<Song>, Refused>>;
}

/// Why a service gave nothing, in words for the person who imports.
#[derive(Clone, Debug, PartialEq)]
pub struct Refused {
    pub why: Why,
    pub message: String,
}

impl Refused {
    fn unreadable() -> Self {
        Self { why: Why::Unavailable, message: UNREAD.into() }
    }

    /// The state of a list that couldn't be read.
    fn state(&self) -> &'static str {
        match self.why {
            Why::RateLimited => "rate_limited",
            Why::Denied | Why::Missing => "unavailable",
            Why::Expired | Why::Unavailable => "failed",
        }
    }
}

const UNREAD: &str = "This could not be read. Start the import again.";
/// What one import may read.
const MAX_PARTS: usize = 1000;
const MAX_TIME: Duration = Duration::from_secs(600);
const MAX_LISTS: usize = 12_000;

/// How many songs one thing can have.
fn most_songs(kind: Kind) -> usize {
    match kind {
        Kind::Liked => 10_000,
        Kind::Playlist => 2_000,
        Kind::Album => 500,
    }
}

/// Validate the shared Node encryption key without exposing its contents.
pub fn validate_encryption_key(key: &str) -> Result<()> {
    let decoded = STANDARD
        .decode(key)
        .map_err(|_| anyhow!("Invalid encryption key"))?;
    if decoded.len() != 32 {
        return Err(anyhow!("Invalid encryption key"));
    }
    Ok(())
}

/// Decrypts the Node `iv.tag.ciphertext` AES-256-GCM envelope.
pub fn decrypt_token(key: &str, payload: &str) -> Result<String> {
    let key = STANDARD
        .decode(key)
        .map_err(|_| anyhow!("Invalid encryption key"))?;
    let parts: Vec<_> = payload.split('.').collect();
    if key.len() != 32 || parts.len() != 3 {
        return Err(anyhow!("Invalid encrypted token"));
    }
    let decode = |part| {
        URL_SAFE_NO_PAD
            .decode(part)
            .map_err(|_| anyhow!("Invalid encrypted token"))
    };
    let iv = decode(parts[0])?;
    let tag = decode(parts[1])?;
    let mut ciphertext = decode(parts[2])?;
    if iv.len() != 12 || tag.len() != 16 || ciphertext.len() > 10_000 {
        return Err(anyhow!("Invalid encrypted token"));
    }
    ciphertext.extend_from_slice(&tag);
    let nonce = Nonce::try_assume_unique_for_key(&iv)
        .map_err(|_| anyhow!("Invalid encrypted token"))?;
    let key = LessSafeKey::new(
        UnboundKey::new(&AES_256_GCM, &key).map_err(|_| anyhow!("Invalid encryption key"))?,
    );
    let plain = key
        .open_in_place(nonce, Aad::empty(), &mut ciphertext)
        .map_err(|_| anyhow!("Invalid encrypted token"))?;
    String::from_utf8(plain.to_vec()).map_err(|_| anyhow!("Invalid encrypted token"))
}

/// Counts what one import has asked for, and stops when the import is no longer this reader's.
struct Reader<'a> {
    pool: &'a PgPool,
    claim: &'a ReaderClaim,
    status: &'static str,
    services: &'a dyn Services,
    service: String,
    token: String,
    started: Instant,
    parts: usize,
}

/// Why reading ended early.
enum Stop {
    /// Somebody else has this import now, or it was cancelled.
    Lost,
    Refused(Refused),
}

impl Reader<'_> {
    async fn may_ask(&mut self) -> Result<(), Stop> {
        if !heartbeat(self.pool, self.claim, self.status).await.unwrap_or(false) {
            return Err(Stop::Lost);
        }
        self.parts += 1;
        if self.parts > MAX_PARTS || self.started.elapsed() > MAX_TIME {
            return Err(Stop::Refused(Refused::unreadable()));
        }
        Ok(())
    }

    /// Everything of one thing somebody chose, in order.
    async fn songs(&mut self, kind: Kind, id: &str) -> Result<Vec<Song>, Stop> {
        let (mut songs, mut after) = (Vec::new(), None::<String>);
        loop {
            self.may_ask().await?;
            let part = self.services.songs(&self.service, &self.token, kind, id, after.as_deref()).await.map_err(Stop::Refused)?;
            songs.extend(part.entries);
            if songs.len() > most_songs(kind) || (part.next.is_some() && part.next == after) {
                return Err(Stop::Refused(Refused::unreadable()));
            }
            after = part.next;
            if after.is_none() {
                return Ok(songs);
            }
        }
    }
}

pub(crate) enum Fetched {
    Songs(Vec<Song>),
    Album(Vec<Value>),
}

/// The songs of an album, if all of them are there with what it takes to recognize the album.
fn album_tracks(songs: Vec<Song>) -> Option<Vec<Value>> {
    let track = |song: Song| {
        let duration = song.duration_ms.filter(|_| song.unavailable.is_none() && !song.artists.is_empty())?;
        Some(json!({ "title": song.title, "artists": song.artists, "durationMs": duration }))
    };
    songs.into_iter().map(track).collect::<Option<Vec<_>>>().filter(|tracks| !tracks.is_empty())
}

/// Atomically claims one reader job. A crashed reader can be reclaimed
/// after 15 minutes.
#[derive(Clone)]
pub struct ReaderClaim {
    pub(crate) id: String,
    pub(crate) version: String,
}

pub async fn claim_scan(pool: &PgPool) -> Result<Option<ReaderClaim>> {
    let row = sqlx::query(
        "update spotify_imports set reader_claimed_until=clock_timestamp()+interval '15 minutes' where id=(
           select p.id from spotify_imports p join users u on u.id=p.user_id
           where p.status='scanning' and u.status='active'
           and (p.reader_claimed_until is null or p.reader_claimed_until<clock_timestamp())
           order by p.created_at limit 1 for update of p,u skip locked) returning id::text,reader_claimed_until::text as version",
    )
    .fetch_optional(pool)
    .await?;
    row.map(|row| {
        Ok(ReaderClaim {
            id: row.try_get("id")?,
            version: row.try_get("version")?,
        })
    })
    .transpose()
}

pub async fn claim_fetch(pool: &PgPool) -> Result<Option<ReaderClaim>> {
    let row = sqlx::query(
        "update spotify_imports set reader_claimed_until=clock_timestamp()+interval '15 minutes' where id=(
           select p.id from spotify_imports p join users u on u.id=p.user_id
           where p.status='running' and p.access_token_enc is not null and u.status='active'
           and (p.reader_claimed_until is null or p.reader_claimed_until<clock_timestamp())
           and exists(select 1 from spotify_import_sources s where s.import_id=p.id and s.selected and s.state='pending')
           order by p.created_at limit 1 for update of p,u skip locked) returning id::text,reader_claimed_until::text as version",
    ).fetch_optional(pool).await?;
    row.map(|row| {
        Ok(ReaderClaim {
            id: row.try_get("id")?,
            version: row.try_get("version")?,
        })
    })
    .transpose()
}

pub async fn expire_choices(pool: &PgPool) -> Result<u64> {
    Ok(sqlx::query(
        "update spotify_imports set status='cancelled',access_token_enc=null,
         error='This choice list expired. Start the import again.',error_kind='expired',updated_at=now()
         where status='ready' and updated_at < now()-interval '50 minutes'",
    ).execute(pool).await?.rows_affected())
}

async fn cancel_inactive(pool: &PgPool) -> Result<()> {
    sqlx::query(
        "with inactive as (
           select p.id from spotify_imports p join users u on u.id=p.user_id
           where u.status<>'active' and p.status in ('authorizing','scanning','ready','running')
           order by p.created_at limit 100 for update of p,u skip locked
         )
         update spotify_imports p set status='cancelled',access_token_enc=null,reader_claimed_until=null,
           error='This account is no longer active.',error_kind=null,updated_at=now()
         from inactive where p.id=inactive.id",
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Run a bounded reader pass. Shutdown is observed between jobs; an in-flight
/// source read is drained. Callers must supervise errors without logging secrets.
pub async fn read_once(
    pool: &PgPool,
    key: &str,
    services: &dyn Services,
    stop: &watch::Receiver<bool>,
) -> Result<()> {
    if *stop.borrow() {
        return Ok(());
    }
    // The states every step below looks for.
    let waiting: bool = sqlx::query_scalar("select exists(select 1 from spotify_imports where status in ('authorizing','scanning','ready','running'))")
        .fetch_one(pool).await?;
    if !waiting {
        return Ok(());
    }
    cancel_inactive(pool).await?;
    for _ in 0..10 {
        if *stop.borrow() {
            return Ok(());
        }
        let Some(id) = claim_scan(pool).await? else {
            break;
        };
        scan(pool, &id, key, services).await?;
    }
    for _ in 0..10 {
        if *stop.borrow() {
            return Ok(());
        }
        let Some(id) = claim_fetch(pool).await? else {
            break;
        };
        fetch_selected(pool, &id, key, services).await?;
    }
    if !*stop.borrow() {
        expire_choices(pool).await?;
    }
    Ok(())
}

pub(crate) async fn encrypted_token(
    pool: &PgPool,
    claim: &ReaderClaim,
    status: &str,
) -> Result<Option<String>> {
    Ok(sqlx::query_scalar(
        "select p.access_token_enc from spotify_imports p join users u on u.id=p.user_id where p.id=$1::uuid and p.status=$2 and p.reader_claimed_until=$3::timestamptz and p.reader_claimed_until>clock_timestamp() and p.access_token_enc is not null and u.status='active'",
    ).bind(&claim.id).bind(status).bind(&claim.version).fetch_optional(pool).await?)
}

pub(crate) async fn heartbeat(pool: &PgPool, claim: &ReaderClaim, status: &str) -> Result<bool> {
    Ok(sqlx::query_scalar("select exists(select 1 from spotify_imports p join users u on u.id=p.user_id where p.id=$1::uuid and p.status=$2 and p.reader_claimed_until=$3::timestamptz and p.reader_claimed_until>clock_timestamp() and u.status='active')")
        .bind(&claim.id).bind(status).bind(&claim.version).fetch_one(pool).await?)
}

pub(crate) async fn insert_source(
    pool: &PgPool,
    claim: &ReaderClaim,
    kind: &str,
    provider: &str,
    title: &str,
    owner: Option<&str>,
    total: i32,
) -> Result<Option<String>> {
    Ok(sqlx::query_scalar(
        "with active as (select p.id from spotify_imports p join users u on u.id=p.user_id where p.id=$1::uuid and p.status='scanning' and p.reader_claimed_until=$7::timestamptz and p.reader_claimed_until>clock_timestamp() and u.status='active' for update of p,u)
         insert into spotify_import_sources(import_id,kind,provider_id,title,owner,total,selected,state)
         select id,$2,$3,$4,$5,$6,false,case when $6>0 then 'ready' else 'empty' end
         from active
         on conflict do nothing returning id::text",
    ).bind(&claim.id).bind(kind).bind(provider).bind(title).bind(owner).bind(total).bind(&claim.version).fetch_optional(pool).await?)
}

async fn fail_scan(pool: &PgPool, claim: &ReaderClaim, refused: &Refused) -> Result<()> {
    eprintln!("An import could not be read: {}", refused.why.word());
    sqlx::query("with active as (select p.id from spotify_imports p join users u on u.id=p.user_id where p.id=$1::uuid and p.status='scanning' and p.reader_claimed_until=$4::timestamptz and p.reader_claimed_until>clock_timestamp() and u.status='active' for update of p,u)
        update spotify_imports p set status='failed',access_token_enc=null,reader_claimed_until=null,error=$2,error_kind=$3,updated_at=now() from active where p.id=active.id")
        .bind(&claim.id).bind(&refused.message).bind(refused.why.word()).bind(&claim.version).execute(pool).await?;
    Ok(())
}

/// Sets up reading for an import this reader has claimed.
async fn reader<'a>(pool: &'a PgPool, claim: &'a ReaderClaim, key: &str, status: &'static str, services: &'a dyn Services) -> Result<Option<Reader<'a>>> {
    let Some(encrypted) = encrypted_token(pool, claim, status).await? else {
        return Ok(None);
    };
    let service = sqlx::query_scalar("select provider from spotify_imports where id=$1::uuid").bind(&claim.id).fetch_one(pool).await?;
    Ok(Some(Reader { pool, claim, status, services, service, token: decrypt_token(key, &encrypted)?, started: Instant::now(), parts: 0 }))
}

/// Read metadata choices for one already-claimed import. What the service says is
/// recorded in the plugin's words; database failures are returned.
pub async fn scan(pool: &PgPool, claim: &ReaderClaim, key: &str, services: &dyn Services) -> Result<()> {
    let Some(mut reader) = reader(pool, claim, key, "scanning", services).await? else {
        return Ok(());
    };
    let (mut after, mut warning, mut seen) = (None::<String>, None, 0);
    loop {
        let part = match reader.may_ask().await {
            Ok(()) => services.lists(&reader.service, &reader.token, after.as_deref()).await.map_err(Stop::Refused),
            Err(stop) => Err(stop),
        };
        let part = match part {
            Ok(part) => part,
            Err(Stop::Lost) => return Ok(()),
            Err(Stop::Refused(refused)) => return fail_scan(pool, claim, &refused).await,
        };
        seen += part.entries.len();
        if seen > MAX_LISTS || (part.next.is_some() && part.next == after) {
            return fail_scan(pool, claim, &Refused::unreadable()).await;
        }
        for list in part.entries {
            if !heartbeat(pool, claim, "scanning").await? {
                return Ok(());
            }
            if list.kind == Kind::Album {
                insert_album(pool, claim, &list).await?;
            } else {
                insert_source(pool, claim, list.kind.word(), &list.id, &list.title, list.owner.as_deref(), list.total).await?;
            }
        }
        warning = part.warning.or(warning);
        after = part.next;
        if after.is_none() {
            break;
        }
    }
    sqlx::query("with active as (select p.id from spotify_imports p join users u on u.id=p.user_id where p.id=$1::uuid and p.status='scanning' and p.reader_claimed_until=$2::timestamptz and p.reader_claimed_until>clock_timestamp() and u.status='active' for update of p,u)
        update spotify_imports p set status='ready',reader_claimed_until=null,error=$3,updated_at=now() from active where p.id=active.id")
        .bind(&claim.id).bind(&claim.version).bind(warning).execute(pool).await?;
    Ok(())
}

/// An album is imported as one item. The source and its item must be committed together so a resumed scan
/// cannot observe an album source without its corresponding item.
async fn insert_album(pool: &PgPool, claim: &ReaderClaim, album: &List) -> Result<()> {
    let owner = album.artists.join(", ");
    let mut tx = pool.begin().await?;
    let source: Option<String> = sqlx::query_scalar(
        "with active as (select p.id from spotify_imports p join users u on u.id=p.user_id where p.id=$1::uuid and p.status='scanning' and p.reader_claimed_until=$5::timestamptz and p.reader_claimed_until>clock_timestamp() and u.status='active' for update of p,u)
         insert into spotify_import_sources(import_id,kind,provider_id,title,owner,total,selected,state)
         select id,'album',$2,$3,$4,$6::int,false,'ready' from active
         on conflict do nothing returning id::text",
    ).bind(&claim.id).bind(&album.id).bind(&album.title).bind(&owner).bind(&claim.version).bind(album.total.max(1)).fetch_optional(&mut *tx).await?;
    let source = if source.is_some() {
        source
    } else {
        sqlx::query_scalar("select s.id::text from spotify_import_sources s join spotify_imports p on p.id=s.import_id join users u on u.id=p.user_id where p.id=$1::uuid and p.status='scanning' and p.reader_claimed_until=$3::timestamptz and p.reader_claimed_until>clock_timestamp() and u.status='active' and s.kind='album' and s.provider_id=$2 for update of p,u")
            .bind(&claim.id).bind(&album.id).bind(&claim.version).fetch_optional(&mut *tx).await?
    };
    if let Some(source) = source {
        sqlx::query("insert into spotify_import_items(import_id,source_id,position,kind,title,artists,album) values($1::uuid,$2::uuid,0,'album',$3,$4,$3) on conflict do nothing")
            .bind(&claim.id).bind(source).bind(&album.title).bind(json!(album.artists)).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Fetch only confirmed sources for an already-claimed import. A fetched
/// source and its complete ordered item snapshot commit atomically.
pub async fn fetch_selected(pool: &PgPool, claim: &ReaderClaim, key: &str, services: &dyn Services) -> Result<()> {
    let Some(mut reader) = reader(pool, claim, key, "running", services).await? else {
        return Ok(());
    };
    let rows: Vec<(String, String, String)> = sqlx::query_as("select id::text,kind,provider_id from spotify_import_sources where import_id=$1::uuid and selected and state='pending' order by title")
        .bind(&claim.id).fetch_all(pool).await?;
    // Once the service wants a pause, or the sign-in has ended, the rest needn't be asked for.
    let mut blocked: Option<Refused> = None;
    for (id, word, provider) in rows {
        let result = match (&blocked, Kind::of(&word)) {
            (Some(refused), _) => Err(refused.clone()),
            (None, None) => Err(Refused::unreadable()),
            (None, Some(kind)) => match reader.songs(kind, &provider).await {
                Err(Stop::Lost) => return Ok(()),
                Err(Stop::Refused(refused)) => Err(refused),
                Ok(songs) if kind == Kind::Album => album_tracks(songs).map(Fetched::Album).ok_or_else(Refused::unreadable),
                Ok(songs) => Ok(Fetched::Songs(songs)),
            },
        };
        if let Err(refused) = &result {
            if matches!(refused.why, Why::RateLimited | Why::Expired) {
                blocked = Some(refused.clone());
            }
        }
        let result = result.map_err(|refused| (refused.state().to_owned(), refused.message));
        match store_source(pool, claim, &id, &word, result).await? {
            Stored::Stop => return Ok(()),
            Stored::Skip | Stored::Done => {}
        }
    }
    finish_fetch(pool, claim).await
}

pub(crate) enum Stored {
    Stop,
    Skip,
    Done,
}

/// Why a song can't be looked for.
fn reason(song: &Song) -> Option<&str> {
    song.unavailable.as_deref().or(song.artists.is_empty().then_some("No artist was given for this song."))
}

/// Commits one fetched source and its ordered items atomically, only while this reader still owns the import.
pub(crate) async fn store_source(
    pool: &PgPool,
    claim: &ReaderClaim,
    id: &str,
    kind: &str,
    result: std::result::Result<Fetched, (String, String)>,
) -> Result<Stored> {
    let import = &claim.id;
    let mut tx = pool.begin().await?;
    let active: Option<i32> = sqlx::query_scalar("select 1 from spotify_imports p join users u on u.id=p.user_id where p.id=$1::uuid and p.status='running' and p.access_token_enc is not null and p.reader_claimed_until=$2::timestamptz and p.reader_claimed_until>clock_timestamp() and u.status='active' for update of p,u")
        .bind(import).bind(&claim.version).fetch_optional(&mut *tx).await?;
    if active.is_none() {
        tx.rollback().await?;
        return Ok(Stored::Stop);
    }
    let pending: Option<i32> = sqlx::query_scalar(
        "select 1 from spotify_import_sources where id=$1::uuid and import_id=$2::uuid and selected and state='pending' for update",
    )
    .bind(id)
    .bind(import)
    .fetch_optional(&mut *tx)
    .await?;
    if pending.is_none() {
        tx.rollback().await?;
        return Ok(Stored::Skip);
    }
    match result {
        Ok(Fetched::Songs(items)) => {
            for (batch, chunk) in items.chunks(500).enumerate() {
                let mut query = QueryBuilder::<Postgres>::new(
                    "insert into spotify_import_items(import_id,source_id,position,kind,title,artists,album,duration_ms,isrc,status,reason) ",
                );
                query.push_values(chunk.iter().enumerate(), |mut values, (offset, item)| {
                    values
                        .push_bind(import)
                        .push_unseparated("::uuid")
                        .push_bind(&id)
                        .push_unseparated("::uuid")
                        .push_bind((batch * 500 + offset) as i32)
                        .push_bind("song")
                        .push_bind(&item.title)
                        .push_bind(json!(item.artists))
                        .push_bind(&item.album)
                        .push_bind(item.duration_ms)
                        .push_bind(&item.isrc)
                        .push_bind(if reason(item).is_some() { "failed" } else { "pending" })
                        .push_bind(reason(item).map(str::to_owned));
                });
                query
                    .push(" on conflict do nothing")
                    .build()
                    .execute(&mut *tx)
                    .await?;
            }
            sqlx::query("update spotify_import_sources set state=$2,error=null,total=$3 where id=$1::uuid and state='pending'")
                .bind(id).bind(if items.is_empty() { "empty" } else { "fetched" }).bind(items.len() as i32).execute(&mut *tx).await?;
        }
        Ok(Fetched::Album(tracks)) => {
            let updated = sqlx::query("update spotify_import_items set album_tracks=$2 where source_id=$1::uuid and kind='album' and position=0 and status='pending'")
                .bind(id).bind(json!(tracks)).execute(&mut *tx).await?;
            if updated.rows_affected() != 1 {
                return Err(anyhow!("the album of an import is gone"));
            }
            sqlx::query("update spotify_import_sources set state='fetched',error=null where id=$1::uuid and state='pending'")
                .bind(id).execute(&mut *tx).await?;
        }
        Err((state, message)) => {
            if kind == "album" {
                sqlx::query("update spotify_import_items set status='failed',reason=$2,claimed_until=null,updated_at=now() where source_id=$1::uuid and kind='album' and status='pending'")
                    .bind(id).bind(&message).execute(&mut *tx).await?;
            }
            sqlx::query("update spotify_import_sources set state=$2,error=$3 where id=$1::uuid and state='pending'")
                .bind(id).bind(state).bind(message).execute(&mut *tx).await?;
        }
    }
    tx.commit().await?;
    Ok(Stored::Done)
}

async fn finish_fetch(pool: &PgPool, claim: &ReaderClaim) -> Result<()> {
    let import = &claim.id;
    let mut tx = pool.begin().await?;
    let active: Option<i32> = sqlx::query_scalar("select 1 from spotify_imports p join users u on u.id=p.user_id where p.id=$1::uuid and p.status='running' and p.access_token_enc is not null and p.reader_claimed_until=$2::timestamptz and p.reader_claimed_until>clock_timestamp() and u.status='active' for update of p,u")
        .bind(import).bind(&claim.version).fetch_optional(&mut *tx).await?;
    if active.is_none() {
        tx.rollback().await?;
        return Ok(());
    }
    sqlx::query("update spotify_import_items i set status='failed',reason='This could not be read. Start the import again.',claimed_until=null,updated_at=now() from spotify_import_sources s where i.source_id=s.id and s.import_id=$1::uuid and s.kind='album' and s.state='pending' and i.status='pending'")
        .bind(import).execute(&mut *tx).await?;
    sqlx::query("update spotify_import_sources set state='failed',error='This could not be read. Start the import again.' where import_id=$1::uuid and state='pending'")
        .bind(import).execute(&mut *tx).await?;
    sqlx::query(
        "update spotify_imports set status='failed',
         error=coalesce((select error from spotify_import_sources where import_id=$1::uuid and error is not null limit 1),'The selected items had nothing to import.'),
         error_kind=null,updated_at=now()
         where id=$1::uuid and status='running' and not exists(select 1 from spotify_import_items where import_id=$1::uuid)",
    ).bind(import).execute(&mut *tx).await?;
    sqlx::query("update spotify_imports set access_token_enc=null,reader_claimed_until=null where id=$1::uuid")
        .bind(import)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Nothing;
    impl Services for Nothing {
        fn lists<'a>(&'a self, _: &'a str, _: &'a str, _: Option<&'a str>) -> BoxFuture<'a, Result<Part<List>, Refused>> {
            panic!("it must not be asked")
        }
        fn songs<'a>(&'a self, _: &'a str, _: &'a str, _: Kind, _: &'a str, _: Option<&'a str>) -> BoxFuture<'a, Result<Part<Song>, Refused>> {
            panic!("it must not be asked")
        }
    }

    #[tokio::test]
    async fn a_service_is_never_asked_when_the_account_check_fails() {
        let pool = sqlx::postgres::PgPoolOptions::new().connect_lazy("postgres://unused:unused@localhost/unused").unwrap();
        pool.close().await;
        let claim = ReaderClaim { id: "00000000-0000-0000-0000-000000000001".into(), version: "unused".into() };
        let mut reader = Reader { pool: &pool, claim: &claim, status: "running", services: &Nothing, service: "demo".into(), token: "unused".into(), started: Instant::now(), parts: 0 };
        assert!(matches!(reader.songs(Kind::Liked, "liked").await, Err(Stop::Lost)));
    }

    #[test]
    fn an_album_counts_only_with_all_its_songs() {
        let song = Song { title: "Title".into(), artists: vec!["Artist".into()], duration_ms: Some(180_000), ..Song::default() };
        assert_eq!(album_tracks(vec![song.clone()]).unwrap(), [json!({"title":"Title","artists":["Artist"],"durationMs":180000})]);
        assert!(album_tracks(Vec::new()).is_none());
        for without in [Song { artists: Vec::new(), ..song.clone() }, Song { duration_ms: None, ..song.clone() }, Song { unavailable: Some("Gone.".into()), ..song.clone() }] {
            assert!(album_tracks(vec![song.clone(), without]).is_none());
        }
    }

    #[test]
    fn token_envelope_authenticates_all_parts() {
        let key = [42; 32];
        let envelope = "AQEBAQEBAQEBAQEB.eGerrToyNUUN_O-pYi4x7Q.Is_B_CttxPtg27ARtg";
        assert_eq!(
            decrypt_token(&STANDARD.encode(key), envelope).unwrap(),
            "fixture-token"
        );
        assert!(decrypt_token(&STANDARD.encode([43; 32]), envelope).is_err());
        assert!(decrypt_token(&STANDARD.encode(key), &format!("{envelope}.extra")).is_err());
    }

    #[tokio::test]
    async fn stopped_reader_does_not_open_database() {
        let pool = sqlx::postgres::PgPoolOptions::new().connect_lazy("postgres://unused@127.0.0.1:1/unused").unwrap();
        let (_sender, stop) = watch::channel(true);
        assert!(read_once(&pool, "not-a-key", &Nothing, &stop).await.is_ok());
    }
}
