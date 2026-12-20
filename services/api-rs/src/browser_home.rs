//! Personal browser Home: history, library and likes shelves plus bounded music plugin shelves.
//!
//! Every personal query is scoped to the session user; library rows use the same playable
//! predicate and grouping as library browsing. Catalog shelves are best effort: when the catalog
//! is unconfigured, busy, slow or invalid they are omitted and Home still answers.
use super::browser_catalog_search::{
    catalog_origin, query_artist, unhurried, YtArtist, YtItem, SEARCH_SLOTS,
};
use super::catalog_pages::{
    library_refs, normalize, query_chart, search_artist_id, snapshot_artist_id, valid_album_browse_id,
    valid_artist_browse_id, LibraryRef, PageRow,
};
use super::catalog::{album_id, artist_id, browser_group_columns, browser_track_columns};
use super::*;
use chrono::Datelike;
use mint_pipeline_index::acquisition::{valid_video_id, PinnedSong};
use serde_json::json;
use std::{
    collections::{HashMap, HashSet},
    sync::{Mutex, OnceLock},
    time::Instant,
};

#[cfg(test)]
#[path = "browser_home_tests.rs"]
mod tests;

const BUDGET: Duration = Duration::from_secs(6);
const CATALOG_TIMEOUT: Duration = Duration::from_secs(4);
const CACHE_TTL: Duration = Duration::from_secs(30 * 60);
const CACHE_LIMIT: usize = 256;
const QUICK_PICKS: usize = 8;
const SHELF: usize = 12;
/// Fewer songs than this don't make a mix.
pub(super) const MIX_SONGS: i64 = 8;
const YT_ARTISTS: usize = 2;
/// Picked artists carry Home until there are plays, so more of them get shelves.
const PICKED_ARTISTS: usize = 3;
/// How many artists a new listener chooses from.
const STARTERS: usize = 18;
const MAX_TEXT: usize = 1000;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Tile {
    kind: &'static str,
    id: String,
    title: String,
    subtitle: Option<String>,
    image_url: Option<String>,
    /// Four albums, when a playlist has no cover of its own.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    artwork_urls: Vec<String>,
    href: String,
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct SongContext {
    #[serde(skip_serializing_if = "Option::is_none")]
    artist_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    album_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    query: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct SongItem {
    kind: &'static str,
    track_id: Option<Uuid>,
    video_id: Option<String>,
    title: String,
    artist: String,
    album: Option<String>,
    image_url: Option<String>,
    artist_id: Option<String>,
    album_id: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    explicit: bool,
    importable: bool,
    library: Option<LibraryRef>,
    context: SongContext,
    /// Additive: library artist/album ids (`ar_`/`al_`) and duration for library tracks.
    #[serde(skip_serializing_if = "Option::is_none")]
    library_artist_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    library_album_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    duration_ms: Option<i64>,
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
enum Item {
    Tile(Tile),
    Song(Box<SongItem>),
}

#[derive(Debug, Serialize)]
struct Shelf {
    id: String,
    title: String,
    subtitle: Option<String>,
    kind: &'static str,
    items: Vec<Item>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Home {
    quick_picks: Vec<Tile>,
    /// Mixes with enough songs to play: `daily`, `rediscover` and `last-year` modes of `/api/music/discover`,
    /// `recap` for `/api/music/recap` and `weekly` for `/api/music/weekly`.
    mixes: Vec<&'static str>,
    shelves: Vec<Shelf>,
}

fn text(row: &sqlx::postgres::PgRow, column: &str) -> Option<String> {
    row.try_get::<Option<String>, _>(column)
        .ok()
        .flatten()
        .filter(|value| value.encode_utf16().count() <= MAX_TEXT)
}

fn album_tile(artist: &str, album: &str, thumb: Option<String>) -> Tile {
    let id = album_id(artist, album);
    Tile {
        kind: "album",
        artwork_urls: Vec::new(),
        href: format!("/app/library/albums/{id}?type=track"),
        id,
        title: album.to_owned(),
        subtitle: Some(artist.to_owned()),
        image_url: thumb,
    }
}

fn artist_tile(name: &str, representative: Uuid) -> Tile {
    let id = artist_id(name);
    Tile {
        kind: "artist",
        artwork_urls: Vec::new(),
        href: format!("/app/library/artists/{id}?type=album"),
        id,
        title: name.to_owned(),
        subtitle: Some("Artist".into()),
        image_url: Some(format!("/api/artwork/{representative}?variant=artist")),
    }
}

/// One `(artist, album)` group of the user's recent plays; `album` is empty for album-less plays.
struct Played {
    artist: String,
    album: String,
    representative: Uuid,
    thumb: Option<String>,
    at: DateTime<Utc>,
}

struct LibraryHome {
    liked: i64,
    played: Vec<Played>,
    playlists: Vec<(Tile, DateTime<Utc>)>,
    added: Vec<Tile>,
    releases: Vec<(String, Tile)>,
    top: Vec<(String, Tile)>,
    liked_songs: Vec<SongItem>,
    mixes: Vec<&'static str>,
}

fn group_row(row: &sqlx::postgres::PgRow) -> Option<(String, String, Uuid, Option<String>)> {
    Some((
        text(row, "artist")?,
        text(row, "album")?,
        row.try_get("representative").ok()?,
        row.try_get::<Option<String>, _>("browser_thumb").ok()?,
    ))
}

/// Distinct tracks in the current user's (`$3`) own library: their imports/requests, likes and
/// entries of collections they own or have accepted, optionally with their listening history.
/// `at` is when the track entered that library, from the user's own timestamps.
fn mine(history: bool) -> String {
    let history = if history {
        format!(
            "UNION ALL (SELECT track_id,created_at FROM music_history h WHERE user_id=$3 AND {} \
             ORDER BY created_at DESC LIMIT 5000)",
            taste::HEARD
        )
    } else {
        String::new()
    };
    format!(
        "SELECT track_id,max(at) AS at FROM (\
           (SELECT track_id,liked_at AS at FROM user_tracks WHERE user_id=$3 ORDER BY liked_at DESC LIMIT 5000) \
           UNION ALL (SELECT track_id,created_at FROM music_likes WHERE user_id=$3 ORDER BY created_at DESC LIMIT 5000) \
           UNION ALL (SELECT e.track_id,c.updated_at FROM music_collections c \
             JOIN music_entries e ON e.collection_id=c.id \
             WHERE c.owner_id=$3 OR EXISTS(SELECT 1 FROM music_members mm \
               WHERE mm.collection_id=c.id AND mm.user_id=$3 AND mm.accepted) \
             ORDER BY c.updated_at DESC LIMIT 5000) {history}\
         ) s GROUP BY track_id"
    )
}

async fn library_home(state: &State, user: Uuid) -> Result<LibraryHome, sqlx::Error> {
    let root = state
        .music_dir
        .to_string_lossy()
        .trim_end_matches('/')
        .to_owned();
    let acquired = state
        .acquired_dir
        .as_ref()
        .and_then(|path| path.to_str())
        .map(|path| path.trim_end_matches('/').to_owned());
    let playable = format!(
        "({}) AND ({}) AND {}",
        playback_queue::playable(),
        local_track::upload_access("$3"),
        taste::allowed("=$3")
    );
    let recent = format!(
        "SELECT track_id,created_at FROM music_history h WHERE user_id=$3 AND {} \
         ORDER BY created_at DESC,id DESC LIMIT 500",
        taste::HEARD
    );
    let mut tx = state.db.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .execute(&mut *tx)
        .await?;
    sqlx::query("SET LOCAL statement_timeout = '5s'")
        .execute(&mut *tx)
        .await?;
    let liked: i64 = sqlx::query_scalar(&format!(
        "SELECT (SELECT count(*) FROM (SELECT 1 FROM music_likes l JOIN tracks t ON t.id=l.track_id WHERE l.user_id=$1 AND {visible} LIMIT 10000) a)
              + (SELECT count(*) FROM (SELECT 1 FROM user_tracks u JOIN tracks t ON t.id=u.track_id WHERE u.user_id=$1 AND u.origin='youtube' AND {visible}
                 AND NOT EXISTS(SELECT 1 FROM music_likes l WHERE l.user_id=$1 AND l.track_id=u.track_id)
                 LIMIT 10000) b)",
        visible = local_track::upload_access("$1")
    ))
    .bind(user)
    .fetch_one(&mut *tx)
    .await?;
    let rows = sqlx::query(&format!(
        "WITH h AS ({recent}) SELECT {}, max(h.created_at) AS last_at \
         FROM h {song} WHERE {playable} \
         GROUP BY {aa},coalesce(t.album,'') ORDER BY last_at DESC,artist,album LIMIT 60",
        browser_group_columns("album"),
        song = taste::song("h.track_id"),
        aa = playback_queue::album_artist("t.artist")
    ))
    .bind(&root)
    .bind(&acquired)
    .bind(user)
    .fetch_all(&mut *tx)
    .await?;
    let played = rows
        .iter()
        .filter_map(|row| {
            let (artist, album, representative, thumb) = group_row(row)?;
            Some(Played {
                artist,
                album,
                representative,
                thumb,
                at: row.try_get("last_at").ok()?,
            })
        })
        .collect();
    let rows = sqlx::query(&format!(
        "WITH h AS ({}) SELECT c.id,CASE WHEN octet_length(c.title)<=4000 THEN c.title END AS title,
           CASE WHEN octet_length(c.artwork_url)<=2048 THEN c.artwork_url END AS artwork_url,p.played_at
         FROM music_collections c
         JOIN LATERAL (SELECT max(h.created_at) AS played_at FROM h JOIN music_entries e
                       ON e.track_id=h.track_id WHERE e.collection_id=c.id) p ON p.played_at IS NOT NULL
         WHERE c.owner_id=$1 OR EXISTS(SELECT 1 FROM music_members m
               WHERE m.collection_id=c.id AND m.user_id=$1 AND m.accepted)
         ORDER BY p.played_at DESC,c.id LIMIT 12",
        recent.replace("$3", "$1")
    ))
    .bind(user)
    .fetch_all(&mut *tx)
    .await?;
    let ids: Vec<Uuid> = rows.iter().filter_map(|row| row.try_get("id").ok()).collect();
    let mut covers = collections::fixed_covers(&mut tx, user, &ids).await?;
    let playlists = rows
        .iter()
        .filter_map(|row| {
            let id: Uuid = row.try_get("id").ok()?;
            let artwork = browser_catalog_search::safe_thumbnail_url(text(row, "artwork_url"));
            let albums = covers.remove(&id).unwrap_or_default();
            Some((
                Tile {
                    kind: "playlist",
                    id: id.to_string(),
                    title: text(row, "title")?,
                    subtitle: Some("Playlist".into()),
                    artwork_urls: if artwork.is_none() && albums.len() == 4 { albums.clone() } else { Vec::new() },
                    image_url: artwork.or_else(|| albums.into_iter().next()),
                    href: format!("/app/collection/{id}"),
                },
                row.try_get("played_at").ok()?,
            ))
        })
        .collect();
    let rows = sqlx::query(&format!(
        "WITH m AS ({}) SELECT {}, max(m.at) AS added_at FROM m {song} \
         WHERE ({playable}) AND coalesce(nullif(trim(t.album),''),'') <> '' \
         GROUP BY {aa},coalesce(t.album,'') ORDER BY added_at DESC,artist,album LIMIT 12",
        mine(false),
        browser_group_columns("album"),
        song = taste::song("m.track_id"),
        aa = playback_queue::album_artist("t.artist")
    ))
    .bind(&root)
    .bind(&acquired)
    .bind(user)
    .fetch_all(&mut *tx)
    .await?;
    let added = rows
        .iter()
        .filter_map(group_row)
        .map(|(artist, album, _, thumb)| album_tile(&artist, &album, thumb))
        .collect();
    let rows = sqlx::query(
        "SELECT * FROM (
           SELECT DISTINCT ON (r.album_id) r.*,f.name AS artist,r.fresh AND r.found_at>f.created_at AS since_follow
           FROM music_followed_artists f JOIN artist_releases r ON r.artist_id=f.artist_id
           WHERE f.user_id=$1 AND r.year>=$2 ORDER BY r.album_id,f.created_at
         ) r ORDER BY since_follow DESC,CASE WHEN since_follow THEN found_at END DESC,year DESC,position,artist
         LIMIT $3",
    )
    .bind(user)
    .bind(followed_releases::recent_year(Utc::now()))
    .bind(SHELF as i64)
    .fetch_all(&mut *tx)
    .await?;
    let releases = rows.iter().filter_map(release_tile).collect();
    let rows = sqlx::query(&format!(
        "SELECT {}, count(*) AS plays, max(h.created_at) AS last_at \
         FROM (SELECT track_id,created_at FROM music_history h WHERE user_id=$3 AND {heard} \
               AND created_at > now() - interval '90 days' ORDER BY created_at DESC LIMIT 5000) h \
         {song} WHERE {playable} \
         GROUP BY {aa} ORDER BY plays DESC,last_at DESC,artist LIMIT 12",
        browser_group_columns("artist"),
        heard = taste::HEARD,
        song = taste::song("h.track_id"),
        aa = playback_queue::album_artist("t.artist")
    ))
    .bind(&root)
    .bind(&acquired)
    .bind(user)
    .fetch_all(&mut *tx)
    .await?;
    let mut top: Vec<(String, Tile)> = rows
        .iter()
        .filter_map(group_row)
        .map(|(artist, _, representative, _)| {
            let tile = artist_tile(&artist, representative);
            (artist, tile)
        })
        .collect();
    if top.len() < SHELF {
        let rows = sqlx::query(&format!(
            "WITH m AS ({}) SELECT {}, count(*) AS tracks FROM m {song} \
             WHERE {playable} GROUP BY {aa} ORDER BY tracks DESC,artist LIMIT 24",
            mine(true),
            browser_group_columns("artist"),
            song = taste::song("m.track_id"),
            aa = playback_queue::album_artist("t.artist")
        ))
        .bind(&root)
        .bind(&acquired)
        .bind(user)
        .fetch_all(&mut *tx)
        .await?;
        for (artist, _, representative, _) in rows.iter().filter_map(group_row) {
            if top.len() < SHELF && top.iter().all(|(known, _)| *known != artist) {
                let tile = artist_tile(&artist, representative);
                top.push((artist, tile));
            }
        }
    }
    let rows = sqlx::query(&format!(
        "SELECT {},t.stage::text AS stage,t.progress FROM music_likes l {} \
         WHERE l.user_id=$3 AND ({playable}) ORDER BY l.created_at DESC,t.id LIMIT 12",
        browser_track_columns(None),
        taste::song("l.track_id")
    ))
    .bind(&root)
    .bind(&acquired)
    .bind(user)
    .fetch_all(&mut *tx)
    .await?;
    let liked_songs = rows.iter().filter_map(liked_song).collect();
    let mut mixes = Vec::new();
    for (mix, songs) in [
        ("daily", taste::known("$3")),
        ("rediscover", taste::shelved("$3")),
        ("last-year", taste::year_ago("$3")),
        ("recap", taste::lately("$3")),
        ("pace", format!(
            "SELECT k.track_id FROM (SELECT track_id FROM ({}) k LIMIT 300) k JOIN track_analysis a ON a.track_id=k.track_id \
             WHERE a.result->'tempo'->>'bpm' IS NOT NULL", taste::known("$3")
        )),
    ] {
        let found: i64 = sqlx::query_scalar(&format!(
            "SELECT count(*) FROM (SELECT 1 FROM ({songs}) k {} \
             WHERE {playable} LIMIT {MIX_SONGS}) s",
            taste::song("k.track_id")
        ))
        .bind(&root)
        .bind(&acquired)
        .bind(user)
        .fetch_one(&mut *tx)
        .await?;
        if found >= MIX_SONGS {
            mixes.push(mix);
        }
    }
    if weekly::ready(&mut tx, user).await? {
        mixes.push("weekly");
    }
    tx.commit().await?;
    Ok(LibraryHome {
        liked,
        played,
        playlists,
        added,
        releases,
        top,
        liked_songs,
        mixes,
    })
}

/// A followed artist's release, with the artist's id.
fn release_tile(row: &sqlx::postgres::PgRow) -> Option<(String, Tile)> {
    let id = text(row, "album_id")?;
    let artist = text(row, "artist")?;
    let kind = match row.try_get::<Option<&str>, _>("release_type").ok()? {
        Some("single") => "Single",
        Some("ep") => "EP",
        _ => "Album",
    };
    Some((
        text(row, "artist_id")?,
        Tile {
            kind: "ytAlbum",
            href: format!("/app/album/{id}"),
            id,
            title: text(row, "title")?,
            subtitle: Some(format!("{kind} · {artist}")),
            image_url: text(row, "thumbnail_url"),
            artwork_urls: Vec::new(),
        },
    ))
}

fn liked_song(row: &sqlx::postgres::PgRow) -> Option<SongItem> {
    let id: Uuid = row.try_get("id").ok()?;
    let artist = text(row, "artist")?;
    let album = if row.try_get::<bool, _>("oversized_album").ok()? {
        return None;
    } else {
        row.try_get::<Option<String>, _>("album").ok()?
    };
    if album
        .as_ref()
        .is_some_and(|album| album.encode_utf16().count() > MAX_TEXT)
    {
        return None;
    }
    let duration: i32 = row.try_get("duration").ok()?;
    let explicit = row.try_get("explicit").ok()?;
    Some(SongItem {
        kind: "song",
        track_id: Some(id),
        video_id: None,
        title: text(row, "title")?,
        library_artist_id: Some(artist_id(&artist)),
        library_album_id: Some(album_id(&artist, album.as_deref().unwrap_or(""))),
        image_url: row
            .try_get::<bool, _>("browser_has_art")
            .ok()?
            .then(|| format!("/api/artwork/{id}")),
        artist,
        album,
        artist_id: None,
        album_id: None,
        explicit,
        importable: false,
        library: Some(LibraryRef {
            track_id: id,
            stage: row.try_get("stage").ok()?,
            progress: row.try_get("progress").ok()?,
            explicit,
        }),
        context: SongContext::default(),
        duration_ms: Some(i64::from(duration.max(0)) * 1000),
    })
}

/// Recent albums, playlists and artists by last play. An artist tile stands for listening across
/// albums: it is dated by the artist's second most recent album group (or an album-less play), so
/// a single album's plays surface only the album.
fn jump_back_in(played: &[Played], playlists: &[(Tile, DateTime<Utc>)]) -> Vec<Tile> {
    let mut entries: Vec<(DateTime<Utc>, u8, Tile)> = Vec::new();
    let mut artists: Vec<(&str, Vec<&Played>)> = Vec::new();
    for group in played {
        if !group.album.trim().is_empty() {
            entries.push((
                group.at,
                0,
                album_tile(&group.artist, &group.album, group.thumb.clone()),
            ));
        }
        match artists.iter_mut().find(|(name, _)| *name == group.artist) {
            Some((_, groups)) => groups.push(group),
            None => artists.push((&group.artist, vec![group])),
        }
    }
    for (tile, at) in playlists {
        entries.push((*at, 1, tile.clone()));
    }
    for (name, groups) in artists {
        let dated = groups
            .iter()
            .find(|group| group.album.trim().is_empty())
            .or_else(|| groups.get(1));
        if let Some(group) = dated {
            entries.push((group.at, 2, artist_tile(name, groups[0].representative)));
        }
    }
    entries.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then(a.1.cmp(&b.1))
            .then_with(|| a.2.id.cmp(&b.2.id))
    });
    entries.into_iter().map(|(_, _, tile)| tile).collect()
}

fn quick_picks(liked: i64, recent: &[Tile], added: &[Tile]) -> Vec<Tile> {
    let mut picks = Vec::with_capacity(QUICK_PICKS);
    if liked > 0 {
        picks.push(Tile {
            kind: "liked",
            artwork_urls: Vec::new(),
            id: "liked".into(),
            title: "Liked Songs".into(),
            subtitle: Some(if liked == 1 {
                "1 song".into()
            } else {
                format!("{liked} songs")
            }),
            image_url: None,
            href: "/app/collection?tab=likes".into(),
        });
    }
    for tile in recent.iter().chain(added) {
        if picks.len() >= QUICK_PICKS {
            break;
        }
        if picks
            .iter()
            .all(|known: &Tile| (known.kind, &known.id) != (tile.kind, &tile.id))
        {
            picks.push(tile.clone());
        }
    }
    picks
}

fn shelf(id: &str, title: String, kind: &'static str, items: Vec<Item>) -> Option<Shelf> {
    (!items.is_empty()).then(|| Shelf {
        id: id.to_owned(),
        title,
        subtitle: None,
        kind,
        items: items.into_iter().take(SHELF).collect(),
    })
}

/// Official, identified artist-shelf song: verified with a duration, or missing only the
/// duration (resolved at admission).
pub(super) fn importable(page: &YtArtist, item: &YtItem) -> bool {
    if item.kind != "song"
        || !item
            .music_video_type
            .as_deref()
            .is_some_and(|kind| ["MUSIC_VIDEO_TYPE_ATV", "MUSIC_VIDEO_TYPE_OMV"].contains(&kind))
        || !item.video_id.as_deref().is_some_and(valid_video_id)
        || item.artist_ids.is_empty()
        || !item.artist_ids.iter().all(|id| valid_artist_browse_id(id))
    {
        return false;
    }
    let (verified, duration) = match item.duration_seconds {
        Some(duration) => (item.audio_verified, duration),
        None => (true, 1),
    };
    verified
        && PinnedSong::from_snapshot(&json!({
            "version": 1, "provider": "ytmusic", "video_id": item.video_id,
            "title": item.title, "artist": song_artist(page, item),
            "album": item.album.as_deref().filter(|s| !s.trim().is_empty()),
            "music_video_type": item.music_video_type, "duration_seconds": duration,
            "artist_ids": item.artist_ids
        }))
        .is_some()
}

type Cache<T> = Mutex<HashMap<String, (Instant, T)>>;

fn cache_get<T: Clone>(cache: &Cache<T>, key: &str) -> Option<T> {
    let entries = cache.lock().ok()?;
    entries
        .get(key)
        .filter(|(at, _)| at.elapsed() < CACHE_TTL)
        .map(|(_, value)| value.clone())
}

fn cache_put<T>(cache: &Cache<T>, key: String, value: T) {
    let Ok(mut entries) = cache.lock() else {
        return;
    };
    entries.retain(|_, (at, _)| at.elapsed() < CACHE_TTL);
    if entries.len() >= CACHE_LIMIT && !entries.contains_key(&key) {
        if let Some(oldest) = entries
            .iter()
            .min_by_key(|(_, (at, _))| *at)
            .map(|(key, _)| key.clone())
        {
            entries.remove(&oldest);
        }
    }
    entries.insert(key, (Instant::now(), value));
}

fn artist_pages() -> &'static Cache<std::sync::Arc<YtArtist>> {
    static PAGES: OnceLock<Cache<std::sync::Arc<YtArtist>>> = OnceLock::new();
    PAGES.get_or_init(Default::default)
}

