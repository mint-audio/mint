//! Conservative source resolution for explicitly confirmed metadata imports.

use std::{fmt, sync::Arc, time::Duration};

use anyhow::Result;
use futures_util::StreamExt;
use serde_json::{json, Value};
use sqlx::{Postgres, Row, Transaction};
use url::Url;

use super::{
    db::enqueue_bulk_in,
    import_match,
    suppliers::{Offer, Suppliers},
    EnqueueResult, PinnedSong,
};

const BODY_LIMIT: usize = 1_000_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportMetadata {
    pub title: String,
    pub artists: Vec<String>,
    pub album: Option<String>,
    pub duration_ms: Option<i32>,
    pub isrc: Option<String>,
}

/// Evidence can only be constructed by resolving the bound metadata.
#[derive(Clone, Debug)]
pub struct VerifiedImport {
    metadata: ImportMetadata,
    source: Source,
    thumbnail_url: Option<String>,
    explicit: bool,
}

#[derive(Clone)]
enum Source {
    Catalog(PinnedSong),
    /// A plugin's song by its ID, and who can add it.
    Plugin(String, Arc<dyn Suppliers>),
}

impl fmt::Debug for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Catalog(source) => source.fmt(f),
            Self::Plugin(id, _) => f.debug_tuple("Plugin").field(id).finish(),
        }
    }
}

impl VerifiedImport {
    pub fn matches(&self, metadata: &ImportMetadata) -> bool {
        &self.metadata == metadata
    }

    /// Cover from the verified catalog row, used as the album cover on import.
    pub fn thumbnail_url(&self) -> Option<&str> {
        self.thumbnail_url.as_deref()
    }

    /// An explicit source pin must match the independently verified source exactly.
    pub fn matches_video_id(&self, video_id: &str) -> bool {
        matches!(&self.source, Source::Catalog(source) if source.video_id == video_id)
    }
}

