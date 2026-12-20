//! Private media transport for analysis workers.
//!
//! The caller authorizes the source, chooses its root and relative ID, and must
//! check its lease and authorization again before committing a result. A fresh
//! [`AnalysisMedia::matches_current`] check compares metadata, not content:
//! it detects ordinary same-size/same-mtime replacements but cannot prove
//! content integrity, and is not atomic with the subsequent commit.
//!
//! The process test requires a freshly built media binary in
//! `PIPELINE_TEST_MEDIA_BINARY`; run it with
//! `cargo test --locked --test analysis_media -- --ignored`. Optionally set
//! `PIPELINE_TEST_NODE_BINARY` to compare its timestamp with Node's `mtimeMs`.

use std::{
    ffi::CString,
    fs::File,
    future::Future,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{
            ffi::OsStrExt,
            fs::{FileExt, MetadataExt, PermissionsExt},
        },
    },
    path::{Component, Path, PathBuf},
    sync::Arc,
};

use anyhow::{anyhow, bail, Result};
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore},
    time::{timeout_at, Instant},
};
use tonic::transport::Channel;

use crate::proto::{
    analysis_media_client::AnalysisMediaClient, analysis_original_response::Part,
    AnalysisOriginalFingerprint, AnalysisOriginalRequest, MediaRoot,
};

pub const MAX_ORIGINAL_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const MAX_CHUNK: usize = 64 * 1024;
const MAX_MESSAGE: usize = MAX_CHUNK + 4096;
const MAX_IN_FLIGHT: usize = 128;

/// Configured, lexically disjoint absolute roots corresponding to the media
/// service's indexed and acquired mounts. Mount aliases and symlinked root
/// ancestors cannot be detected lexically; the caller must configure matching,
/// trusted mounts. The media service confines each subsequent relative open.
#[derive(Clone)]
pub struct MediaRoots {
    indexed: PathBuf,
    acquired: Option<PathBuf>,
}

/// A selected original expressed only as a media root and relative ID.
#[derive(Clone, PartialEq, Eq)]
pub struct MediaLocation {
    pub root: MediaRoot,
    pub id: String,
}

impl MediaRoots {
    pub fn new(indexed: impl AsRef<Path>, acquired: Option<&Path>) -> Result<Self> {
        let indexed = indexed.as_ref();
        if !valid_absolute(indexed, true)
            || acquired.is_some_and(|root| {
                !valid_absolute(root, true)
                    || root.starts_with(indexed)
                    || indexed.starts_with(root)
            })
        {
            bail!("invalid analysis media root configuration");
        }
        Ok(Self {
            indexed: indexed.to_owned(),
            acquired: acquired.map(Path::to_owned),
        })
    }

    /// Select `file_path ?? existing_file_path`; an invalid selected path
    /// is an error and never triggers fallback to the other field.
    pub fn select(
        &self,
        file_path: Option<&str>,
        existing_file_path: Option<&str>,
    ) -> Result<MediaLocation> {
        let selected = file_path
            .or(existing_file_path)
            .ok_or_else(|| anyhow!("invalid analysis source"))?;
        let path = Path::new(selected);
        if !valid_absolute(path, false) {
            bail!("invalid analysis source");
        }
        let location = if let Ok(relative) = path.strip_prefix(&self.indexed) {
            Some((MediaRoot::Indexed, relative))
        } else {
            self.acquired
                .as_ref()
                .and_then(|root| path.strip_prefix(root).ok())
                .map(|relative| (MediaRoot::Acquired, relative))
        };
        let (root, id) = location.ok_or_else(|| anyhow!("invalid analysis source"))?;
        let id = id
            .to_str()
            .ok_or_else(|| anyhow!("invalid analysis source"))?;
        if crate::model::validate_id(id).is_err() {
            bail!("invalid analysis source");
        }
        Ok(MediaLocation {
            root,
            id: id.to_owned(),
        })
    }
}

fn valid_absolute(path: &Path, root_ok: bool) -> bool {
    let Some(value) = path.to_str() else {
        return false;
    };
    if value == "/" {
        return root_ok;
    }
    let Some(rest) = value.strip_prefix('/') else {
        return false;
    };
    value.len() <= 4096
        && !value.contains('\\')
        && !value.chars().any(char::is_control)
        && rest
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != ".." && part.len() <= 255)
}

/// A completed download. The unnamed file is read-only and seekable, starts
/// at offset zero, and is removed when its final descriptor closes.
pub struct DownloadedOriginal {
    pub file: File,
    pub fingerprint: AnalysisOriginalFingerprint,
}