fn artist_links() -> &'static Cache<Option<String>> {
    static LINKS: OnceLock<Cache<Option<String>>> = OnceLock::new();
    LINKS.get_or_init(Default::default)
}

/// One catalog call holding a shared search slot, bounded by 4 s and the Home deadline.
async fn catalog_call<T>(
    deadline: tokio::time::Instant,
    call: impl Future<Output = Result<T, ()>>,
) -> Option<T> {
    // Background lookups wait for everyone else's, so they get longer.
    let patience = if unhurried() { 6 * CATALOG_TIMEOUT } else { CATALOG_TIMEOUT };
    let limit = deadline.min(tokio::time::Instant::now() + patience);
    tokio::time::timeout_at(limit, async {
        let _permit = SEARCH_SLOTS.acquire().await.ok()?;
        call.await.ok()
    })
    .await
    .ok()?
}

/// Verified acquisition snapshots first, then an exact-name artist search (cached by name).
pub(super) async fn resolve_artist(
    db: &PgPool,
    origin: &url::Url,
    name: &str,
    deadline: tokio::time::Instant,
) -> Option<String> {
    let key = normalize(name);
    let cached = cache_get(artist_links(), &key);
    if let Some(Some(id)) = cached {
        return Some(id);
    }
    let limit = deadline.min(tokio::time::Instant::now() + CATALOG_TIMEOUT);
    if let Ok(Ok(Some(id))) = tokio::time::timeout_at(limit, snapshot_artist_id(db, name)).await {
        cache_put(artist_links(), key, Some(id.clone()));
        return Some(id);
    }
    // Not found last time: only a song that came in since can tell more.
    if cached.is_some() {
        return None;
    }
    let id = catalog_call(deadline, search_artist_id(origin, name)).await?;
    cache_put(artist_links(), key, id.clone());
    id
}

