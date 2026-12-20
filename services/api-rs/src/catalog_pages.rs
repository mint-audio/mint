//! Artist and album pages of the music plugin, audio-verified import sources and library links.
use super::browser_catalog_search::{
    acquire_slot, catalog_origin, query_artist, safe_thumbnail_url, valid_text, valid_yt_artist_id,
    valid_yt_id, ytmusic_search, Page, Row as SearchRow, YtArtist, YtItem,
};
use super::*;
use mint_pipeline_index::acquisition::{valid_video_id, PinnedSong};
use serde_json::json;
use tower::ServiceExt;

const AUTH: &str = "Approved membership required.";
const MAX_BODY: usize = 256 * 1024;
/// An artist's full songs list is larger than one page; the catalog caps it at 500 rows.
const MAX_SONGS_BODY: usize = 1024 * 1024;
/// Songs requested from the catalog for an artist; admission reads the same (cached) list.
const ARTIST_SONGS_LIMIT: usize = 500;
const ARTIST_RELEASES_LIMIT: usize = 500;
const MAX_LINK_TEXT: usize = 200;
/// Official-audio classifications; `PinnedSong` independently enforces the same rule.
const OFFICIAL_MUSIC_VIDEO_TYPES: [&str; 2] = ["MUSIC_VIDEO_TYPE_ATV", "MUSIC_VIDEO_TYPE_OMV"];

/// `^MPRE[A-Za-z0-9_-]{1,60}$`
pub(super) fn valid_album_browse_id(id: &str) -> bool {
    id.strip_prefix("MPRE").is_some_and(|rest| {
        (1..=60).contains(&rest.len())
            && rest
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
    })
}

/// `^(MPLA)?UC[A-Za-z0-9_-]{22}$`
pub(super) fn valid_artist_browse_id(id: &str) -> bool {
    let id = id.strip_prefix("MPLA").unwrap_or(id);
    id.strip_prefix("UC").is_some_and(|rest| {
        rest.len() == 22
            && rest
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
    })
}

/// Lowercase, trim and collapse whitespace for display-name comparison.
pub(super) fn normalize(value: &str) -> String {
    value
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

#[derive(Deserialize)]
pub(super) struct YtAlbum {
    pub(super) source: String,
    pub(super) browse_id: String,
    pub(super) title: String,
    #[serde(default)]
    pub(super) artist: Option<String>,
    #[serde(default)]
    pub(super) artist_ids: Vec<String>,
    #[serde(default)]
    pub(super) year: Option<String>,
    #[serde(default)]
    pub(super) album_type: Option<String>,
    #[serde(default)]
    pub(super) thumbnail_url: Option<String>,
    pub(super) tracks: Vec<YtAlbumTrack>,
    pub(super) complete: bool,
}

#[derive(Deserialize)]
pub(super) struct YtAlbumTrack {
    pub(super) position: u32,
    pub(super) title: String,
    #[serde(default)]
    pub(super) video_id: Option<String>,
    #[serde(default)]
    pub(super) music_video_type: Option<String>,
    #[serde(default)]
    pub(super) duration_seconds: Option<u32>,
    #[serde(default)]
    pub(super) artist: Option<String>,
    #[serde(default)]
    pub(super) artist_ids: Vec<String>,
    #[serde(default)]
    pub(super) thumbnail_url: Option<String>,
    #[serde(default)]
    pub(super) audio_verified: bool,
    #[serde(default)]
    pub(super) unavailable: bool,
    #[serde(default)]
    pub(super) explicit: bool,
}

fn valid_ids(ids: &[String]) -> bool {
    ids.len() <= 16 && ids.iter().all(|id| valid_yt_artist_id(id))
}

fn optional_text(value: &Option<String>, max: usize) -> bool {
    value.as_ref().is_none_or(|s| valid_text(s, max, true))
}

pub(super) async fn get_json(origin: &url::Url, path: &str, max: usize) -> Result<axum::body::Bytes, ()> {
    let url = origin.join(path).map_err(|_| ())?;
    let mut endpoint = Endpoint::from_shared(origin.as_str().to_owned())
        .map_err(|_| ())?
        .connect_timeout(IO_TIMEOUT);
    if origin.scheme() == "https" {
        endpoint = endpoint
            .tls_config(ClientTlsConfig::new().with_webpki_roots())
            .map_err(|_| ())?;
    }
    let channel = endpoint.connect().await.map_err(|_| ())?;
    let request = browser_catalog_search::catalog_request(&url)
        .body(tonic::body::empty_body())
        .map_err(|_| ())?;
    let response = channel.oneshot(request).await.map_err(|_| ())?;
    if !response.status().is_success() {
        return Err(());
    }
    to_bytes(Body::new(response.into_body()), max)
        .await
        .map_err(|_| ())
}

pub(super) async fn query_album(origin: &url::Url, id: &str) -> Result<YtAlbum, ()> {
    if !valid_album_browse_id(id) {
        return Err(());
    }
    let bytes = get_json(origin, &format!("/v1/ytmusic/albums/{id}"), MAX_BODY).await?;
    let mut album: YtAlbum = serde_json::from_slice(&bytes).map_err(|_| ())?;
    if album.source != "ytmusic"
        || album.browse_id != id
        || !valid_text(&album.title, 512, false)
        || !optional_text(&album.artist, 512)
        || !valid_ids(&album.artist_ids)
        || !optional_text(&album.year, 32)
        || !optional_text(&album.album_type, 64)
        || album.tracks.len() > 200
    {
        return Err(());
    }
    for track in &album.tracks {
        if track.position > 1000
            || !valid_text(&track.title, 512, false)
            || track.video_id.as_deref().is_some_and(|id| !valid_yt_id(id))
            || track
                .music_video_type
                .as_deref()
                .is_some_and(|kind| !valid_text(kind, 64, false))
            || track
                .duration_seconds
                .is_some_and(|duration| duration == 0 || duration > 86400)
            || !optional_text(&track.artist, 512)
            || !valid_ids(&track.artist_ids)
        {
            return Err(());
        }
    }
    album.thumbnail_url = safe_thumbnail_url(album.thumbnail_url.take());
    for track in &mut album.tracks {
        track.thumbnail_url = safe_thumbnail_url(track.thumbnail_url.take());
    }
    Ok(album)
}

#[derive(Deserialize)]
struct YtArtistSongsBody {
    source: String,
    browse_id: String,
    name: String,
    #[serde(default)]
    songs_browse_id: Option<String>,
    items: Vec<YtItem>,
    complete: bool,
}

/// An artist's full songs list, shaped as an artist whose items are all songs.
pub(super) struct ArtistSongs {
    artist: YtArtist,
    songs_browse_id: Option<String>,
    complete: bool,
}

impl ArtistSongs {
    pub(super) fn into_items(self) -> Vec<YtItem> {
        self.artist.items
    }
}

fn valid_song_item(item: &YtItem) -> bool {
    item.source == "ytmusic"
        && item.kind == "song"
        && valid_yt_id(&item.provider_id)
        && valid_text(&item.title, 512, false)
        && optional_text(&item.artist, 512)
        && optional_text(&item.album, 512)
        && item.video_id.as_deref().is_none_or(valid_yt_id)
        && item
            .music_video_type
            .as_deref()
            .is_none_or(|kind| valid_text(kind, 64, false))
        && item
            .duration_seconds
            .is_none_or(|duration| (1..=86400).contains(&duration))
        && valid_ids(&item.artist_ids)
        && optional_text(&item.year, 32)
}

/// `^VL[A-Za-z0-9_-]{10,80}$`
fn valid_playlist_browse_id(id: &str) -> bool {
    id.strip_prefix("VL")
        .is_some_and(|rest| (10..=80).contains(&rest.len()) && valid_yt_id(rest))
}

pub(super) async fn query_artist_songs(origin: &url::Url, id: &str) -> Result<ArtistSongs, ()> {
    if !valid_yt_artist_id(id) {
        return Err(());
    }
    let bytes = get_json(
        origin,
        &format!("/v1/ytmusic/artists/{id}/songs?limit={ARTIST_SONGS_LIMIT}"),
        MAX_SONGS_BODY,
    )
    .await?;
    parse_songs(&bytes, id)
}

#[derive(Deserialize)]
struct YtReleasesBody {
    source: String,
    browse_id: String,
    name: String,
    items: Vec<YtItem>,
    complete: bool,
}

fn valid_release_item(item: &YtItem) -> bool {
    item.source == "ytmusic"
        && item.kind == "album"
        && valid_album_browse_id(&item.provider_id)
        && valid_text(&item.title, 512, false)
        && optional_text(&item.artist, 512)
        && optional_text(&item.year, 32)
        && item
            .album_type
            .as_deref()
            .is_none_or(|kind| matches!(kind, "album" | "single" | "ep"))
}

/// Every release of an artist, newest first, and whether that is all of them.
pub(super) async fn query_artist_releases(
    origin: &url::Url,
    id: &str,
) -> Result<(YtArtist, bool), ()> {
    if !valid_yt_artist_id(id) {
        return Err(());
    }
    let path = format!("/v1/ytmusic/artists/{id}/releases");
    let bytes = get_json(origin, &path, MAX_SONGS_BODY).await?;
    let mut body: YtReleasesBody = serde_json::from_slice(&bytes).map_err(|_| ())?;
    if body.source != "ytmusic"
        || body.browse_id != id
        || !valid_text(&body.name, 512, false)
        || body.items.len() > ARTIST_RELEASES_LIMIT
        || !body.items.iter().all(valid_release_item)
    {
        return Err(());
    }
    for item in &mut body.items {
        item.thumbnail_url = safe_thumbnail_url(item.thumbnail_url.take());
        // An album row is never playable by itself.
        item.video_id = None;
        item.artist_ids.clear();
    }
    let artist = YtArtist {
        source: body.source,
        browse_id: body.browse_id,
        name: body.name,
        thumbnail_url: None,
        items: body.items,
        complete: false,
    };
    Ok((artist, body.complete))
}

/// `global` or a country code. The catalog knows which ones have a chart.
pub(super) fn valid_chart_slug(slug: &str) -> bool {
    slug == "global" || slug.len() == 2 && slug.bytes().all(|byte| byte.is_ascii_lowercase())
}

pub(super) async fn query_chart(origin: &url::Url, slug: &str) -> Result<ArtistSongs, ()> {
    if !valid_chart_slug(slug) {
        return Err(());
    }
    let bytes = get_json(origin, &format!("/v1/ytmusic/charts/{slug}"), MAX_SONGS_BODY).await?;
    parse_songs(&bytes, slug)
}

/// A public playlist's name, its songs in order and whether that is all of them.
pub(super) async fn query_playlist(
    origin: &url::Url,
    id: &str,
) -> Result<(String, Vec<YtItem>, bool), ()> {
    if !valid_playlist_browse_id(&format!("VL{id}")) {
        return Err(());
    }
    let bytes = get_json(origin, &format!("/v1/ytmusic/playlists/{id}"), MAX_SONGS_BODY).await?;
    let list = parse_songs(&bytes, id)?;
    Ok((list.artist.name, list.artist.items, list.complete))
}

fn parse_songs(bytes: &[u8], id: &str) -> Result<ArtistSongs, ()> {
    let body: YtArtistSongsBody = serde_json::from_slice(bytes).map_err(|_| ())?;
    if body.source != "ytmusic"
        || body.browse_id != id
        || !valid_text(&body.name, 512, false)
        || body
            .songs_browse_id
            .as_deref()
            .is_some_and(|list| !valid_playlist_browse_id(list))
        || body.items.len() > ARTIST_SONGS_LIMIT
        || !body.items.iter().all(valid_song_item)
    {
        return Err(());
    }
    let mut items = body.items;
    for item in &mut items {
        item.thumbnail_url = safe_thumbnail_url(item.thumbnail_url.take());
    }
    Ok(ArtistSongs {
        artist: YtArtist {
            source: body.source,
            browse_id: body.browse_id,
            name: body.name,
            thumbnail_url: None,
            items,
            complete: false,
        },
        songs_browse_id: body.songs_browse_id,
        complete: body.complete,
    })
}

#[derive(Clone, Copy)]
struct Evidence<'a> {
    verified: bool,
    video_id: Option<&'a str>,
    title: &'a str,
    artist: Option<&'a str>,
    album: Option<&'a str>,
    music_video_type: Option<&'a str>,
    duration_seconds: Option<u32>,
    artist_ids: &'a [String],
    thumbnail_url: Option<&'a str>,
    explicit: bool,
}

