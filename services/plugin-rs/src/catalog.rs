//! What every kind of music plugin answers, on the web or next to Mint: `docs/plugins.md` describes
//! it. An entry that makes no sense is left out; the rest still counts.

use crate::local::{Audio, Plugin, Unreachable};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fmt;
use url::Url;

/// Upper bound for one JSON answer, a picture and a song.
pub const MAX_ANSWER: usize = 2 << 20;
pub const MAX_PICTURE: usize = 8 << 20;
pub const MAX_AUDIO: u64 = 600 << 20;
/// Shelves and searches one plugin may have, entries in one answer, and songs on one page.
pub const CATALOGS: usize = 12;
pub const SHELF: usize = 30;
pub const SONGS: usize = 500;

/// Where the manifest of a program next to Mint is said to be. The port changes with every start, so
/// what Mint keeps is written with this address instead; [`Plugin::fetch`] knows the real one.
pub const HOME: &str = "http://plugin.invalid/v2/manifest.json";

pub fn home() -> Url {
    Url::parse(HOME).expect("a valid address")
}

#[derive(Clone, Debug, PartialEq)]
pub struct Manifest {
    pub key: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub logo: Option<String>,
    pub resources: Vec<String>,
    pub catalogs: Vec<Catalog>,
    /// For a plugin with files: whether Mint's catalog should describe its music (`true`, as when its names come from
    /// the files) or nobody (`false`, as when it has proper names and covers), until an administrator chooses. None
    /// when it doesn't say, and Mint goes by its entries.
    pub describe: Option<bool>,
}

impl Manifest {
    pub fn offers(&self, resource: &str) -> bool {
        self.resources.iter().any(|name| name == resource)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Catalog {
    pub kind: &'static str,
    pub id: String,
    pub name: String,
    /// It answers searches.
    pub search: bool,
    /// It can be asked for what comes after the first entries.
    pub skip: bool,
    /// It has something to show without a search.
    pub shelf: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct License {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// What a plugin says about a song's file, so that Mint can compare sources before it fetches one.
/// Everything is optional: what isn't known is left out.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Quality {
    /// Such as `flac`, `alac`, `pcm`, `mp3`, `aac`, `opus` or `vorbis`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub codec: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lossless: Option<bool>,
    /// In Hz.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sample_rate: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bit_depth: Option<u32>,
    /// On average, in kbit/s.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bitrate: Option<u32>,
    /// The size of the whole file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
}

impl Quality {
    /// What can't be true is left out. None when nothing remains.
    fn read(given: &Value) -> Option<Self> {
        let number = |name: &str, from: u64, to: u64| given[name].as_u64().filter(|n| (from..=to).contains(n));
        let small = |name: &str, from: u32, to: u32| number(name, from.into(), to.into()).and_then(|n| u32::try_from(n).ok());
        let codec = line(&given["codec"], 20).map(|codec| codec.to_ascii_lowercase());
        let lossless = match codec.as_deref() {
            Some("flac" | "alac" | "pcm") => Some(true),
            Some("mp3" | "aac" | "opus" | "vorbis") => Some(false),
            _ => given["lossless"].as_bool(),
        };
        let quality = Self {
            codec,
            lossless,
            sample_rate: small("sampleRate", 8_000, 768_000),
            bit_depth: small("bitDepth", 8, 64),
            bitrate: small("bitrate", 8, 50_000),
            bytes: number("bytes", 1, MAX_AUDIO),
        };
        (quality != Self::default()).then_some(quality)
    }
}

/// A song, an album, a playlist or an artist. Mint keeps it as JSON, so fields are only ever added.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Item {
    #[serde(skip)]
    pub kind: &'static str,
    #[serde(skip)]
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub artist: Option<String>,
    #[serde(default)]
    pub album: Option<String>,
    #[serde(default)]
    pub poster: Option<String>,
    #[serde(default)]
    pub year: Option<String>,
    #[serde(default)]
    pub duration: Option<i32>,
    /// `Some(false)` only where the plugin says that this is the clean version; None when it doesn't say. Mint kept
    /// `false` for "not said" before, which now reads as clean: the careful way round.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub explicit: Option<bool>,
    /// The music of a film, a series or a game, where the plugin says so: Mint links it only to another soundtrack.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub soundtrack: Option<bool>,
    /// The artist's page at the same plugin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artist_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<License>,
    /// Its page at the source, for people.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    /// Whom to name, where the artist alone isn't enough.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credit: Option<String>,
    /// The recording's own number, the same at every source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub isrc: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quality: Option<Quality>,
}

impl Item {
    pub fn is_explicit(&self) -> bool { self.explicit == Some(true) }
}

/// One answer of a catalog.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shelf {
    pub items: Vec<Item>,
    /// How many entries these came from, for the next `skip`. 0 is the end.
    pub read: usize,
}

/// An album, playlist or artist with what is on its page.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Page {
    pub about: Item,
    pub description: Option<String>,
    pub songs: Vec<Item>,
    /// Only on an artist's page; playlists can be among them.
    pub albums: Vec<Item>,
    /// The plugin has more than [`SONGS`] of either.
    pub cut: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Lyrics {
    pub plain: Option<String>,
    pub synced: Option<String>,
    pub source: Option<String>,
}

fn line(value: &Value, limit: usize) -> Option<String> {
    let text = match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        _ => return None,
    };
    let text: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let text: String = text.trim().chars().take(limit).collect();
    (!text.is_empty()).then_some(text)
}