pub(super) async fn artist_page(
    origin: &url::Url,
    id: String,
    deadline: tokio::time::Instant,
) -> Option<std::sync::Arc<YtArtist>> {
    if let Some(page) = cache_get(artist_pages(), &id) {
        return Some(page);
    }
    let page = std::sync::Arc::new(catalog_call(deadline, query_artist(origin, &id)).await?);
    cache_put(artist_pages(), id, page.clone());
    Some(page)
}

fn catalog_artist_tile(id: &str, title: &str, image_url: Option<String>) -> Tile {
    Tile {
        kind: "ytArtist",
        artwork_urls: Vec::new(),
        id: id.to_owned(),
        title: title.to_owned(),
        subtitle: Some("Artist".into()),
        image_url,
        href: format!("/app/artist/{id}"),
    }
}

pub(super) async fn blocked_artists(db: &PgPool, user: Uuid) -> Result<HashSet<String>, sqlx::Error> {
    let artists: Vec<String> =
        sqlx::query_scalar("SELECT artist FROM music_artist_exclusions WHERE user_id=$1")
            .bind(user)
            .fetch_all(db)
            .await?;
    Ok(artists.iter().map(|artist| normalize(artist)).collect())
}

/// Whether the lead artist of `artist` is one of [`blocked_artists`], also one with a comma in the name.
pub(super) fn is_blocked(blocked: &HashSet<String>, artist: &str) -> bool {
    let artist = normalize(artist);
    blocked.iter().any(|name| artist.strip_prefix(name.as_str()).is_some_and(|rest| rest.is_empty() || rest.starts_with(", ")))
}