/// A bounded client for a trusted private media service.
///
/// The caller configures and connects `client` to a trusted private service.
/// `scratch_dir` must be an absolute, trusted existing directory on a filesystem
/// supporting Linux `O_TMPFILE`; its ancestors must also be trusted. The final
/// directory component is opened without following symlinks. Originals are
/// never linked into the filesystem. The shared concurrency limit applies to
/// downloads and inspections, including blocking filesystem operations still
/// running after cancellation or timeout. Creating separate clients creates
/// separate limits. The caller must bound the number of completed files retained
/// by its decoder and provision a scratch quota: active downloads may each
/// consume up to `max_bytes`, in addition to completed files still held open.
/// At most 128 operations may be configured.
#[derive(Clone)]
pub struct AnalysisMedia {
    client: AnalysisMediaClient<Channel>,
    scratch_dir: PathBuf,
    max_bytes: u64,
    slots: Arc<Semaphore>,
}

impl AnalysisMedia {
    pub fn new(
        client: AnalysisMediaClient<Channel>,
        scratch_dir: impl AsRef<Path>,
        max_bytes: u64,
        max_in_flight: usize,
    ) -> Result<Self> {
        let scratch_dir = scratch_dir.as_ref();
        if max_bytes == 0
            || max_bytes > MAX_ORIGINAL_BYTES
            || max_in_flight == 0
            || max_in_flight > MAX_IN_FLIGHT
        {
            bail!("invalid analysis media limits");
        }
        if !scratch_dir.is_absolute()
            || scratch_dir
                .components()
                .any(|part| part == Component::ParentDir)
        {
            bail!("invalid analysis scratch directory");
        }
        Ok(Self {
            client: client.max_decoding_message_size(MAX_MESSAGE),
            scratch_dir: scratch_dir.to_owned(),
            max_bytes,
            slots: Arc::new(Semaphore::new(max_in_flight)),
        })
    }

    pub(crate) fn max_bytes(&self) -> u64 {
        self.max_bytes
    }

    async fn admit(&self, wait: bool) -> Result<Arc<OwnedSemaphorePermit>> {
        let slots = self.slots.clone();
        let permit = if wait {
            slots
                .acquire_owned()
                .await
                .map_err(|_| anyhow!("analysis media client is busy"))?
        } else {
            slots
                .try_acquire_owned()
                .map_err(|_| anyhow!("analysis media client is busy"))?
        };
        Ok(Arc::new(permit))
    }

    /// Downloads a complete original before an absolute Tokio `deadline`.
    /// Dropping this future cancels delivery and never exposes a partially
    /// downloaded file. A blocking filesystem call cannot be interrupted; its
    /// descriptor and slot remain held until that call actually returns.
    pub async fn download(
        &self,
        root: MediaRoot,
        id: &str,
        deadline: Instant,
    ) -> Result<DownloadedOriginal> {
        self.download_with_admission(root, id, deadline, false)
            .await
    }

    pub(crate) async fn download_wait(
        &self,
        root: MediaRoot,
        id: &str,
        deadline: Instant,
    ) -> Result<DownloadedOriginal> {
        self.download_with_admission(root, id, deadline, true).await
    }

    async fn download_with_admission(
        &self,
        root: MediaRoot,
        id: &str,
        deadline: Instant,
        wait: bool,
    ) -> Result<DownloadedOriginal> {
        before(deadline, async {
            let request = source(root, id)?;
            let permit = self.admit(wait).await?;
            let directory = self.scratch_dir.clone();
            let file = blocking(permit.clone(), move || anonymous_file(&directory)).await?;
            let file = Arc::new(file);
            let mut client = self.client.clone();
            let mut stream = client
                .stream_original(request)
                .await
                .map_err(|_| anyhow!("analysis original request failed"))?
                .into_inner();
            let header = match stream
                .message()
                .await
                .map_err(|_| anyhow!("analysis original stream failed"))?
            {
                Some(message) => match message.part {
                    Some(Part::Header(header)) => header,
                    _ => bail!("analysis original missing initial header"),
                },
                None => bail!("analysis original missing initial header"),
            };
            validate_fingerprint(&header, self.max_bytes)?;
            let mut position = 0u64;
            while let Some(message) = stream
                .message()
                .await
                .map_err(|_| anyhow!("analysis original stream failed"))?
            {
                let data = match message.part {
                    Some(Part::Data(data)) if !data.is_empty() && data.len() <= MAX_CHUNK => data,
                    _ => bail!("invalid analysis original message"),
                };
                let end = position
                    .checked_add(data.len() as u64)
                    .ok_or_else(|| anyhow!("analysis original size exceeded"))?;
                if end > header.size_bytes {
                    bail!("analysis original size exceeded");
                }
                let output = file.clone();
                blocking(permit.clone(), move || {
                    output
                        .write_all_at(&data, position)
                        .map_err(|_| anyhow!("analysis scratch write failed"))
                })
                .await?;
                position = end;
            }
            if position != header.size_bytes {
                bail!("analysis original incomplete");
            }
            let file =
                Arc::try_unwrap(file).map_err(|_| anyhow!("analysis scratch file unavailable"))?;
            let file =
                blocking(permit.clone(), move || read_only_anonymous(file, position)).await?;
            Ok(DownloadedOriginal {
                file,
                fingerprint: header,
            })
        })
        .await
    }

