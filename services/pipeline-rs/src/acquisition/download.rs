//! Songs downloaded by a plugin next to Mint. Source eligibility and
//! audio decoding belong to the caller; receiving bytes is not evidence that a
//! track is ready.

use std::{
    ffi::CString,
    fmt,
    fs::File,
    io::{Read, Seek, SeekFrom},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{ffi::OsStrExt, fs::MetadataExt},
    },
    path::{Component, Path, PathBuf},
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};

use anyhow::Context;
use mint_plugin::{
    download::{Container, ProgressFn},
    Local, Plugin, DOWNLOAD,
};
pub use mint_plugin::download::{Downloader, Error as DownloadError};

#[cfg(all(test, target_os = "linux"))]
#[path = "../../tests/support/download_contract.rs"]
mod contracts;

const FILE_LIMIT: u64 = mint_plugin::download::MAX_BYTES;
/// Upper bound for one acquisition across every strategy.
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(600);

/// Downloads selected songs into unnamed files in a private scratch
/// directory.
pub struct Songs {
    plugin: Plugin,
    downloader: Downloader,
    /// Who fetches music videos, if anyone does.
    video: Option<Downloader>,
    scratch: File,
}

pub struct DownloadedAudio {
    pub(crate) file: File,
    pub bytes: u64,
    /// The volunteer who sent it.
    pub worker: Option<String>,
    /// Until the first byte and from there to the last.
    pub start_ms: u64,
    pub fetch_ms: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ScratchError;

impl fmt::Display for ScratchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Invalid private acquisition scratch directory")
    }
}

impl std::error::Error for ScratchError {}

impl Songs {
    /// `scratch_root` must be an absolute, symlink-free directory owned by
    /// this user with no group or other permissions, on a filesystem with
    /// `O_TMPFILE` support.
    pub fn new(plugins: &Local, scratch_root: PathBuf) -> anyhow::Result<Self> {
        let plugin = plugins.first(DOWNLOAD).context("No plugin downloads songs")?;
        let scratch = open_scratch(&scratch_root)?;
        unnamed_file(&scratch)?;
        Ok(Self {
            downloader: Downloader::new(plugin.clone()),
            plugin: plugin.clone(),
            video: plugins.video(),
            scratch,
        })
    }

    /// What the plugin calls itself.
    pub fn name(&self) -> &str {
        &self.plugin.name
    }

    pub fn id(&self) -> &str {
        &self.plugin.id
    }

    /// The plugin as a source of songs: its key and its name.
    pub(super) fn source(&self) -> (String, &str) {
        (self.plugin.key(), &self.plugin.name)
    }

    /// Whether the plugin is there and downloads at all, whatever its source makes of a song.
    pub(super) async fn answers(&self) -> bool {
        self.plugin.about().await.is_ok_and(|about| about.does.iter().any(|what| what == DOWNLOAD))
    }

    pub(super) fn has_videos(&self) -> bool {
        self.video.is_some()
    }

    pub async fn download(
        &self,
        video_id: &str,
        max_bytes: u64,
        progress: Option<ProgressFn>,
    ) -> Result<DownloadedAudio, DownloadError> {
        if !mint_plugin::valid_video_id(video_id) {
            return Err(DownloadError::InvalidVideoId);
        }
        if max_bytes == 0 || max_bytes > FILE_LIMIT {
            return Err(DownloadError::InvalidConfig("byte limit"));
        }
        let mut file = unnamed_file(&self.scratch).map_err(|_| DownloadError::Io)?;
        let (asked, first) = (Instant::now(), Arc::new(OnceLock::new()));
        let seen = first.clone();
        let progress: ProgressFn = Arc::new(move |now| {
            seen.get_or_init(|| asked.elapsed());
            if let Some(progress) = &progress {
                progress(now);
            }
        });
        let download = tokio::time::timeout(
            DOWNLOAD_TIMEOUT,
            self.downloader.download(video_id, &file, Some(progress)),
        )
        .await
        .map_err(|_| DownloadError::Timeout)??;
        if download.bytes > max_bytes {
            return Err(DownloadError::TooLarge);
        }
        if !matches!(download.container, Some(Container::WebM | Container::Mp4)) {
            return Err(DownloadError::NoAudioFormat);
        }
        if file.metadata().map_err(|_| DownloadError::Io)?.len() != download.bytes {
            return Err(DownloadError::LengthMismatch);
        }
        file.seek(SeekFrom::Start(0))
            .map_err(|_| DownloadError::Io)?;
        let whole = asked.elapsed();
        let start = first.get().copied().unwrap_or(whole);
        Ok(DownloadedAudio {
            file,
            bytes: download.bytes,
            worker: None,
            start_ms: start.as_millis() as u64,
            fetch_ms: (whole - start).as_millis() as u64,
        })
    }
}