#[derive(Debug)]
pub enum ImportResolution {
    Resolved(Box<VerifiedImport>),
    Pending,
    Review,
    ProviderUnavailable,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ImportAdmission {
    Admitted { track_id: String },
    Review,
    Unauthorized,
}

fn valid_text(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= 512 && !value.chars().any(char::is_control)
}

fn valid_metadata(item: &ImportMetadata) -> bool {
    valid_text(&item.title)
        && !item.artists.is_empty()
        && item.artists.len() <= 16
        && item.artists.iter().all(|artist| valid_text(artist))
        && item.album.as_deref().is_none_or(valid_text)
        && item
            .duration_ms
            // A pasted list has no lengths.
            .is_none_or(|ms| (1_000..=3_600_000).contains(&ms))
        && item
            .isrc
            .as_deref()
            .is_none_or(|value| valid_text(value) && value.len() <= 32)
}

/// An eligible catalog row: whether it is marked explicit, how well it matches, and its evidence.
type Match = (bool, f64, PinnedSong, Option<String>);

/// How far the length may differ when a row is taken for its album.
const ALBUM_SONG_LENGTH: u32 = 5;

/// Whether `source` is the song on the very album that was asked for. The same song is often on
/// compilations too, with another name and cover.
fn on_album(item: &ImportMetadata, source: &PinnedSong) -> bool {
    import_match::same_album(item.album.as_deref(), source.album.as_deref())
        && import_match::core_title(&item.title) == import_match::core_title(&source.title)
        && import_match::artist_similarity(&item.artists, &source.artist) >= 1.0
        && item.duration_ms.is_none_or(|ms| (ms / 1000).abs_diff(source.duration) <= ALBUM_SONG_LENGTH)
}

/// Whether a catalog row is marked explicit, its evidence and its cover, if Mint may use it at all.
fn eligible(row: &Value) -> Option<(bool, PinnedSong, Option<String>)> {
    if row.get("source").and_then(Value::as_str) != Some("ytmusic")
        || row.get("kind").and_then(Value::as_str) != Some("song")
        || row.get("audio_verified").and_then(Value::as_bool) != Some(true)
        || row.get("provider_id") != row.get("video_id")
    {
        return None;
    }
    let source = PinnedSong::from_snapshot(&json!({
        "version": 1, "provider": "ytmusic", "video_id": row["video_id"],
        "music_video_type": row["music_video_type"], "duration_seconds": row["duration_seconds"],
        "title": row["title"], "artist": row["artist"], "album": row["album"],
        "artist_ids": row["artist_ids"]
    }))?;
    let explicit = row.get("explicit").and_then(Value::as_bool) == Some(true);
    let thumbnail = row
        .get("thumbnail_url")
        .and_then(Value::as_str)
        .filter(|url| url.len() <= 2048 && url.starts_with("https://"))
        .map(str::to_owned);
    Some((explicit, source, thumbnail))
}

/// Every verified row that stands for `item`, best first. Censored edits are never preferred:
/// an explicit match outranks any clean one.
fn matches(item: &ImportMetadata, page: &Value) -> Vec<Match> {
    let Some(rows) = page
        .get("results")
        .and_then(Value::as_array)
        .filter(|rows| rows.len() <= 30)
    else {
        return Vec::new();
    };
    let wanted = import_match::Wanted {
        title: &item.title,
        artists: &item.artists,
        album: item.album.as_deref(),
        duration_ms: item.duration_ms,
    };
    let mut found: Vec<Match> = rows
        .iter()
        .filter_map(|row| {
            let (explicit, source, thumbnail) = eligible(row)?;
            let score = import_match::score(
                &wanted,
                &import_match::Offered {
                    title: &source.title,
                    artist: &source.artist,
                    album: source.album.as_deref(),
                    seconds: Some(i64::from(source.duration)),
                    official_audio: source.is_album_audio(),
                },
            )?;
            Some((explicit, score, source, thumbnail))
        })
        .collect();
    // Stable, so equally good rows keep the catalog's own order.
    found.sort_by(|a, b| {
        b.0.cmp(&a.0).then(on_album(item, &b.2).cmp(&on_album(item, &a.2))).then(b.1.total_cmp(&a.1))
    });
    found
}

fn select(item: &ImportMetadata, page: &Value, clean: bool) -> Option<VerifiedImport> {
    let (explicit, _, source, thumbnail_url) =
        matches(item, page).into_iter().find(|(explicit, ..)| !(clean && *explicit))?;
    Some(VerifiedImport { metadata: item.clone(), source: Source::Catalog(source), thumbnail_url, explicit })
}

/// Other official uploads of exactly this recording, best first: the same song name by the same
/// lead artist, within `tolerance` seconds. Each carries its own fresh catalog evidence.
fn same_recording(wanted: &PinnedSong, page: &Value, tolerance: u32, clean: bool) -> Vec<PinnedSong> {
    let item = recording(wanted);
    matches(&item, page)
        .into_iter()
        .filter(|(explicit, ..)| !(clean && *explicit))
        .map(|(_, _, source, _)| source)
        .filter(|source| {
            source.video_id != wanted.video_id
                && import_match::core_title(&source.title) == import_match::core_title(&wanted.title)
                && import_match::artist_similarity(&item.artists, &source.artist) >= 1.0
                && source.duration.abs_diff(wanted.duration) <= tolerance
        })
        .collect()
}

fn recording(source: &PinnedSong) -> ImportMetadata {
    ImportMetadata {
        title: source.title.clone(),
        artists: credited(&source.artist),
        album: source.album.clone(),
        duration_ms: Some(source.duration.saturating_mul(1000)),
        isrc: None,
    }
}

/// Asks the catalog for other official uploads of `wanted`. Empty when there are none or the
/// catalog can't say; callers then carry on with what they have. `clean` leaves explicit ones out.
pub(super) async fn other_uploads(
    origin: &str,
    wanted: &PinnedSong,
    tolerance: u32,
    clean: bool,
) -> Vec<PinnedSong> {
    let item = recording(wanted);
    if !valid_metadata(&item) {
        return Vec::new();
    }
    let Some((client, url)) = catalog(Some(origin)) else {
        return Vec::new();
    };
    let mut found: Vec<PinnedSong> = Vec::new();
    for query in queries(&item).into_iter().take(2) {
        let Ok(Some(page)) = search_page(&client, &url, &query, "song").await else {
            continue;
        };
        for source in same_recording(wanted, &page, tolerance, clean) {
            if !found.iter().any(|known| known.video_id == source.video_id) {
                found.push(source);
            }
        }
        if !found.is_empty() {
            break;
        }
    }
    found
}

/// A version of a song somebody can pick instead of the one Mint has.
#[derive(Clone, Debug)]
pub struct Version {
    pub source: PinnedSong,
    pub thumbnail_url: Option<String>,
    pub explicit: bool,
}

/// More than this is a search, not a choice.
const VERSIONS: usize = 8;

/// Versions of a song in `pages`, live ones and remixes too: the same kind as `title` first.
fn select_versions(title: &str, artists: &[String], pages: &[Value]) -> Vec<Version> {
    let mut found: Vec<Version> = Vec::new();
    for row in pages.iter().filter_map(|page| page["results"].as_array()).flatten() {
        let Some((explicit, source, thumbnail_url)) = eligible(row) else {
            continue;
        };
        if import_match::title_similarity(title, &source.title) >= 0.7
            && import_match::artist_similarity(artists, &source.artist) > 0.0
            && !found.iter().any(|known| known.source.video_id == source.video_id)
        {
            found.push(Version { source, thumbnail_url, explicit });
        }
    }
    let wanted = import_match::version_flags(title);
    found.sort_by_key(|version| import_match::version_flags(&version.source.title) != wanted);
    found.truncate(VERSIONS);
    found
}

/// Official versions of a song to choose from, with fresh evidence. None when the catalog can't
/// say.
pub async fn versions(origin: &str, title: &str, artist: &str) -> Option<Vec<Version>> {
    let artists = credited(artist);
    if !valid_text(title) || artists.is_empty() {
        return Some(Vec::new());
    }
    let (client, url) = catalog(Some(origin))?;
    let item = ImportMetadata {
        title: title.to_owned(),
        artists,
        album: None,
        duration_ms: None,
        isrc: None,
    };
    let (mut pages, mut answered) = (Vec::new(), false);
    for query in queries(&item).into_iter().take(2) {
        if let Ok(page) = search_page(&client, &url, &query, "song").await {
            answered = true;
            pages.extend(page);
        }
    }
    answered.then(|| select_versions(title, &item.artists, &pages))
}

/// The names in a `A, B & C` credit.
pub fn credited(artist: &str) -> Vec<String> {
    artist
        .split([',', '&'])
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
        .take(16)
        .collect()
}

/// Words that mark an official upload which isn't the music video itself.
const NOT_THE_VIDEO: [&str; 8] = [
    "audio", "lyric", "lyrics", "visualizer", "visualiser", "behind the scenes", "making of", "teaser",
];

/// The song's official music video in a page of video results.
fn select_video(title: &str, artists: &[String], seconds: u32, page: &Value) -> Option<String> {
    let mut plain = None;
    for row in page["results"].as_array()? {
        let (Some(name), Some(artist), Some(id), Some(length)) = (
            row["title"].as_str(),
            row["artist"].as_str(),
            row["video_id"].as_str().filter(|id| super::valid_video_id(id)),
            row["duration_seconds"].as_u64(),
        ) else {
            continue;
        };
        let words = format!(" {} ", import_match::fold(name));
        if row["music_video_type"] != "MUSIC_VIDEO_TYPE_OMV"
            || import_match::core_title(name) != import_match::core_title(title)
            || import_match::version_flags(name) != import_match::version_flags(title)
            || import_match::artist_similarity(artists, artist) < 1.0
            || NOT_THE_VIDEO.iter().any(|word| words.contains(&format!(" {word} ")))
            // Films around a song run long; excerpts and shorts are not the video.
            || !(u64::from(seconds) / 2..=1200).contains(&length)
        {
            continue;
        }
        if words.contains(" video ") {
            return Some(id.to_owned());
        }
        plain.get_or_insert_with(|| id.to_owned());
    }
    plain
}

/// The official music video of a song, if it has one. An error when the catalog can't say.
pub(super) async fn music_video(
    origin: &str,
    title: &str,
    artist: &str,
    seconds: u32,
) -> Result<Option<String>, ()> {
    let artists = credited(artist);
    if !valid_text(title) || artists.is_empty() {
        return Ok(None);
    }
    let mut query = format!("{artist} {} official video", import_match::core_title(title));
    while query.len() > 256 {
        query.remove(0);
    }
    let (client, url) = catalog(Some(origin)).ok_or(())?;
    Ok(search_page(&client, &url, &query, "video")
        .await?
        .and_then(|page| select_video(title, &artists, seconds, &page)))
}

fn queries(item: &ImportMetadata) -> Vec<String> {
    let lead = item.artists.first().map(String::as_str).unwrap_or_default();
    let mut all = vec![
        format!("{} {}", item.artists.join(" "), item.title),
        format!("{} {}", lead, import_match::core_title(&item.title)),
        format!("{} {}", import_match::core_title(&item.title), lead),
        import_match::core_title(&item.title),
    ];
    all.retain(|q| !q.trim().is_empty() && q.len() <= 256);
    let mut seen = std::collections::HashSet::new();
    all.retain(|q| seen.insert(q.clone()));
    all
}

async fn search_page(
    client: &reqwest::Client,
    base: &Url,
    query: &str,
    kind: &str,
) -> Result<Option<Value>, ()> {
    let mut url = base.clone();
    url.query_pairs_mut()
        .append_pair("q", query)
        .append_pair("source", "ytmusic")
        .append_pair("kind", kind)
        .append_pair("limit", "30")
        .append_pair("mode", "lexical");
    let Ok(response) = client
        .get(url)
        .header("accept-encoding", "identity")
        .send()
        .await
    else {
        return Err(());
    };
    if !response.status().is_success()
        || response
            .content_length()
            .is_some_and(|length| length > BODY_LIMIT as u64)
        || response
            .headers()
            .get(reqwest::header::CONTENT_ENCODING)
            .is_some_and(|encoding| encoding.as_bytes() != b"identity")
    {
        return Err(());
    }
    let mut stream = response.bytes_stream();
    let mut body = Vec::new();
    while let Some(chunk) = stream.next().await {
        let Ok(chunk) = chunk else {
            return Err(());
        };
        if body.len() + chunk.len() > BODY_LIMIT {
            return Err(());
        }
        body.extend_from_slice(&chunk);
    }
    let Ok(page) = serde_json::from_slice::<Value>(&body) else {
        return Err(());
    };
    if page.get("has_more").and_then(Value::as_bool).is_none()
        || page
            .get("results")
            .and_then(Value::as_array)
            .is_none_or(|rows| rows.len() > 30)
    {
        return Err(());
    }
    if page.get("has_more").and_then(Value::as_bool) == Some(false)
        && page
            .get("results")
            .and_then(Value::as_array)
            .is_some_and(Vec::is_empty)
    {
        return Ok(None);
    }
    Ok(Some(page))
}

/// The catalog's search endpoint and a client that talks to nothing else.
fn catalog(origin: Option<&str>) -> Option<(reqwest::Client, Url)> {
    let mut url = origin.and_then(|s| Url::parse(s).ok()).filter(|url| {
        matches!(url.scheme(), "http" | "https")
            && url.host().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.path() == "/"
            && url.query().is_none()
            && url.fragment().is_none()
    })?;
    url.set_path("/v1/search");
    let client = reqwest::Client::builder()
        .no_proxy()
        .no_gzip()
        .no_deflate()
        .no_brotli()
        .no_zstd()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(12))
        .build()
        .ok()?;
    Some((client, url))
}