impl Evidence<'_> {
    /// Builds the snapshot only from server-fetched, catalog-verified official-audio evidence.
    fn source(&self) -> Option<PinnedSong> {
        if !self.verified
            || !self
                .music_video_type
                .is_some_and(|kind| OFFICIAL_MUSIC_VIDEO_TYPES.contains(&kind))
        {
            return None;
        }
        let video_id = self.video_id.filter(|id| valid_video_id(id))?;
        if self.artist_ids.is_empty()
            || !self.artist_ids.iter().all(|id| valid_artist_browse_id(id))
        {
            return None;
        }
        let artist = self.artist?;
        let duration = self.duration_seconds?;
        PinnedSong::from_snapshot(&json!({
            "version": 1, "provider": "ytmusic", "video_id": video_id,
            "title": self.title, "artist": artist, "album": self.album,
            "music_video_type": self.music_video_type, "duration_seconds": duration,
            "artist_ids": self.artist_ids
        }))
    }

    /// Verified from search evidence: the context row carries the identity, the search row the
    /// duration that some provider pages (artist song shelves) omit.
    fn with_duration(&self, duration: u32) -> Self {
        Self {
            verified: true,
            duration_seconds: Some(duration),
            ..*self
        }
    }

    /// Official, identified row whose only missing evidence is the duration.
    fn needs_duration(&self) -> bool {
        self.duration_seconds.is_none() && self.with_duration(1).source().is_some()
    }

    fn verified(&self) -> Option<(PinnedSong, Option<String>)> {
        Some((self.source()?, self.thumbnail_url.map(str::to_owned)))
    }
}

fn album_track_evidence<'a>(album: &'a YtAlbum, track: &'a YtAlbumTrack) -> Evidence<'a> {
    let artist = track
        .artist
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .or(album.artist.as_deref());
    let artist_ids = if track.artist_ids.is_empty() {
        &album.artist_ids
    } else {
        &track.artist_ids
    };
    Evidence {
        verified: track.audio_verified && !track.unavailable,
        video_id: track.video_id.as_deref(),
        title: &track.title,
        artist,
        album: Some(&album.title),
        music_video_type: track.music_video_type.as_deref(),
        duration_seconds: track.duration_seconds,
        artist_ids,
        thumbnail_url: track
            .thumbnail_url
            .as_deref()
            .or(album.thumbnail_url.as_deref()),
        explicit: track.explicit,
    }
}

fn album_track_source(
    album: &YtAlbum,
    track: &YtAlbumTrack,
) -> Option<(PinnedSong, Option<String>)> {
    album_track_evidence(album, track).verified()
}

fn artist_item_evidence<'a>(artist: &'a YtArtist, item: &'a YtItem) -> Option<Evidence<'a>> {
    if item.kind != "song" {
        return None;
    }
    let name = item
        .artist
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(&artist.name);
    Some(Evidence {
        verified: item.audio_verified,
        video_id: item.video_id.as_deref(),
        title: &item.title,
        artist: Some(name),
        album: item.album.as_deref().filter(|s| !s.trim().is_empty()),
        music_video_type: item.music_video_type.as_deref(),
        duration_seconds: item.duration_seconds,
        artist_ids: &item.artist_ids,
        thumbnail_url: item.thumbnail_url.as_deref(),
        explicit: item.explicit,
    })
}

/// Artist song shelves omit durations; such rows are importable and resolved at admission.
fn artist_item_importable(artist: &YtArtist, item: &YtItem) -> bool {
    artist_item_evidence(artist, item)
        .is_some_and(|evidence| evidence.source().is_some() || evidence.needs_duration())
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct LibraryRef {
    pub(super) track_id: Uuid,
    pub(super) stage: String,
    pub(super) progress: f32,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) explicit: bool,
}