fn id(value: &Value) -> Option<String> {
    line(value, 501).filter(|id| id.len() <= 500)
}

fn kind(value: &Value) -> Option<&'static str> {
    ["song", "album", "playlist", "artist"].into_iter().find(|kind| value == *kind)
}

fn web(url: Url) -> Option<String> {
    (matches!(url.scheme(), "http" | "https") && url.as_str().len() <= 1200).then(|| url.into())
}

/// A picture's address, also one that is written from the plugin's own.
fn picture(home: &Url, value: &Value) -> Option<String> {
    let given = value.as_str().map(str::trim).filter(|url| !url.is_empty())?;
    web(home.join(given).ok()?)
}

/// A page that people open in their browser, so never one of the plugin's own short addresses.
fn link(value: &Value) -> Option<String> {
    web(Url::parse(value.as_str()?.trim()).ok()?)
}

/// `US-ABC-24-00001` and `usabc2400001` are the same recording.
fn isrc(value: &Value) -> Option<String> {
    let code: String = value.as_str()?.chars().filter(|c| !matches!(c, '-' | ' ')).collect();
    let fits = code.len() == 12 && code.bytes().enumerate().all(|(at, b)| match at {
        0 | 1 => b.is_ascii_alphabetic(),
        2..=4 => b.is_ascii_alphanumeric(),
        _ => b.is_ascii_digit(),
    });
    fits.then(|| code.to_ascii_uppercase())
}

fn license(value: &Value) -> Option<License> {
    Some(License { name: line(&value["name"], 100)?, url: link(&value["url"]) })
}

/// The manifest at `home`, or in words for an administrator why it is none.
pub fn manifest(home: &Url, body: &[u8]) -> Result<Manifest, String> {
    let body: Value = serde_json::from_slice(body).map_err(|_| "Its manifest isn’t JSON.")?;
    let wrong = |what: &str| format!("Its manifest has no {what}.");
    let key = line(&body["id"], 101)
        .filter(|key| (2..=100).contains(&key.len()))
        .filter(|key| key.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)))
        .ok_or_else(|| wrong("usable id"))?;
    let list = |value: &Value| value.as_array().cloned().unwrap_or_default();
    let resources: Vec<String> = list(&body["resources"])
        .iter()
        .filter_map(|given| given.as_str().or_else(|| given["name"].as_str()))
        .filter(|name| ["catalog", "meta", "stream", "lyrics"].contains(name))
        .map(str::to_owned)
        .collect();
    if resources.is_empty() {
        return Err(wrong("resources that Mint knows"));
    }
    let catalogs = list(&body["catalogs"])
        .iter()
        .filter_map(|given| {
            let extra = list(&given["extra"]);
            let has = |name: &str| extra.iter().any(|extra| extra["name"] == name);
            Some(Catalog {
                kind: kind(&given["type"])?,
                id: id(&given["id"])?,
                name: line(&given["name"], 80)?,
                search: has("search"),
                skip: has("skip"),
                // One that only answers searches has nothing to show by itself.
                shelf: !extra.iter().any(|extra| extra["isRequired"] == true),
            })
        })
        .take(CATALOGS)
        .collect();
    Ok(Manifest {
        key,
        name: line(&body["name"], 60).ok_or_else(|| wrong("name"))?,
        version: line(&body["version"], 30).unwrap_or_default(),
        description: line(&body["description"], 300).unwrap_or_default(),
        logo: picture(home, &body["logo"]),
        resources,
        catalogs,
        describe: body["describe"].as_bool(),
    })
}