fn album_query(item: &ImportMetadata) -> Option<String> {
    let query = format!("{} {} {}", item.artists.first()?, import_match::core_title(&item.title), item.album.as_deref()?);
    (query.len() <= 256).then_some(query)
}

/// Asks once more with the album's name when `found` is the song on another album.
async fn from_album(
    client: &reqwest::Client,
    url: &Url,
    item: &ImportMetadata,
    found: &VerifiedImport,
    clean: bool,
) -> Option<VerifiedImport> {
    let Source::Catalog(source) = &found.source else { return None };
    if on_album(item, source) {
        return None;
    }
    let page = search_page(client, url, &album_query(item)?, "song").await.ok()??;
    select(item, &page, clean)
        .filter(|other| other.explicit >= found.explicit)
        .filter(|other| matches!(&other.source, Source::Catalog(source) if on_album(item, source)))
}

/// A cover for a saved song, and the album it belongs to.
pub(super) struct Cover {
    pub album: Option<String>,
    pub artwork: String,
}

/// The cover of `source` in the catalog. With `wanted`, what an import asked for, the album it named is
/// preferred over the one the song was found on. An error when the catalog can't say.
pub(super) async fn cover(
    origin: &str,
    source: &PinnedSong,
    wanted: Option<&ImportMetadata>,
) -> Result<Option<Cover>, ()> {
    let (client, url) = catalog(Some(origin)).ok_or(())?;
    let item = recording(source);
    let mut own = None;
    let asked = wanted.and_then(album_query).into_iter().chain(album_query(&item)).chain(queries(&item).into_iter().take(1));
    let mut seen = std::collections::HashSet::new();
    for query in asked.filter(|query| seen.insert(query.clone())).collect::<Vec<_>>() {
        let Some(page) = search_page(&client, &url, &query, "song").await? else { continue };
        if let Some(cover) = wanted.and_then(|wanted| album_cover(wanted, &page)) {
            return Ok(Some(cover));
        }
        own = own.or_else(|| own_cover(&item, source, &page));
        // Without another album to look for, the first cover will do.
        if own.is_some() && wanted.is_none() {
            break;
        }
    }
    Ok(own)
}