    /// Reopens the same authorized `root` and `id` used for the download and
    /// compares size, exact mtime, Node-compatible floating-point milliseconds
    /// and the private metadata identity token. Treat both `false` and errors
    /// as reasons not to commit. This does not prove content integrity or
    /// make the check atomic with a result commit.
    pub async fn matches_current(
        &self,
        root: MediaRoot,
        id: &str,
        expected: &AnalysisOriginalFingerprint,
        deadline: Instant,
    ) -> Result<bool> {
        self.matches_current_with_admission(root, id, expected, deadline, false)
            .await
    }

    pub(crate) async fn matches_current_wait(
        &self,
        root: MediaRoot,
        id: &str,
        expected: &AnalysisOriginalFingerprint,
        deadline: Instant,
    ) -> Result<bool> {
        self.matches_current_with_admission(root, id, expected, deadline, true)
            .await
    }

    async fn matches_current_with_admission(
        &self,
        root: MediaRoot,
        id: &str,
        expected: &AnalysisOriginalFingerprint,
        deadline: Instant,
        wait: bool,
    ) -> Result<bool> {
        before(deadline, async {
            let request = source(root, id)?;
            validate_fingerprint(expected, self.max_bytes)?;
            let _permit = self.admit(wait).await?;
            let mut client = self.client.clone();
            let current = client
                .inspect_original(request)
                .await
                .map_err(|_| anyhow!("analysis original inspection failed"))?
                .into_inner();
            validate_fingerprint(&current, self.max_bytes)?;
            Ok(current.size_bytes == expected.size_bytes
                && current.mtime_seconds == expected.mtime_seconds
                && current.mtime_nanos == expected.mtime_nanos
                && current.mtime_ms == expected.mtime_ms
                && current.identity_token == expected.identity_token)
        })
        .await
    }
}

async fn before<T>(deadline: Instant, operation: impl Future<Output = Result<T>>) -> Result<T> {
    if Instant::now() >= deadline {
        bail!("analysis media deadline exceeded");
    }
    let result = timeout_at(deadline, operation)
        .await
        .map_err(|_| anyhow!("analysis media deadline exceeded"))?;
    if Instant::now() >= deadline {
        bail!("analysis media deadline exceeded");
    }
    result
}

fn source(root: MediaRoot, id: &str) -> Result<AnalysisOriginalRequest> {
    if id.starts_with('/') || crate::model::validate_id(id).is_err() {
        bail!("invalid analysis original identifier");
    }
    Ok(AnalysisOriginalRequest {
        id: id.to_owned(),
        root: root as i32,
    })
}

fn validate_fingerprint(fingerprint: &AnalysisOriginalFingerprint, max_bytes: u64) -> Result<()> {
    if fingerprint.size_bytes == 0
        || fingerprint.size_bytes > max_bytes
        || fingerprint.mtime_nanos >= 1_000_000_000
        || fingerprint.identity_token.len() != 33
        || fingerprint.identity_token.first() != Some(&1)
        || !fingerprint.mtime_ms.is_finite()
        || fingerprint.mtime_ms
            != fingerprint.mtime_seconds as f64 * 1000.0
                + f64::from(fingerprint.mtime_nanos) / 1_000_000.0
    {
        bail!("invalid analysis original fingerprint");
    }
    Ok(())
}

async fn blocking<T: Send + 'static>(
    permit: Arc<OwnedSemaphorePermit>,
    operation: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        operation()
    })
    .await
    .map_err(|_| anyhow!("analysis scratch operation failed"))?
}