/// A page row as seen by the library lookup.
pub(super) struct PageRow<'a> {
    pub(super) video_id: Option<&'a str>,
    pub(super) title: &'a str,
    pub(super) artist: Option<&'a str>,
    pub(super) album: Option<&'a str>,
    /// Its clean version, which somebody on clean songs only may have added, is not this song.
    pub(super) explicit: bool,
}

/// One query for all rows on a page. Rows match by video id, or (for cobalt imports, which may
/// have been admitted as the ATV counterpart of an OMV row) by normalized album, title and
/// artist. Ready rows win over in-progress or failed duplicates.
pub(super) async fn library_refs(
    db: &PgPool,
    user: Uuid,
    rows: &[PageRow<'_>],
) -> Result<Vec<Option<LibraryRef>>, sqlx::Error> {
    let mut refs = vec![None; rows.len()];
    // Album rows have neither, and a long list of them would be compared with every track.
    if rows.iter().all(|row| row.video_id.is_none() && row.album.is_none()) {
        return Ok(refs);
    }
    let text = |value: Option<&str>| value.map(normalize).filter(|value| !value.is_empty());
    let video_ids: Vec<Option<String>> = rows
        .iter()
        .map(|row| {
            row.video_id
                .filter(|id| valid_video_id(id))
                .map(str::to_owned)
        })
        .collect();
    let titles: Vec<Option<String>> = rows.iter().map(|row| text(Some(row.title))).collect();
    let artists: Vec<Option<String>> = rows.iter().map(|row| text(row.artist)).collect();
    let albums: Vec<Option<String>> = rows.iter().map(|row| text(row.album)).collect();
    let explicit: Vec<bool> = rows.iter().map(|row| row.explicit).collect();
    let found = sqlx::query(&format!(
        // Separate joins, because one with OR compares every row with every track. The last is a plugin's song that
        // is linked to this one, so that a song is in the library once whichever source has its file.
        r"WITH p AS MATERIALIZED (
           SELECT * FROM unnest($1::text[],$2::text[],$3::text[],$4::text[],$6::bool[])
             WITH ORDINALITY AS p(video_id,title,artist,album,explicit,i)),
         hit AS (
           SELECT p.i,t.id FROM p JOIN tracks t ON t.youtube_video_id = p.video_id
           UNION SELECT p.i,t.id FROM p JOIN tracks t ON t.blocked_video_ids @> ARRAY[p.video_id]
           UNION SELECT p.i,t.id FROM p JOIN tracks t
             ON t.source::text = 'cobalt' AND p.album IS NOT NULL AND NOT (p.explicit AND t.explicit IS FALSE)
               AND lower(regexp_replace(btrim(t.album),'\s+',' ','g')) = p.album
               AND lower(regexp_replace(btrim(t.title),'\s+',' ','g')) = p.title
               AND lower(regexp_replace(btrim(t.artist),'\s+',' ','g')) = p.artist
           UNION SELECT p.i,t.id FROM p JOIN plugin_links l ON l.described = p.video_id AND l.kind = 'song' AND l.state IN ('auto','manual')
             JOIN tracks t ON t.catalog_song_key = 'plugin:' || l.item AND NOT (p.explicit AND t.explicit IS FALSE))
         SELECT DISTINCT ON (p.i) p.i,t.id,t.stage::text AS stage,t.progress,coalesce(t.explicit,false) AS explicit
         FROM hit JOIN p USING (i) JOIN tracks t ON t.id = hit.id
         WHERE {}
         ORDER BY p.i,(t.stage::text IN ('ready','analyzing')) DESC,
                  (t.youtube_video_id IS NOT DISTINCT FROM p.video_id) DESC,t.updated_at DESC,t.id",
        local_track::upload_access("$5")
    ))
    .bind(&video_ids)
    .bind(&titles)
    .bind(&artists)
    .bind(&albums)
    .bind(user)
    .bind(&explicit)
    .fetch_all(db)
    .await?;
    for row in found {
        let index: i64 = row.try_get("i")?;
        if let Some(slot) = usize::try_from(index - 1)
            .ok()
            .and_then(|index| refs.get_mut(index))
        {
            *slot = Some(LibraryRef {
                track_id: row.try_get("id")?,
                stage: row.try_get("stage")?,
                progress: row.try_get("progress")?,
                explicit: row.try_get("explicit")?,
            });
        }
    }
    let unmarked: Vec<&str> = rows
        .iter()
        .zip(&refs)
        .filter(|(row, found)| row.explicit && found.as_ref().is_some_and(|found| !found.explicit))
        .filter_map(|(row, _)| row.video_id)
        .collect();
    super::explicit_songs::mark(db, &unmarked).await;
    Ok(refs)
}

#[derive(Serialize)]
pub(super) struct ArtistView {
    source: &'static str,
    browse_id: String,
    name: String,
    thumbnail_url: Option<String>,
    items: Vec<ArtistItemView>,
    pub(super) complete: bool,
}

#[derive(Serialize)]
pub(super) struct ArtistItemView {
    source: &'static str,
    kind: String,
    provider_id: String,
    title: String,
    artist: Option<String>,
    album: Option<String>,
    thumbnail_url: Option<String>,
    video_id: Option<String>,
    duration_seconds: Option<u32>,
    artist_ids: Vec<String>,
    year: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    album_type: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    explicit: bool,
    importable: bool,
    library: Option<LibraryRef>,
    /// Other sources that have it, through plugins' links.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    also: Vec<serde_json::Value>,
}

pub(super) async fn artist_view(db: &PgPool, user: Uuid, mut artist: YtArtist) -> Result<ArtistView, sqlx::Error> {
    clean_songs::keep(db, user, &mut artist.items, |item| item.explicit).await;
    let rows: Vec<_> = artist
        .items
        .iter()
        .map(|item| PageRow {
            video_id: item.video_id.as_deref(),
            title: &item.title,
            artist: Some(
                item.artist
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(&artist.name),
            ),
            album: item.album.as_deref().filter(|_| item.kind == "song"),
            explicit: item.explicit,
        })
        .collect();
    let library = library_refs(db, user, &rows).await?;
    let items = artist
        .items
        .iter()
        .zip(library)
        .map(|(item, library)| ArtistItemView {
            source: "ytmusic",
            kind: item.kind.clone(),
            provider_id: item.provider_id.clone(),
            title: item.title.clone(),
            artist: item.artist.clone(),
            album: item.album.clone(),
            thumbnail_url: item.thumbnail_url.clone(),
            video_id: item.video_id.clone(),
            duration_seconds: item.duration_seconds,
            artist_ids: item.artist_ids.clone(),
            year: item.year.clone(),
            album_type: item.album_type.clone(),
            explicit: item.explicit,
            importable: artist_item_importable(&artist, item),
            library,
            also: Vec::new(),
        })
        .collect();
    Ok(ArtistView {
        source: "ytmusic",
        browse_id: artist.browse_id,
        name: artist.name,
        thumbnail_url: artist.thumbnail_url,
        items,
        complete: artist.complete,
    })
}

#[derive(Serialize)]
pub(super) struct ArtistSongsView {
    source: &'static str,
    browse_id: String,
    name: String,
    songs_browse_id: Option<String>,
    complete: bool,
    songs: Vec<ArtistItemView>,
}

pub(super) async fn artist_songs_view(
    db: &PgPool,
    user: Uuid,
    songs: ArtistSongs,
) -> Result<ArtistSongsView, sqlx::Error> {
    let view = artist_view(db, user, songs.artist).await?;
    Ok(ArtistSongsView {
        source: "ytmusic",
        browse_id: view.browse_id,
        name: view.name,
        songs_browse_id: songs.songs_browse_id,
        complete: songs.complete,
        songs: view.items,
    })
}

/// A song of an artist that somebody could ask for.
pub(super) struct NewSong {
    pub(super) id: String,
    pub(super) title: String,
    pub(super) artist: Option<String>,
}

