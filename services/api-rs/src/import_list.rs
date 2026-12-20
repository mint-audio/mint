//! Imports that need no account anywhere: a public playlist link, or song lists the app read from
//! pasted text or an exported file. They skip choosing and go straight to the usual matching.
use super::spotify_import::{playlist_for, Provider};
use super::*;
use mint_pipeline_index::video_credit::video_credit;
use serde_json::{json, Value};

/// A list of every song allowed below, with long names.
pub(super) const MAX_BODY: usize = 6 * 1024 * 1024;
const MAX_SONGS: usize = 10_000;
const MAX_LISTS: usize = 200;
/// The rest of a history was heard once or twice.
const MAX_PLAYED: usize = 2_000;
const PLAYED_NOTE: &str =
    "Mint gets the songs you played most. Plays of other songs are added when Mint already has them.";
const MAX_PAGE: usize = 4 * 1024 * 1024;
/// Spotify's public player page never lists more than this.
const SPOTIFY_PAGE_SONGS: usize = 100;
/// Phones give up on a request soon after this.
const LINK_TIMEOUT: Duration = Duration::from_secs(22);
const UNREADABLE: &str =
    "That playlist couldn’t be read. Check that it’s public and try again, or paste its songs instead.";

#[derive(Debug, Deserialize)]
pub(super) struct Body {
    #[serde(default)]
    link: Option<String>,
    #[serde(default)]
    playlists: Vec<List>,
    /// Songs heard on another service, with when they were played.
    #[serde(default)]
    history: Vec<Song>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct List {
    title: String,
    #[serde(default)]
    liked: bool,
    /// A listening history instead of a playlist.
    #[serde(skip)]
    played: bool,
    songs: Vec<Song>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Song {
    title: String,
    #[serde(default)]
    artists: Vec<String>,
    #[serde(default)]
    album: Option<String>,
    #[serde(default)]
    duration_ms: Option<i64>,
    #[serde(default)]
    isrc: Option<String>,
    /// When each play ended, in minutes since 1970, and how many seconds were heard.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    plays: Vec<(i64, i64)>,
}

/// One line of at most `max` bytes, without control characters.
fn line(value: &str, max: usize) -> String {
    let words: String = value
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut end = words.len().min(max);
    while !words.is_char_boundary(end) {
        end -= 1;
    }
    words[..end].trim().to_owned()
}

impl Song {
    fn tidy(self) -> Option<Self> {
        let title = line(&self.title, 500);
        (!title.is_empty()).then(|| Self {
            title,
            artists: self
                .artists
                .iter()
                .map(|name| line(name, 500))
                .filter(|name| !name.is_empty())
                .take(16)
                .collect(),
            album: self.album.map(|name| line(&name, 500)).filter(|name| !name.is_empty()),
            duration_ms: self.duration_ms.filter(|ms| (1_000..=3_600_000).contains(ms)),
            isrc: self.isrc.filter(|code| {
                (5..=32).contains(&code.len()) && code.bytes().all(|b| b.is_ascii_alphanumeric())
            }),
            plays: self.plays,
        })
    }
}

#[derive(Debug, PartialEq)]
enum Link {
    /// `playlist` or `album`, and its ID.
    Spotify(&'static str, String),
    Catalog(String),
}

fn link(value: &str) -> Option<Link> {
    let spotify = |kind: &str, id: &str| {
        let kind = match kind {
            "playlist" => "playlist",
            "album" => "album",
            _ => return None,
        };
        (id.len() == 22 && id.bytes().all(|b| b.is_ascii_alphanumeric()))
            .then(|| Link::Spotify(kind, id.to_owned()))
    };
    let value = value.trim();
    if let Some((kind, id)) = value.strip_prefix("spotify:").and_then(|v| v.split_once(':')) {
        return spotify(kind, id);
    }
    let url = url::Url::parse(value).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    match url.host_str()? {
        "open.spotify.com" => {
            // Some links carry a language first: /intl-de/playlist/…
            let parts: Vec<&str> = url.path_segments()?.collect();
            parts.windows(2).find_map(|pair| spotify(pair[0], pair[1]))
        }
        "music.youtube.com" | "www.youtube.com" | "youtube.com" | "m.youtube.com" | "youtu.be" => {
            let id = url.query_pairs().find(|(key, _)| key == "list")?.1.into_owned();
            // Radios and private lists (LL, WL, RD…) are made for one listener and can't be read.
            (["PL", "OLAK", "VL"].iter().any(|prefix| id.starts_with(prefix))
                && (12..=80).contains(&id.len())
                && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')))
            .then(|| Link::Catalog(id.strip_prefix("VL").unwrap_or(&id).to_owned()))
        }
        _ => None,
    }
}

/// The playlist in the data Spotify's public player page is drawn from.
fn parse_spotify(page: &str) -> Option<List> {
    let data = page.split_once("id=\"__NEXT_DATA__\"")?.1;
    let data = data.split_once('>')?.1.split_once("</script>")?.0;
    let data: Value = serde_json::from_str(data).ok()?;
    let entity = data.pointer("/props/pageProps/state/data/entity")?;
    let songs = entity["trackList"]
        .as_array()?
        .iter()
        .filter(|row| row["entityType"].as_str().is_none_or(|kind| kind == "track"))
        .filter_map(|row| {
            Some(Song {
                title: row["title"].as_str()?.to_owned(),
                artists: row["subtitle"].as_str().unwrap_or("").split(',').map(str::to_owned).collect(),
                album: None,
                duration_ms: row["duration"].as_i64(),
                isrc: None,
                plays: Vec::new(),
            })
        })
        .collect();
    let title = entity["title"].as_str().or_else(|| entity["name"].as_str());
    Some(List { title: title.unwrap_or("Playlist").to_owned(), liked: false, played: false, songs })
}

async fn read_spotify(kind: &str, id: &str) -> Option<List> {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(15))
        .build()
        .ok()?;
    let mut response = client
        .get(format!("https://open.spotify.com/embed/{kind}/{id}"))
        .header(header::USER_AGENT, "Mozilla/5.0")
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?;
    let mut page = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if page.len() + chunk.len() > MAX_PAGE {
            return None;
        }
        page.extend_from_slice(&chunk);
    }
    parse_spotify(std::str::from_utf8(&page).ok()?)
}

async fn read_youtube(id: &str) -> Option<(List, bool)> {
    let origin = browser_catalog_search::catalog_origin()?;
    let (title, rows, complete) = catalog_pages::query_playlist(origin, id).await.ok()?;
    let songs = rows
        .into_iter()
        .map(|row| {
            let channel = row.artist.unwrap_or_default();
            if row.music_video_type.as_deref() == Some("MUSIC_VIDEO_TYPE_ATV") {
                return Song {
                    title: row.title,
                    artists: channel.split(',').map(str::to_owned).collect(),
                    album: row.album,
                    duration_ms: row.duration_seconds.map(|s| i64::from(s) * 1000),
                    isrc: None,
                    plays: Vec::new(),
                };
            }
            // A video's length isn't the song's.
            let (title, artist) = video_credit(&row.title, &channel);
            let artists = artist.iter().flat_map(|names| names.split(',')).map(str::to_owned).collect();
            Song { title, artists, album: None, duration_ms: None, isrc: None, plays: Vec::new() }
        })
        .collect();
    Some((List { title, liked: false, played: false, songs }, complete))
}

struct Found {
    provider: &'static str,
    description: String,
    /// Names each list across imports, so bringing one over again tops up the same playlist.
    key: Option<String>,
    lists: Vec<List>,
    note: Option<String>,
}

async fn read_link(state: &State, value: &str) -> Result<Found, (StatusCode, String)> {
    let Some(link) = link(value) else {
        let catalog = plugins::catalog_name(state).filter(|_| !browser_catalog_search::music_off());
        return Err((
            StatusCode::BAD_REQUEST,
            match catalog {
                Some(name) => format!("Use a link to a Spotify or {name} playlist."),
                None => "Use a link to a Spotify playlist.".into(),
            },
        ));
    };
    let read = async {
        Some(match &link {
            Link::Spotify(kind, id) => {
                let list = read_spotify(kind, id).await?;
                let complete = list.songs.len() < SPOTIFY_PAGE_SONGS;
                (Provider::Spotify, id, list, complete)
            }
            Link::Catalog(id) => {
                let (list, complete) = read_youtube(id).await?;
                (Provider::Catalog, id, list, complete)
            }
        })
    };
    let (provider, id, list, complete) = timeout(LINK_TIMEOUT, read)
        .await
        .ok()
        .flatten()
        .filter(|(_, _, list, _)| !list.songs.is_empty())
        .ok_or((StatusCode::BAD_GATEWAY, UNREADABLE.to_owned()))?;
    let note = (!complete).then(|| {
        format!(
            "A link only shows the first {} songs. For a longer playlist, add its exported file too.",
            list.songs.len()
        )
    });
    Ok(Found {
        provider: provider.id(),
        description: provider.description(state),
        key: Some(id.clone()),
        lists: vec![list],
        note,
    })
}

/// The most played songs with an artist, and only plays that count and can have happened.
fn most_played(songs: Vec<Song>) -> List {
    let now = chrono::Utc::now().timestamp() / 60;
    // Spotify opened in October 2008.
    let first = 1_222_800_000 / 60;
    let mut songs: Vec<Song> = songs
        .into_iter()
        .filter(|song| !song.artists.is_empty())
        .map(|mut song| {
            song.plays.retain(|(minute, seconds)| (first..=now).contains(minute) && (30..=86_400).contains(seconds));
            song
        })
        .filter(|song| !song.plays.is_empty())
        .collect();
    songs.sort_by_key(|song| std::cmp::Reverse(song.plays.len()));
    songs.truncate(MAX_PLAYED);
    List { title: "Your plays".into(), liked: false, played: true, songs }
}

async fn save(state: &State, user: Uuid, found: Found) -> Result<Uuid, sqlx::Error> {
    let mut tx = state.db.begin().await?;
    let import: Uuid = sqlx::query_scalar(
        "INSERT INTO spotify_imports(user_id,status,provider,error,confirmed_at) VALUES($1,'running',$2,$3,now()) RETURNING id",
    )
    .bind(user)
    .bind(found.provider)
    .bind(&found.note)
    .fetch_one(&mut *tx)
    .await?;
    let mut seen = std::collections::HashSet::new();
    for list in found.lists {
        let songs = json!(list.songs).to_string();
        let key = match &found.key {
            Some(key) => key.clone(),
            None if list.played => "plays".to_owned(),
            None => format!("list:{}", hash(&format!("{}\n{songs}", list.title))),
        };
        if !seen.insert(key.clone()) {
            continue;
        }
        let collection = if list.liked || list.played {
            None
        } else {
            Some(playlist_for(&mut tx, user, &key, &list.title, &found.description).await?)
        };
        let source: Uuid = sqlx::query_scalar(
            "INSERT INTO spotify_import_sources(import_id,kind,provider_id,title,total,selected,state,collection_id) VALUES($1,$2,$3,$4,$5,true,'fetched',$6) RETURNING id",
        )
        .bind(import)
        .bind(if list.played { "plays" } else if list.liked { "liked" } else { "playlist" })
        .bind(&key)
        .bind(&list.title)
        .bind(list.songs.len() as i32)
        .bind(collection)
        .fetch_one(&mut *tx)
        .await?;
        sqlx::query(
            "INSERT INTO spotify_import_items(import_id,source_id,position,kind,title,artists,album,duration_ms,isrc,plays,status,reason)
             SELECT $1,$2,(n-1)::int,'song',v->>'title',v->'artists',v->>'album',(v->>'durationMs')::int,v->>'isrc',v->'plays',
               CASE WHEN v->'artists'='[]'::jsonb THEN 'failed' ELSE 'pending' END,
               CASE WHEN v->'artists'='[]'::jsonb THEN 'No artist was given for this song.' END
             FROM jsonb_array_elements($3::jsonb) WITH ORDINALITY AS song(v,n)",
        )
        .bind(import)
        .bind(source)
        .bind(songs)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(import)
}

pub(super) async fn create(state: &State, user: Uuid, body: Body) -> Result<Uuid, (StatusCode, String)> {
    let mut found = match body.link {
        Some(value) => read_link(state, &value).await?,
        None => Found {
            provider: "list",
            description: "Imported".into(),
            key: None,
            lists: body.playlists,
            note: None,
        },
    };
    let songs: usize = found.lists.iter().map(|list| list.songs.len()).sum();
    if songs > MAX_SONGS || found.lists.len() > MAX_LISTS {
        return Err((
            StatusCode::BAD_REQUEST,
            format!("Bring over up to {MAX_SONGS} songs at a time."),
        ));
    }
    let played = most_played(body.history);
    if !played.songs.is_empty() {
        found.note.get_or_insert_with(|| PLAYED_NOTE.to_owned());
        found.lists.push(played);
    }
    for list in &mut found.lists {
        let title = line(&list.title, 200);
        list.title = if title.is_empty() { "Imported songs".to_owned() } else { title };
        list.songs = std::mem::take(&mut list.songs).into_iter().filter_map(Song::tidy).collect();
    }
    found.lists.retain(|list| !list.songs.is_empty());
    if found.lists.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "No songs were found in that list.".into()));
    }
    match timeout(READ_TIMEOUT, save(state, user, found)).await {
        Ok(Ok(id)) => Ok(id),
        _ => Err((
            StatusCode::SERVICE_UNAVAILABLE,
            "That list couldn’t be saved. Try again.".into(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_reach_only_public_playlists_on_known_hosts() {
        let id = "37i9dQZF1DXcBWIGoYBM5M";
        let list = || Some(Link::Spotify("playlist", id.into()));
        assert_eq!(link(&format!(" https://open.spotify.com/playlist/{id}?si=abc ")), list());
        assert_eq!(link(&format!("https://open.spotify.com/intl-de/playlist/{id}")), list());
        assert_eq!(link(&format!("spotify:playlist:{id}")), list());
        assert_eq!(
            link(&format!("https://open.spotify.com/album/{id}")),
            Some(Link::Spotify("album", id.into()))
        );
        assert_eq!(
            link("https://music.youtube.com/playlist?list=PLabcdefghijklmnop&si=x"),
            Some(Link::Catalog("PLabcdefghijklmnop".into()))
        );
        for refused in [
            "https://open.spotify.com/track/37i9dQZF1DXcBWIGoYBM5M",
            "https://open.spotify.com.example.test/playlist/37i9dQZF1DXcBWIGoYBM5M",
            "https://open.spotify.com/playlist/../../etc",
            "https://music.youtube.com/playlist?list=LM",
            "https://www.youtube.com/watch?v=abcdefghijk",
            "file:///etc/passwd",
            "http://127.0.0.1/playlist?list=PLabcdefghijklmnop",
        ] {
            assert_eq!(link(refused), None, "{refused}");
        }
    }

    #[test]
    fn spotify_page_gives_songs_in_order_and_a_missing_one_gives_nothing() {
        let page = |data: &Value| format!("<html><script id=\"__NEXT_DATA__\" type=\"application/json\">{data}</script></html>");
        let list = parse_spotify(&page(&json!({"props":{"pageProps":{"state":{"data":{"entity":{"title":"Mix","trackList":[
            {"title":"One","subtitle":"First,\u{a0}Second","duration":187906,"entityType":"track"},
            {"title":"A talk","subtitle":"Someone","duration":1,"entityType":"episode"},
            {"title":"Two","subtitle":"Third","duration":200000,"entityType":"track"}]}}}}}}))).unwrap();
        assert_eq!(list.title, "Mix");
        let songs: Vec<Song> = list.songs.into_iter().filter_map(Song::tidy).collect();
        assert_eq!(songs.iter().map(|s| s.title.as_str()).collect::<Vec<_>>(), ["One", "Two"]);
        assert_eq!(songs[0].artists, ["First", "Second"]);
        assert_eq!(songs[0].duration_ms, Some(187_906));
        assert!(parse_spotify(&page(&json!({"props":{"pageProps":{"status":404}}}))).is_none());
        assert!(parse_spotify("<html></html>").is_none());
    }

    #[test]
    fn a_history_keeps_its_most_played_songs_and_possible_plays() {
        let song = |title: &str, plays: &[(i64, i64)]| json!({"title":title,"artists":["A"],"plays":plays});
        let body: Body = serde_json::from_value(json!({"history":[
            song("Once", &[(28_000_000, 200)]),
            song("Often", &[(28_000_000, 200), (28_000_010, 180), (28_000_020, 5), (99_000_000, 200), (-1, 200)]),
            song("Skipped", &[(28_000_000, 29)]),
            {"title":"Nobody","plays":[[28_000_000,200]]}]})).unwrap();
        assert!(body.playlists.is_empty());
        let list = most_played(body.history);
        let kept: Vec<_> = list.songs.iter().map(|s| (s.title.as_str(), s.plays.len())).collect();
        assert_eq!(kept, [("Often", 2), ("Once", 1)]);
        assert_eq!(json!(list.songs)[1]["plays"], json!([[28_000_000, 200]]));
    }

    #[test]
    fn songs_are_tidied_before_they_are_stored() {
        let song = Song {
            title: format!(" A\u{0}\n title {}", "é".repeat(400)),
            artists: vec![" ".into(), "Artist".into()],
            album: Some("".into()),
            duration_ms: Some(5),
            isrc: Some("not a code".into()),
            plays: Vec::new(),
        }
        .tidy()
        .unwrap();
        assert!(song.title.starts_with("A title é") && song.title.len() <= 500);
        assert_eq!(song.artists, ["Artist"]);
        assert!(song.album.is_none() && song.duration_ms.is_none() && song.isrc.is_none());
        assert!(line("\u{7}", 10).is_empty());
    }
}
