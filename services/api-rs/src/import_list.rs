//! Imports that need no account anywhere: a public playlist link that a plugin reads, or song lists the app read from
//! pasted text or an exported file. They skip choosing and go straight to the usual matching.
use super::spotify_import::{description, playlist_for};
use super::*;
use mint_plugin::import::line;
use serde_json::json;

/// A list of every song allowed below, with long names.
pub(super) const MAX_BODY: usize = 6 * 1024 * 1024;
const MAX_SONGS: usize = 10_000;
const MAX_LISTS: usize = 200;
/// The rest of a history was heard once or twice.
const MAX_PLAYED: usize = 2_000;
const PLAYED_NOTE: &str =
    "Mint gets the songs you played most. Plays of other songs are added when Mint already has them.";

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

struct Found {
    /// The id of the service it came from, and its name.
    provider: String,
    service: Option<String>,
    description: String,
    /// Names each list across imports, so bringing one over again tops up the same playlist.
    key: Option<String>,
    lists: Vec<List>,
    note: Option<String>,
}

async fn read_link(state: &State, value: &str) -> Result<Found, (StatusCode, String)> {
    let (service, found) = plugins::imports::link(state, value).await?;
    let songs = found.songs.into_iter().filter(|song| song.unavailable.is_none());
    let songs = songs.map(|song| Song { title: song.title, artists: song.artists, album: song.album, duration_ms: song.duration_ms.map(i64::from), isrc: song.isrc, plays: Vec::new() }).collect();
    Ok(Found {
        provider: service.id().to_owned(),
        description: description(Some(&service.name)),
        service: Some(service.name),
        key: Some(found.key),
        lists: vec![List { title: found.title, liked: false, played: false, songs }],
        note: found.note,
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
        "INSERT INTO spotify_imports(user_id,status,provider,service_name,error,confirmed_at) VALUES($1,'running',$2,$3,$4,now()) RETURNING id",
    )
    .bind(user)
    .bind(&found.provider)
    .bind(&found.service)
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
            provider: plugins::imports::NO_SERVICE.into(),
            service: None,
            description: description(None),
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
    }
}