fn percent(part: &str) -> String {
    part.bytes()
        .map(|b| match b {
            b if b.is_ascii_alphanumeric() || b"-._~".contains(&b) => (b as char).to_string(),
            b => format!("%{b:02X}"),
        })
        .collect()
}

/// `…/catalog/album/new/search=blue.json`, next to the manifest at `home`.
pub fn address(home: &Url, parts: &[&str], extra: &[(&str, &str)]) -> Option<Url> {
    let folder = home.path().strip_suffix("manifest.json")?;
    let mut path: Vec<String> = parts.iter().map(|part| percent(part)).collect();
    if !extra.is_empty() {
        let extra: Vec<_> =
            extra.iter().map(|(name, value)| format!("{}={}", percent(name), percent(value))).collect();
        path.push(extra.join("&"));
    }
    let mut url = home.clone();
    url.set_path(&format!("{folder}{}.json", path.join("/")));
    Some(url)
}

fn item(home: &Url, given: &Value, usual: &'static str) -> Option<Item> {
    let duration = given["duration"]
        .as_f64()
        .filter(|seconds| (1.0..=86_400.0).contains(seconds))
        .map(|seconds| seconds.round() as i32);
    Some(Item {
        kind: kind(&given["type"]).unwrap_or(usual),
        id: id(&given["id"])?,
        name: line(&given["name"], 300)?,
        artist: line(&given["artist"], 300),
        album: line(&given["album"], 300),
        poster: picture(home, &given["poster"]),
        year: line(&given["year"], 10),
        duration,
        explicit: given["explicit"].as_bool(),
        soundtrack: given["soundtrack"].as_bool(),
        artist_id: id(&given["artistId"]),
        license: license(&given["license"]),
        link: link(&given["link"]),
        credit: line(&given["credit"], 500),
        isrc: isrc(&given["isrc"]),
        quality: Quality::read(&given["quality"]),
    })
}

/// One entry as in a catalog's lists, of a program next to Mint. It must say its `type`.
pub fn entry(given: &Value) -> Option<Item> {
    item(&home(), given, kind(&given["type"])?)
}

/// What `catalog/…` answers; `usual` is the catalog's own kind.
pub fn shelf(home: &Url, body: &[u8], usual: &'static str) -> Shelf {
    let body: Value = serde_json::from_slice(body).unwrap_or_default();
    let mut shelf = Shelf::default();
    for given in body["metas"].as_array().into_iter().flatten() {
        if shelf.items.len() == SHELF {
            break;
        }
        shelf.read += 1;
        shelf.items.extend(item(home, given, usual));
    }
    shelf
}

/// What `meta/…` answers for `known`. Songs take after the page where they say nothing themselves.
pub fn page(home: &Url, body: &[u8], known: &Item) -> Page {
    let body: Value = serde_json::from_slice(body).unwrap_or_default();
    let meta = &body["meta"];
    let mut given = meta.clone();
    if given["id"].is_null() && given.is_object() {
        given["id"] = json!(known.id);
    }
    let about = Item {
        kind: known.kind,
        id: known.id.clone(),
        ..item(home, &given, known.kind).unwrap_or_else(|| known.clone())
    };
    let mut cut = false;
    let mut list = |name: &str, usual, kinds: &[&str]| -> Vec<Item> {
        let given = meta[name].as_array().into_iter().flatten();
        let mut items: Vec<Item> = given
            .filter_map(|given| item(home, given, usual))
            .filter(|item| kinds.contains(&item.kind))
            .take(SONGS + 1)
            .map(|item| after(item, &about))
            .collect();
        cut |= items.len() > SONGS;
        items.truncate(SONGS);
        items
    };
    let songs = list("songs", "song", &["song"]);
    let albums = if known.kind == "artist" { list("albums", "album", &["album", "playlist"]) } else { Vec::new() };
    Page { description: line(&meta["description"], 1000), songs, albums, about, cut }
}