fn album_cover(wanted: &ImportMetadata, page: &Value) -> Option<Cover> {
    matches(wanted, page)
        .into_iter()
        .find(|(_, _, found, artwork)| artwork.is_some() && on_album(wanted, found))
        .and_then(|(_, _, found, artwork)| Some(Cover { album: found.album, artwork: artwork? }))
}

fn own_cover(item: &ImportMetadata, source: &PinnedSong, page: &Value) -> Option<Cover> {
    let rows: Vec<_> = page["results"].as_array()?.iter().filter_map(eligible).collect();
    rows.iter()
        .find(|(_, found, artwork)| artwork.is_some() && found.video_id == source.video_id)
        .or_else(|| {
            // Any song of the album wears the same cover.
            rows.iter().find(|(_, found, artwork)| {
                artwork.is_some()
                    && found.album.is_some()
                    && found.album == source.album
                    && import_match::artist_similarity(&item.artists, &found.artist) >= 1.0
            })
        })
        .and_then(|(_, _, artwork)| Some(Cover { album: source.album.clone(), artwork: artwork.clone()? }))
}

/// Search the configured catalog only. Metadata supplied by an import is not source evidence.
/// `clean` is for members who only get clean songs.
pub async fn resolve_import(origin: Option<&str>, item: &ImportMetadata, clean: bool) -> ImportResolution {
    if !valid_metadata(item) {
        return ImportResolution::Review;
    }
    let Some((client, url)) = catalog(origin) else {
        return ImportResolution::ProviderUnavailable;
    };
    let mut any = false;
    for query in queries(item) {
        match search_page(&client, &url, &query, "song").await {
            Err(()) => return ImportResolution::ProviderUnavailable,
            Ok(None) => {}
            Ok(Some(page)) => {
                any = true;
                if let Some(verified) = select(item, &page, clean) {
                    let better = from_album(&client, &url, item, &verified, clean).await;
                    return ImportResolution::Resolved(Box::new(better.unwrap_or(verified)));
                }
            }
        }
    }
    if any { ImportResolution::Review } else { ImportResolution::Pending }
}

/// Where imported songs may come from.
#[derive(Clone, Copy)]
pub struct Sources<'a> {
    pub catalog: Option<&'a str>,
    /// Whether songs of the catalog may be downloaded.
    pub authorized: bool,
    pub plugins: Option<&'a Arc<dyn Suppliers>>,
}

impl Sources<'_> {
    pub async fn any(&self) -> bool {
        self.authorized
            || match self.plugins {
                Some(plugins) => plugins.any().await,
                None => false,
            }
    }

    /// The catalog's song where it has one, and otherwise the best of the plugins'.
    pub async fn resolve(&self, item: &ImportMetadata, clean: bool) -> ImportResolution {
        let first = match self.authorized {
            true => Some(resolve_import(self.catalog, item, clean).await),
            false => None,
        };
        let asks = matches!(first, None | Some(ImportResolution::Review | ImportResolution::Pending));
        let Some(plugins) = self.plugins.filter(|_| asks && valid_metadata(item)) else {
            return first.unwrap_or(ImportResolution::Review);
        };
        match (resolve_plugins(plugins, item, clean).await, first) {
            (found @ ImportResolution::Resolved(_), _) | (found, None) => found,
            // A plugin that is down doesn't change what the catalog said.
            (_, Some(first)) => first,
        }
    }
}

async fn resolve_plugins(
    plugins: &Arc<dyn Suppliers>,
    item: &ImportMetadata,
    clean: bool,
) -> ImportResolution {
    let (mut answered, mut failed) = (0, 0);
    let mut asked = std::collections::HashSet::new();
    for query in queries(item) {
        // The same words in another order find nothing new there.
        let mut words: Vec<_> = import_match::fold(&query).split(' ').map(str::to_owned).collect();
        words.sort_unstable();
        if !asked.insert(words) {
            continue;
        }
        let offers = plugins.search(&query).await;
        answered += offers.answered;
        failed += offers.failed;
        if let Some(offer) = best_offer(item, offers.songs, clean) {
            return ImportResolution::Resolved(Box::new(VerifiedImport {
                metadata: item.clone(),
                source: Source::Plugin(offer.id, plugins.clone()),
                thumbnail_url: offer.thumbnail_url,
                explicit: offer.explicit,
            }));
        }
        if answered == 0 && failed > 0 {
            return ImportResolution::ProviderUnavailable;
        }
    }
    // The one that is down may have the song.
    if failed > 0 { ImportResolution::Pending } else { ImportResolution::Review }
}