impl Songs {
    /// A music video's picture and soundtrack, as two unnamed private files.
    pub(super) async fn video(&self, video_id: &str) -> Result<(File, File), DownloadError> {
        let downloader = self.video.as_ref().ok_or(DownloadError::Transport)?;
        let file = || unnamed_file(&self.scratch).map_err(|_| DownloadError::Io);
        let (picture, soundtrack) = (file()?, file()?);
        tokio::time::timeout(
            DOWNLOAD_TIMEOUT,
            downloader.download_video(video_id, &picture, &soundtrack),
        )
        .await
        .map_err(|_| DownloadError::Timeout)??;
        Ok((picture, soundtrack))
    }

    /// Size and codec of the audio a download would fetch, without fetching it.
    pub(super) async fn offered(&self, video_id: &str) -> Result<(String, u64), DownloadError> {
        let offer = self.downloader.resolve_audio(video_id).await?;
        let bytes = offer.content_length.ok_or(DownloadError::NoAudioFormat)?;
        Ok((offer.codec, bytes))
    }

    /// Take over a volunteer's staged upload as an unnamed private file.
    pub(super) async fn adopt(
        &self,
        path: &Path,
        max_bytes: u64,
    ) -> Result<DownloadedAudio, DownloadError> {
        let scratch = self.scratch.try_clone().map_err(|_| DownloadError::Io)?;
        let path = path.to_owned();
        let limit = max_bytes.min(FILE_LIMIT);
        let (file, bytes) = tokio::task::spawn_blocking(move || {
            super::volunteer::adopt_staged(&scratch, &path, limit)
        })
        .await
        .map_err(|_| DownloadError::Io)?
        .map_err(|_| DownloadError::NoAudioFormat)?;
        Ok(DownloadedAudio { file, bytes, worker: None, start_ms: 0, fetch_ms: 0 })
    }
}

/// One song to listen to before picking it, and its content type. It is never saved.
pub async fn preview(
    downloader: &Downloader,
    video_id: &str,
) -> Result<(Vec<u8>, &'static str), DownloadError> {
    let fd = unsafe { libc::memfd_create(c"mint-preview".as_ptr(), libc::MFD_CLOEXEC) };
    if fd < 0 {
        return Err(DownloadError::Io);
    }
    let mut file = unsafe { File::from_raw_fd(fd) };
    let download = downloader.download(video_id, &file, None).await?;
    let content_type = match download.container {
        Some(Container::WebM) => "audio/webm",
        Some(Container::Mp4) => "audio/mp4",
        _ => return Err(DownloadError::NoAudioFormat),
    };
    let mut audio = Vec::new();
    file.seek(SeekFrom::Start(0))
        .and_then(|_| file.read_to_end(&mut audio))
        .map_err(|_| DownloadError::Io)?;
    Ok((audio, content_type))
}

pub(super) fn unnamed(directory: &File) -> std::io::Result<File> {
    unnamed_file(directory).map_err(|_| std::io::Error::other("scratch"))
}

fn open_scratch(path: &Path) -> Result<File, ScratchError> {
    if !path.is_absolute() {
        return Err(ScratchError);
    }
    let mut directory = open_directory(libc::AT_FDCWD, c"/")?;
    for component in path.components() {
        match component {
            Component::RootDir => {}
            Component::Normal(name) => {
                let name = CString::new(name.as_bytes()).map_err(|_| ScratchError)?;
                directory = open_directory(directory.as_raw_fd(), &name)?;
            }
            _ => return Err(ScratchError),
        }
    }
    let metadata = directory.metadata().map_err(|_| ScratchError)?;
    if metadata.uid() != unsafe { libc::geteuid() } || metadata.mode() & 0o077 != 0 {
        return Err(ScratchError);
    }
    Ok(directory)
}

fn open_directory(parent: i32, name: &std::ffi::CStr) -> Result<File, ScratchError> {
    let fd = unsafe {
        libc::openat(
            parent,
            name.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(ScratchError);
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}

fn unnamed_file(directory: &File) -> Result<File, ScratchError> {
    // Pin the directory inode and never create a pathname, even during failure
    // or cancellation. Filesystems without O_TMPFILE fail closed.
    let fd = unsafe {
        libc::openat(
            directory.as_raw_fd(),
            c".".as_ptr(),
            libc::O_TMPFILE | libc::O_EXCL | libc::O_RDWR | libc::O_CLOEXEC,
            0o600,
        )
    };
    if fd < 0 {
        return Err(ScratchError);
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}