/// An artist's songs that this member doesn't have, the best known first.
pub(super) async fn new_songs(db: &PgPool, user: Uuid, songs: ArtistSongs) -> Result<Vec<NewSong>, sqlx::Error> {
    let view = artist_songs_view(db, user, songs).await?;
    Ok(view.songs.into_iter().filter(|song| song.importable && song.library.is_none())
        .filter_map(|song| Some(NewSong { id: song.video_id?, title: song.title, artist: song.artist }))
        .collect())
}

#[derive(Serialize)]
pub(super) struct AlbumView {
    source: &'static str,
    browse_id: String,
    title: String,
    artist: Option<String>,
    artist_ids: Vec<String>,
    year: Option<String>,
    album_type: Option<String>,
    thumbnail_url: Option<String>,
    complete: bool,
    tracks: Vec<AlbumTrackView>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    also: Vec<serde_json::Value>,
}

impl AlbumView {
    /// Which songs, and whether the album, other sources have too. A song that one of them has can be played.
    pub(super) async fn add_also(&mut self, state: &State, user: Uuid) {
        let ids: Vec<String> = self.tracks.iter().filter_map(|track| track.video_id.clone()).chain([self.browse_id.clone()]).collect();
        let mut also = plugins::mixed::also(state, user, &ids).await;
        self.also = also.remove(&self.browse_id).unwrap_or_default();
        for track in &mut self.tracks {
            track.also = track.video_id.as_ref().and_then(|id| also.remove(id)).unwrap_or_default();
            track.importable |= !track.also.is_empty();
        }
        // Art the catalog lacks is that of a linked plugin's files. A song without its own takes its album's cover
        // first, which is the catalog's too; only where the album has none either does it take its link's.
        let bare = |art: &Option<String>| art.as_deref().is_none_or(|url| !plugins::links::real_art(url));
        if !bare(&self.thumbnail_url) { return; }
        let ids: Vec<String> = self.tracks.iter().filter(|track| bare(&track.thumbnail_url)).filter_map(|track| track.video_id.clone())
            .chain([self.browse_id.clone()]).collect();
        let mut arts = plugins::mixed::arts(state, user, &ids).await;
        self.thumbnail_url = arts.remove(&self.browse_id);
        for track in self.tracks.iter_mut().filter(|track| bare(&track.thumbnail_url)) {
            let linked = track.video_id.as_ref().and_then(|id| arts.remove(id));
            track.thumbnail_url = plugins::links::song_on_album_art(None, None, linked.as_deref(), self.thumbnail_url.as_deref()).map(str::to_owned);
        }
    }
}

impl ArtistSongsView {
    pub(super) async fn add_also(&mut self, state: &State, user: Uuid) {
        let mut view = ArtistView { source: "ytmusic", browse_id: String::new(), name: String::new(), thumbnail_url: None, items: std::mem::take(&mut self.songs), complete: false };
        view.add_also(state, user).await;
        self.songs = view.items;
    }
}

impl ArtistView {
    pub(super) async fn add_also(&mut self, state: &State, user: Uuid) {
        let ids: Vec<String> = self.items.iter().map(|item| item.video_id.clone().unwrap_or_else(|| item.provider_id.clone())).collect();
        let named: Vec<plugins::mixed::Named> = self.items.iter().zip(&ids)
            .map(|(item, id)| (id.as_str(), item.title.as_str(), item.artist.as_deref(), item.album.as_deref().filter(|_| item.kind == "song"), item.explicit)).collect();
        let mut also = plugins::mixed::also_of_songs(state, user, &named).await;
        let bare = |art: &Option<String>| art.as_deref().is_none_or(|url| !plugins::links::real_art(url));
        let lacking: Vec<String> = self.items.iter().zip(&ids).filter(|(item, _)| bare(&item.thumbnail_url)).map(|(_, id)| id.clone()).collect();
        let arts = if lacking.is_empty() { std::collections::HashMap::new() } else { plugins::mixed::arts(state, user, &lacking).await };
        for (item, id) in self.items.iter_mut().zip(ids) {
            item.also = also.remove(&id).unwrap_or_default();
            item.importable |= item.kind == "song" && !item.also.is_empty();
            if bare(&item.thumbnail_url) { if let Some(art) = arts.get(&id) { item.thumbnail_url = Some(art.clone()); } }
        }
    }
}

#[derive(Serialize)]
pub(super) struct AlbumTrackView {
    position: u32,
    title: String,
    video_id: Option<String>,
    duration_seconds: Option<u32>,
    artist: Option<String>,
    artist_ids: Vec<String>,
    thumbnail_url: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    explicit: bool,
    importable: bool,
    library: Option<LibraryRef>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    also: Vec<serde_json::Value>,
}

pub(super) async fn album_view(db: &PgPool, user: Uuid, mut album: YtAlbum) -> Result<AlbumView, sqlx::Error> {
    clean_songs::keep(db, user, &mut album.tracks, |track| track.explicit).await;
    let rows: Vec<_> = album
        .tracks
        .iter()
        .map(|track| {
            let evidence = album_track_evidence(&album, track);
            PageRow {
                video_id: evidence.video_id,
                title: evidence.title,
                artist: evidence.artist,
                album: evidence.album,
                explicit: track.explicit,
            }
        })
        .collect();
    let library = library_refs(db, user, &rows).await?;
    let tracks = album
        .tracks
        .iter()
        .zip(library)
        .map(|(track, library)| AlbumTrackView {
            position: track.position,
            title: track.title.clone(),
            video_id: track.video_id.clone(),
            duration_seconds: track.duration_seconds,
            artist: track.artist.clone(),
            artist_ids: track.artist_ids.clone(),
            thumbnail_url: track.thumbnail_url.clone(),
            explicit: track.explicit,
            importable: album_track_source(&album, track).is_some(),
            library,
            also: Vec::new(),
        })
        .collect();
    Ok(AlbumView {
        source: "ytmusic",
        browse_id: album.browse_id,
        title: album.title,
        artist: album.artist,
        artist_ids: album.artist_ids,
        year: album.year,
        album_type: album.album_type,
        thumbnail_url: album.thumbnail_url,
        complete: album.complete,
        tracks,
        also: Vec::new(),
    })
}

fn not_configured() -> Response {
    error(
        StatusCode::SERVICE_UNAVAILABLE,
        "Catalog search is not configured.",
    )
}

fn busy() -> Response {
    error(
        StatusCode::SERVICE_UNAVAILABLE,
        "Catalog search is busy. Try again.",
    )
}

pub(super) async fn artist(
    AxumState(state): AxumState<State>,
    headers: HeaderMap,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
) -> Response {
    let session = match browser_session(&state, &headers, AUTH).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    if plugins::artist_id(&id) && query.is_none() {
        return plugins::artist(&state, &session, &id, plugins::Shown::All).await;
    }
    if !valid_yt_artist_id(&id) || query.is_some() {
        return error(StatusCode::BAD_REQUEST, "Invalid artist selection.");
    }
    let Some(origin) = catalog_origin() else {
        return not_configured();
    };
    let Ok(_permit) = acquire_slot().await.ok_or(()) else {
        return busy();
    };
    let db = state.db.clone();
    match checked_playback_operation(
        &state,
        &session,
        async {
            timeout(Duration::from_secs(12), async {
                let artist = query_artist(origin, &id).await?;
                let mut view = artist_view(&db, session.user_id, artist)
                    .await
                    .map_err(|_| ())?;
                view.add_also(&state, session.user_id).await;
                Ok::<_, ()>(view)
            })
            .await
            .map_err(|_| ())?
        },
        |_| {
            error(
                StatusCode::SERVICE_UNAVAILABLE,
                "This artist couldn’t load.",
            )
        },
        AUTH,
    )
    .await
    {
        Ok(artist) => Json(artist).into_response(),
        Err(response) => response,
    }
}