/// Judged like the catalog's rows, but only with the same full title: plugins can bring music from anywhere,
/// also classical. Among equally good ones the first plugin's is taken.
fn best_offer(item: &ImportMetadata, offers: Vec<Offer>, clean: bool) -> Option<Offer> {
    let wanted = import_match::Wanted {
        title: &item.title,
        artists: &item.artists,
        album: item.album.as_deref(),
        duration_ms: item.duration_ms,
    };
    let mut found: Vec<(f64, Offer)> = offers
        .into_iter()
        .filter(|offer| !(clean && offer.explicit) && import_match::same_title(&item.title, &offer.title))
        .filter_map(|offer| {
            let score = import_match::score(
                &wanted,
                &import_match::Offered {
                    title: &offer.title,
                    artist: &offer.artist,
                    album: offer.album.as_deref(),
                    seconds: Some(i64::from(offer.seconds)),
                    official_audio: false,
                },
            )?;
            Some((score, offer))
        })
        .collect();
    found.sort_by(|(a, one), (b, other)| other.explicit.cmp(&one.explicit).then(b.total_cmp(a)));
    found.into_iter().next().map(|(_, offer)| offer)
}

/// The caller must fence the confirmed item and lease, compare `matches`, and update the
/// item in this same transaction. An error requires rolling back the transaction.
pub async fn admit_import_in(
    tx: &mut Transaction<'_, Postgres>,
    member_id: &str,
    verified: &VerifiedImport,
) -> Result<ImportAdmission> {
    if !super::valid_uuid(member_id) {
        return Ok(ImportAdmission::Unauthorized);
    }
    let active =
        sqlx::query("SELECT id FROM users WHERE id=$1::uuid AND status='active' FOR SHARE")
            .bind(member_id)
            .fetch_optional(&mut **tx)
            .await?;
    if active.is_none() {
        return Ok(ImportAdmission::Unauthorized);
    }
    let source = match &verified.source {
        Source::Catalog(source) => source,
        Source::Plugin(id, plugins) => {
            return Ok(match plugins.admit(tx, member_id, id).await? {
                Some(track_id) => ImportAdmission::Admitted { track_id },
                None => ImportAdmission::Review,
            });
        }
    };
    let chosen = &source.video_id;
    // Its upload may have been replaced since; import the one that plays.
    let source = &super::current_source_in(tx, source.clone()).await?;
    let snapshot = source.snapshot();
    let key = source.catalog_key();
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('mint-fs-library-index',783))")
        .execute(&mut **tx)
        .await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,974123))")
        .bind(format!("cobalt:{}", source.video_id))
        .execute(&mut **tx)
        .await?;
    let rows = sqlx::query(
        "SELECT id::text AS id,stage::text AS stage,title,artist,album,duration_sec,source::text AS source,
         catalog_song_key,youtube_video_id,mb_recording_id,mb_release_group_id,mb_artist_id,
         file_path,existing_file_path,remote_at::text AS remote_at,source_choices
         FROM tracks WHERE catalog_song_key=$1 OR youtube_video_id=$2 ORDER BY id FOR UPDATE"
    ).bind(&key).bind(&source.video_id).fetch_all(&mut **tx).await?;
    if rows.len() > 1 {
        return Ok(ImportAdmission::Review);
    }
    let (id, stage) = if let Some(row) = rows.first() {
        let id: String = row.try_get("id")?;
        let stage: String = row.try_get("stage")?;
        let job = sqlx::query(
            "SELECT state,source_snapshot FROM acquisition_jobs WHERE track_id=$1::uuid FOR UPDATE",
        )
        .bind(&id)
        .fetch_optional(&mut **tx)
        .await?;
        let Some(job) = job else {
            return Ok(ImportAdmission::Review);
        };
        let stored: Option<Value> = job.try_get("source_snapshot")?;
        let ready = matches!(stage.as_str(), "ready" | "analyzing");
        let consistent = row.try_get::<String, _>("title")? == source.title
            && row.try_get::<String, _>("artist")? == source.artist
            && row
                .try_get::<Option<i32>, _>("duration_sec")?
                .is_some_and(|duration| {
                    if ready {
                        // What a file may differ by, also one from another source.
                        duration.abs_diff(source.duration) <= 5
                    } else {
                        duration == source.duration
                    }
                })
            && row.try_get::<Option<String>, _>("source")?.as_deref() == Some("cobalt")
            && row
                .try_get::<Option<String>, _>("catalog_song_key")?
                .as_deref()
                == Some(&key)
            && row
                .try_get::<Option<String>, _>("youtube_video_id")?
                .as_deref()
                == Some(&source.video_id)
            && [
                "mb_recording_id",
                "mb_release_group_id",
                "mb_artist_id",
                "existing_file_path",
                "remote_at",
            ]
            .iter()
            .all(|column| {
                row.try_get::<Option<String>, _>(*column)
                    .is_ok_and(|value| value.is_none())
            })
            && row.try_get::<Option<Value>, _>("source_choices")?.is_none()
            && (ready || row.try_get::<Option<String>, _>("file_path")?.is_none())
            // The album may have been corrected since; see `covers`.
            && stored.as_ref().and_then(PinnedSong::from_snapshot).is_some_and(|stored| stored.video_id == source.video_id);
        let job_state: String = job.try_get("state")?;
        if !consistent
            || !matches!(
                stage.as_str(),
                "queued"
                    | "matching"
                    | "searching"
                    | "importing"
                    | "tagging"
                    | "failed"
                    | "ready"
                    | "analyzing"
            )
            || (stage == "failed" && matches!(job_state.as_str(), "queued" | "running"))
        {
            return Ok(ImportAdmission::Review);
        }
        (id, stage)
    } else {
        let id: String = sqlx::query_scalar(
            "INSERT INTO tracks(title,artist,album,duration_sec,catalog_song_key,youtube_video_id,source,stage,detail,explicit)
             VALUES($1,$2,$3,$4,$5,$6,'cobalt','queued','Requested selected audio source',$7) RETURNING id::text"
        ).bind(&source.title).bind(&source.artist).bind(&source.album).bind(source.duration)
            .bind(&key).bind(&source.video_id)
            .bind((source.video_id == *chosen).then_some(verified.explicit)).fetch_one(&mut **tx).await?;
        (id, "queued".to_owned())
    };
    // The cover belongs to the upload that was found, not to one that has taken its place.
    if let Some(artwork) = verified.thumbnail_url().filter(|_| source.video_id == *chosen) {
        sqlx::query("UPDATE tracks SET artwork_url=$2,cover_checked_at=now() WHERE id=$1::uuid AND coalesce(artwork_url,'')=''")
            .bind(&id).bind(artwork).execute(&mut **tx).await?;
    }
    if stage == "failed" {
        sqlx::query("UPDATE tracks SET stage='queued',progress=0,error=NULL,detail='Requested selected audio source',updated_at=now() WHERE id=$1::uuid")
            .bind(&id).execute(&mut **tx).await?;
    }
    sqlx::query("INSERT INTO user_tracks(user_id,track_id,origin) VALUES($1::uuid,$2::uuid,'request') ON CONFLICT DO NOTHING")
        .bind(member_id).bind(&id).execute(&mut **tx).await?;
    match enqueue_bulk_in(tx, &id, member_id).await? {
        EnqueueResult::Unauthorized => anyhow::bail!("Import acquisition authorization changed"),
        EnqueueResult::Queued => {
            sqlx::query("UPDATE acquisition_jobs SET source_snapshot=$2 WHERE track_id=$1::uuid AND state='queued'")
                .bind(&id).bind(snapshot).execute(&mut **tx).await?;
        }
        EnqueueResult::AlreadyQueued | EnqueueResult::AlreadyReady => {}
    }
    Ok(ImportAdmission::Admitted { track_id: id })
}

