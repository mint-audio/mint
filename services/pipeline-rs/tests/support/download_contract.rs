#[path = "download_fixture.rs"]
mod download_fixture;

use std::{
    fs,
    io::Read,
    os::unix::fs::{symlink, MetadataExt, PermissionsExt},
    path::PathBuf,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use super::{
    super::{FailureKind, Worker},
    Songs, DownloadError,
};
use mint_plugin::{
    fake::{Cut, Served},
    Local, Plugin, DOWNLOAD,
};
use tokio::time::timeout;
use download_fixture::{serving, serving_video};

struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join(format!(".youtube-fixture-{}-{nonce}", std::process::id()));
        fs::create_dir(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        Self(path)
    }

    fn empty(&self) {
        assert_eq!(fs::read_dir(&self.0).unwrap().count(), 0);
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn webm(len: usize) -> Vec<u8> {
    let mut audio: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
    audio[..4].copy_from_slice(&[0x1a, 0x45, 0xdf, 0xa3]);
    audio
}

#[tokio::test]
async fn download_is_seekable_private_unnamed_and_complete() {
    let mut m4a = b"\0\0\0\x18ftypM4A \0\0\0\0".to_vec();
    m4a.extend(std::iter::repeat_n(7u8, 3000));
    for (audio, codec) in [(webm(3 * 1024 * 1024 + 5), "opus"), (m4a, "mp4a.40.2")] {
        let scratch = Scratch::new();
        let fixture = serving(audio.clone(), codec).await;
        let source = Songs::new(&fixture.local(), scratch.0.clone()).unwrap();
        let mut downloaded = source
            .download("abcdefgh_12", 64 * 1024 * 1024, None)
            .await
            .unwrap();
        assert_eq!(downloaded.bytes, audio.len() as u64);
        let metadata = downloaded.file.metadata().unwrap();
        assert_eq!(metadata.nlink(), 0);
        assert_eq!(metadata.mode() & 0o777, 0o600);
        let mut received = Vec::new();
        downloaded.file.read_to_end(&mut received).unwrap();
        assert_eq!(received, audio);
        assert_eq!(fixture.count("audio"), 1);
        scratch.empty();
    }
}

#[tokio::test]
async fn missing_audio_oversize_and_unknown_containers_fail() {
    let scratch = Scratch::new();
    let empty = serving(Vec::new(), "opus").await;
    let source = Songs::new(&empty.local(), scratch.0.clone()).unwrap();
    assert_eq!(
        source.download("abcdefgh_12", 1024, None).await.err(),
        Some(DownloadError::NoAudioFormat)
    );
    let large = serving(webm(4096), "opus").await;
    let source = Songs::new(&large.local(), scratch.0.clone()).unwrap();
    assert_eq!(
        source.download("abcdefgh_12", 1024, None).await.err(),
        Some(DownloadError::TooLarge)
    );
    let unknown = serving(vec![0u8; 4096], "opus").await;
    let source = Songs::new(&unknown.local(), scratch.0.clone()).unwrap();
    assert_eq!(
        source
            .download("abcdefgh_12", 1024 * 1024, None)
            .await
            .err(),
        Some(DownloadError::NoAudioFormat)
    );
    scratch.empty();
}

#[tokio::test]
async fn invalid_ids_and_limits_do_not_make_requests() {
    let scratch = Scratch::new();
    let fixture = serving(webm(64), "opus").await;
    let source = Songs::new(&fixture.local(), scratch.0.clone()).unwrap();
    for id in [
        "",
        "abcdefgh_1",
        "abcdefgh_123",
        "abcdefgh/12",
        "../../etc/x",
    ] {
        assert_eq!(
            source.download(id, 64, None).await.err(),
            Some(DownloadError::InvalidVideoId)
        );
    }
    for limit in [0, 512 * 1024 * 1024 + 1] {
        assert!(source.download("abcdefgh_12", limit, None).await.is_err());
    }
    assert!(fixture.calls().is_empty());
}

#[tokio::test]
async fn cancelled_download_leaves_no_named_scratch_file() {
    let scratch = Scratch::new();
    let fixture = serving(webm(4096), "opus").await;
    fixture.before(|_| std::future::pending());
    let source = Arc::new(Songs::new(&fixture.local(), scratch.0.clone()).unwrap());
    let task = tokio::spawn(async move { source.download("abcdefgh_12", 1 << 20, None).await });
    timeout(Duration::from_secs(5), async {
        while fixture.count("audio") == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    task.abort();
    assert!(matches!(task.await, Err(error) if error.is_cancelled()));
    scratch.empty();
}

#[tokio::test]
async fn scratch_directory_inode_is_pinned_across_path_replacement() {
    let scratch = Scratch::new();
    let original = scratch.0.join("original");
    let replacement = scratch.0.join("replacement");
    fs::create_dir(&original).unwrap();
    fs::create_dir(&replacement).unwrap();
    fs::set_permissions(&original, fs::Permissions::from_mode(0o700)).unwrap();
    let fixture = serving(webm(64), "opus").await;
    let source = Songs::new(&fixture.local(), original.clone()).unwrap();
    fs::rename(&original, scratch.0.join("pinned")).unwrap();
    symlink(&replacement, &original).unwrap();
    let audio = source.download("abcdefgh_12", 1024, None).await.unwrap();
    assert_eq!(audio.bytes, 64);
    assert_eq!(audio.file.metadata().unwrap().nlink(), 0);
    assert_eq!(fs::read_dir(&replacement).unwrap().count(), 0);
    assert_eq!(fs::read_dir(scratch.0.join("pinned")).unwrap().count(), 0);
}

#[test]
fn scratch_rejects_symlinks_and_nonprivate_directories() {
    let scratch = Scratch::new();
    let local: Local = vec![Plugin::new(
        "fake",
        "Fake",
        "http://127.0.0.1:1",
        "token",
        vec![DOWNLOAD.into()],
    )
    .unwrap()]
    .into();
    let alias = scratch.0.join("alias");
    symlink(&scratch.0, &alias).unwrap();
    for path in [
        alias.clone(),
        alias.join("alias"),
        PathBuf::from("."),
        scratch.0.join("alias/.."),
    ] {
        assert!(Songs::new(&local, path).is_err());
    }
    fs::remove_file(alias).unwrap();
    fs::set_permissions(&scratch.0, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(Songs::new(&local, scratch.0.clone()).is_err());
}

#[tokio::test]
async fn a_plugins_own_words_for_a_failure_arrive_unchanged() {
    let scratch = Scratch::new();
    let fixture = serving(webm(64), "opus").await;
    let source = Songs::new(&fixture.local(), scratch.0.clone()).unwrap();
    for (error, kind) in [
        (DownloadError::RateLimited, FailureKind::Retry),
        (DownloadError::BotCheck, FailureKind::Retry),
        (DownloadError::Timeout, FailureKind::Retry),
        (DownloadError::YtDlpFailed, FailureKind::Retry),
        (DownloadError::Unplayable, FailureKind::Review),
        (DownloadError::Unavailable, FailureKind::Review),
        (DownloadError::AgeRestricted, FailureKind::Review),
        (DownloadError::NoAudioFormat, FailureKind::Review),
    ] {
        fixture.on_download(move |_| Err(error));
        let refused = source.download("abcdefgh_12", 1024 * 1024, None).await;
        assert_eq!(refused.err(), Some(error));
        assert_eq!(error.is_permanent(), kind == FailureKind::Review);
        assert_eq!(Worker::download_failure(&source, error).await.kind, kind, "{error:?}");
    }
    scratch.empty();
}

#[tokio::test]
async fn a_plugin_that_breaks_off_is_a_passing_failure() {
    let scratch = Scratch::new();
    for cut in [Cut::Crash(0), Cut::Crash(700), Cut::Short(0), Cut::Short(700)] {
        let fixture = serving_video(Served {
            picture: webm(4096),
            ..Served::audio(webm(4096), "opus")
        })
        .await;
        fixture.cut(cut);
        let source = Songs::new(&fixture.local(), scratch.0.clone()).unwrap();
        let error = source.download("abcdefgh_12", 1024 * 1024, None).await.err().unwrap();
        assert!(!error.is_permanent(), "{cut:?}: {error:?}");
        assert!(source.video("abcdefgh_12").await.is_err_and(|error| !error.is_permanent()));
        let offered = source.offered("abcdefgh_12").await;
        assert!(!offered.is_err_and(|error| error.is_permanent()));
    }
    scratch.empty();
}

#[tokio::test]
async fn a_song_waits_for_a_plugin_that_is_down() {
    let scratch = Scratch::new();
    let mut fixture = serving(webm(64), "opus").await;
    let source = Songs::new(&fixture.local(), scratch.0.clone()).unwrap();
    let kind = |error| {
        let source = &source;
        async move { Worker::download_failure(source, error).await.kind }
    };
    assert_eq!(kind(DownloadError::Transport).await, FailureKind::Retry, "the plugin is away");
    fixture.stop().await;
    for error in [DownloadError::Transport, DownloadError::Timeout, DownloadError::InvalidResponse] {
        assert_eq!(kind(error).await, FailureKind::Wait, "{error:?}");
    }
    assert_eq!(kind(DownloadError::Unavailable).await, FailureKind::Review, "said before it went");
}

#[tokio::test]
async fn a_plugin_is_needed_only_for_what_it_does() {
    let scratch = Scratch::new();
    assert!(Songs::new(&Local::default(), scratch.0.clone()).is_err());
    let songs = Plugin::new("songs", "Songs", "http://127.0.0.1:1", "t", vec![DOWNLOAD.into()]);
    let songs = Songs::new(&vec![songs.unwrap()].into(), scratch.0.clone()).unwrap();
    assert!(!songs.has_videos());
    assert!(songs.video("abcdefgh_12").await.is_err_and(|error| !error.is_permanent()));
}
