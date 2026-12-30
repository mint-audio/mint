//! The Subsonic API (`/rest/…`), so other music apps can play this library.
//!
//! Off unless the launcher's Other music apps setting is on. An app signs in with the password made for it (see
//! `subsonic_apps.rs`) and then does only what its member may do: browse, play, like songs, keep
//! playlists and add to their history. Artists and albums have the same ids as in the browser.
use super::catalog::{album_id, artist_id, scope, BROWSER_HAS_ART};
use super::playback_queue::{album_artist, playable};
use super::subsonic_apps::{self, Member};
use super::*;
use collection_store::{collection_detail, collection_detail_page, mutate_collection_in, CollectionError};
use serde_json::{json, Map, Value};
use sqlx::{postgres::{PgArguments, PgRow}, Arguments};
use std::fmt::Write;

const VERSION: &str = "1.16.1";
const DEADLINE: Duration = Duration::from_secs(20);
const FORM_LIMIT: usize = 1024 * 1024;
const NO_ALBUM: &str = "Other songs";
const FROM: &str = "tracks t LEFT JOIN music_likes l ON l.track_id=t.id AND l.user_id=$3";

#[derive(Debug, PartialEq)]
pub(super) enum Fail {
    Missing,
    Password,
    Forbidden,
    NotFound,
    Unsupported,
    Server,
}

impl Fail {
    fn parts(&self) -> (u8, &'static str) {
        match self {
            Self::Missing => (10, "Something is missing from the request."),
            Self::Password => (40, "Wrong username or password. Use the password Mint made for this app."),
            Self::Forbidden => (50, "You can't change that."),
            Self::NotFound => (70, "Not found."),
            Self::Unsupported => (0, "Mint doesn't support this."),
            Self::Server => (0, "Mint could not do that. Try again later."),
        }
    }
}

impl From<sqlx::Error> for Fail {
    fn from(_: sqlx::Error) -> Self {
        Self::Server
    }
}

impl From<CollectionError> for Fail {
    fn from(error: CollectionError) -> Self {
        status_fail(error.status)
    }
}

fn status_fail(status: u16) -> Fail {
    match status {
        400 => Fail::Unsupported,
        401 => Fail::Password,
        403 => Fail::Forbidden,
        404 => Fail::NotFound,
        _ => Fail::Server,
    }
}

struct Params(Vec<(String, String)>);

impl Params {
    fn read(&mut self, encoded: &[u8]) {
        self.0.extend(url::form_urlencoded::parse(encoded).into_owned());
    }
    fn get(&self, key: &str) -> Option<String> {
        self.0.iter().find(|(name, _)| name == key).map(|(_, value)| value.clone())
    }
    fn need(&self, key: &str) -> Result<String, Fail> {
        self.get(key).ok_or(Fail::Missing)
    }
    fn number(&self, key: &str, default: i64, max: i64) -> i64 {
        self.get(key).and_then(|value| value.parse().ok()).unwrap_or(default).clamp(0, max)
    }
    fn song(&self, key: &str) -> Result<Uuid, Fail> {
        Uuid::parse_str(&self.need(key)?).map_err(|_| Fail::NotFound)
    }
    fn songs(&self, key: &str) -> Result<Vec<Uuid>, Fail> {
        self.all(key).map(|id| Uuid::parse_str(id).map_err(|_| Fail::NotFound)).collect()
    }
    fn all<'a>(&'a self, key: &'a str) -> impl Iterator<Item = &'a str> {
        self.0.iter().filter(move |(name, _)| name == key).map(|(_, value)| value.as_str())
    }
}

enum Answer {
    Data(Value),
    File(Response),
}

pub(super) async fn rest(AxumState(state): AxumState<State>, Path(name): Path<String>, request: Request) -> Response {
    handle(&state, &name, request, subsonic_apps::key()).await
}

async fn handle(state: &State, name: &str, request: Request, key: Option<[u8; 32]>) -> Response {
    let Some(key) = key else {
        return error(StatusCode::NOT_FOUND, "Not found");
    };
    let (parts, body) = request.into_parts();
    let mut params = Params(Vec::new());
    params.read(parts.uri.query().unwrap_or("").as_bytes());
    if parts.method == Method::POST {
        match timeout(IO_TIMEOUT, to_bytes(body, FORM_LIMIT)).await {
            Ok(Ok(form)) => params.read(&form),
            _ => return error(StatusCode::BAD_REQUEST, "The request could not be read."),
        }
    }
    let name = name.strip_suffix(".view").unwrap_or(name);
    // PostgreSQL text can't hold it.
    let result = if params.0.iter().any(|(_, value)| value.contains('\0')) {
        Err(Fail::NotFound)
    } else {
        answer(state, name, &params, &key, parts.method, parts.headers).await
    };
    let json = params.get("f").as_deref() == Some("json");
    let mut response = match result {
        Ok(Answer::File(response)) => response,
        Ok(Answer::Data(data)) => reply(json, "ok", data),
        Err(fail) => {
            let (code, message) = fail.parts();
            reply(json, "failed", json!({"error": {"code": code, "message": message}}))
        }
    };
    // Apps that run in a browser; the password is in the request, so no cookie is ever involved.
    response.headers_mut().insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
    response
}