/// The lead artists of the world's most played songs, with their pictures, for a new listener to pick from.
/// Their pages stay cached, so the shelves the picks lead to come quickly. `None` without an answer.
pub(super) async fn starter_tiles(db: &PgPool, user: Uuid, origin: &url::Url) -> Option<Vec<Tile>> {
    use futures_util::StreamExt;
    static CHART: OnceLock<Cache<Vec<(String, Option<Tile>)>>> = OnceLock::new();
    let charts = CHART.get_or_init(Default::default);
    let deadline = tokio::time::Instant::now() + BUDGET;
    let artists = match cache_get(charts, origin.as_str()) {
        Some(artists) => artists,
        None => {
            let mut seen = HashSet::new();
            let artists: Vec<_> = catalog_call(deadline, query_chart(origin, "global"))
                .await?
                .into_items()
                .into_iter()
                .filter_map(|song| {
                    let id = song.artist_ids.first().filter(|id| valid_artist_browse_id(id))?.clone();
                    // Only a song by one artist says what that artist is called.
                    let name = song.artist.filter(|name| song.artist_ids.len() == 1 && !name.trim().is_empty());
                    let tile = name.map(|name| catalog_artist_tile(&id, &name, song.thumbnail_url));
                    seen.insert(id.clone()).then_some((id, tile))
                })
                .take(STARTERS)
                .collect();
            cache_put(charts, origin.as_str().to_owned(), artists.clone());
            artists
        }
    };
    let blocked = blocked_artists(db, user).await.ok()?;
    let tiles = futures_util::stream::iter(artists)
        .map(|(id, from_song)| async move {
            match artist_page(origin, id, deadline).await {
                Some(page) => Some(catalog_artist_tile(
                    &page.browse_id,
                    &page.name,
                    page.thumbnail_url.clone().or(from_song.and_then(|tile| tile.image_url)),
                )),
                None => from_song,
            }
        })
        .buffered(6)
        .filter_map(|tile| async move { tile })
        .collect::<Vec<_>>()
        .await;
    Some(tiles.into_iter().filter(|tile| !blocked.contains(&normalize(&tile.title))).collect())
}