/// `GET /api/music/catalog/ytmusic/artist/{id}/songs`: the artist's full songs list with the
/// same item shape (importable + library state) as the artist page.
pub(super) async fn artist_songs(
    AxumState(state): AxumState<State>,
    headers: HeaderMap,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
) -> Response {
    let session = match browser_session(&state, &headers, AUTH).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    if plugins::artist_id(&id) && query.is_none() {
        return plugins::artist(&state, &session, &id, plugins::Shown::Songs).await;
    }
    if !valid_yt_artist_id(&id) || query.is_some() {
        return error(StatusCode::BAD_REQUEST, "Invalid artist selection.");
    }
    let Some(origin) = catalog_origin() else {
        return not_configured();
    };
    let Ok(_permit) = acquire_slot().await.ok_or(()) else {
        return busy();
    };
    let db = state.db.clone();
    match checked_playback_operation(
        &state,
        &session,
        async {
            timeout(ARTIST_SONGS_TIMEOUT, async {
                let songs = query_artist_songs(origin, &id).await?;
                let mut view = artist_songs_view(&db, session.user_id, songs)
                    .await
                    .map_err(|_| ())?;
                view.add_also(&state, session.user_id).await;
                Ok::<_, ()>(view)
            })
            .await
            .map_err(|_| ())?
        },
        |_| {
            error(
                StatusCode::SERVICE_UNAVAILABLE,
                "This artist’s songs couldn’t load.",
            )
        },
        AUTH,
    )
    .await
    {
        Ok(songs) => Json(songs).into_response(),
        Err(response) => response,
    }
}

/// `GET /api/music/catalog/ytmusic/artist/{id}/releases`: every album, single and EP, newest first,
/// with the same item shape as the artist page.
pub(super) async fn artist_releases(
    AxumState(state): AxumState<State>,
    headers: HeaderMap,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
) -> Response {
    let session = match browser_session(&state, &headers, AUTH).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    if plugins::artist_id(&id) && query.is_none() {
        return plugins::artist(&state, &session, &id, plugins::Shown::Releases).await;
    }
    if !valid_yt_artist_id(&id) || query.is_some() {
        return error(StatusCode::BAD_REQUEST, "Invalid artist selection.");
    }
    let Some(origin) = catalog_origin() else {
        return not_configured();
    };
    let Ok(_permit) = acquire_slot().await.ok_or(()) else {
        return busy();
    };
    let db = state.db.clone();
    match checked_playback_operation(
        &state,
        &session,
        async {
            timeout(ARTIST_SONGS_TIMEOUT, async {
                let (artist, complete) = query_artist_releases(origin, &id).await?;
                let mut view = artist_view(&db, session.user_id, artist)
                    .await
                    .map_err(|_| ())?;
                view.complete = complete;
                view.add_also(&state, session.user_id).await;
                Ok::<_, ()>(view)
            })
            .await
            .map_err(|_| ())?
        },
        |_| {
            error(
                StatusCode::SERVICE_UNAVAILABLE,
                "This artist’s releases could not load. Try again.",
            )
        },
        AUTH,
    )
    .await
    {
        Ok(releases) => Json(releases).into_response(),
        Err(response) => response,
    }
}

/// The catalog follows up to several playlist pages (one request per second) on a cold cache.
pub(super) async fn chart(
    AxumState(state): AxumState<State>,
    headers: HeaderMap,
    Path(slug): Path<String>,
    RawQuery(query): RawQuery,
) -> Response {
    let session = match browser_session(&state, &headers, AUTH).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    if !valid_chart_slug(&slug) || query.is_some() {
        return error(StatusCode::BAD_REQUEST, "Unknown chart.");
    }
    let Some(origin) = catalog_origin() else {
        return not_configured();
    };
    let Ok(_permit) = acquire_slot().await.ok_or(()) else {
        return busy();
    };
    let db = state.db.clone();
    match checked_playback_operation(
        &state,
        &session,
        async {
            timeout(ARTIST_SONGS_TIMEOUT, async {
                let songs = query_chart(origin, &slug).await?;
                artist_songs_view(&db, session.user_id, songs)
                    .await
                    .map_err(|_| ())
            })
            .await
            .map_err(|_| ())?
        },
        |_| error(StatusCode::SERVICE_UNAVAILABLE, "Charts are unavailable right now."),
        AUTH,
    )
    .await
    {
        Ok(songs) => Json(songs).into_response(),
        Err(response) => response,
    }
}

const ARTIST_SONGS_TIMEOUT: Duration = Duration::from_secs(30);

/// A live chart's rows in the shape station pages use. `Err` means the provider failed.
pub(super) async fn chart_songs(
    db: &PgPool,
    user: Uuid,
    slug: &str,
) -> Result<Vec<serde_json::Value>, ()> {
    let origin = catalog_origin().ok_or(())?;
    let _permit = acquire_slot().await.ok_or(())?;
    let songs = timeout(ARTIST_SONGS_TIMEOUT, query_chart(origin, slug))
        .await
        .map_err(|_| ())??;
    chart_view(db, user, songs, slug).await.map_err(|_| ())
}

/// A chart's songs as a station lists them, without what the listener blocked.
async fn chart_view(
    db: &PgPool,
    user: Uuid,
    songs: ArtistSongs,
    slug: &str,
) -> Result<Vec<serde_json::Value>, sqlx::Error> {
    let view = artist_songs_view(db, user, songs).await?;
    let artists = super::browser_home::blocked_artists(db, user).await?;
    let held = view.songs.iter().filter_map(|item| Some(item.library.as_ref()?.track_id));
    let blocked = super::taste::blocked_songs(db, user, held).await?;
    Ok(view
        .songs
        .into_iter()
        .filter(|item| item.kind == "song")
        .filter(|item| !super::browser_home::is_blocked(&artists, item.artist.as_deref().unwrap_or_default()))
        .filter(|item| !item.library.as_ref().is_some_and(|library| blocked.contains(&library.track_id)))
        .map(|item| {
            json!({
                "title": item.title, "artist": item.artist.unwrap_or_default(), "album": item.album,
                "explicit": item.explicit || item.library.as_ref().is_some_and(|library| library.explicit),
                "artworkUrl": item.thumbnail_url, "durationSec": item.duration_seconds,
                "artistIds": item.artist_ids, "videoId": item.video_id, "importable": item.importable,
                "library": item.library, "context": {"chartId": slug},
            })
        })
        .collect())
}

pub(super) async fn album(
    AxumState(state): AxumState<State>,
    headers: HeaderMap,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
) -> Response {
    let session = match browser_session(&state, &headers, AUTH).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    if !valid_album_browse_id(&id) || query.is_some() {
        return error(StatusCode::BAD_REQUEST, "Invalid album selection.");
    }
    if plugins::album_id(&id) {
        return plugins::album(&state, &session, &id).await;
    }
    let Some(origin) = catalog_origin() else {
        return not_configured();
    };
    let Ok(_permit) = acquire_slot().await.ok_or(()) else {
        return busy();
    };
    let db = state.db.clone();
    match checked_playback_operation(
        &state,
        &session,
        async {
            timeout(Duration::from_secs(12), async {
                let album = query_album(origin, &id).await?;
                let mut view = album_view(&db, session.user_id, album)
                    .await
                    .map_err(|_| ())?;
                view.add_also(&state, session.user_id).await;
                Ok::<_, ()>(view)
            })
            .await
            .map_err(|_| ())?
        },
        |_| {
            error(
                StatusCode::SERVICE_UNAVAILABLE,
                "This album couldn’t load.",
            )
        },
        AUTH,
    )
    .await
    {
        Ok(album) => Json(album).into_response(),
        Err(response) => response,
    }
}

/// Server-side context the selected video must appear in; never client metadata.
pub(super) enum SongContext {
    Search(String),
    Album(String),
    Artist(String),
    Chart(String),
}

/// All matching rows must agree, so duplicated occurrences cannot smuggle different metadata.
fn single_source(
    mut candidates: impl Iterator<Item = Option<(PinnedSong, Option<String>)>>,
) -> Result<(PinnedSong, Option<String>), StatusCode> {
    let first = candidates.next().flatten().ok_or(StatusCode::CONFLICT)?;
    for other in candidates {
        if other.is_none_or(|(source, _)| source.snapshot() != first.0.snapshot()) {
            return Err(StatusCode::CONFLICT);
        }
    }
    Ok(first)
}