#[cfg(test)]
mod tests {
    use super::{super::suppliers::Offers, *};
    use futures_util::future::BoxFuture;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn metadata() -> ImportMetadata {
        ImportMetadata {
            title: "Fixture Song".into(),
            artists: vec!["Fixture Artist".into()],
            album: Some("Fixture Album".into()),
            duration_ms: Some(200_000),
            isrc: None,
        }
    }

    fn page() -> Value {
        json!({"has_more": false, "results": [{
            "source": "ytmusic", "kind": "song", "provider_id": "fixture_001",
            "video_id": "fixture_001", "audio_verified": true, "music_video_type": "MUSIC_VIDEO_TYPE_ATV",
            "title": "Fixture Song", "artist": "Fixture Artist", "album": "Fixture Album",
            "duration_seconds": 200, "artist_ids": ["UC0000000000000000000000"]
        }]})
    }

    #[test]
    fn the_song_on_its_own_album_comes_before_a_compilation() {
        let item = metadata();
        let mut page = page();
        let plain = page["results"][0].clone();
        let rows = page["results"].as_array_mut().unwrap();
        rows.clear();
        for (id, album, artist, seconds) in [
            ("fixture_hit", "Greatest Viral Hits", "Fixture Artist", 200),
            ("fixture_oth", "Fixture Album", "Other Artist", 200),
            ("fixture_own", "Fixture Album (Deluxe Edition)", "Fixture Artist", 204),
        ] {
            let mut row = plain.clone();
            for (key, value) in [("video_id", json!(id)), ("provider_id", json!(id)), ("album", json!(album)), ("artist", json!(artist)),
                ("duration_seconds", json!(seconds)), ("thumbnail_url", json!(format!("https://covers.example/{id}")))] {
                row[key] = value;
            }
            rows.push(row);
        }
        let found = select(&item, &page, false).unwrap();
        assert!(found.matches_video_id("fixture_own"));
        assert_eq!(found.thumbnail_url(), Some("https://covers.example/fixture_own"));
        // The compilation's song takes its album's cover, or its own when no album was named.
        assert_eq!(album_cover(&item, &page).unwrap().artwork, "https://covers.example/fixture_own");
        let (_, hit, _) = eligible(&page["results"][0]).unwrap();
        assert_eq!(own_cover(&recording(&hit), &hit, &page).unwrap().artwork, "https://covers.example/fixture_hit");
        let elsewhere = ImportMetadata { album: Some("Unheard".into()), ..item };
        assert!(album_cover(&elsewhere, &page).is_none());
    }

    #[test]
    fn versions_to_pick_from_include_live_ones_but_no_other_song_or_artist() {
        let mut page = page();
        let plain = page["results"][0].clone();
        let rows = page["results"].as_array_mut().unwrap();
        rows.clear();
        for (id, field, value) in [
            ("fixture_00l", "title", json!("Fixture Song (Live)")),
            ("fixture_001", "duration_seconds", json!(260)),
            ("fixture_001", "album", json!("Repeated")),
            ("fixture_00x", "title", json!("Another Tune")),
            ("fixture_00y", "artist", json!("Other Artist")),
            ("fixture_00z", "audio_verified", json!(false)),
        ] {
            let mut row = plain.clone();
            row["video_id"] = json!(id);
            row["provider_id"] = json!(id);
            row[field] = value;
            rows.push(row);
        }
        let ids = |title: &str| -> Vec<String> {
            select_versions(title, &["Fixture Artist".to_owned()], std::slice::from_ref(&page))
                .into_iter()
                .map(|version| version.source.video_id)
                .collect()
        };
        assert_eq!(ids("Fixture Song"), ["fixture_001", "fixture_00l"]);
        assert_eq!(ids("Fixture Song (Live)"), ["fixture_00l", "fixture_001"]);
    }

