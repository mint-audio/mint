//! Both sides over a real loopback connection, and what Mint makes of a plugin that misbehaves.

use mint_plugin::{
    catalog::{self, Failure},
    download::{self, AudioOffer, Container, Download, Downloader, Error as DownloadError, Progress, ProgressFn, MAX_BYTES},
    fake::{item, said, Cut, Fake, Served, Told},
    music::{self, *},
    server::{DownloadProvider, Server},
    Local, Plugin, Unreachable, CATALOG, DOWNLOAD, MUSIC, PROTOCOL, VIDEO,
};
use serde::Serialize;
use serde_json::{json, Value};
use std::{
    fmt::Debug,
    fs::File,
    future::{pending, Future},
    os::unix::fs::{FileExt, OpenOptionsExt},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    time::{sleep, timeout, Instant},
};

const SONG: &str = "abcdefgh_12";
const CHANNEL: &str = "UCabcdefghijklmnopqrstuv";
const LIST: &str = "VLPLabcdefghijkl";

fn file() -> File {
    File::options()
        .read(true)
        .write(true)
        .custom_flags(libc::O_TMPFILE)
        .open(std::env::temp_dir())
        .unwrap()
}

fn content(file: &File) -> Vec<u8> {
    let mut bytes = vec![0; file.metadata().unwrap().len() as usize];
    file.read_exact_at(&mut bytes, 0).unwrap();
    bytes
}

/// Bytes that show it when any two pieces are swapped.
fn noise(length: usize) -> Vec<u8> {
    let mut state = 1u32;
    let mut bytes: Vec<u8> = (0..length)
        .map(|_| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 24) as u8
        })
        .collect();
    bytes[..4].copy_from_slice(&[0x1a, 0x45, 0xdf, 0xa3]);
    bytes
}

fn song() -> MusicItem {
    MusicItem {
        artist: Some("Ünï 🎵".into()),
        album: Some("Album \"1\"".into()),
        music_video_type: Some("MUSIC_VIDEO_TYPE_ATV".into()),
        duration_seconds: Some(200),
        artist_ids: vec![CHANNEL.into()],
        thumbnail_url: Some("https://i.ytimg.com/x.jpg".into()),
        explicit: true,
        ..item(MusicKind::Song, SONG, "One")
    }
}

fn page() -> MusicPage {
    MusicPage {
        items: vec![song(), item(MusicKind::Video, SONG, "Two")],
        has_more: true,
        continuation: Some("next%3D".into()),
        corrected: Some("one".into()),
    }
}

fn artist() -> Artist {
    Artist {
        source: MusicSource::YouTubeMusic,
        browse_id: CHANNEL.into(),
        name: "Artist".into(),
        radio_playlist_id: Some("RD".into()),
        thumbnail_url: None,
        items: vec![MusicItem {
            year: Some("2001".into()),
            album_type: Some("ep".into()),
            ..item(MusicKind::Album, "MPREb_1", "Album")
        }],
        songs_browse_id: Some(LIST.into()),
        release_lists: vec![ReleaseList {
            release_type: "single".into(),
            browse_id: "MPAD1".into(),
            params: "p".into(),
        }],
    }
}

fn album() -> Album {
    Album {
        source: MusicSource::YouTubeMusic,
        browse_id: "MPREb_1".into(),
        title: "Album".into(),
        thumbnail_url: None,
        artist: Some("Artist".into()),
        artist_ids: vec![CHANNEL.into()],
        year: Some("2001".into()),
        album_type: Some("Album".into()),
        tracks: vec![TrackOccurrence {
            position: 1,
            video_id: Some(SONG.into()),
            title: "One".into(),
            unavailable: false,
            music_video_type: Some("MUSIC_VIDEO_TYPE_OMV".into()),
            duration_seconds: Some(3),
            artist: None,
            artist_ids: vec![],
            explicit: false,
        }],
    }
}