fn reply(as_json: bool, status: &str, data: Value) -> Response {
    let mut body = Map::new();
    for (key, value) in [("status", status), ("version", VERSION), ("type", "mint"), ("serverVersion", env!("CARGO_PKG_VERSION"))] {
        body.insert(key.into(), value.into());
    }
    body.insert("openSubsonic".into(), true.into());
    if let Value::Object(data) = data {
        body.extend(data);
    }
    let body = Value::Object(body);
    let (kind, text) = if as_json {
        ("application/json; charset=utf-8", json!({"subsonic-response": body}).to_string())
    } else {
        let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>");
        xml(&mut out, "subsonic-response", &body, " xmlns=\"http://subsonic.org/restapi\"");
        ("text/xml; charset=utf-8", out)
    };
    ([(header::CONTENT_TYPE, kind), (header::CACHE_CONTROL, "private, no-store")], text).into_response()
}

/// Subsonic's XML holds the same data as its JSON: plain values are attributes, `value` is the text
/// inside an element, and a list repeats its element.
fn xml(out: &mut String, name: &str, value: &Value, attributes: &str) {
    match value {
        Value::Null => {}
        Value::Array(items) => items.iter().for_each(|item| xml(out, name, item, "")),
        Value::Object(fields) => {
            let _ = write!(out, "<{name}{attributes}");
            let nested = |value: &Value| value.is_array() || value.is_object();
            for (key, field) in fields.iter().filter(|(key, field)| !nested(field) && !field.is_null() && *key != "value") {
                let _ = write!(out, " {key}=\"{}\"", escape(field));
            }
            out.push('>');
            if let Some(text) = fields.get("value") {
                out.push_str(&escape(text));
            }
            for (key, field) in fields.iter().filter(|(_, field)| nested(field)) {
                xml(out, key, field, "");
            }
            let _ = write!(out, "</{name}>");
        }
        plain => {
            let _ = write!(out, "<{name}>{}</{name}>", escape(plain));
        }
    }
}

fn escape(value: &Value) -> String {
    let text = value.as_str().map_or_else(|| value.to_string(), str::to_owned);
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\n' => out.push_str("&#10;"),
            // Not allowed in XML at all.
            c if c.is_control() || matches!(c, '\u{fffe}' | '\u{ffff}') => {}
            c => out.push(c),
        }
    }
    out
}

async fn answer(state: &State, name: &str, params: &Params, key: &[u8; 32], method: Method, headers: HeaderMap) -> Result<Answer, Fail> {
    // Apps ask for this before they have a password.
    if name == "getOpenSubsonicExtensions" {
        return Ok(Answer::Data(json!({"openSubsonicExtensions": [
            {"name": "formPost", "versions": [1]}, {"name": "songLyrics", "versions": [1]}]})));
    }
    let member = timeout(IO_TIMEOUT, subsonic_apps::sign_in(&state.db, key, |name| params.get(name)))
        .await
        .map_err(|_| Fail::Server)??;
    let library = Library { state, member: &member };
    match name {
        "stream" | "download" => return library.stream(params, name == "stream", method, headers).await.map(Answer::File),
        "getCoverArt" => return library.cover(&params.need("id")?, method, headers).await.map(Answer::File),
        _ => {}
    }
    timeout(DEADLINE, library.data(name, params)).await.map_err(|_| Fail::Server)?.map(Answer::Data)
}

struct Library<'a> {
    state: &'a State,
    member: &'a Member,
}

/// The three values every library query starts with, then the ones given.
macro_rules! with {
    ($library:expr $(, $value:expr)*) => {{
        #[allow(unused_mut)]
        let mut arguments = $library.arguments();
        $(arguments.add($value).map_err(|_| Fail::Server)?;)*
        arguments
    }};
}