fn after(mut item: Item, page: &Item) -> Item {
    let artist = page.kind == "artist";
    if item.artist.is_none() {
        item.artist = if artist { Some(page.name.clone()) } else { page.artist.clone() };
        let id = if artist { Some(&page.id) } else { page.artist_id.as_ref() };
        item.artist_id = item.artist_id.or_else(|| id.cloned());
    }
    if !artist {
        item.poster = item.poster.or_else(|| page.poster.clone());
    }
    if page.kind == "album" {
        item.album = item.album.or_else(|| Some(page.name.clone()));
        item.link = item.link.or_else(|| page.link.clone());
        // A song with a licence of its own may have other people to name.
        if item.license.is_none() {
            item.license = page.license.clone();
            item.credit = item.credit.or_else(|| page.credit.clone());
        }
    }
    item
}

/// For how many seconds an answer may be kept at most, if it says so. `0`: not at all.
pub fn good_for(body: &[u8]) -> Option<u64> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Said {
        cache_max_age: Option<u64>,
    }
    serde_json::from_slice::<Said>(body).ok()?.cache_max_age
}

/// Where a song's audio is, and what it is like if the plugin says so.
#[derive(Clone, Debug, PartialEq)]
pub struct Stream {
    pub url: Url,
    pub quality: Option<Quality>,
}

/// The first usable entry of `stream/song/…`.
pub fn first_stream(home: &Url, body: &[u8]) -> Option<Stream> {
    let body: Value = serde_json::from_slice(body).ok()?;
    let mut streams = body["streams"].as_array()?.iter();
    streams.find_map(|stream| {
        let url = home.join(stream["url"].as_str()?).ok()?;
        matches!(url.scheme(), "http" | "https").then(|| Stream { url, quality: Quality::read(&stream["quality"]) })
    })
}

/// Where `stream/song/…` says a song's audio is.
pub fn stream(home: &Url, body: &[u8]) -> Option<Url> {
    first_stream(home, body).map(|stream| stream.url)
}

pub fn lyrics(body: &[u8]) -> Option<Lyrics> {
    let body: Value = serde_json::from_slice(body).ok()?;
    let given = &body["lyrics"];
    let text = |name: &str| given[name].as_str().filter(|text| !text.trim().is_empty()).map(str::to_owned);
    Some(Lyrics { plain: text("plain"), synced: text("synced"), source: line(&given["source"], 100) })
        .filter(|lyrics| lyrics.plain.is_some() || lyrics.synced.is_some())
}

/// Why a plugin gave nothing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Failure {
    /// It says that there is no such thing, so asking again is no use.
    Missing,
    /// Passes.
    Unreachable(Unreachable),
}

impl From<Unreachable> for Failure {
    fn from(reason: Unreachable) -> Self {
        Self::Unreachable(reason)
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing => f.write_str("the plugin doesn't have it"),
            Self::Unreachable(reason) => reason.fmt(f),
        }
    }
}

impl std::error::Error for Failure {}

/// A program next to Mint, asked the way a plugin on the web is. Every address is below [`HOME`].
impl Plugin {
    /// What tells this plugin from all others, for as long as it exists. One on the web can't have
    /// the same: its ids have no colon.
    pub fn key(&self) -> String {
        format!("program:{}", self.id)
    }

    /// Whether an address is one of the plugin's own, which only [`Self::fetch`] and [`Self::audio`]
    /// can open.
    pub fn owns(url: &Url) -> bool {
        url.origin() == home().origin()
    }

    pub async fn manifest(&self) -> Result<Manifest, Failure> {
        let body = self.fetch(&home(), MAX_ANSWER).await?;
        manifest(&home(), &body).map_err(|_| Unreachable::InvalidResponse.into())
    }

    /// A whole answer or picture of at most `limit` bytes.
    pub async fn fetch(&self, url: &Url, limit: usize) -> Result<Vec<u8>, Failure> {
        self.own_bytes(url, limit).await
    }