#[tokio::test]
async fn every_music_answer_arrives_as_it_was_given() {
    let fake = Fake::start().await;
    let music = fake.music();
    let playlist = PlaylistPage { title: None, items: vec![song()], continuation: None };
    let songs = PlaylistSongs { browse_id: LIST.into(), title: Some("List".into()), items: vec![song()], complete: false };
    let releases = ArtistReleases { browse_id: CHANNEL.into(), name: "Artist".into(), items: vec![], complete: true };
    let credits = vec![Credit { role: "Written by".into(), names: vec!["A".into(), "B".into()] }];
    let lyrics = Some(Lyrics { plain: Some("La\nla".into()), synced_lrc: None, source: Some("LyricFind".into()) });

    async fn same<T: Serialize + PartialEq + Debug>(
        fake: &Fake,
        asked: impl Future<Output = Result<T, music::Error>>,
        expected: T,
        what: &str,
        question: Value,
    ) {
        let answer = serde_json::to_value(&expected).unwrap();
        fake.on_music(move |_| Ok(answer.clone()));
        assert_eq!(asked.await.as_ref(), Ok(&expected), "{what}");
        let call = fake.calls().pop().unwrap();
        assert_eq!((call.what, call.question), (what, question));
    }
    same(&fake, music.search_page(" one ", MusicKind::Song), page(), "search_page", json!({"query":"one","kind":"song"})).await;
    same(&fake, music.search_more("next%3D", MusicKind::Album), page(), "search_more", json!({"token":"next%3D","kind":"album"})).await;
    same(&fake, music.search_mixed("one"), page(), "search_mixed", json!({"query":"one"})).await;
    same(&fake, music.get_artist(CHANNEL), artist(), "artist", json!({"browse_id":CHANNEL})).await;
    same(&fake, music.get_album("MPREb_1"), album(), "album", json!({"browse_id":"MPREb_1"})).await;
    same(&fake, music.get_playlist_page(LIST), playlist.clone(), "playlist_page", json!({"browse_id":LIST})).await;
    same(&fake, music.get_playlist_continuation("t"), playlist, "playlist_continuation", json!({"token":"t"})).await;
    same(&fake, music.get_playlist_songs(LIST, 100_000), songs, "playlist_songs", json!({"browse_id":LIST,"limit":MAX_PLAYLIST_SONGS})).await;
    same(&fake, music.get_artist_releases(CHANNEL), releases, "artist_releases", json!({"browse_id":CHANNEL})).await;
    same(&fake, music.get_credits(SONG), credits, "credits", json!({"video_id":SONG})).await;
    same(&fake, music.get_lyrics(SONG), lyrics, "lyrics", json!({"video_id":SONG})).await;
    same(&fake, music.get_lyrics(SONG), None, "lyrics", json!({"video_id":SONG})).await;
}

#[tokio::test]
async fn what_cannot_be_looked_up_is_refused_without_asking() {
    let fake = Fake::start().await;
    let music = fake.music();
    let invalid = |what| Err(music::Error::InvalidInput(what));
    assert_eq!(music.search_page(" ", MusicKind::Song).await, invalid("query"));
    assert_eq!(music.search_mixed(&"x".repeat(257)).await, invalid("query"));
    assert_eq!(music.search_more("a b", MusicKind::Song).await, invalid("continuation"));
    assert_eq!(music.get_artist("MPRE_x").await, Err(music::Error::InvalidInput("artist ID")));
    assert_eq!(music.get_album("UCx").await, Err(music::Error::InvalidInput("album ID")));
    assert_eq!(music.get_playlist_songs("VL", 5).await, Err(music::Error::InvalidInput("playlist ID")));
    assert_eq!(music.get_lyrics("../x").await, Err(music::Error::InvalidInput("video ID")));
    let downloader = fake.downloader();
    assert_eq!(downloader.download("../x", &file(), None).await, Err(DownloadError::InvalidVideoId));
    assert_eq!(downloader.resolve_audio("").await, Err(DownloadError::InvalidVideoId));
    assert!(fake.calls().is_empty());
}

#[tokio::test]
async fn music_errors_and_the_priority_travel() {
    let fake = Fake::start().await;
    let throttled = music::Error::Http { status: 429, retry_after_seconds: Some(120) };
    let error = throttled.clone();
    fake.on_music(move |_| Err(error.clone()));
    let music = fake.music();
    assert_eq!(music.get_artist(CHANNEL).await, Err(throttled.clone()));
    assert_eq!(in_background(music.get_artist(CHANNEL)).await, Err(throttled));
    let background: Vec<bool> = fake.calls().iter().map(|call| call.background).collect();
    assert_eq!(background, [false, true]);
}