    #[test]
    fn resolves_only_independently_corroborated_unique_audio() {
        let item = metadata();
        let verified = select(&item, &page(), false).unwrap();
        assert!(verified.matches(&item));
        assert!(verified.matches_video_id("fixture_001"));
        assert!(!verified.matches_video_id("fixture_002"));
        let mut changed = item.clone();
        changed.isrc = Some("USAAA0000001".into());
        assert!(!verified.matches(&changed));
        for (field, value) in [
            ("title", json!("Fixture Song (Live)")),
            ("artist", json!("Other Artist")),
            ("duration_seconds", json!(230)),
            ("audio_verified", json!(false)),
            ("video_id", json!("fixture_002")),
        ] {
            let mut candidate = page();
            candidate["results"][0][field] = value;
            assert!(select(&item, &candidate, false).is_none(), "{field}");
        }
        // A tolerant matcher still picks the closest of several candidates.
        let mut several = page();
        let mut second = several["results"][0].clone();
        second["video_id"] = json!("fixture_002");
        second["provider_id"] = json!("fixture_002");
        second["duration_seconds"] = json!(206);
        several["results"].as_array_mut().unwrap().push(second);
        assert!(select(&item, &several, false).unwrap().matches_video_id("fixture_001"));
        let mut spelled = page();
        spelled["results"][0]["title"] = json!("Fixture Song - Remastered 2011");
        spelled["results"][0]["artist"] = json!("Fixture Artist, Guest");
        spelled["results"][0]["album"] = json!("Other Album");
        spelled["results"][0]["duration_seconds"] = json!(204);
        assert!(select(&item, &spelled, false).is_some());
    }