async fn verify_in(
    origin: &url::Url,
    context: &SongContext,
    video_id: &str,
) -> Result<Resolved, StatusCode> {
    let unavailable = |_| StatusCode::SERVICE_UNAVAILABLE;
    match context {
        SongContext::Search(query) => {
            let page = ytmusic_search(origin, query, "song")
                .await
                .map_err(unavailable)?;
            let mut matches = page
                .results
                .into_iter()
                .filter(|row| row.provider_id == video_id);
            let row = matches.next().ok_or(StatusCode::CONFLICT)?;
            if matches.next().is_some() {
                return Err(StatusCode::CONFLICT);
            }
            let source = PinnedSong::from_snapshot(&json!({
                "version": 1, "provider": "ytmusic", "video_id": row.provider_id,
                "title": row.title, "artist": row.artist, "album": row.album,
                "music_video_type": row.music_video_type, "duration_seconds": row.duration_seconds,
                "artist_ids": row.artist_ids
            }))
            .ok_or(StatusCode::CONFLICT)?;
            Ok(Resolved {
                source,
                thumbnail_url: row.thumbnail_url,
                row_duration: true,
                search: None,
                explicit: row.explicit,
            })
        }
        SongContext::Album(id) => {
            let album = query_album(origin, id).await.map_err(unavailable)?;
            let rows: Vec<_> = album
                .tracks
                .iter()
                .filter(|track| track.video_id.as_deref() == Some(video_id))
                .map(|track| album_track_evidence(&album, track))
                .collect();
            resolve(origin, &rows).await
        }
        SongContext::Chart(slug) => {
            let chart = query_chart(origin, slug).await.map_err(unavailable)?;
            let rows: Vec<_> = chart
                .artist
                .items
                .iter()
                .filter(|item| item.video_id.as_deref() == Some(video_id))
                .filter_map(|item| artist_item_evidence(&chart.artist, item))
                .collect();
            resolve(origin, &rows).await
        }
        SongContext::Artist(id) => {
            let artist = query_artist(origin, id).await.map_err(unavailable)?;
            let rows: Vec<_> = artist
                .items
                .iter()
                .filter(|item| item.video_id.as_deref() == Some(video_id))
                .filter_map(|item| artist_item_evidence(&artist, item))
                .collect();
            if !rows.is_empty() {
                return resolve(origin, &rows).await;
            }
            // Not on the artist page itself: the artist's full songs list is the context.
            let songs = query_artist_songs(origin, id).await.map_err(unavailable)?;
            let rows: Vec<_> = songs
                .artist
                .items
                .iter()
                .filter(|item| item.video_id.as_deref() == Some(video_id))
                .filter_map(|item| artist_item_evidence(&songs.artist, item))
                .collect();
            resolve(origin, &rows).await
        }
    }
}

/// One lexical `<artist> <title>` song search, shared by duration and ATV-counterpart lookups.
pub(super) async fn song_search(origin: &url::Url, artist: &str, title: &str) -> Result<Page, StatusCode> {
    let mut query = format!("{artist} {title}")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    while query.len() > 256 {
        query.pop();
    }
    ytmusic_search(origin, query.trim_end(), "song")
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
}

/// Duration of the same video in search results; the matching row must itself be audio-verified.
fn search_duration(page: &Page, video_id: &str) -> Option<u32> {
    page.results
        .iter()
        .find(|hit| {
            hit.provider_id == video_id
                && hit.audio_verified
                && hit
                    .music_video_type
                    .as_deref()
                    .is_some_and(|kind| OFFICIAL_MUSIC_VIDEO_TYPES.contains(&kind))
        })
        .and_then(|hit| hit.duration_seconds)
        .filter(|duration| (1..=3600).contains(duration))
}

/// A verified context source before any ATV substitution.
pub(super) struct Resolved {
    source: PinnedSong,
    thumbnail_url: Option<String>,
    /// Whether the duration came from the context row itself rather than the video's search row.
    row_duration: bool,
    search: Option<Page>,
    /// The row is marked explicit.
    explicit: bool,
}

/// A song the catalog knows under the given title and artist, ready to be added from `query`.
pub(super) struct SongMatch {
    pub(super) video_id: String,
    pub(super) title: String,
    pub(super) artist: String,
    pub(super) album: Option<String>,
    pub(super) artwork_url: Option<String>,
    pub(super) duration: i32,
    pub(super) artist_ids: Vec<String>,
    pub(super) explicit: bool,
}