#[tokio::test]
async fn a_download_arrives_byte_for_byte() {
    let fake = Fake::start().await;
    let audio = noise(70 * 1024 * 1024 + 13);
    let progress = [1, 2, 3].map(|n| Progress { downloaded: n, total: (n > 1).then_some(3) });
    let served = Served { progress: progress.to_vec(), ..Served::audio(audio.clone(), "opus") };
    fake.on_download(move |_| Ok(served.clone()));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = seen.clone();
    let target = file();
    target.write_all_at(b"left over", 0).unwrap();
    let tell: ProgressFn = Arc::new(move |now| sink.lock().unwrap().push(now));
    let download = fake.downloader().download(SONG, &target, Some(tell)).await.unwrap();
    assert_eq!((download.bytes, download.container), (audio.len() as u64, Some(Container::WebM)));
    assert_eq!((download.client.as_str(), download.elapsed), ("fake", Duration::from_millis(1)));
    assert!(content(&target) == audio);
    assert_eq!(*seen.lock().unwrap(), progress);
    assert_eq!(
        fake.downloader().resolve_audio(SONG).await,
        Ok(AudioOffer { codec: "opus".into(), content_length: Some(audio.len() as u64), quality: None })
    );
}

#[tokio::test]
async fn a_video_arrives_as_two_files() {
    let fake = Fake::start().await;
    let (picture, sound) = (noise(900_001), noise(300_007));
    let served = Served { picture: picture.clone(), ..Served::audio(sound.clone(), "aac") };
    fake.on_download(move |_| Ok(served.clone()));
    let files = (file(), file());
    fake.downloader().download_video(SONG, &files.0, &files.1).await.unwrap();
    assert!(content(&files.0) == picture && content(&files.1) == sound);
}

#[tokio::test]
async fn download_errors_keep_their_meaning() {
    let fake = Fake::start().await;
    for error in [DownloadError::AgeRestricted, DownloadError::TooLarge, DownloadError::Http(503), DownloadError::YtDlpMissing] {
        fake.on_download(move |_| Err(error));
        assert_eq!(fake.downloader().download(SONG, &file(), None).await, Err(error));
        assert_eq!(fake.downloader().download_video(SONG, &file(), &file()).await, Err(error));
        assert_eq!(fake.downloader().resolve_audio(SONG).await, Err(error));
    }
}