fn year(value: Option<&str>) -> Option<i32> {
    let value = value?.trim();
    let digits = value.get(..4)?;
    digits
        .bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| digits.parse().ok())
        .flatten()
}

/// Related artists, albums not in the library (newest first) and popular importable songs for
/// up to two top artists, or the ones a new listener picked. Any failure omits the shelves.
async fn catalog_shelves(
    db: &PgPool,
    user: Uuid,
    origin: &url::Url,
    top: &[(String, Tile)],
    deadline: tokio::time::Instant,
) -> Vec<Shelf> {
    use futures_util::StreamExt;
    let mut artists: Vec<(String, Option<String>)> =
        top.iter().take(YT_ARTISTS).map(|(name, _)| (name.clone(), None)).collect();
    if artists.len() < YT_ARTISTS {
        let picks = tokio::time::timeout_at(deadline, starters::picked(db, user)).await;
        let picks = picks.ok().and_then(Result::ok).unwrap_or_default();
        artists.extend(picks.into_iter().map(|pick| (pick.name, Some(pick.id))));
        let mut names = HashSet::new();
        artists.retain(|(name, _)| names.insert(normalize(name)));
        artists.truncate(if top.is_empty() { PICKED_ARTISTS } else { YT_ARTISTS });
    }
    let pages: Vec<(String, std::sync::Arc<YtArtist>)> = futures_util::stream::iter(artists)
        .map(|(name, id)| async move {
            let id = match id {
                Some(id) => id,
                None => resolve_artist(db, origin, &name, deadline).await?,
            };
            Some((name, artist_page(origin, id, deadline).await?))
        })
        .buffered(PICKED_ARTISTS)
        .filter_map(|page| async move { page })
        .collect()
        .await;
    let mut seen = HashSet::new();
    let pages: Vec<_> = pages
        .into_iter()
        .filter(|(_, page)| seen.insert(page.browse_id.clone()))
        .collect();
    if pages.is_empty() {
        return Vec::new();
    }
    let annotated = tokio::time::timeout_at(deadline, annotate(db, user, &pages)).await;
    let Ok(Ok((owned, refs, blocked))) = annotated else {
        return Vec::new();
    };
    let top_ids: HashSet<&str> = pages
        .iter()
        .map(|(_, page)| page.browse_id.as_str())
        .collect();
    let current = Utc::now().year();
    let (mut related, mut albums, mut popular) = (Vec::new(), Vec::new(), Vec::new());
    let mut refs = refs.into_iter();
    for (name, page) in &pages {
        let mut ids = HashSet::new();
        let items: Vec<Item> = page
            .items
            .iter()
            .filter(|item| {
                item.kind == "artist"
                    && valid_artist_browse_id(&item.provider_id)
                    && !top_ids.contains(item.provider_id.as_str())
                    && !blocked.artists.contains(&normalize(&item.title))
                    && ids.insert(item.provider_id.as_str())
            })
            .map(|item| {
                Item::Tile(catalog_artist_tile(&item.provider_id, &item.title, item.thumbnail_url.clone()))
            })
            .collect();
        related.extend(shelf(
            &format!("more-like-{}", page.browse_id),
            format!("More like {name}"),
            "artists",
            items,
        ));
        let mut ids = HashSet::new();
        let mut candidates: Vec<_> = page
            .items
            .iter()
            .filter(|item| {
                item.kind == "album"
                    && valid_album_browse_id(&item.provider_id)
                    && !owned.contains(&(normalize(name), normalize(&item.title)))
                    && !owned.contains(&(normalize(&page.name), normalize(&item.title)))
                    && ids.insert(item.provider_id.as_str())
            })
            .collect();
        candidates.sort_by_key(|item| std::cmp::Reverse(year(item.year.as_deref())));
        let fresh = candidates
            .first()
            .and_then(|item| year(item.year.as_deref()))
            .is_some_and(|newest| newest >= current - 1);
        let items = candidates
            .into_iter()
            .map(|item| {
                Item::Tile(Tile {
                    kind: "ytAlbum",
                    artwork_urls: Vec::new(),
                    id: item.provider_id.clone(),
                    title: item.title.clone(),
                    subtitle: year(item.year.as_deref()).map(|year| year.to_string()),
                    image_url: item.thumbnail_url.clone(),
                    href: format!("/app/album/{}", item.provider_id),
                })
            })
            .collect();
        albums.extend(shelf(
            &format!("new-from-{}", page.browse_id),
            if fresh {
                format!("New from {name}")
            } else {
                format!("Albums from {name}")
            },
            "cards",
            items,
        ));
        let items = songs(page)
            .zip(refs.by_ref())
            .filter(|(item, library)| {
                !(blocked.explicit && item.explicit) && !library.as_ref().is_some_and(|library| blocked.songs.contains(&library.track_id))
            })
            .map(|(item, library)| {
                Item::Song(Box::new(SongItem {
                    kind: "song",
                    track_id: library.as_ref().map(|library| library.track_id),
                    video_id: item.video_id.clone(),
                    title: item.title.clone(),
                    artist: song_artist(page, item).to_owned(),
                    album: item.album.clone().filter(|album| !album.trim().is_empty()),
                    image_url: item.thumbnail_url.clone(),
                    artist_id: Some(page.browse_id.clone()),
                    album_id: None,
                    explicit: item.explicit,
                    importable: importable(page, item),
                    library,
                    context: SongContext {
                        artist_id: Some(page.browse_id.clone()),
                        ..SongContext::default()
                    },
                    library_artist_id: None,
                    library_album_id: None,
                    duration_ms: item
                        .duration_seconds
                        .map(|seconds| i64::from(seconds) * 1000),
                }))
            })
            .collect();
        popular.extend(shelf(
            &format!("popular-{}", page.browse_id),
            format!("Popular from {name}"),
            "songs",
            items,
        ));
    }
    if top.is_empty() {
        // Someone new needs songs to play before more names to look through.
        return popular.into_iter().chain(albums).chain(related).collect();
    }
    related.into_iter().chain(albums).chain(popular).collect()
}