    /// A song that the plugin sends itself.
    pub async fn audio(&self, url: &Url) -> Result<Audio, Failure> {
        self.own_audio(url).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(url: &str) -> Url {
        Url::parse(url).unwrap()
    }

    #[test]
    fn odd_manifests_are_refused_and_odd_parts_left_out() {
        let home = at("https://music.example/me/manifest.json");
        for bad in [
            "{}",
            "[]",
            "x",
            r#"{"id":"a b","name":"x","resources":["stream"]}"#,
            r#"{"id":"program:x","name":"x","resources":["stream"]}"#,
            r#"{"id":"abc","name":"x","resources":["theme"]}"#,
            r#"{"id":"abc","resources":["stream"]}"#,
        ] {
            assert!(manifest(&home, bad.as_bytes()).is_err(), "{bad}");
        }
        let given = json!({"id": "org.x", "name": " X\n", "version": 2, "logo": "logo.png", "resources": ["catalog", {"name": "stream"}, 3],
            "catalogs": [{"type": "movie", "id": "a", "name": "A"},
                {"type": "artist", "id": "who", "name": "Artists", "extra": [{"name": "skip"}]},
                {"type": "song", "id": "find", "name": "Find", "extra": [{"name": "search", "isRequired": true}]}]});
        let found = manifest(&home, given.to_string().as_bytes()).unwrap();
        assert_eq!((found.name.as_str(), found.version.as_str(), found.logo.as_deref()), ("X", "2", Some("https://music.example/me/logo.png")));
        assert!(found.offers("stream") && !found.offers("lyrics"));
        assert_eq!(found.catalogs, [
            Catalog { kind: "artist", id: "who".into(), name: "Artists".into(), search: false, skip: true, shelf: true },
            Catalog { kind: "song", id: "find".into(), name: "Find".into(), search: true, skip: false, shelf: false },
        ]);
        assert_eq!(found.describe, None, "it doesn't say who describes its music");
        let says = |describe: Value| manifest(&home, json!({"id": "x1", "name": "X", "resources": ["stream"], "describe": describe}).to_string().as_bytes()).unwrap().describe;
        assert_eq!((says(json!(true)), says(json!(false)), says(json!("yes"))), (Some(true), Some(false), None));
    }

    #[test]
    fn addresses_are_next_to_the_manifest() {
        let home = at("https://music.example/KEY/manifest.json");
        let url = |parts: &[&str], extra: &[(&str, &str)]| address(&home, parts, extra).unwrap().to_string();
        assert_eq!(url(&["meta", "album", "a/1 ü"], &[]), "https://music.example/KEY/meta/album/a%2F1%20%C3%BC.json");
        assert_eq!(
            url(&["catalog", "song", "find"], &[("search", "a&b = 50% +"), ("skip", "30")]),
            "https://music.example/KEY/catalog/song/find/search=a%26b%20%3D%2050%25%20%2B&skip=30.json"
        );
        assert_eq!(address(&super::home(), &["stream", "song", "1"], &[]).unwrap().as_str(), "http://plugin.invalid/v2/stream/song/1.json");
        assert_eq!(address(&at("https://music.example/"), &["meta"], &[]), None);
    }

    #[test]
    fn a_shelf_leaves_out_what_makes_no_sense_and_says_how_far_it_read() {
        let home = at("https://music.example/manifest.json");
        let given = br#"{"metas":[{"id":"1","name":"One","duration":61.6,"poster":"javascript:x","license":{"url":"https://a.example/"},"link":"one.html"},
            {"name":"No id"},{"id":2,"type":"album","name":"Two"},{"id":"3","type":"artist","name":"Ada"},
            {"id":"4","name":"Four","license":{"name":"CC BY 4.0","url":"https://creativecommons.org/licenses/by/4.0/"},"link":"https://a.example/4","credit":"Ada\nand Bo","artistId":"3"}]}"#;
        let shelf = super::shelf(&home, given, "song");
        assert_eq!(shelf.read, 5);
        let seen: Vec<_> = shelf.items.iter().map(|item| (item.kind, item.id.as_str(), item.duration)).collect();
        assert_eq!(seen, [("song", "1", Some(62)), ("album", "2", None), ("artist", "3", None), ("song", "4", None)]);
        let [first, .., last] = &shelf.items[..] else { panic!() };
        assert_eq!((&first.poster, &first.license, &first.link), (&None, &None, &None));
        assert_eq!(last.license, Some(License { name: "CC BY 4.0".into(), url: Some("https://creativecommons.org/licenses/by/4.0/".into()) }));
        assert_eq!((last.link.as_deref(), last.credit.as_deref(), last.artist_id.as_deref()), (Some("https://a.example/4"), Some("Ada and Bo"), Some("3")));
        assert_eq!(super::shelf(&home, b"oops", "song"), Shelf::default());