    #[test]
    fn another_upload_must_be_the_same_recording() {
        let wanted = PinnedSong::from_snapshot(&json!({
            "version": 1, "provider": "ytmusic", "video_id": "blocked_001",
            "music_video_type": "MUSIC_VIDEO_TYPE_OMV", "duration_seconds": 203,
            "title": "Fixture Song", "artist": "Fixture Artist & Guest", "album": null,
            "artist_ids": ["UC0000000000000000000000"]
        }))
        .unwrap();
        let found = same_recording(&wanted, &page(), 10, false);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].video_id, "fixture_001");
        assert!(found[0].is_album_audio() && !wanted.is_album_audio());
        assert!(same_recording(&found[0], &page(), 10, false).is_empty(), "itself");
        assert!(same_recording(&wanted, &page(), 2, false).is_empty(), "length");
        for (field, value) in [
            ("title", json!("Fixture Song (Live)")),
            ("title", json!("Fixture Song Reprise")),
            ("artist", json!("Guest")),
            ("artist", json!("Other Artist")),
            ("audio_verified", json!(false)),
        ] {
            let mut other = page();
            other["results"][0][field] = value.clone();
            assert!(same_recording(&wanted, &other, 10, false).is_empty(), "{field} {value}");
        }
    }

    #[test]
    fn a_music_video_is_the_songs_own_official_one() {
        let row = |id: &str, title: &str, artist: &str, kind: &str, seconds: u32| {
            json!({"video_id": id, "title": title, "artist": artist,
                "music_video_type": format!("MUSIC_VIDEO_TYPE_{kind}"), "duration_seconds": seconds})
        };
        let find = |rows: Vec<Value>| {
            select_video("Fixture Song", &["Fixture Artist".into()], 200, &json!({"results": rows}))
        };
        let other = [
            row("fixture_010", "Fixture Song", "Fan Channel", "UGC", 200),
            row("fixture_011", "Fixture Song (Live)", "Fixture Artist", "OMV", 200),
            row("fixture_012", "Fixture Song (Official Audio)", "Fixture Artist", "OMV", 200),
            row("fixture_013", "Fixture Song (Lyric Video)", "Fixture Artist", "OMV", 200),
            row("fixture_014", "Fixture Song", "Cover Band", "OMV", 200),
            row("fixture_015", "Other Song (Official Video)", "Fixture Artist", "OMV", 200),
            row("fixture_016", "Fixture Song", "Fixture Artist", "OMV", 20),
        ];
        assert_eq!(find(other.to_vec()), None);
        let mut rows = other.to_vec();
        rows.push(row("fixture_017", "Fixture Song", "Guest, Fixture Artist", "OMV", 260));
        assert_eq!(find(rows.clone()).as_deref(), Some("fixture_017"));
        rows.push(row("fixture_018", "Fixture Song (Official Video)", "Fixture Artist", "OMV", 700));
        assert_eq!(find(rows).as_deref(), Some("fixture_018"));
    }

    #[test]
    fn explicit_upload_outranks_a_clean_edit() {
        let item = metadata();
        let mut both = page();
        let mut explicit = both["results"][0].clone();
        explicit["video_id"] = json!("fixture_002");
        explicit["provider_id"] = json!("fixture_002");
        explicit["explicit"] = json!(true);
        // The clean edit matches slightly better (same duration), yet loses.
        explicit["duration_seconds"] = json!(203);
        both["results"].as_array_mut().unwrap().push(explicit);
        assert!(select(&item, &both, false).unwrap().matches_video_id("fixture_002"));
        assert!(select(&item, &both, true).unwrap().matches_video_id("fixture_001"));
    }

    /// Plugins that have `songs` for every search, of which `failed` don't answer.
    struct Shop {
        songs: Vec<Offer>,
        answered: usize,
        failed: usize,
        asked: std::sync::Mutex<Vec<String>>,
    }

    impl Suppliers for Shop {
        fn any(&self) -> BoxFuture<'_, bool> {
            Box::pin(async { self.answered + self.failed > 0 })
        }
        fn search<'a>(&'a self, words: &'a str) -> BoxFuture<'a, Offers> {
            self.asked.lock().unwrap().push(words.to_owned());
            let found = Offers { songs: self.songs.clone(), answered: self.answered, failed: self.failed };
            Box::pin(async move { found })
        }
        fn admit<'a>(&'a self, _: &'a mut Transaction<'_, Postgres>, _: &'a str, _: &'a str) -> BoxFuture<'a, Result<Option<String>>> {
            unreachable!()
        }
        fn fetch(&self) {}
    }

    fn shop(songs: Vec<Offer>, answered: usize, failed: usize) -> (Arc<Shop>, Arc<dyn Suppliers>) {
        let shop = Arc::new(Shop { songs, answered, failed, asked: Default::default() });
        (shop.clone(), shop)
    }

    fn offer(id: &str, title: &str, artist: &str, seconds: i32) -> Offer {
        Offer { id: id.into(), title: title.into(), artist: artist.into(), album: None, seconds, explicit: false, thumbnail_url: None }
    }

    #[tokio::test]
    async fn plugins_supply_only_the_song_itself() {
        let item = metadata();
        let resolve = |plugins: Arc<dyn Suppliers>, clean| {
            let item = item.clone();
            async move { Sources { catalog: None, authorized: false, plugins: Some(&plugins) }.resolve(&item, clean).await }
        };
        let picked = |found| match found {
            ImportResolution::Resolved(found) => match found.source {
                Source::Plugin(id, _) => id,
                Source::Catalog(_) => panic!("not the catalog's"),
            },
            other => panic!("{other:?}"),
        };
        let wrong = [
            offer("live", "Fixture Song (Live)", "Fixture Artist", 200),
            offer("other", "Fixture Song", "Other Artist", 200),
            offer("long", "Fixture Song", "Fixture Artist", 260),
            offer("name", "Another Tune", "Fixture Artist", 200),
            offer("part", "Fixture Song No. 2", "Fixture Artist", 200),
        ];
        let (asked, plugins) = shop(wrong.to_vec(), 1, 0);
        assert!(matches!(resolve(plugins, false).await, ImportResolution::Review));
        assert_eq!(*asked.asked.lock().unwrap(), ["Fixture Artist Fixture Song", "fixture song"]);

        let mut songs = wrong.to_vec();
        songs.push(offer("near", "Fixture Song", "Fixture Artist", 205));
        songs.push(offer("first", "Fixture Song", "Fixture Artist", 200));
        songs.push(offer("second", "Fixture Song", "Fixture Artist", 200));
        assert_eq!(picked(resolve(shop(songs.clone(), 2, 0).1, false).await), "first");
        songs[6].explicit = true;
        assert_eq!(picked(resolve(shop(songs, 1, 1).1, true).await), "second");

        assert!(matches!(resolve(shop(Vec::new(), 1, 1).1, false).await, ImportResolution::Pending));
        assert!(matches!(resolve(shop(Vec::new(), 0, 2).1, false).await, ImportResolution::ProviderUnavailable));
        assert!(!Sources { catalog: None, authorized: false, plugins: Some(&shop(Vec::new(), 0, 0).1) }.any().await);
    }

    #[tokio::test]
    async fn catalog_transport_distinguishes_evidence_review_and_outage() {
        async fn fixture(status: &str, body: &str) -> String {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            tokio::spawn(async move {
                loop {
                    let (mut socket, _) = listener.accept().await.unwrap();
                    let mut request = [0; 4096];
                    let n = socket.read(&mut request).await.unwrap();
                    let request = String::from_utf8_lossy(&request[..n]);
                    assert!(request.contains("source=ytmusic"));
                    assert!(request.contains("kind=song"));
                    socket.write_all(response.as_bytes()).await.unwrap();
                }
            });
            format!("http://{address}")
        }

        let origin = fixture("200 OK", &page().to_string()).await;
        assert!(matches!(
            resolve_import(Some(&origin), &metadata(), false).await,
            ImportResolution::Resolved(_)
        ));
        // Where the catalog has the song, no plugin is asked.
        let (asked, plugins) = shop(vec![offer("theirs", "Fixture Song", "Fixture Artist", 200)], 1, 0);
        let both = |origin: String| {
            let plugins = plugins.clone();
            async move { Sources { catalog: Some(&origin), authorized: true, plugins: Some(&plugins) }.resolve(&metadata(), false).await }
        };
        assert!(matches!(both(origin).await, ImportResolution::Resolved(found) if found.matches_video_id("fixture_001")));
        assert!(asked.asked.lock().unwrap().is_empty());
        let origin = fixture("200 OK", r#"{"has_more":false,"results":[]}"#).await;
        assert!(matches!(
            resolve_import(Some(&origin), &metadata(), false).await,
            ImportResolution::Pending
        ));
        assert!(matches!(both(origin).await, ImportResolution::Resolved(found) if matches!(found.source, Source::Plugin(..))));
        let origin = fixture("200 OK", r#"{"has_more":true,"results":[]}"#).await;
        assert!(matches!(
            resolve_import(Some(&origin), &metadata(), false).await,
            ImportResolution::Review
        ));
        let origin = fixture("200 OK", r#"{"has_more":false,"results":[{}]}"#).await;
        assert!(matches!(
            resolve_import(Some(&origin), &metadata(), false).await,
            ImportResolution::Review
        ));
        let origin = fixture("503 Service Unavailable", "{}").await;
        assert!(matches!(
            resolve_import(Some(&origin), &metadata(), false).await,
            ImportResolution::ProviderUnavailable
        ));
        let origin = fixture("200 OK", "{}").await;
        assert!(matches!(
            resolve_import(Some(&origin), &metadata(), false).await,
            ImportResolution::ProviderUnavailable
        ));
        // A pasted list has no lengths; the song is still looked up.
        let mut pasted = metadata();
        pasted.duration_ms = None;
        assert!(matches!(
            resolve_import(None, &pasted, false).await,
            ImportResolution::ProviderUnavailable
        ));
        let mut missing = metadata();
        missing.duration_ms = Some(10);
        assert!(matches!(
            resolve_import(None, &missing, false).await,
            ImportResolution::Review
        ));
    }
}