fn songs(page: &YtArtist) -> impl Iterator<Item = &YtItem> {
    page.items
        .iter()
        .filter(|item| item.kind == "song")
        .take(SHELF)
}

pub(super) fn song_artist<'a>(page: &'a YtArtist, item: &'a YtItem) -> &'a str {
    item.artist
        .as_deref()
        .filter(|artist| !artist.trim().is_empty())
        .unwrap_or(&page.name)
}

struct Blocked {
    songs: HashSet<Uuid>,
    artists: HashSet<String>,
    explicit: bool,
}

/// One library lookup for every popular song, the listener's blocks, and one for album titles already held for the
/// shelf artists (any stage, so in-progress imports are not suggested again).
#[allow(clippy::type_complexity)]
async fn annotate(
    db: &PgPool,
    user: Uuid,
    pages: &[(String, std::sync::Arc<YtArtist>)],
) -> Result<(HashSet<(String, String)>, Vec<Option<LibraryRef>>, Blocked), sqlx::Error> {
    let rows: Vec<PageRow> = pages
        .iter()
        .flat_map(|(_, page)| {
            songs(page).map(move |item| PageRow {
                video_id: item.video_id.as_deref(),
                title: &item.title,
                artist: Some(song_artist(page, item)),
                album: item.album.as_deref(),
                explicit: item.explicit,
            })
        })
        .collect();
    let refs = library_refs(db, user, &rows).await?;
    let artists: Vec<String> = pages
        .iter()
        .flat_map(|(name, page)| [normalize(name), normalize(&page.name)])
        .collect();
    let owned: Vec<(String, String)> = sqlx::query_as(&format!(
        r"WITH m AS ({}) SELECT DISTINCT lower(regexp_replace(btrim(t.artist),'\s+',' ','g')) AS artist,
                lower(regexp_replace(btrim(t.album),'\s+',' ','g')) AS album
         FROM m JOIN tracks t ON t.id=m.track_id
         WHERE lower(regexp_replace(btrim(t.artist),'\s+',' ','g')) = ANY($1)
           AND {}
           AND coalesce(nullif(trim(t.album),''),'') <> ''
         LIMIT 2000",
        mine(true).replace("$3", "$2"),
        local_track::upload_access("$2")
    ))
    .bind(&artists)
    .bind(user)
    .fetch_all(db)
    .await?;
    let found = refs.iter().flatten().map(|library| library.track_id);
    let songs = taste::blocked_songs(db, user, found).await?;
    let blocked = Blocked { songs, artists: blocked_artists(db, user).await?, explicit: clean_songs::only(db, user).await };
    Ok((owned.into_iter().collect(), refs, blocked))
}