        let metas: Vec<_> = (0..70).map(|n| json!({"id": n, "name": if n == 0 { "" } else { "x" }})).collect();
        let shelf = super::shelf(&home, json!({ "metas": metas }).to_string().as_bytes(), "song");
        assert_eq!((shelf.items.len(), shelf.read), (30, 31));
    }

    #[test]
    fn songs_take_after_their_page() {
        let home = at("https://music.example/manifest.json");
        let by = json!({"name": "CC BY 4.0"});
        let known = |kind| Item { kind, id: "p".into(), name: "Known".into(), ..Item::default() };
        let read = |kind, meta: Value| page(&home, json!({ "meta": meta }).to_string().as_bytes(), &known(kind));
        let songs = json!([{"id": "1", "name": "One"}, {"id": "2", "name": "Two", "artist": "Bo", "license": {"name": "CC0"}}, {"id": "3", "type": "album", "name": "No song"}]);

        let album = read("album", json!({"name": "First", "artist": "Ada", "artistId": "ada", "poster": "a.jpg", "license": by, "credit": "Ada, 2020", "link": "https://a.example/", "songs": songs, "albums": songs}));
        assert_eq!((album.about.id.as_str(), album.about.kind, album.songs.len(), album.albums.len()), ("p", "album", 2, 0));
        let [one, two] = &album.songs[..] else { panic!() };
        assert_eq!((one.artist.as_deref(), one.artist_id.as_deref(), one.album.as_deref()), (Some("Ada"), Some("ada"), Some("First")));
        assert_eq!((one.credit.as_deref(), one.link.as_deref()), (Some("Ada, 2020"), Some("https://a.example/")));
        assert_eq!((one.license.as_ref().unwrap().name.as_str(), one.poster.as_deref()), ("CC BY 4.0", Some("https://music.example/a.jpg")));
        assert_eq!((two.license.as_ref().unwrap().name.as_str(), &two.credit, &two.artist_id), ("CC0", &None, &None));

        let playlist = read("playlist", json!({"license": by, "poster": "p.jpg", "songs": songs}));
        assert_eq!(playlist.about, known("playlist"), "one without a name stays as it was listed");
        assert_eq!((&playlist.songs[0].license, &playlist.songs[0].album), (&None, &None));

        let artist = read("artist", json!({"name": "Ada", "poster": "ada.jpg", "description": "Plays.", "songs": songs, "albums": [{"id": "a", "name": "First"}, {"id": "l", "type": "playlist", "name": "Best"}, {"id": "s", "type": "song", "name": "x"}]}));
        assert_eq!(artist.description.as_deref(), Some("Plays."));
        assert_eq!((artist.songs[0].artist.as_deref(), artist.songs[0].artist_id.as_deref(), &artist.songs[0].poster), (Some("Ada"), Some("p"), &None));
        assert_eq!(artist.albums.iter().map(|album| album.kind).collect::<Vec<_>>(), ["album", "playlist"]);
        assert_eq!(page(&home, b"oops", &known("album")).about, known("album"));

        let many = |n: usize| read("playlist", json!({"songs": (0..n).map(|id| json!({"id": id, "name": "x"})).collect::<Vec<_>>()}));
        assert_eq!((many(500).songs.len(), many(500).cut), (500, false));
        assert_eq!((many(501).songs.len(), many(501).cut), (500, true));
    }

    #[test]
    fn what_mint_kept_before_can_still_be_read() {
        let old = r#"{"name":"One","artist":"Ada","album":null,"poster":null,"year":"2024","duration":2,"explicit":false}"#;
        let item: Item = serde_json::from_str(old).unwrap();
        assert_eq!(serde_json::to_value(&item).unwrap(), serde_json::from_str::<Value>(old).unwrap());
        let unsaid: Item = serde_json::from_str(r#"{"name":"One"}"#).unwrap();
        assert_eq!((unsaid.explicit, serde_json::to_value(&unsaid).unwrap().get("explicit")), (None, None));
    }

    #[test]
    fn clean_is_kept_apart_from_not_said() {
        let home = at("https://music.example/manifest.json");
        let read = |explicit: Value| shelf(&home, json!({"metas": [{"id": "a", "name": "One", "explicit": explicit}]}).to_string().as_bytes(), "song").items[0].explicit;
        assert_eq!((read(json!(true)), read(json!(false)), read(json!(null)), read(json!("yes"))), (Some(true), Some(false), None, None));
    }

    #[test]
    fn a_soundtrack_says_so() {
        let home = at("https://music.example/manifest.json");
        let read = |soundtrack: Value| shelf(&home, json!({"metas": [{"id": "a", "name": "Dune", "soundtrack": soundtrack}]}).to_string().as_bytes(), "album").items[0].soundtrack;
        assert_eq!((read(json!(true)), read(json!(false)), read(json!(null))), (Some(true), Some(false), None));
        let page = page(&home, json!({"meta": {"name": "Dune", "soundtrack": true, "songs": [{"id": "s", "name": "Paul"}]}}).to_string().as_bytes(), &Item { kind: "album", id: "a".into(), name: "Dune".into(), ..Item::default() });
        assert_eq!(page.about.soundtrack, Some(true));
    }

    #[test]
    fn quality_is_read_where_it_makes_sense() {
        let home = at("https://music.example/manifest.json");
        let read = |quality: Value| first_stream(&home, json!({"streams": [{"url": "a", "quality": quality}]}).to_string().as_bytes()).unwrap().quality;
        let flac = json!({"codec": "flac", "lossless": true, "sampleRate": 96000, "bitDepth": 24, "bitrate": 2900, "bytes": 80000000});
        let found = read(flac.clone()).unwrap();
        assert_eq!(serde_json::to_value(&found).unwrap(), flac, "Mint keeps it the way plugins write it");
        assert_eq!((found.sample_rate, found.bit_depth, found.bytes), (Some(96_000), Some(24), Some(80_000_000)));
        for nothing in [json!(null), json!({}), json!("flac"), json!([1]), json!({"bitrate": -1, "bytes": 0, "sampleRate": "x", "bitDepth": 900})] {
            assert_eq!(read(nothing.clone()), None, "{nothing}");
        }
        assert_eq!(read(json!({"codec": "MP3", "lossless": true})).unwrap().lossless, Some(false), "an MP3 is never lossless");
        assert_eq!(read(json!({"codec": "flac"})).unwrap().lossless, Some(true));
        assert_eq!(read(json!({"codec": "wavpack"})).unwrap().lossless, None);

        let song = |isrc: &str| shelf(&home, json!({"metas": [{"id": "1", "name": "One", "isrc": isrc, "quality": {"codec": "opus"}}]}).to_string().as_bytes(), "song").items.remove(0);
        assert_eq!(song("us-abc-24-00001").isrc.as_deref(), Some("USABC2400001"));
        assert_eq!((song("12ABC2400001").isrc, song("USABC24000").isrc, song("ÜSABC240000").isrc), (None, None, None));
        let one = song("USABC2400001");
        assert_eq!(serde_json::from_value::<Item>(json!(one)).unwrap(), Item { kind: "", id: String::new(), ..one });
    }

    #[test]
    fn an_answer_can_say_how_long_it_is_good_for() {
        for (body, seconds) in [(r#"{"metas":[],"cacheMaxAge":300}"#, Some(300)), (r#"{"cacheMaxAge":0}"#, Some(0)), (r#"{"metas":[]}"#, None), (r#"{"cacheMaxAge":"x"}"#, None)] {
            assert_eq!(good_for(body.as_bytes()), seconds, "{body}");
        }
    }

    #[test]
    fn streams_and_lyrics() {
        let home = at("https://music.example/me/manifest.json");
        assert_eq!(stream(&home, br#"{"streams":[{"url":"file:///x"}]}"#), None);
        assert_eq!(stream(&home, br#"{"streams":[{},{"url":"a.mp3"}]}"#).unwrap().as_str(), "https://music.example/me/a.mp3");
        assert!(Plugin::owns(&stream(&super::home(), br#"{"streams":[{"url":"audio/1"}]}"#).unwrap()));
        assert!(!Plugin::owns(&stream(&super::home(), br#"{"streams":[{"url":"https://a.example/1"}]}"#).unwrap()));
        assert_eq!(lyrics(br#"{"lyrics":{"plain":" "}}"#), None);
        assert_eq!(lyrics(br#"{"lyrics":{"synced":"[00:01.00]La"}}"#).unwrap().synced.as_deref(), Some("[00:01.00]La"));
    }
}