impl Library<'_> {
    fn user(&self) -> Uuid {
        self.member.session.user_id
    }

    fn arguments(&self) -> PgArguments {
        let root = |path: &PathBuf| path.to_string_lossy().trim_end_matches('/').to_owned();
        let mut arguments = PgArguments::default();
        arguments.add(root(&self.state.music_dir)).expect("text encodes");
        arguments.add(self.state.acquired_dir.as_ref().map(root)).expect("text encodes");
        arguments.add(self.user()).expect("ids encode");
        arguments
    }

    async fn data(&self, name: &str, params: &Params) -> Result<Value, Fail> {
        Ok(match name {
            "ping" => json!({}),
            "getLicense" => json!({"license": {"valid": true}}),
            "getUser" => json!({"user": self.profile()}),
            "getMusicFolders" => json!({"musicFolders": {"musicFolder": [{"id": 1, "name": "Music"}]}}),
            "getArtists" => json!({"artists": {"ignoredArticles": "", "index": self.index().await?}}),
            "getIndexes" => json!({"indexes": {"ignoredArticles": "", "lastModified": Utc::now().timestamp_millis(), "index": self.index().await?}}),
            "getArtist" => json!({"artist": self.artist(&params.need("id")?, "album").await?}),
            "getAlbum" => json!({"album": self.album(&params.need("id")?, "song").await?}),
            "getMusicDirectory" => json!({"directory": self.directory(&params.need("id")?).await?}),
            "getSong" => {
                let id = params.song("id")?;
                let songs = self.songs("t.id=$4", "", with!(self, id)).await?;
                json!({"song": songs.into_iter().next().ok_or(Fail::NotFound)?})
            }
            "getAlbumList" => json!({"albumList": {"album": self.album_list(params).await?}}),
            "getAlbumList2" => json!({"albumList2": {"album": self.album_list(params).await?}}),
            "getRandomSongs" => {
                let (from, to) = (params.number("fromYear", 0, 9999) as i32, params.number("toYear", 9999, 9999) as i32);
                // Mint has no genres to choose from.
                let songs = if params.get("genre").is_some_and(|genre| !genre.is_empty()) { vec![] } else {
                    self.songs("(($4=0 AND $5=9999) OR t.year BETWEEN $4 AND $5)", "ORDER BY random() LIMIT $6",
                        with!(self, from, to, params.number("size", 10, 500))).await?
                };
                json!({"randomSongs": {"song": songs}})
            }
            "getTopSongs" => {
                let songs = self.songs(&format!("{}=$4", main()),
                    "ORDER BY (SELECT count(*) FROM music_history h WHERE h.track_id=t.id) DESC,t.title,t.id LIMIT $5",
                    with!(self, params.need("artist")?, params.number("count", 50, 500))).await?;
                json!({"topSongs": {"song": songs}})
            }
            "getSimilarSongs" => json!({"similarSongs": {"song": self.similar(params).await?}}),
            "getSimilarSongs2" => json!({"similarSongs2": {"song": self.similar(params).await?}}),
            "getStarred" => json!({"starred": self.starred().await?}),
            "getStarred2" => json!({"starred2": self.starred().await?}),
            "search2" => json!({"searchResult2": self.search(params).await?}),
            "search3" => json!({"searchResult3": self.search(params).await?}),
            "getPlaylists" => json!({"playlists": {"playlist": self.playlists(None).await?}}),
            "getPlaylist" => json!({"playlist": self.playlist(params.song("id")?).await?}),
            "createPlaylist" => {
                let songs = params.songs("songId")?;
                let id = match params.get("playlistId") {
                    Some(_) => {
                        let id = params.song("playlistId")?;
                        self.edit(id, params.get("name"), None, songs, Remove::All).await?;
                        id
                    }
                    None => self.create(params.need("name")?, songs).await?,
                };
                json!({"playlist": self.playlist(id).await?})
            }
            "updatePlaylist" => {
                let indexes = params.all("songIndexToRemove").map(|index| index.parse().map_err(|_| Fail::NotFound)).collect::<Result<_, _>>()?;
                self.edit(params.song("playlistId")?, params.get("name"), params.get("comment"),
                    params.songs("songIdToAdd")?, Remove::Indexes(indexes)).await?;
                json!({})
            }
            "deletePlaylist" => {
                self.delete(params.song("id")?).await?;
                json!({})
            }
            "star" | "unstar" => {
                self.like(params, name == "star").await?;
                json!({})
            }
            "scrobble" => {
                self.scrobble(params).await?;
                json!({})
            }
            "getLyricsBySongId" => json!({"lyricsList": {"structuredLyrics": self.lyrics(params.song("id")?).await?}}),
            "getLyrics" => json!({"lyrics": self.lyrics_by_name(params).await?}),
            // Apps ask for these while loading and show nothing for an empty answer.
            "getGenres" => json!({"genres": {"genre": []}}),
            "getSongsByGenre" => json!({"songsByGenre": {"song": []}}),
            "getNowPlaying" => json!({"nowPlaying": {"entry": []}}),
            "getArtistInfo" => json!({"artistInfo": {}}),
            "getArtistInfo2" => json!({"artistInfo2": {}}),
            "getAlbumInfo" | "getAlbumInfo2" => json!({"albumInfo": {}}),
            "getPodcasts" => json!({"podcasts": {"channel": []}}),
            "getNewestPodcasts" => json!({"newestPodcasts": {"episode": []}}),
            "getInternetRadioStations" => json!({"internetRadioStations": {"internetRadioStation": []}}),
            "getBookmarks" => json!({"bookmarks": {"bookmark": []}}),
            "getShares" => json!({"shares": {"share": []}}),
            "getScanStatus" => json!({"scanStatus": {"scanning": false}}),
            _ => return Err(Fail::Unsupported),
        })
    }

    fn profile(&self) -> Value {
        let mut profile = json!({"username": self.member.email, "email": self.member.email, "folder": [1]});
        for role in ["scrobblingEnabled", "streamRole", "downloadRole", "playlistRole"] {
            profile[role] = true.into();
        }
        for role in ["adminRole", "settingsRole", "uploadRole", "coverArtRole", "commentRole", "podcastRole", "jukeboxRole", "shareRole", "videoConversionRole"] {
            profile[role] = false.into();
        }
        profile
    }

    async fn rows(&self, sql: &str, arguments: PgArguments) -> Result<Vec<PgRow>, Fail> {
        Ok(sqlx::query_with(sql, arguments).fetch_all(&self.state.db).await?)
    }

    async fn songs(&self, condition: &str, tail: &str, arguments: PgArguments) -> Result<Vec<Value>, Fail> {
        let sql = format!(
            "SELECT t.id,t.title,t.artist,{} AS main,coalesce(t.album,'') AS album,t.year,t.bytes,t.created_at,\
             coalesce(t.duration_sec,t.existing_duration_sec) AS seconds,coalesce(t.file_path,t.existing_file_path) AS file,\
             l.created_at AS liked_at,{BROWSER_HAS_ART} AS art FROM {FROM} WHERE {} AND {condition} {tail}",
            main(), visible());
        Ok(self.rows(&sql, arguments).await?.iter().map(song).collect())
    }

    /// `condition` chooses songs (`t`), `tail` albums: filter, order and limit.
    async fn albums(&self, condition: &str, tail: &str, arguments: PgArguments) -> Result<Vec<Value>, Fail> {
        // Plays are added as rows of their own: joined to every song, a large library took minutes.
        let sql = format!(
            "SELECT * FROM (SELECT main,album,sum(songs)::bigint AS songs,max(year) AS year,coalesce(sum(seconds),0)::bigint AS seconds,\
             max(added) AS added,min(cover)::uuid AS cover,sum(plays)::bigint AS plays,max(heard) AS heard FROM (\
               SELECT {main} AS main,coalesce(t.album,'') AS album,count(*) AS songs,max(t.year) AS year,\
                 sum(coalesce(t.duration_sec,t.existing_duration_sec)) AS seconds,coalesce(max(t.ready_at),max(t.created_at)) AS added,\
                 min(t.id::text) FILTER (WHERE {BROWSER_HAS_ART}) AS cover,0 AS plays,NULL::timestamptz AS heard \
               FROM {FROM} WHERE {visible} AND {condition} GROUP BY 1,2 UNION ALL \
               SELECT {main},coalesce(t.album,''),0,NULL,NULL,NULL,NULL,h.plays,h.heard FROM \
                 (SELECT track_id,count(*) AS plays,max(created_at) AS heard FROM music_history WHERE user_id=$3 GROUP BY 1) h \
                 JOIN tracks t ON t.id=h.track_id) s \
             GROUP BY 1,2 HAVING sum(songs)>0) g WHERE main<>'' {tail}",
            main = main(), visible = visible());
        Ok(self.rows(&sql, arguments).await?.iter().map(album).collect())
    }

    async fn artists(&self, condition: &str, tail: &str, arguments: PgArguments) -> Result<Vec<Value>, Fail> {
        let sql = format!(
            "SELECT * FROM (SELECT {} AS main,count(DISTINCT coalesce(t.album,'')) AS albums FROM {FROM} \
             WHERE {} AND {condition} GROUP BY 1) g WHERE main<>'' {tail}",
            main(), visible());
        Ok(self.rows(&sql, arguments).await?.iter().map(|row| {
            let name: String = row.get("main");
            let id = artist_id(&name);
            json!({"id": id, "name": name, "coverArt": id, "albumCount": row.get::<i64, _>("albums")})
        }).collect())
    }

    /// Artists under their first letter.
    async fn index(&self) -> Result<Vec<Value>, Fail> {
        let mut letters = std::collections::BTreeMap::<String, Vec<Value>>::new();
        for artist in self.artists("true", "ORDER BY mint_search_text(main),main", with!(self)).await? {
            let first = artist["name"].as_str().and_then(|name| name.chars().next()).filter(|c| c.is_alphabetic());
            letters.entry(first.map_or_else(|| "#".into(), |c| c.to_uppercase().collect())).or_default().push(artist);
        }
        Ok(letters.into_iter().map(|(name, artist)| json!({"name": name, "artist": artist})).collect())
    }

    async fn artist(&self, id: &str, list: &str) -> Result<Value, Fail> {
        let (Some(name), _) = scope("artist", Some(id)).ok_or(Fail::NotFound)? else {
            return Err(Fail::NotFound);
        };
        let albums = self.albums(&format!("{}=$4", main()), "ORDER BY (album=''),year DESC NULLS LAST,album", with!(self, name.clone())).await?;
        if albums.is_empty() {
            return Err(Fail::NotFound);
        }
        Ok(json!({"id": id, "name": name, "coverArt": id, "albumCount": albums.len(), list: albums}))
    }

    async fn album(&self, id: &str, list: &str) -> Result<Value, Fail> {
        let (Some(artist), Some(title)) = scope("album", Some(id)).ok_or(Fail::NotFound)? else {
            return Err(Fail::NotFound);
        };
        let condition = format!("{}=$4 AND coalesce(t.album,'')=$5", main());
        let mut album = self.albums(&condition, "", with!(self, artist.clone(), title.clone())).await?.pop().ok_or(Fail::NotFound)?;
        // Mint keeps no track numbers; a library's file names usually start with them.
        album[list] = self.songs(&condition, "ORDER BY t.existing_library_key,t.title,t.id", with!(self, artist, title)).await?.into();
        Ok(album)
    }

    async fn directory(&self, id: &str) -> Result<Value, Fail> {
        if id == "1" {
            let mut artists = self.artists("true", "ORDER BY mint_search_text(main),main", with!(self)).await?;
            for artist in &mut artists {
                artist["title"] = artist["name"].clone();
                artist["isDir"] = true.into();
            }
            return Ok(json!({"id": "1", "name": "Music", "child": artists}));
        }
        if id.starts_with("al_") { self.album(id, "child").await } else { self.artist(id, "child").await }
    }

    async fn album_list(&self, params: &Params) -> Result<Vec<Value>, Fail> {
        let (size, offset) = (params.number("size", 10, 500), params.number("offset", 0, i64::MAX));
        let order = match params.need("type")?.as_str() {
            "random" => "ORDER BY random()",
            "newest" => "ORDER BY added DESC,album,main",
            "frequent" | "highest" => "AND plays>0 ORDER BY plays DESC,album,main",
            "recent" => "AND plays>0 ORDER BY heard DESC,album,main",
            "alphabeticalByName" => "ORDER BY mint_search_text(album),album,main",
            "alphabeticalByArtist" => "ORDER BY mint_search_text(main),main,album",
            "byYear" => {
                let (from, to) = (params.number("fromYear", 0, 9999) as i32, params.number("toYear", 9999, 9999) as i32);
                let order = if from > to { "DESC" } else { "ASC" };
                return self.albums("t.album<>''", &format!("AND year BETWEEN $4 AND $5 ORDER BY year {order},album,main LIMIT $6 OFFSET $7"),
                    with!(self, from.min(to), from.max(to), size, offset)).await;
            }
            // Only songs are liked in Mint, and it has no genres.
            "starred" | "byGenre" => return Ok(vec![]),
            _ => return Err(Fail::Unsupported),
        };
        self.albums("t.album<>''", &format!("{order} LIMIT $4 OFFSET $5"), with!(self, size, offset)).await
    }

    /// Other songs by the same artist, shuffled.
    async fn similar(&self, params: &Params) -> Result<Vec<Value>, Fail> {
        let id = params.need("id")?;
        let artist = if let Some((Some(artist), _)) = scope("artist", Some(&id)).or_else(|| scope("album", Some(&id))) { artist } else {
            let id = Uuid::parse_str(&id).map_err(|_| Fail::NotFound)?;
            let sql = format!("SELECT {} FROM {FROM} WHERE {} AND t.id=$4", main(), visible());
            self.rows(&sql, with!(self, id)).await?.first().ok_or(Fail::NotFound)?.get(0)
        };
        self.songs(&format!("{}=$4 AND t.id::text<>$5", main()), "ORDER BY random() LIMIT $6", with!(self, artist, id, params.number("count", 50, 500))).await
    }

    async fn starred(&self) -> Result<Value, Fail> {
        let songs = self.songs("l.track_id IS NOT NULL", "ORDER BY l.created_at DESC,t.id", with!(self)).await?;
        Ok(json!({"artist": [], "album": [], "song": songs}))
    }

    /// An empty search lists everything, which is how many apps copy a library.
    async fn search(&self, params: &Params) -> Result<Value, Fail> {
        let query = params.get("query").unwrap_or_default();
        let words: Option<String> = sqlx::query_scalar("SELECT string_agg(word || ':*',' & ') FROM unnest(string_to_array(mint_search_text($1),' ')) word WHERE word<>''")
            .bind(&query).fetch_one(&self.state.db).await?;
        let matches = |text: &str| format!("($4::text IS NULL OR to_tsvector('simple',mint_search_text({text})) @@ to_tsquery('simple',$4))");
        // The index is on all of a song's words, so every list starts from it.
        let song = matches("t.title || ' ' || t.artist || ' ' || coalesce(t.album,'')");
        // What starts with the words comes first.
        let tail = |text: &str, order: &str| format!("ORDER BY ($5<>'' AND starts_with(mint_search_text({text}),mint_search_text($5))) DESC,{order} LIMIT $6 OFFSET $7");
        let page = |kind: &str| (params.number(&format!("{kind}Count"), 20, 5000), params.number(&format!("{kind}Offset"), 0, i64::MAX));
        let (artists, albums, songs) = (page("artist"), page("album"), page("song"));
        Ok(json!({
            "artist": if artists.0 == 0 { vec![] } else {
                self.artists(&format!("{song} AND {}", matches(&main())), &tail("main", "main"), with!(self, words.clone(), query.clone(), artists.0, artists.1)).await?
            },
            "album": if albums.0 == 0 { vec![] } else {
                self.albums(&format!("t.album<>'' AND {song} AND {}", matches(&format!("t.album || ' ' || {}", main()))), &tail("album", "album,main"),
                    with!(self, words.clone(), query.clone(), albums.0, albums.1)).await?
            },
            "song": if songs.0 == 0 { vec![] } else {
                self.songs(&song, &tail("t.title", "t.title,t.id"),
                    with!(self, words, query, songs.0, songs.1)).await?
            },
        }))
    }

    async fn playlists(&self, id: Option<Uuid>) -> Result<Vec<Value>, Fail> {
        let sql = format!(
            "SELECT c.id,c.title,c.description,c.created_at,c.updated_at,c.owner_id=$3 AS own,u.name,\
             (c.rules IS NOT NULL AND c.rules<>'null'::jsonb) AS smart,n.songs,n.seconds,n.cover \
             FROM music_collections c JOIN users u ON u.id=c.owner_id CROSS JOIN LATERAL (\
               SELECT count(*) AS songs,coalesce(sum(coalesce(t.duration_sec,t.existing_duration_sec)),0)::bigint AS seconds,\
               (array_agg(t.id ORDER BY e.position,e.id))[1] AS cover \
               FROM music_entries e JOIN tracks t ON t.id=e.track_id WHERE e.collection_id=c.id AND {}) n \
             WHERE (c.owner_id=$3 OR EXISTS(SELECT 1 FROM music_members m WHERE m.collection_id=c.id AND m.user_id=$3 AND m.accepted)) \
             AND ($4::uuid IS NULL OR c.id=$4) ORDER BY c.updated_at DESC,c.id LIMIT 1000", visible());
        let mut playlists = Vec::new();
        for row in self.rows(&sql, with!(self, id)).await? {
            let id: Uuid = row.get("id");
            let smart: bool = row.get("smart");
            let mut playlist = json!({
                "id": id, "name": row.get::<String, _>("title"), "comment": row.get::<String, _>("description"),
                // Apps allow editing when the owner is who signed in.
                "owner": if row.get("own") { self.member.email.clone() } else { row.get("name") },
                "public": false, "readonly": smart, "songCount": row.get::<i64, _>("songs"), "duration": row.get::<i64, _>("seconds"),
                "created": row.get::<DateTime<Utc>, _>("created_at"), "changed": row.get::<DateTime<Utc>, _>("updated_at"),
                "coverArt": row.get::<Option<Uuid>, _>("cover"),
            });
            if smart {
                // One broken rule must not hide the other playlists.
                let Ok(detail) = collection_detail_page(&self.state.db, self.user(), id, Some(0), None).await else { continue };
                playlist["songCount"] = detail["entryTotal"].clone();
                playlist["duration"] = detail["durationTotal"].clone();
                playlist["coverArt"] = detail["entries"][0]["track"]["id"].clone();
            }
            if playlist["coverArt"].is_null() {
                playlist.as_object_mut().map(|playlist| playlist.remove("coverArt"));
            }
            playlists.push(playlist);
        }
        Ok(playlists)
    }

    async fn playlist(&self, id: Uuid) -> Result<Value, Fail> {
        let mut playlist = self.playlists(Some(id)).await?.pop().ok_or(Fail::NotFound)?;
        let songs = if playlist["readonly"] == true {
            let detail = collection_detail(&self.state.db, self.user(), id).await?;
            let ids: Vec<Uuid> = detail["entries"].as_array().into_iter().flatten()
                .filter_map(|entry| Uuid::parse_str(entry["track"]["id"].as_str()?).ok()).collect();
            self.songs("t.id=ANY($4)", "ORDER BY array_position($4,t.id)", with!(self, ids)).await?
        } else {
            self.entries(id).await?
        };
        playlist["songCount"] = songs.len().into();
        playlist["entry"] = songs.into();
        Ok(playlist)
    }

    /// Apps remove songs by their index here, so this must list the same entries as `shown` in `edit`.
    async fn entries(&self, id: Uuid) -> Result<Vec<Value>, Fail> {
        let sql = format!("SELECT array_agg(t.id ORDER BY e.position,e.id) FROM music_entries e JOIN tracks t ON t.id=e.track_id WHERE e.collection_id=$4 AND {}", visible());
        let ids: Vec<Uuid> = self.rows(&sql, with!(self, id)).await?.first().and_then(|row| row.get(0)).unwrap_or_default();
        let songs: std::collections::HashMap<String, Value> = self.songs("t.id=ANY($4)", "", with!(self, ids.clone())).await?
            .into_iter().map(|song| (song["id"].as_str().unwrap_or_default().to_owned(), song)).collect();
        Ok(ids.iter().filter_map(|id| songs.get(&id.to_string()).cloned()).collect())
    }

    async fn change<T: Send + 'static>(
        &self,
        operation: impl for<'a> FnOnce(&'a mut sqlx::Transaction<'static, sqlx::Postgres>) -> MutationFuture<'a, T, CollectionError> + Send + 'static,
    ) -> Result<T, Fail> {
        guarded_playback_mutation(self.state, &self.member.session, Duration::from_secs(30), None, operation,
            |error| operation_error(error.status, error.message)).await.map_err(|response| status_fail(response.status().as_u16()))
    }

    async fn create(&self, name: String, songs: Vec<Uuid>) -> Result<Uuid, Fail> {
        let user = self.user();
        self.change(move |tx| Box::pin(async move {
            let made = collection_store::create_collection_in(tx, user, json!({"title": name})).await?;
            let id = serde_json::from_value(made["id"].clone()).map_err(|_| sqlx::Error::RowNotFound)?;
            append(tx, user, id, 1, &songs).await?;
            Ok(id)
        })).await
    }

    async fn delete(&self, id: Uuid) -> Result<(), Fail> {
        let user = self.user();
        self.change(move |tx| Box::pin(async move {
            let revision = revision(tx, id).await?;
            mutate_collection_in(tx, user, id, json!({"action": "delete", "revision": revision})).await.map(|_| ())
        })).await
    }

    async fn edit(&self, id: Uuid, title: Option<String>, comment: Option<String>, add: Vec<Uuid>, remove: Remove) -> Result<(), Fail> {
        let user = self.user();
        // Songs still on their way aren't shown to apps, so replacing the rest leaves them alone.
        let shown_entries = format!("SELECT e.id FROM music_entries e JOIN tracks t ON t.id=e.track_id WHERE e.collection_id=$4 AND $3::uuid IS NOT NULL AND {} ORDER BY e.position,e.id", visible());
        let arguments = with!(self, id);
        self.change(move |tx| Box::pin(async move {
            let revision = revision(tx, id).await?;
            let mut update = json!({"action": "update", "revision": revision});
            for (key, value) in [("title", title), ("description", comment)] {
                if let Some(value) = value {
                    update[key] = value.into();
                }
            }
            // Also checks that this member may edit it.
            mutate_collection_in(tx, user, id, update).await?;
            if !matches!(&remove, Remove::Indexes(indexes) if indexes.is_empty()) {
                let shown: Vec<Uuid> = sqlx::query_with(&shown_entries, arguments).fetch_all(&mut **tx).await?.iter().map(|row| row.get(0)).collect();
                let gone: Vec<Uuid> = match remove {
                    Remove::All => shown,
                    Remove::Indexes(indexes) => indexes.iter().filter_map(|index| shown.get(*index).copied()).collect(),
                };
                sqlx::query("DELETE FROM music_entries WHERE collection_id=$1 AND id=ANY($2)").bind(id).bind(gone).execute(&mut **tx).await?;
            }
            append(tx, user, id, revision + 1, &add).await
        })).await
    }

    async fn like(&self, params: &Params, liked: bool) -> Result<(), Fail> {
        // Albums and artists are saved from Mint's own pages, which know them by other ids.
        let songs = params.songs("id").map_err(|_| Fail::Unsupported)?;
        if songs.is_empty() {
            return Err(if params.get("albumId").or(params.get("artistId")).is_some() { Fail::Unsupported } else { Fail::Missing });
        }
        let user = self.user();
        guarded_playback_mutation(self.state, &self.member.session, IO_TIMEOUT, Some("4s"), move |tx| Box::pin(async move {
            for song in songs {
                music_state::set_like_in_tx(tx, user, song, liked).await?;
            }
            Ok(())
        }), music_state_routes::map_error).await.map_err(|response| status_fail(response.status().as_u16()))
    }

    /// An app reports a song once it counts as played, sometimes much later and more than once.
    async fn scrobble(&self, params: &Params) -> Result<(), Fail> {
        let songs = params.songs("id")?;
        if songs.is_empty() {
            return Err(Fail::Missing);
        }
        if params.get("submission").as_deref() == Some("false") {
            return Ok(());
        }
        let now = Utc::now();
        let times: Vec<Option<DateTime<Utc>>> = params.all("time").map(|time| DateTime::from_timestamp_millis(time.parse().ok()?)).collect();
        for (index, song) in songs.into_iter().enumerate() {
            let at = times.get(index).copied().flatten().unwrap_or(now).min(now);
            let digest = Sha256::digest(format!("subsonic:{}:{song}:{}", self.user(), at.timestamp_millis()));
            let play = music_state::HistoryInput {
                event_id: Uuid::from_slice(&digest[..16]).map_err(|_| Fail::Server)?,
                track_id: song,
                // The app doesn't say how much was heard; this is cut to the song's length.
                listened_ms: 86_400_000,
                completed: true,
                started_at: Some(at),
            };
            let played = music_state::record_history(&self.state.db, self.user(), play);
            match linked::watch(self.state.links.clone(), None, played).await {
                // A song that has left the library must not block the rest.
                Ok(_) | Err(music_state::MusicStateError::NotFound(_)) => {}
                Err(_) => return Err(Fail::Server),
            }
        }
        Ok(())
    }

    async fn lyrics(&self, id: Uuid) -> Result<Vec<Value>, Fail> {
        let song = self.songs("t.id=$4", "", with!(self, id)).await?.pop().ok_or(Fail::NotFound)?;
        let found = player_metadata::lyrics_for_session(&self.state, id.to_string(), &self.member.session, "lyrics").await
            .map_err(|response| status_fail(response.status().as_u16()))?;
        let mut list = Vec::new();
        for (key, synced) in [("syncedLyrics", true), ("plainLyrics", false)] {
            let Some(text) = found["lyrics"][key].as_str().filter(|text| !text.trim().is_empty()) else { continue };
            let lines = if synced { timed_lines(text, found["offsetMs"].as_i64().unwrap_or(0)) } else {
                text.lines().map(|line| json!({"value": line.trim()})).collect()
            };
            if !lines.is_empty() {
                list.push(json!({"displayArtist": song["artist"], "displayTitle": song["title"], "lang": "und", "synced": synced, "line": lines}));
            }
        }
        Ok(list)
    }

    /// The older call names a song instead of giving its id.
    async fn lyrics_by_name(&self, params: &Params) -> Result<Value, Fail> {
        let (artist, title) = (params.get("artist").unwrap_or_default(), params.get("title").unwrap_or_default());
        let song = self.songs(&format!("lower(t.title)=lower($4) AND lower($5) IN (lower(t.artist),lower({}))", main()), "ORDER BY t.id LIMIT 1", with!(self, title, artist)).await?.pop();
        let Some(song) = song else { return Ok(json!({})) };
        let id = song["id"].as_str().and_then(|id| Uuid::parse_str(id).ok()).ok_or(Fail::Server)?;
        let lines: Vec<String> = self.lyrics(id).await?.pop().and_then(|lyrics| Some(lyrics["line"].as_array()?.iter()
            .filter_map(|line| line["value"].as_str().map(str::to_owned)).collect())).unwrap_or_default();
        Ok(if lines.is_empty() { json!({}) } else { json!({"artist": song["artist"], "title": song["title"], "value": lines.join("\n")}) })
    }

    async fn stream(&self, params: &Params, may_convert: bool, method: Method, headers: HeaderMap) -> Result<Response, Fail> {
        let id = params.song("id")?;
        let song = timeout(IO_TIMEOUT, self.songs("t.id=$4", "", with!(self, id))).await.map_err(|_| Fail::Server)??.pop().ok_or(Fail::NotFound)?;
        let serve = |format| serve_audio(self.state.clone(), id, method.clone(), headers.clone(), self.member.session.clone(), format);
        if may_convert && wants_mp3(&song, params.get("format").as_deref(), params.number("maxBitRate", 0, i64::MAX)) {
            let response = serve(Some(proto::ConvertedFormat::Mp3)).await;
            // The file itself is better than nothing when converting is off or busy.
            if !response.status().is_server_error() {
                return Ok(response);
            }
        }
        Ok(serve(None).await)
    }

    async fn cover(&self, id: &str, method: Method, headers: HeaderMap) -> Result<Response, Fail> {
        let artist = id.starts_with("ar_");
        let track = if let Ok(id) = Uuid::parse_str(id) { id } else {
            let (name, title) = scope(if artist { "artist" } else { "album" }, Some(id)).ok_or(Fail::NotFound)?;
            let sql = format!("SELECT t.id FROM {FROM} WHERE {} AND {}=$4 AND ($5::text IS NULL OR coalesce(t.album,'')=$5) ORDER BY {BROWSER_HAS_ART} DESC,t.id::text LIMIT 1", visible(), main());
            timeout(DEADLINE, self.rows(&sql, with!(self, name, title))).await.map_err(|_| Fail::Server)??.first().ok_or(Fail::NotFound)?.get(0)
        };
        let serve = |kind| serve_artwork(self.state.clone(), public_artwork::shared(), track, kind, method.clone(), headers.clone());
        if artist {
            let response = serve(ArtworkKind::Artist).await;
            if response.status().is_success() || response.status() == StatusCode::NOT_MODIFIED {
                return Ok(response);
            }
        }
        Ok(serve(ArtworkKind::Album).await)
    }
}