pub(super) async fn build(
    state: &State,
    user: Uuid,
    origin: Option<&url::Url>,
    deadline: tokio::time::Instant,
) -> Result<Home, ()> {
    let library = tokio::time::timeout_at(
        deadline.min(tokio::time::Instant::now() + IO_TIMEOUT),
        library_home(state, user),
    )
    .await
    .map_err(|_| ())?
    .map_err(|_| ())?;
    let recent = jump_back_in(&library.played, &library.playlists);
    let quick_picks = quick_picks(library.liked, &recent, &library.added);
    let mut shelves: Vec<Shelf> = [
        shelf(
            "jump-back-in",
            "Jump back in".into(),
            "cards",
            recent.into_iter().map(Item::Tile).collect(),
        ),
        shelf(
            "new-releases",
            "New releases".into(),
            "cards",
            library
                .releases
                .iter()
                .map(|(_, tile)| Item::Tile(tile.clone()))
                .collect(),
        )
        .map(|shelf| Shelf {
            subtitle: Some("From artists you follow".into()),
            ..shelf
        }),
        shelf(
            "recently-added",
            "Recently added".into(),
            "cards",
            library.added.into_iter().map(Item::Tile).collect(),
        ),
        shelf(
            "top-artists",
            "Your top artists".into(),
            "artists",
            library
                .top
                .iter()
                .map(|(_, tile)| Item::Tile(tile.clone()))
                .collect(),
        ),
    ]
    .into_iter()
    .flatten()
    .collect();
    if let Some(origin) = origin {
        // An artist in "New releases" needs no row of their own.
        let followed: HashSet<String> = library
            .releases
            .iter()
            .map(|(artist, _)| format!("new-from-{artist}"))
            .collect();
        let found = catalog_shelves(&state.db, user, origin, &library.top, deadline).await;
        shelves.extend(found.into_iter().filter(|shelf| !followed.contains(&shelf.id)));
    }
    shelves.extend(shelf(
        "liked-recent",
        "Recently liked".into(),
        "songs",
        library
            .liked_songs
            .into_iter()
            .map(|song| Item::Song(Box::new(song)))
            .collect(),
    ));
    Ok(Home {
        quick_picks,
        mixes: library.mixes,
        shelves,
    })
}

pub(super) async fn home(AxumState(state): AxumState<State>, request: Request) -> Response {
    let deadline = tokio::time::Instant::now() + BUDGET;
    let session =
        match music_state_routes::browser_authorize(&state, request.headers(), request.method())
            .await
        {
            Ok(session) => session,
            Err(response) => return response,
        };
    if request.uri().query().is_some_and(|query| !query.is_empty()) {
        return error(StatusCode::BAD_REQUEST, "Invalid music request.");
    }
    if let Err(response) = music_state_routes::empty_body(&state, &session, request).await {
        return response;
    }
    match music_state_routes::checked(&state, &session, async {
        let (home, more) = tokio::join!(
            build(&state, session.user_id, catalog_origin(), deadline),
            plugins::home(&state, session.user_id),
        );
        let mut home = serde_json::to_value(home.map_err(|_| unavailable())?).map_err(|_| unavailable())?;
        if let Some(shelves) = home["shelves"].as_array_mut() {
            shelves.extend(more);
        }
        Ok(home)
    })
    .await
    {
        Ok(home) => Json(home).into_response(),
        Err(response) => response,
    }
}