fn loose_words(value: &str) -> String {
    use unicode_normalization::{char::is_combining_mark, UnicodeNormalization};
    let (mut plain, mut depth) = (String::new(), 0u32);
    for c in value.to_lowercase().nfkd().filter(|c| !is_combining_mark(*c)) {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = depth.saturating_sub(1),
            _ if depth > 0 => {}
            '&' => plain.push_str(" and "),
            '\'' | '’' | '‘' => {}
            c if c.is_alphanumeric() => plain.push(c),
            _ => plain.push(' '),
        }
    }
    plain
        .split_whitespace()
        .filter(|word| !matches!(*word, "the" | "and" | "feat" | "ft" | "featuring"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Same title, and an artist that overlaps either way.
pub(super) fn same_song(title: &str, artist: &str, hit_title: &str, hit_artist: &str) -> bool {
    let (title, hit_title) = (loose_words(title), loose_words(hit_title));
    if title.is_empty() || title != hit_title {
        return false;
    }
    let (artist, hit_artist) = (loose_words(artist), loose_words(hit_artist));
    !artist.is_empty()
        && !hit_artist.is_empty()
        && (hit_artist.contains(&artist)
            || artist.contains(&hit_artist)
            || artist
                .split(' ')
                .any(|word| word.chars().count() > 2 && hit_artist.split(' ').any(|other| other == word)))
}

/// The cover of a chart's first song.
pub(super) async fn chart_artwork(slug: &str) -> Option<String> {
    let origin = catalog_origin()?;
    let _permit = acquire_slot().await?;
    let songs = timeout(ARTIST_SONGS_TIMEOUT, query_chart(origin, slug)).await.ok()?.ok()?;
    let items = songs.artist.items.into_iter();
    items.filter_map(|item| safe_thumbnail_url(item.thumbnail_url)).next()
}

/// The titles of an artist's best known songs, most played first; empty when the catalog doesn't
/// have the artist.
pub(super) async fn artist_hits(artist: &str) -> Result<Vec<String>, ()> {
    let origin = catalog_origin().ok_or(())?;
    let _permit = acquire_slot().await.ok_or(())?;
    timeout(Duration::from_secs(20), async {
        let Some(id) = search_artist_id(origin, artist).await? else {
            return Ok(Vec::new());
        };
        let page = query_artist(origin, &id).await?;
        Ok(page
            .items
            .into_iter()
            .filter(|item| item.kind == "song")
            .map(|item| item.title)
            .collect())
    })
    .await
    .map_err(|_| ())?
}

/// `Err` means the catalog could not be asked; `Ok(None)` means it doesn't have the song.
pub(super) async fn find_song(query: &str, title: &str, artist: &str) -> Result<Option<SongMatch>, ()> {
    let origin = catalog_origin().ok_or(())?;
    let _permit = acquire_slot().await.ok_or(())?;
    let page = timeout(Duration::from_secs(12), ytmusic_search(origin, query, "song"))
        .await
        .map_err(|_| ())??;
    Ok(page.results.into_iter().find_map(|row| {
        if !same_song(title, artist, &row.title, &row.artist) {
            return None;
        }
        // The same evidence admission will ask for, so a matched song is always addable.
        let source = PinnedSong::from_snapshot(&json!({
            "version": 1, "provider": "ytmusic", "video_id": row.provider_id,
            "title": row.title, "artist": row.artist, "album": row.album,
            "music_video_type": row.music_video_type, "duration_seconds": row.duration_seconds,
            "artist_ids": row.artist_ids
        }))?;
        Some(SongMatch {
            video_id: source.video_id,
            title: source.title,
            artist: source.artist,
            album: source.album,
            artwork_url: row.thumbnail_url,
            duration: source.duration,
            artist_ids: source.artist_ids,
            explicit: row.explicit,
        })
    }))
}

/// Resolves every matching context row (searching at most once for a missing duration); all
/// rows must agree, so duplicated occurrences cannot smuggle different metadata.
async fn resolve(origin: &url::Url, rows: &[Evidence<'_>]) -> Result<Resolved, StatusCode> {
    let mut duration = None;
    let mut search = None;
    if let Some(row) = rows.iter().find(|row| row.needs_duration()) {
        if let (Some(video_id), Some(artist)) = (row.video_id, row.artist) {
            let page = song_search(origin, artist, row.title).await?;
            duration = search_duration(&page, video_id);
            search = Some(page);
        }
    }
    let (source, thumbnail_url) = single_source(rows.iter().map(|row| match duration {
        Some(duration) if row.needs_duration() => row.with_duration(duration).verified(),
        _ => row.verified(),
    }))?;
    Ok(Resolved {
        row_duration: !rows.iter().any(|row| row.needs_duration()),
        source,
        thumbnail_url,
        search,
        explicit: rows.iter().any(|row| row.explicit),
    })
}

/// The unique audio-verified ATV upload of an OMV row's recording: same normalized title, at
/// least one shared artist id, and (when the context row carried one) a duration within 2s.
/// Without a row duration the match must be unambiguous on its own.
fn atv_counterpart(
    source: &PinnedSong,
    row_duration: bool,
    hits: &[SearchRow],
) -> Option<PinnedSong> {
    let title = normalize(&source.title);
    let mut found: Option<(&str, u32)> = None;
    for hit in hits {
        let Some(duration) = hit
            .duration_seconds
            .filter(|duration| (1..=3600).contains(duration))
        else {
            continue;
        };
        if !hit.audio_verified
            || hit.music_video_type.as_deref() != Some("MUSIC_VIDEO_TYPE_ATV")
            || !valid_video_id(&hit.provider_id)
            || hit.provider_id == source.video_id
            || normalize(&hit.title) != title
            || !hit
                .artist_ids
                .iter()
                .any(|id| source.artist_ids.contains(id))
            || (row_duration && i64::from(duration).abs_diff(i64::from(source.duration)) > 2)
        {
            continue;
        }
        match found {
            Some((known, _)) if known != hit.provider_id => return None,
            Some(_) => {}
            None => found = Some((&hit.provider_id, duration)),
        }
    }
    let (video_id, duration) = found?;
    PinnedSong::from_snapshot(&json!({
        "version": 1, "provider": "ytmusic", "video_id": video_id,
        "title": source.title, "artist": source.artist, "album": source.album,
        "music_video_type": "MUSIC_VIDEO_TYPE_ATV", "duration_seconds": duration,
        "artist_ids": source.artist_ids
    }))
}

/// The explicit upload of a recording whose selected source is a clean edit. Mint never
/// admits censored versions: when the row for `source` is not explicit and the same song
/// (normalized title, shared artist id, near-equal duration) has an explicit audio-verified
/// row, that row wins. For somebody on clean songs only it is the other way round.
fn explicit_counterpart(source: &PinnedSong, hits: &[SearchRow], clean: bool) -> Option<PinnedSong> {
    if hits.iter().any(|hit| hit.provider_id == source.video_id && hit.explicit != clean) {
        return None;
    }
    let title = normalize(&source.title);
    let hit = hits.iter().find(|hit| {
        hit.explicit != clean
            && hit.audio_verified
            && hit.provider_id != source.video_id
            && valid_video_id(&hit.provider_id)
            && hit.music_video_type.as_deref() == Some("MUSIC_VIDEO_TYPE_ATV")
            && normalize(&hit.title) == title
            && hit.artist_ids.iter().any(|id| source.artist_ids.contains(id))
            && hit
                .duration_seconds
                .is_some_and(|d| (1..=3600).contains(&d) && i64::from(d).abs_diff(i64::from(source.duration)) <= 5)
    })?;
    PinnedSong::from_snapshot(&json!({
        "version": 1, "provider": "ytmusic", "video_id": hit.provider_id,
        "title": hit.title, "artist": source.artist, "album": hit.album.clone().or_else(|| source.album.clone()),
        "music_video_type": "MUSIC_VIDEO_TYPE_ATV", "duration_seconds": hit.duration_seconds,
        "artist_ids": hit.artist_ids
    }))
}

/// Music videos often carry intros/outros that fail the worker's duration check, so an OMV
/// selection is admitted as its official audio upload when one is found; otherwise (including
/// search failures) the OMV source is kept. A clean edit is then swapped for its explicit twin,
/// or the explicit one for its `clean` twin.
async fn prefer_atv(origin: &url::Url, resolved: Resolved, clean: bool) -> Picked {
    let Resolved {
        source,
        thumbnail_url,
        row_duration,
        search,
        explicit,
    } = resolved;
    let page = match search {
        Some(page) => Some(page),
        None => timeout(
            Duration::from_secs(5),
            song_search(origin, &source.artist, &source.title),
        )
        .await
        .ok()
        .and_then(Result::ok),
    };
    let Some(page) = page else {
        return Picked { source, artwork: thumbnail_url, explicit: explicit.then_some(true) };
    };
    let chosen = source.video_id.clone();
    let source = if source.music_video_type == "MUSIC_VIDEO_TYPE_OMV" {
        atv_counterpart(&source, row_duration, &page.results).unwrap_or(source)
    } else {
        source
    };
    let source = explicit_counterpart(&source, &page.results, clean).unwrap_or(source);
    let explicit = page
        .results
        .iter()
        .find(|hit| hit.provider_id == source.video_id)
        .map(|hit| hit.explicit)
        .or((explicit && source.video_id == chosen).then_some(true));
    Picked { source, artwork: thumbnail_url, explicit }
}

/// The upload Mint will add.
pub(super) struct Picked {
    pub(super) source: PinnedSong,
    /// Its validated cover image, which is not part of the source's snapshot.
    pub(super) artwork: Option<String>,
    /// None when the catalog didn't say.
    pub(super) explicit: Option<bool>,
}

pub(super) async fn verified_source(
    context: &SongContext,
    video_id: &str,
    clean: bool,
) -> Result<Picked, StatusCode> {
    let origin = catalog_origin().ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    let _permit = acquire_slot()
        .await
        .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    let limit = match context {
        SongContext::Artist(_) | SongContext::Chart(_) => ARTIST_SONGS_TIMEOUT,
        _ => Duration::from_secs(12),
    };
    let resolved = timeout(limit, verify_in(origin, context, video_id))
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)??;
    Ok(prefer_atv(origin, resolved, clean).await)
}

#[cfg(test)]
pub(super) async fn verify_and_pick(
    origin: &url::Url,
    context: &SongContext,
    video_id: &str,
    clean: bool,
) -> Result<Picked, StatusCode> {
    Ok(prefer_atv(origin, verify_in(origin, context, video_id).await?, clean).await)
}

pub(super) struct AlbumCandidate {
    /// The album page's video id; results stay keyed by it even after ATV substitution.
    pub(super) video_id: String,
    pub(super) source: Option<(PinnedSong, Option<String>)>,
    pub(super) explicit: Option<bool>,
}

/// Distinct album videos in track order; conflicting duplicates are not importable.
fn album_candidates(album: &YtAlbum) -> Vec<AlbumCandidate> {
    let mut candidates: Vec<AlbumCandidate> = Vec::new();
    for track in &album.tracks {
        let Some(video_id) = track.video_id.as_deref().filter(|id| valid_video_id(id)) else {
            continue;
        };
        let source = album_track_source(album, track);
        if let Some(known) = candidates.iter_mut().find(|c| c.video_id == video_id) {
            if known.source.as_ref().map(|(s, _)| s.snapshot())
                != source.as_ref().map(|(s, _)| s.snapshot())
            {
                known.source = None;
            }
            continue;
        }
        candidates.push(AlbumCandidate {
            video_id: video_id.to_owned(),
            source,
            explicit: track.explicit.then_some(true),
        });
    }
    candidates
}

const SUBSTITUTION_CONCURRENCY: usize = 4;

/// Swaps OMV album tracks for their ATV uploads with bounded concurrency; anything unresolved by
/// `deadline` keeps its OMV source.
async fn substitute_album_candidates(
    origin: &url::Url,
    candidates: Vec<AlbumCandidate>,
    deadline: tokio::time::Instant,
    clean: bool,
) -> Vec<AlbumCandidate> {
    use futures_util::StreamExt;
    futures_util::stream::iter(candidates)
        .map(|candidate| async move {
            let Some((source, thumbnail_url)) = candidate.source else {
                return candidate;
            };
            let resolved = Resolved {
                source,
                thumbnail_url,
                row_duration: true,
                search: None,
                explicit: candidate.explicit == Some(true),
            };
            let fallback = Picked {
                source: resolved.source.clone(),
                artwork: resolved.thumbnail_url.clone(),
                explicit: candidate.explicit,
            };
            let picked = tokio::time::timeout_at(deadline, prefer_atv(origin, resolved, clean))
                .await
                .unwrap_or(fallback);
            AlbumCandidate {
                video_id: candidate.video_id,
                source: Some((picked.source, picked.artwork)),
                explicit: picked.explicit,
            }
        })
        .buffered(SUBSTITUTION_CONCURRENCY)
        .collect()
        .await
}

/// One catalog album fetch for bulk admission, plus bounded ATV lookups for OMV tracks. With
/// `clean`, songs known to be explicit only are left out.
pub(super) async fn verified_album_candidates(
    album_id: &str,
    deadline: tokio::time::Instant,
    clean: bool,
) -> Result<Vec<AlbumCandidate>, StatusCode> {
    let origin = catalog_origin().ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    let _permit = acquire_slot()
        .await
        .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    let album = timeout(Duration::from_secs(12), query_album(origin, album_id))
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let deadline = deadline.min(tokio::time::Instant::now() + Duration::from_secs(20));
    let mut found = substitute_album_candidates(origin, album_candidates(&album), deadline, clean).await;
    if clean {
        found.retain(|candidate| candidate.explicit != Some(true));
    }
    Ok(found)
}

fn link_input(raw: Option<String>, keys: &[&str]) -> Option<Vec<String>> {
    let raw = raw?;
    if raw.len() > 2048 {
        return None;
    }
    let mut values: Vec<Option<String>> = vec![None; keys.len()];
    for (key, value) in url::form_urlencoded::parse(raw.as_bytes()) {
        let index = keys.iter().position(|known| *known == key.as_ref())?;
        if values[index].replace(value.into_owned()).is_some() {
            return None;
        }
    }
    values
        .into_iter()
        .map(|value| {
            value.filter(|value| {
                value.len() <= MAX_LINK_TEXT
                    && !value.trim().is_empty()
                    && !value.chars().any(char::is_control)
            })
        })
        .collect()
}

/// Most common verified artist id across acquired tracks credited to this library artist.
pub(super) async fn snapshot_artist_id(db: &PgPool, name: &str) -> Result<Option<String>, sqlx::Error> {
    let ids: Vec<String> = sqlx::query_scalar(
        "SELECT a.id FROM (
           SELECT j.source_snapshot->'artist_ids' AS ids
           FROM tracks t JOIN acquisition_jobs j ON j.track_id=t.id
           WHERE lower(regexp_replace(btrim(t.artist),'\\s+',' ','g'))=$1
             AND jsonb_typeof(j.source_snapshot->'artist_ids')='array'
           LIMIT 1000
         ) s CROSS JOIN LATERAL jsonb_array_elements_text(s.ids) WITH ORDINALITY AS a(id,position)
         GROUP BY a.id ORDER BY count(*) DESC,min(a.position),a.id LIMIT 16",
    )
    .bind(normalize(name))
    .fetch_all(db)
    .await?;
    Ok(ids.into_iter().find(|id| valid_artist_browse_id(id)))
}

pub(super) async fn search_artist_id(origin: &url::Url, name: &str) -> Result<Option<String>, ()> {
    let wanted = normalize(name);
    let page = ytmusic_search(origin, &wanted, "artist").await?;
    Ok(page
        .results
        .into_iter()
        .find(|row| normalize(&row.title) == wanted && valid_artist_browse_id(&row.provider_id))
        .map(|row| row.provider_id))
}

/// The album of a song. A song with guests names them too, but the album is the first one's.
async fn album_id_of(origin: &url::Url, artist: &str, album: &str) -> Result<Option<String>, ()> {
    let found = search_album_id(origin, artist, album).await?;
    let lead = artist.split([',', '&']).next().unwrap_or_default().trim();
    if found.is_some() || lead.is_empty() || lead == artist.trim() {
        return Ok(found);
    }
    search_album_id(origin, lead, album).await
}

pub(super) async fn search_album_id(
    origin: &url::Url,
    artist: &str,
    album: &str,
) -> Result<Option<String>, ()> {
    let (artist, album) = (normalize(artist), normalize(album));
    let page = ytmusic_search(origin, &format!("{album} {artist}"), "album").await?;
    Ok(page
        .results
        .into_iter()
        .find(|row| {
            normalize(&row.title) == album
                && normalize(&row.artist) == artist
                && valid_album_browse_id(&row.provider_id)
        })
        .map(|row| row.provider_id))
}

fn link(browse_id: Option<String>) -> Response {
    Json(json!({ "browseId": browse_id })).into_response()
}

fn link_unavailable() -> Response {
    error(
        StatusCode::SERVICE_UNAVAILABLE,
        "This link couldn’t load.",
    )
}

pub(super) async fn artist_link(
    AxumState(state): AxumState<State>,
    headers: HeaderMap,
    RawQuery(query): RawQuery,
) -> Response {
    let session = match browser_session(&state, &headers, AUTH).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    let Some([name]) = link_input(query, &["name"]).and_then(|v| <[String; 1]>::try_from(v).ok())
    else {
        return error(StatusCode::BAD_REQUEST, "Invalid artist selection.");
    };
    let db = state.db.clone();
    let stored = checked_playback_operation(
        &state,
        &session,
        async {
            timeout(IO_TIMEOUT, snapshot_artist_id(&db, &name))
                .await
                .map_err(|_| ())?
                .map_err(|_| ())
        },
        |_| link_unavailable(),
        AUTH,
    )
    .await;
    match stored {
        Ok(Some(id)) => return link(Some(id)),
        Ok(None) => {}
        Err(response) => return response,
    }
    // Songs of a plugin that are linked lead to the artist that describes them.
    if let Some(id) = plugins::mixed::described_artist(&state, &name).await.filter(|id| valid_artist_browse_id(id) || plugins::artist_id(id)) {
        return link(Some(id));
    }
    if let Some(id) = plugins::page_of(&state, &name, None).await {
        return link(Some(id));
    }
    if browser_catalog_search::music_off() {
        return link(None);
    }
    let Some(origin) = catalog_origin() else {
        return not_configured();
    };
    let Ok(_permit) = acquire_slot().await.ok_or(()) else {
        return busy();
    };
    match checked_playback_operation(
        &state,
        &session,
        async {
            timeout(Duration::from_secs(12), search_artist_id(origin, &name))
                .await
                .map_err(|_| ())?
        },
        |_| link_unavailable(),
        AUTH,
    )
    .await
    {
        Ok(id) => link(id),
        Err(response) => response,
    }
}

pub(super) async fn album_link(
    AxumState(state): AxumState<State>,
    headers: HeaderMap,
    RawQuery(query): RawQuery,
) -> Response {
    let session = match browser_session(&state, &headers, AUTH).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    let Some([artist, album]) =
        link_input(query, &["artist", "album"]).and_then(|v| <[String; 2]>::try_from(v).ok())
    else {
        return error(StatusCode::BAD_REQUEST, "Invalid album selection.");
    };
    if let Some(id) = plugins::page_of(&state, &album, Some(&artist)).await {
        return link(Some(id));
    }
    if browser_catalog_search::music_off() {
        return link(None);
    }
    let Some(origin) = catalog_origin() else {
        return not_configured();
    };
    let Ok(_permit) = acquire_slot().await.ok_or(()) else {
        return busy();
    };
    match checked_playback_operation(
        &state,
        &session,
        async {
            timeout(
                Duration::from_secs(12),
                album_id_of(origin, &artist, &album),
            )
            .await
            .map_err(|_| ())?
        },
        |_| link_unavailable(),
        AUTH,
    )
    .await
    {
        Ok(id) => link(id),
        Err(response) => response,
    }
}

#[cfg(test)]
#[path = "catalog_pages_tests.rs"]
mod tests;