enum Remove {
    Indexes(Vec<usize>),
    All,
}

async fn revision(tx: &mut sqlx::Transaction<'static, sqlx::Postgres>, id: Uuid) -> Result<i32, CollectionError> {
    sqlx::query_scalar("SELECT revision FROM music_collections WHERE id=$1 FOR UPDATE")
        .bind(id).fetch_optional(&mut **tx).await?
        .ok_or(CollectionError { status: 404, message: "Playlist not found or invitation not accepted." })
}

async fn append(tx: &mut sqlx::Transaction<'static, sqlx::Postgres>, user: Uuid, id: Uuid, mut revision: i32, songs: &[Uuid]) -> Result<(), CollectionError> {
    for songs in songs.chunks(1000) {
        mutate_collection_in(tx, user, id, json!({"action": "append", "revision": revision, "trackIds": songs})).await?;
        revision += 1;
    }
    Ok(())
}

fn main() -> String {
    album_artist("t.artist")
}

/// Songs this member can play now.
fn visible() -> String {
    format!("({}) AND {}", playable(), local_track::upload_access("$3"))
}

fn song(row: &PgRow) -> Value {
    let id: Uuid = row.get("id");
    let (title, main, album): (String, String, String) = (row.get("title"), row.get("main"), row.get("album"));
    let file: String = row.get("file");
    let suffix = file.rsplit_once('.').map(|(_, suffix)| suffix.to_ascii_lowercase()).unwrap_or_default();
    let seconds = row.get::<Option<i32>, _>("seconds").filter(|seconds| *seconds > 0);
    let bytes = row.get::<Option<i64>, _>("bytes").filter(|bytes| *bytes > 0);
    let album_name = if album.is_empty() { NO_ALBUM } else { &album };
    let part = |text: &str| text.replace(['/', '\\'], "_");
    let album_id = album_id(&main, &album);
    let mut song = json!({
        "id": id, "parent": album_id, "isDir": false, "isVideo": false, "type": "music", "mediaType": "song",
        "title": title, "album": album_name, "artist": row.get::<String, _>("artist"),
        "albumId": album_id, "artistId": artist_id(&main), "contentType": media_type(&file), "suffix": suffix,
        // Apps name their downloads after it; it isn't where the file is.
        "path": format!("{}/{}/{}.{suffix}", part(&main), part(album_name), part(&title)),
        "created": row.get::<DateTime<Utc>, _>("created_at"),
    });
    if row.get("art") {
        song["coverArt"] = json!(id);
    }
    for (key, value) in [
        ("year", row.get::<Option<i32>, _>("year").map(i64::from)),
        ("duration", seconds.map(i64::from)),
        ("size", bytes),
        ("bitRate", seconds.zip(bytes).map(|(seconds, bytes)| bytes * 8 / 1000 / i64::from(seconds))),
    ] {
        if let Some(value) = value {
            song[key] = value.into();
        }
    }
    if let Some(liked) = row.get::<Option<DateTime<Utc>>, _>("liked_at") {
        song["starred"] = json!(liked);
    }
    song
}