/// Set once the plugin's work has been dropped.
struct Dropped(Arc<AtomicBool>);
impl Drop for Dropped {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

#[tokio::test]
async fn hanging_up_stops_the_work_in_the_plugin() {
    let fake = Arc::new(Fake::start().await);
    for what in ["artist", "audio", "video", "resolve"] {
        let dropped = Arc::new(AtomicBool::new(false));
        let flag = dropped.clone();
        fake.before(move |_| {
            let guard = Dropped(flag.clone());
            async move {
                let _guard = guard;
                pending().await
            }
        });
        let asked = fake.clone();
        let task = tokio::spawn(async move {
            match what {
                "artist" => drop(asked.music().get_artist(CHANNEL).await),
                "audio" => drop(asked.downloader().download(SONG, &file(), None).await),
                "video" => drop(asked.downloader().download_video(SONG, &file(), &file()).await),
                _ => drop(asked.downloader().resolve_audio(SONG).await),
            }
        });
        until(|| fake.count(what) == 1).await;
        // Long enough to be well into waiting.
        sleep(Duration::from_millis(150)).await;
        assert!(!dropped.load(Ordering::SeqCst), "{what}");
        task.abort();
        until(|| dropped.load(Ordering::SeqCst)).await;
    }
}

async fn until(done: impl Fn() -> bool) {
    timeout(Duration::from_secs(5), async {
        while !done() {
            sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("it did not happen in time");
}

fn passing(error: DownloadError) {
    assert!(!error.is_permanent() && !error.is_final(), "{error:?}");
    // `InvalidConfig` is not permanent either, but is not tried again.
    assert!(
        matches!(error, DownloadError::Transport | DownloadError::Timeout | DownloadError::InvalidResponse | DownloadError::LengthMismatch),
        "{error:?}"
    );
}

async fn all_pass(plugin: &Plugin) {
    let downloader = Downloader::new(plugin.clone());
    passing(downloader.download(SONG, &file(), None).await.unwrap_err());
    passing(downloader.download_video(SONG, &file(), &file()).await.unwrap_err());
    passing(downloader.resolve_audio(SONG).await.unwrap_err());
    let music = Music::new(plugin.clone());
    let passing = |error| {
        assert!(matches!(error, music::Error::Transport | music::Error::InvalidResponse), "{error:?}");
    };
    passing(music.search_page("x", MusicKind::Song).await.unwrap_err());
    passing(music.get_playlist_songs(LIST, 5).await.unwrap_err());
    passing(music.get_credits(SONG).await.unwrap_err());
    passing(music.get_lyrics(SONG).await.unwrap_err());
    assert!(plugin.about().await.is_err());
}

#[tokio::test(start_paused = true)]
async fn a_dead_plugin_or_a_wrong_token_is_a_passing_failure() {
    let mut fake = Fake::start().await;
    all_pass(&fake.plugin_with("other")).await;
    assert!(fake.calls().is_empty());
    let started = Instant::now();
    fake.stop().await;
    assert_eq!(fake.music().get_artist(CHANNEL).await, Err(music::Error::Transport));
    assert!(started.elapsed() < Duration::from_secs(5), "people wait for this one");
    all_pass(&fake.plugin()).await;
}

#[tokio::test]
async fn a_plugin_that_breaks_off_is_a_passing_failure() {
    let fake = Fake::start().await;
    fake.on_music(|_| said(page()));
    fake.on_download(|_| Ok(Served { picture: noise(600_000), ..Served::audio(noise(600_000), "opus") }));
    for at in [0, 3, 40, 300_000] {
        for cut in [Cut::Crash(at), Cut::Short(at)] {
            fake.cut(cut);
            passing(fake.downloader().download(SONG, &file(), None).await.unwrap_err());
            passing(fake.downloader().download_video(SONG, &file(), &file()).await.unwrap_err());
            if at < 100 {
                let error = fake.music().search_mixed("x").await.unwrap_err();
                assert!(matches!(error, music::Error::Transport | music::Error::InvalidResponse));
            }
        }
    }
}

/// Answers every connection with `answer`, `size` bytes at a time.
async fn raw(answer: Vec<u8>, size: usize) -> Plugin {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let _ = socket.set_nodelay(true);
            let answer = answer.clone();
            tokio::spawn(async move {
                let mut request = [0; 4096];
                let _ = socket.read(&mut request).await;
                for piece in answer.chunks(size) {
                    if socket.write_all(piece).await.is_err() {
                        return;
                    }
                    tokio::task::yield_now().await;
                }
                let _ = socket.shutdown().await;
                // What was not read would reset the connection.
                while matches!(socket.read(&mut request).await, Ok(1..)) {}
            });
        }
    });
    let does = [MUSIC, DOWNLOAD, VIDEO].map(str::to_owned).to_vec();
    Plugin::new("raw", "Raw", &format!("http://{address}"), "t", does).unwrap()
}

fn http(body: &[u8]) -> Vec<u8> {
    [b"HTTP/1.1 200 OK\r\nconnection: close\r\n\r\n", body].concat()
}

/// As README.md describes it, independently of the code under test.
fn frame(kind: u8, payload: &[u8]) -> Vec<u8> {
    [&[kind][..], &(payload.len() as u32).to_be_bytes(), payload].concat()
}

#[tokio::test]
async fn nonsense_is_a_passing_failure() {
    let done = br#"{"bytes":4,"container":"webm"}"#;
    for body in [
        b"".to_vec(),
        b"{}".to_vec(),
        b"null".to_vec(),
        b"[]".to_vec(),
        b"<html>Not found</html>".to_vec(),
        br#"{"ok":{}}"#.to_vec(),
        br#"{"ok":{"items":null}}"#.to_vec(),
        br#"{"error":null}"#.to_vec(),
        br#"{"error":{"code":"gone"}}"#.to_vec(),
        br#"{"ok":[],"error":{}}"#.to_vec(),
        frame(9, b"x"),
        frame(4, b"{}"),
        frame(4, br#"{"bytes":0,"container":"webm"}"#),
        frame(4, br#"{"picture":0,"soundtrack":0}"#),
        frame(5, b"oops"),
        frame(5, br#"{"code":"no_such_song"}"#),
        frame(1, b"half"),
        [vec![2, 0xff, 0xff, 0xff, 0xff], vec![0; 100]].concat(),
        [frame(2, b"abc"), frame(4, done)].concat(),
        [frame(2, b"abcde"), frame(4, done)].concat(),
        [frame(2, b"abcd"), frame(3, b"abcd"), frame(4, done)].concat(),
        frame(2, b"abcd"),
    ] {
        all_pass(&raw(http(&body), 4096).await).await;
    }
    for answer in [
        b"nonsense\r\n\r\n".to_vec(),
        b"HTTP/1.1 500 Oops\r\ncontent-length: 11\r\n\r\n{\"ok\":null}".to_vec(),
        b"HTTP/1.1 404 No\r\ncontent-length: 11\r\n\r\n{\"ok\":null}".to_vec(),
        b"HTTP/1.1 302 There\r\nlocation: /v2/about\r\ncontent-length: 0\r\n\r\n".to_vec(),
        Vec::new(),
    ] {
        all_pass(&raw(answer, 4096).await).await;
    }
    let endless = http(&vec![b' '; 17 * 1024 * 1024]);
    let music = Music::new(raw(endless, 65_536).await);
    assert_eq!(music.get_lyrics(SONG).await, Err(music::Error::ResponseTooLarge));
}

#[tokio::test]
async fn a_hand_written_plugin_in_small_pieces_works() {
    let audio = noise(5000);
    let body = [
        frame(0, b""),
        frame(1, br#"{"downloaded":10,"total":null}"#),
        frame(2, &audio[..1]),
        frame(0, b""),
        frame(2, &audio[1..]),
        frame(4, br#"{"bytes":5000,"container":"webm"}"#),
    ]
    .concat();
    for size in [1, 7, 4096] {
        let target = file();
        let plugin = raw(http(&body), size).await;
        let download = Downloader::new(plugin).download(SONG, &target, None).await.unwrap();
        assert_eq!((download.bytes, download.itag), (5000, None));
        assert!(content(&target) == audio);
    }
    let video = [frame(2, b"pic"), frame(3, b"sound"), frame(4, br#"{"picture":3,"soundtrack":5}"#)].concat();
    let files = (file(), file());
    Downloader::new(raw(http(&video), 2).await).download_video(SONG, &files.0, &files.1).await.unwrap();
    assert_eq!((content(&files.0), content(&files.1)), (b"pic".to_vec(), b"sound".to_vec()));

    let item = r#"{"kind":"song","id":"abcdefgh_12","title":"One","artist_ids":[],"explicit":false}"#;
    let page = format!(r#"{{"ok":{{"items":[{item}],"has_more":false}}}}"#);
    let music = Music::new(raw(http(page.as_bytes()), 3).await);
    let found = music.search_mixed("x").await.unwrap();
    assert_eq!(found.items, [MusicItem { video_id: None, ..mint_plugin::fake::item(MusicKind::Song, SONG, "One") }]);
}

#[tokio::test]
async fn a_plugin_that_is_restarting_is_waited_for() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    drop(listener);
    let plugin = Plugin::new("late", "Late", &format!("http://{address}"), "t", vec![]).unwrap();
    let target = file();
    let downloader = Downloader::new(plugin);
    let asked = downloader.download(SONG, &target, None);
    let start = async {
        sleep(Duration::from_millis(500)).await;
        let server = Server::new("late", "Late", "1", "t".into())
            .downloads(Large(3), std::env::temp_dir())
            .unwrap();
        server.serve(TcpListener::bind(address).await.unwrap()).await.unwrap();
    };
    tokio::select! {
        download = asked => assert_eq!(download.unwrap().bytes, 3),
        _ = start => unreachable!(),
    }
}

/// Serves so many zeros.
struct Large(u64);
impl DownloadProvider for Large {
    async fn resolve_audio(&self, _: &str) -> Result<AudioOffer, DownloadError> {
        Err(DownloadError::NoAudioFormat)
    }
    async fn download(&self, _: &str, file: &File, _: Option<ProgressFn>) -> Result<Download, DownloadError> {
        file.set_len(self.0).map_err(|_| DownloadError::Io)?;
        Ok(Download {
            bytes: self.0,
            strategy: download::Strategy::YtDlp,
            client: String::new(),
            itag: Some(251),
            container: None,
            elapsed: Duration::ZERO,
        })
    }
    async fn download_video(&self, _: &str, picture: &File, soundtrack: &File) -> Result<(), DownloadError> {
        picture.set_len(self.0).and(soundtrack.set_len(1)).map_err(|_| DownloadError::Io)
    }
}

#[tokio::test]
async fn the_size_limit_holds_on_both_sides() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = Server::new("large", "Large", "1", "t".into())
        .downloads(Large(MAX_BYTES + 1), std::env::temp_dir())
        .unwrap();
    tokio::spawn(server.serve(listener));
    let downloader = Downloader::new(Plugin::new("large", "Large", &url, "t", vec![]).unwrap());
    assert_eq!(downloader.download(SONG, &file(), None).await, Err(DownloadError::TooLarge));
    assert_eq!(downloader.download_video(SONG, &file(), &file()).await, Err(DownloadError::TooLarge));

    // One that forgets the limit is stopped, and is not taken for a song that is too long.
    let mega = frame(2, &vec![0; 1024 * 1024]);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let _ = socket.read(&mut [0; 4096]).await;
        let _ = socket.write_all(&http(b"")).await;
        while socket.write_all(&mega).await.is_ok() {}
    });
    let downloader = Downloader::new(Plugin::new("endless", "Endless", &url, "t", vec![]).unwrap());
    let target = file();
    assert_eq!(downloader.download(SONG, &target, None).await, Err(DownloadError::InvalidResponse));
    assert_eq!(target.metadata().unwrap().len(), MAX_BYTES);
}

#[tokio::test(start_paused = true)]
async fn a_silent_plugin_is_given_up_and_a_slow_one_is_not() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let silent = Plugin::new("silent", "Silent", &url, "t", vec![]).unwrap();
    let started = Instant::now();
    let error = Downloader::new(silent.clone()).download(SONG, &file(), None).await;
    assert_eq!(error, Err(DownloadError::Timeout));
    assert!(started.elapsed() < Duration::from_secs(120));
    assert_eq!(Music::new(silent.clone()).get_lyrics(SONG).await, Err(music::Error::Timeout));
    assert_eq!(Downloader::new(silent.clone()).resolve_audio(SONG).await, Err(DownloadError::Timeout));
    assert_eq!(silent.about().await, Err(Unreachable::Timeout));

    // It says every few seconds that it is still working.
    let fake = Fake::start().await;
    fake.on_download(|_| Ok(Served::audio(noise(100), "opus")));
    fake.before(|_| sleep(Duration::from_secs(590)));
    let started = Instant::now();
    assert!(fake.downloader().download(SONG, &file(), None).await.is_ok());
    assert!(started.elapsed() >= Duration::from_secs(590));
}

#[tokio::test]
async fn about_tells_what_it_does_and_what_went_wrong() {
    let fake = Fake::start().await;
    for n in 0..25 {
        fake.troubles().record(format!("trouble {n}"));
    }
    let about = fake.plugin().about().await.unwrap();
    assert_eq!((about.id.as_str(), about.protocol), ("fake", PROTOCOL));
    assert_eq!(about.does, [MUSIC, DOWNLOAD, VIDEO]);
    assert_eq!(about.troubles.len(), 20);
    assert_eq!(about.troubles[19].message, "trouble 24");
    assert!(about.troubles.windows(2).all(|pair| pair[0].at < pair[1].at));
}

async fn status(address: std::net::SocketAddr, headers: &str) -> String {
    let mut socket = tokio::net::TcpStream::connect(address).await.unwrap();
    let request = format!("GET /v2/about HTTP/1.1\r\nhost: x\r\nconnection: close\r\n{headers}\r\n");
    socket.write_all(request.as_bytes()).await.unwrap();
    let mut answer = String::new();
    socket.read_to_string(&mut answer).await.unwrap();
    answer.split(' ').nth(1).unwrap().to_owned()
}

#[tokio::test]
async fn only_the_right_token_and_protocol_are_let_in() {
    for (token, expected) in [("secret", "200"), ("", "401")] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(Server::new("a", "A", "1", token.into()).serve(listener));
        let auth = format!("authorization: Bearer {token}\r\n");
        assert_eq!(status(address, &format!("{auth}x-mint-plugin-protocol: 2\r\n")).await, expected);
        assert_eq!(status(address, "x-mint-plugin-protocol: 2\r\n").await, "401");
        assert_eq!(status(address, "authorization: Bearer secre\r\nx-mint-plugin-protocol: 2\r\n").await, "401");
        if expected == "200" {
            assert_eq!(status(address, &auth).await, "400");
            assert_eq!(status(address, &format!("{auth}x-mint-plugin-protocol: 3\r\n")).await, "400");
        }
    }
    let open = TcpListener::bind("0.0.0.0:0").await.unwrap();
    assert!(Server::new("a", "A", "1", "t".into()).serve(open).await.is_err());
}

#[test]
fn the_list_of_plugins_is_read_from_its_file() {
    let directory = std::env::temp_dir().join(format!("mint-plugin-list-{}", std::process::id()));
    std::fs::create_dir(&directory).unwrap();
    let path = directory.join("plugins.json");
    let read = |text: &str| {
        std::fs::write(&path, text).unwrap();
        Local::read(&path)
    };
    assert!(Local::read(&path).unwrap().plugins().is_empty(), "no file");
    for empty in ["", "\n", "[]"] {
        assert!(read(empty).unwrap().plugins().is_empty());
    }
    let entry = |id: &str, url: &str, token: &str, does: &[&str]| json!({"id":id,"name":"N","url":url,"token":token,"does":does});
    let local = read(&json!([
        entry("lists", "http://127.0.0.1:4100", "one", &["something-new", "music"]),
        entry("second", "http://127.0.0.1:4101/", "two", &["music", "download"]),
    ]).to_string()).unwrap();
    assert_eq!(local.first(MUSIC).unwrap().id, "lists");
    assert_eq!(local.first(DOWNLOAD).unwrap().id, "second");
    assert!(local.music().is_some() && local.downloader().is_some() && local.video().is_none());
    assert!(!format!("{local:?}").contains("one"));
    for url in ["http://example.com:80", "http://192.168.1.2:4100", "https://127.0.0.1:4100", "http://127.0.0.1", "http://127.0.0.1:4100/x", "x"] {
        assert!(read(&json!([entry("a", url, "SECRET", &[])]).to_string()).is_err(), "{url}");
    }
    for bad in ["{", "{}", r#"[{"id":"a"}]"#, &json!([entry("a", "http://127.0.0.1:4100", "", &[])]).to_string()] {
        assert!(read(bad).is_err(), "{bad}");
    }
    let error = read(&json!([entry("a", "http://127.0.0.1:4100", "SECRET\n", &[])]).to_string()).unwrap_err();
    assert!(!error.contains("SECRET"));
    std::fs::remove_dir_all(&directory).unwrap();
}

/// Where a catalog has something, as Mint writes it down.
fn own(path: &str) -> url::Url {
    catalog::home().join(path).unwrap()
}

async fn whole(plugin: &Plugin, path: &str) -> Result<Vec<u8>, Failure> {
    let mut audio = plugin.audio(&own(path)).await?;
    let mut bytes = Vec::new();
    while let Some(chunk) = audio.chunk().await? {
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

#[tokio::test]
async fn a_program_answers_as_a_plugin_on_the_web_does() {
    let fake = Fake::catalog("demo", "Demo").await;
    let song = noise(3_000_000);
    let sent = song.clone();
    fake.on_catalog(move |path| match path {
        "manifest.json" => Told::Json(json!({"id": "demo", "name": "Demo", "logo": "logo.png", "resources": ["catalog", "stream"],
            "catalogs": [{"type": "song", "id": "find", "name": "Songs", "extra": [{"name": "search", "isRequired": true}]}]})),
        "catalog/song/find/search=blue%20%2F%20sky.json" => Told::Json(json!({"metas": [{"id": "a/1", "name": "Blue", "poster": "cover.png"}]})),
        "stream/song/a%2F1.json" => Told::Json(json!({"streams": [{"url": "audio/a%2F1?best=1"}]})),
        "audio/a%2F1" => Told::File("audio/webm", sent.clone()),
        "cover.png" => Told::File("image/png", vec![1, 2, 3]),
        _ => Told::Missing,
    });
    let plugin = fake.plugin();
    assert_eq!(plugin.key(), "program:demo");
    assert_eq!(plugin.about().await.unwrap().does, [CATALOG]);
    let manifest = plugin.manifest().await.unwrap();
    assert_eq!(manifest.logo.as_deref(), Some("http://plugin.invalid/v2/logo.png"), "without the port of today");

    let home = catalog::home();
    let ask = catalog::address(&home, &["catalog", "song", "find"], &[("search", "blue / sky")]).unwrap();
    let body = mint_plugin::music::in_background(plugin.fetch(&ask, catalog::MAX_ANSWER)).await.unwrap();
    let found = catalog::shelf(&home, &body, "song").items.remove(0);
    let cover = found.poster.unwrap().parse().unwrap();
    assert_eq!(plugin.fetch(&cover, catalog::MAX_PICTURE).await, Ok(vec![1, 2, 3]));
    assert_eq!(plugin.fetch(&cover, 2).await, Err(Unreachable::ResponseTooLarge.into()));
    let ask = catalog::address(&home, &["stream", "song", &found.id], &[]).unwrap();
    let at = catalog::stream(&home, &plugin.fetch(&ask, catalog::MAX_ANSWER).await.unwrap()).unwrap();
    assert_eq!(plugin.audio(&at).await.unwrap().size(), Some(song.len() as u64));
    assert!(whole(&plugin, at.as_str()).await.unwrap() == song);

    let calls: Vec<_> = fake.calls().iter().map(|call| (call.what, call.background)).collect();
    assert_eq!(calls[..3], [("manifest", false), ("catalog", true), ("file", false)]);
    assert_eq!(fake.count("stream"), 1);
}

#[tokio::test(start_paused = true)]
async fn a_catalog_says_what_it_does_not_have_and_everything_else_passes() {
    let mut fake = Fake::catalog("demo", "Demo").await;
    let plugin = fake.plugin();
    let fetch = async |path: &str| plugin.fetch(&own(path), 100).await;
    assert_eq!(fetch("meta/album/1.json").await, Err(Unreachable::Transport.into()), "it is broken");
    fake.on_catalog(|_| Told::Missing);
    assert_eq!(fetch("meta/album/1.json").await, Err(Failure::Missing));
    assert_eq!(whole(&plugin, "audio/1").await, Err(Failure::Missing));
    fake.on_catalog(|_| Told::Json(json!({})));
    assert_eq!(plugin.manifest().await, Err(Unreachable::InvalidResponse.into()));
    assert_eq!(fake.plugin_with("other").fetch(&own("a"), 100).await, Err(Unreachable::Transport.into()));

    // The token never goes anywhere else.
    let before = fake.calls().len();
    for elsewhere in ["https://plugin.invalid/v2/a", "http://plugin.invalid:81/v2/a", "http://127.0.0.1:4100/v2/a", "https://music.example/a"] {
        let url = elsewhere.parse().unwrap();
        assert_eq!(plugin.fetch(&url, 100).await, Err(Unreachable::InvalidResponse.into()), "{elsewhere}");
        assert!(plugin.audio(&url).await.is_err());
    }
    assert_eq!(fake.calls().len(), before);

    fake.before(|_| pending());
    let started = Instant::now();
    assert_eq!(fetch("a").await, Err(Unreachable::Timeout.into()));
    assert!(started.elapsed() <= Duration::from_secs(16));
    assert_eq!(whole(&plugin, "a").await, Err(Unreachable::Timeout.into()));
    fake.stop().await;
    assert_eq!(fetch("a").await, Err(Unreachable::Transport.into()));
}

#[tokio::test]
async fn half_a_song_is_never_taken_for_a_whole_one() {
    let fake = Fake::catalog("demo", "Demo").await;
    fake.on_catalog(|_| Told::File("audio/webm", noise(600_000)));
    // With its size known, an early end is a break like any other.
    for cut in [Cut::Crash(300_000), Cut::Short(300_000), Cut::Crash(0)] {
        fake.cut(cut);
        assert_eq!(whole(&fake.plugin(), "a").await, Err(Unreachable::Transport.into()), "{cut:?}");
    }
    let chunked = b"HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n3\r\nabc\r\n";
    assert_eq!(whole(&raw(chunked.to_vec(), 7).await, "a").await, Err(Unreachable::Transport.into()));
    let ended = [&chunked[..], b"0\r\n\r\n"].concat();
    assert_eq!(whole(&raw(ended, 7).await, "a").await, Ok(b"abc".to_vec()));
    let large = format!("HTTP/1.1 200 OK\r\ncontent-length: {}\r\n\r\n", catalog::MAX_AUDIO + 1);
    assert_eq!(whole(&raw(large.into_bytes(), 4096).await, "a").await, Err(Unreachable::ResponseTooLarge.into()));
    let moved = b"HTTP/1.1 302 There\r\nlocation: https://music.example/\r\ncontent-length: 0\r\n\r\n";
    assert_eq!(whole(&raw(moved.to_vec(), 4096).await, "a").await, Err(Unreachable::Transport.into()));
}

#[tokio::test]
async fn letting_go_of_a_song_stops_the_plugin() {
    let dropped = Arc::new(AtomicBool::new(false));
    let flag = dropped.clone();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = Server::new("slow", "Slow", "1", "t".into()).catalog(move |_| {
        let guard = Dropped(flag.clone());
        async move {
            let body = futures_util::stream::unfold(guard, |guard| async {
                sleep(Duration::from_millis(5)).await;
                Some((Ok::<_, std::io::Error>("more"), guard))
            });
            axum::response::Response::new(axum::body::Body::from_stream(body))
        }
    });
    tokio::spawn(server.serve(listener));
    let plugin = Plugin::new("slow", "Slow", &url, "t", vec![CATALOG.into()]).unwrap();
    let mut audio = plugin.audio(&own("audio/1")).await.unwrap();
    assert_eq!(audio.size(), None);
    assert!(audio.chunk().await.unwrap().is_some() && !dropped.load(Ordering::SeqCst));
    drop(audio);
    until(|| dropped.load(Ordering::SeqCst)).await;
}

#[tokio::test]
async fn every_catalog_counts_and_none_is_asked_for_anything_else() {
    let (one, two, youtube) = (Fake::catalog("one", "One").await, Fake::catalog("two", "Two").await, Fake::start().await);
    let local = Local::from(vec![two.plugin(), youtube.plugin(), one.plugin()]);
    assert_eq!(local.catalogs().map(|plugin| plugin.id.as_str()).collect::<Vec<_>>(), ["two", "one"]);
    assert_eq!(local.first(MUSIC).unwrap().id, "fake");
    assert!(Local::from(vec![one.plugin()]).music().is_none());
}