fn anonymous_file(directory: &Path) -> Result<File> {
    let path = CString::new(directory.as_os_str().as_bytes())
        .map_err(|_| anyhow!("invalid analysis scratch directory"))?;
    let fd = unsafe {
        libc::open(
            path.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        bail!("analysis scratch directory unavailable");
    }
    let directory = unsafe { File::from_raw_fd(fd) };
    let fd = unsafe {
        libc::openat(
            directory.as_raw_fd(),
            c".".as_ptr(),
            libc::O_TMPFILE | libc::O_EXCL | libc::O_RDWR | libc::O_CLOEXEC,
            0o600,
        )
    };
    if fd < 0 {
        bail!("analysis scratch file unavailable");
    }
    let file = unsafe { File::from_raw_fd(fd) };
    file.set_permissions(std::fs::Permissions::from_mode(0o600))
        .map_err(|_| anyhow!("analysis scratch file unavailable"))?;
    let metadata = file
        .metadata()
        .map_err(|_| anyhow!("analysis scratch file unavailable"))?;
    if !metadata.is_file()
        || metadata.nlink() != 0
        || metadata.len() != 0
        || metadata.mode() & 0o7777 != 0o600
    {
        bail!("analysis scratch file unavailable");
    }
    Ok(file)
}

fn read_only_anonymous(file: File, expected: u64) -> Result<File> {
    let before = file
        .metadata()
        .map_err(|_| anyhow!("analysis scratch file unavailable"))?;
    let reopened = File::open(format!("/proc/self/fd/{}", file.as_raw_fd()))
        .map_err(|_| anyhow!("analysis scratch file unavailable"))?;
    let after = reopened
        .metadata()
        .map_err(|_| anyhow!("analysis scratch file unavailable"))?;
    if !after.is_file()
        || after.nlink() != 0
        || after.mode() & 0o7777 != 0o600
        || after.len() != expected
        || before.dev() != after.dev()
        || before.ino() != after.ino()
    {
        bail!("analysis scratch file unavailable");
    }
    Ok(reopened)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn roots_and_selected_paths_are_strict_and_do_not_fallback() {
        let roots = MediaRoots::new("/indexed", Some(Path::new("/acquired"))).unwrap();
        let indexed = roots.select(None, Some("/indexed/album/song.wav")).unwrap();
        assert_eq!(indexed.root, MediaRoot::Indexed);
        assert_eq!(indexed.id, "album/song.wav");
        let acquired = roots
            .select(Some("/acquired/song.wav"), Some("/indexed/song.wav"))
            .unwrap();
        assert_eq!(acquired.root, MediaRoot::Acquired);
        assert_eq!(acquired.id, "song.wav");

        for selected in [
            "",
            "indexed/song.wav",
            "/indexed",
            "/indexed/",
            "/indexed-other/song.wav",
            "/indexed/../outside.wav",
            "/indexed/./song.wav",
            "/indexed//song.wav",
            "/indexed/song.wav/",
            "/indexed\\song.wav",
            "/indexed/\0song.wav",
        ] {
            assert!(roots
                .select(Some(selected), Some("/indexed/valid.wav"))
                .is_err());
        }
        assert!(roots.select(None, None).is_err());
        let no_acquired = MediaRoots::new("/indexed", None).unwrap();
        assert!(no_acquired
            .select(Some("/acquired/song.wav"), Some("/indexed/valid.wav"))
            .is_err());
        for (indexed, acquired) in [
            ("relative", None),
            ("/indexed/", None),
            ("/indexed/../other", None),
            ("/indexed", Some("/indexed")),
            ("/indexed", Some("/indexed/nested")),
            ("/indexed/nested", Some("/indexed")),
            ("/", Some("/indexed")),
        ] {
            assert!(MediaRoots::new(indexed, acquired.map(Path::new)).is_err());
        }
    }

    #[tokio::test]
    async fn timed_out_blocking_work_retains_admission_until_it_finishes() {
        let slots = Arc::new(Semaphore::new(1));
        let permit = Arc::new(slots.clone().try_acquire_owned().unwrap());
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let task = tokio::spawn(before(
            Instant::now() + Duration::from_secs(1),
            blocking(permit, move || {
                let _ = started_tx.send(());
                release_rx.recv().unwrap();
                Ok(())
            }),
        ));
        started_rx.await.unwrap();
        assert!(task.await.unwrap().is_err());
        assert!(slots.clone().try_acquire_owned().is_err());
        release_tx.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if slots.clone().try_acquire_owned().is_ok() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("slot not released after blocking operation completed");
    }

    #[tokio::test]
    async fn worker_waits_for_a_slot_and_cancels_the_wait() {
        let channel = tonic::transport::Endpoint::from_static("http://127.0.0.1:1").connect_lazy();
        let client = AnalysisMedia::new(
            AnalysisMediaClient::new(channel),
            env!("CARGO_MANIFEST_DIR"),
            1024,
            1,
        )
        .unwrap();
        let permit = client.admit(false).await.unwrap();
        assert!(client.admit(false).await.is_err());
        assert!(
            tokio::time::timeout(Duration::from_millis(20), client.admit(true))
                .await
                .is_err()
        );
        drop(permit);
        assert!(
            tokio::time::timeout(Duration::from_secs(1), client.admit(true))
                .await
                .unwrap()
                .is_ok()
        );
    }
}