fn album(row: &PgRow) -> Value {
    let (artist, title): (String, String) = (row.get("main"), row.get("album"));
    let name = if title.is_empty() { NO_ALBUM } else { &title };
    let artist_id = artist_id(&artist);
    let mut album = json!({
        "id": album_id(&artist, &title), "parent": artist_id, "isDir": true, "name": name, "title": name, "album": name,
        "artist": artist, "artistId": artist_id, "songCount": row.get::<i64, _>("songs"), "duration": row.get::<i64, _>("seconds"),
        "playCount": row.get::<i64, _>("plays"), "created": row.get::<DateTime<Utc>, _>("added"),
    });
    if let Some(year) = row.get::<Option<i32>, _>("year") {
        album["year"] = year.into();
    }
    if let Some(cover) = row.get::<Option<Uuid>, _>("cover") {
        album["coverArt"] = json!(cover);
    }
    album
}

/// Mint converts only to MP3, which takes a while, so it is worth it only for an app that can't play
/// the file or has asked to save data.
fn wants_mp3(song: &Value, format: Option<&str>, max_kbps: i64) -> bool {
    if format == Some("raw") {
        return false;
    }
    let smaller = max_kbps > 0 && song["bitRate"].as_i64().is_some_and(|kbps| kbps > max_kbps.max(192));
    smaller || (format == Some("mp3") && song["suffix"] != "mp3")
}

fn timed_lines(text: &str, offset: i64) -> Vec<Value> {
    static TIMES: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    static WORDS: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let times = TIMES.get_or_init(|| regex::Regex::new(r"\[(\d{1,3}):(\d{2})(?:\.(\d{1,3}))?\]").expect("valid regex"));
    let words = WORDS.get_or_init(|| regex::Regex::new(r"<\d{1,3}:\d{2}(?:\.\d{1,3})?>").expect("valid regex"));
    let mut lines = Vec::new();
    for line in text.lines() {
        let words = words.replace_all(line, "");
        let value = times.replace_all(&words, "").trim().to_owned();
        for time in times.captures_iter(line) {
            let part = |index: usize| time.get(index).map_or("", |part| part.as_str());
            let number = |text: &str| text.parse::<i64>().unwrap_or(0);
            let start = (number(part(1)) * 60 + number(part(2))) * 1000 + number(&format!("{:0<3}", part(3))) + offset;
            lines.push((start.max(0), value.clone()));
        }
    }
    lines.sort_by_key(|(start, _)| *start);
    lines.into_iter().map(|(start, value)| json!({"start": start, "value": value})).collect()
}

#[cfg(test)]
#[path = "subsonic_tests.rs"]
mod tests;
