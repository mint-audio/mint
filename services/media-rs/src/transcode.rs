use std::{
    collections::HashMap,
    ffi::CString,
    fs::File,
    io,
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::{
            ffi::OsStrExt,
            fs::{FileExt, MetadataExt},
        },
    },
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, Mutex},
    time::Duration,
};

use tokio::{
    io::AsyncReadExt,
    process::Command,
    sync::{watch, OwnedSemaphorePermit, Semaphore},
};
use tonic::Status;

use crate::{
    file_error,
    files::Root,
    proto::{ConvertedFormat, MediaRoot},
};

const MAX_OUTPUT: u64 = 512 * 1024 * 1024;
const MAX_CACHE: u64 = 2 * 1024 * 1024 * 1024;
/// How many copies are made at once. The tests count on two.
fn conversions() -> usize {
    let cores = std::thread::available_parallelism().map_or(8, |cores| cores.get());
    if cfg!(test) { 2 } else { (cores / 4).clamp(2, 8) }
}
/// Each one holds two open files.
const MAX_ENTRIES: usize = 300;
const TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct Key {
    namespace: MediaRoot,
    id: String,
    identity: Identity,
    format: ConvertedFormat,
}

pub fn content_type(format: ConvertedFormat) -> &'static str {
    match format {
        ConvertedFormat::OpusSmall | ConvertedFormat::OpusStandard => "audio/ogg",
        ConvertedFormat::Mp3 | ConvertedFormat::Mp3Small => "audio/mpeg",
    }
}

fn encoding(format: ConvertedFormat) -> &'static [&'static str] {
    match format {
        ConvertedFormat::Mp3 => &["-c:a", "libmp3lame", "-b:a", "192k", "-f", "mp3"],
        ConvertedFormat::Mp3Small => {
            &["-ac", "2", "-c:a", "libmp3lame", "-b:a", "96k", "-f", "mp3"]
        }
        // Bitexact keeps Ogg's stream number fixed, so a range read after the copy was made again still fits.
        ConvertedFormat::OpusSmall => {
            &["-ac", "2", "-c:a", "libopus", "-b:a", "64k", "-fflags", "+bitexact", "-f", "ogg"]
        }
        ConvertedFormat::OpusStandard => {
            &["-ac", "2", "-c:a", "libopus", "-b:a", "128k", "-fflags", "+bitexact", "-f", "ogg"]
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct Identity {
    dev: u64,
    ino: u64,
    size: u64,
    mtime: i64,
    mtime_nsec: i64,
    ctime: i64,
    ctime_nsec: i64,
}

impl From<&std::fs::Metadata> for Identity {
    fn from(m: &std::fs::Metadata) -> Self {
        Self {
            dev: m.dev(),
            ino: m.ino(),
            size: m.len(),
            mtime: m.mtime(),
            mtime_nsec: m.mtime_nsec(),
            ctime: m.ctime(),
            ctime_nsec: m.ctime_nsec(),
        }
    }
}

pub struct Output {
    file: Arc<File>,
    // Keep the source inode alive while this identity is cached.
    source: File,
    pub size: u64,
}

type ConversionResult = Result<Arc<Output>, Status>;

// Files precede permits so detached blocking tasks retain accounting through close.
struct Opened {
    file: File,
    identity: Identity,
    _permit: OwnedSemaphorePermit,
}

struct Validated {
    source: Option<File>,
    output: Arc<Output>,
    _conversion: Option<Arc<OwnedSemaphorePermit>>,
    _permit: OwnedSemaphorePermit,
}

struct Temporary {
    file: File,
    _permit: Arc<OwnedSemaphorePermit>,
}

struct Writing {
    file: Arc<File>,
    _permit: Arc<OwnedSemaphorePermit>,
}

struct Entry {
    output: Arc<Output>,
    used: u64,
}

struct Flight {
    token: Arc<()>,
    waiters: usize,
    receiver: watch::Receiver<Option<ConversionResult>>,
    cancel: watch::Sender<bool>,
}

struct Publication {
    root: Root,
    key: Key,
    token: Arc<()>,
    sender: watch::Sender<Option<ConversionResult>>,
    permit: Arc<OwnedSemaphorePermit>,
    cancelled: watch::Receiver<bool>,
}

#[derive(Default)]
struct State {
    entries: HashMap<Key, Entry>,
    flights: HashMap<Key, Flight>,
    bytes: u64,
    retiring: usize,
    clock: u64,
}

pub struct Converter {
    directory: OwnedFd,
    ffmpeg: PathBuf,
    slots: Arc<Semaphore>,
    read_slots: Arc<Semaphore>,
    metadata_slots: Arc<Semaphore>,
    cache_change: watch::Sender<()>,
    state: Mutex<State>,
    max_output: u64,
    max_cache: u64,
    max_entries: usize,
    #[cfg(test)]
    publish_hook: Option<Arc<PublishHook>>,
}

#[cfg(test)]
pub(crate) struct PublishHook {
    pub id: String,
    pub entered: std::sync::mpsc::Sender<()>,
    pub release: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
}

struct Waiter {
    converter: Arc<Converter>,
    key: Key,
    token: Arc<()>,
}

impl Drop for Waiter {
    fn drop(&mut self) {
        let mut state = self.converter.state.lock().unwrap();
        if let Some(flight) = state.flights.get_mut(&self.key) {
            if Arc::ptr_eq(&flight.token, &self.token) {
                flight.waiters -= 1;
                if flight.waiters == 0 {
                    let flight = state.flights.remove(&self.key).unwrap();
                    flight.cancel.send_replace(true);
                }
            }
        }
    }
}

impl Converter {
    pub fn from_env() -> Result<Option<Self>, &'static str> {
        match (
            std::env::var_os("MEDIA_MP3_CACHE_DIR"),
            std::env::var_os("MEDIA_MP3_FFMPEG"),
        ) {
            (None, None) => Ok(None),
            (Some(dir), Some(ffmpeg)) => Self::new(Path::new(&dir), Path::new(&ffmpeg))
                .map(Some)
                .map_err(|_| "invalid MP3 conversion configuration"),
            _ => Err("both MEDIA_MP3_CACHE_DIR and MEDIA_MP3_FFMPEG are required"),
        }
    }

    pub(crate) fn new(directory: &Path, ffmpeg: &Path) -> io::Result<Self> {
        if !directory.is_absolute() || !ffmpeg.is_absolute() {
            return Err(io::Error::other("absolute paths required"));
        }
        let name = CString::new(directory.as_os_str().as_bytes())
            .map_err(|_| io::Error::other("invalid directory"))?;
        let fd = unsafe {
            libc::open(
                name.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let directory = unsafe { OwnedFd::from_raw_fd(fd) };
        let metadata = File::from(directory.try_clone()?).metadata()?;
        if metadata.uid() != unsafe { libc::geteuid() } || metadata.mode() & 0o077 != 0 {
            return Err(io::Error::other(
                "directory must be private and owned by service",
            ));
        }
        let converter = Self {
            directory,
            ffmpeg: ffmpeg.to_owned(),
            slots: Arc::new(Semaphore::new(conversions())),
            read_slots: Arc::new(Semaphore::new(128)),
            metadata_slots: Arc::new(Semaphore::new(128)),
            cache_change: watch::channel(()).0,
            state: Mutex::new(State::default()),
            max_output: MAX_OUTPUT,
            max_cache: MAX_CACHE,
            max_entries: MAX_ENTRIES,
            #[cfg(test)]
            publish_hook: None,
        };
        drop(Self::temporary(&converter.directory)?);
        Ok(converter)
    }

    #[cfg(test)]
    pub(crate) fn with_limits(mut self, bytes: u64, entries: usize) -> Self {
        self.max_cache = bytes;
        self.max_entries = entries;
        self
    }

    #[cfg(test)]
    pub(crate) fn with_output_limit(mut self, bytes: u64) -> Self {
        self.max_output = bytes;
        self
    }

    #[cfg(test)]
    pub(crate) fn with_publish_hook(mut self, hook: Arc<PublishHook>) -> Self {
        self.publish_hook = Some(hook);
        self
    }

    #[cfg(test)]
    pub(crate) fn available_slots(&self) -> usize {
        self.slots.available_permits()
    }

    #[cfg(test)]
    pub(crate) fn waiters(&self, id: &str) -> usize {
        self.state
            .lock()
            .unwrap()
            .flights
            .iter()
            .filter(|(key, _)| key.id == id)
            .map(|(_, flight)| flight.waiters)
            .sum()
    }

    #[cfg(test)]
    pub(crate) fn cache_stats(&self) -> (usize, u64) {
        let state = self.state.lock().unwrap();
        (state.entries.len(), state.bytes)
    }

    fn temporary(directory: &OwnedFd) -> io::Result<File> {
        let fd = unsafe {
            libc::openat(
                directory.as_raw_fd(),
                c".".as_ptr(),
                libc::O_TMPFILE | libc::O_RDWR | libc::O_CLOEXEC,
                0o600,
            )
        };
        if fd < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(unsafe { File::from_raw_fd(fd) })
        }
    }

    pub async fn get(
        self: &Arc<Self>,
        root: &Root,
        namespace: MediaRoot,
        id: &str,
        format: ConvertedFormat,
    ) -> ConversionResult {
        let open_permit = self
            .metadata_slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| Status::resource_exhausted("compatibility metadata is busy"))?;
        let open_root = root.clone();
        let open_id = id.to_owned();
        let opened = tokio::task::spawn_blocking(move || {
            let (source, _) = open_root.file(&open_id).map_err(file_error)?;
            let identity = Identity::from(&source.metadata().map_err(file_error)?);
            Ok::<_, Status>(Opened {
                file: source,
                identity,
                _permit: open_permit,
            })
        })
        .await
        .map_err(|_| Status::internal("compatibility source open failed"))??;
        let Opened {
            file: source,
            identity,
            _permit: open_permit,
        } = opened;
        drop(open_permit);
        let key = Key {
            namespace,
            id: id.to_owned(),
            identity,
            format,
        };
        let worker_source = source.try_clone().map_err(file_error)?;
        let (cached, pending) = {
            let mut state = self.state.lock().unwrap();
            state.clock = state.clock.wrapping_add(1);
            let used = state.clock;
            if let Some(entry) = state.entries.get_mut(&key) {
                entry.used = used;
                (Some(entry.output.clone()), None)
            } else {
                if !state.flights.contains_key(&key) {
                    let permit = self.slots.clone().try_acquire_owned().map_err(|_| {
                        Status::resource_exhausted("compatibility conversion is busy")
                    })?;
                    let source = worker_source;
                    let (sender, receiver) = watch::channel(None);
                    let (cancel, mut cancelled) = watch::channel(false);
                    let token = Arc::new(());
                    let worker = self.clone();
                    let root = root.clone();
                    let worker_key = key.clone();
                    let worker_token = token.clone();
                    tokio::spawn(async move {
                        let permit = Arc::new(permit);
                        let converted = worker
                            .convert(source, format, permit.clone(), &mut cancelled)
                            .await;
                        let result = match converted {
                            Ok(output) => {
                                tokio::select! {
                                    biased;
                                    _ = cancelled.changed() => Err(Status::cancelled("compatibility conversion cancelled")),
                                    result = worker.check(&root, &worker_key, None, output, Some(permit.clone()), true) => result,
                                }
                            }
                            Err(error) => Err(error),
                        };
                        worker
                            .publish(
                                result,
                                Publication {
                                    root,
                                    key: worker_key,
                                    token: worker_token,
                                    sender,
                                    permit,
                                    cancelled,
                                },
                            )
                            .await;
                    });
                    state.flights.insert(
                        key.clone(),
                        Flight {
                            token,
                            waiters: 0,
                            receiver,
                            cancel,
                        },
                    );
                }
                let flight = state.flights.get_mut(&key).unwrap();
                flight.waiters += 1;
                let waiter = Waiter {
                    converter: self.clone(),
                    key: key.clone(),
                    token: flight.token.clone(),
                };
                (None, Some((waiter, flight.receiver.clone())))
            }
        };
        let output = if let Some(output) = cached {
            output
        } else {
            let (_waiter, mut receiver) = pending.unwrap();
            loop {
                let result = receiver.borrow().clone();
                if let Some(result) = result {
                    break result?;
                }
                receiver
                    .changed()
                    .await
                    .map_err(|_| Status::internal("compatibility conversion failed"))?;
            }
        };
        self.check(root, &key, Some(source), output, None, false)
            .await
    }

    async fn check(
        &self,
        root: &Root,
        key: &Key,
        source: Option<File>,
        output: Arc<Output>,
        conversion_permit: Option<Arc<OwnedSemaphorePermit>>,
        publish: bool,
    ) -> ConversionResult {
        let permit = self
            .metadata_slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| Status::resource_exhausted("compatibility metadata is busy"))?;
        let root = root.clone();
        let key = key.clone();
        #[cfg(test)]
        let hook = self.publish_hook.clone();
        #[cfg(not(test))]
        let _ = publish;
        let validated = tokio::task::spawn_blocking(move || {
            let mut validated = Validated {
                source,
                output,
                _conversion: conversion_permit,
                _permit: permit,
            };
            #[cfg(test)]
            if publish {
                if let Some(hook) = hook.filter(|hook| hook.id == key.id) {
                    let receiver = hook.release.lock().unwrap().take();
                    if let Some(receiver) = receiver {
                        let _ = hook.entered.send(());
                        let _ = receiver.recv();
                    }
                }
            }
            validate(
                &root,
                &key,
                validated
                    .source
                    .as_ref()
                    .unwrap_or(&validated.output.source),
            )?;
            if Identity::from(&validated.output.source.metadata().map_err(file_error)?)
                != key.identity
            {
                return Err(Status::failed_precondition(
                    "source changed during conversion",
                ));
            }
            drop(validated.source.take());
            Ok::<_, Status>(validated)
        })
        .await
        .map_err(|_| Status::internal("compatibility source validation failed"))??;
        let output = validated.output.clone();
        drop(validated);
        Ok(output)
    }

    async fn publish(self: &Arc<Self>, result: ConversionResult, publication: Publication) {
        let Publication {
            root,
            key,
            token,
            sender,
            permit,
            mut cancelled,
        } = publication;
        let output = match result {
            Ok(output) => output,
            Err(error) => {
                let mut state = self.state.lock().unwrap();
                if state
                    .flights
                    .get(&key)
                    .is_some_and(|f| Arc::ptr_eq(&f.token, &token))
                {
                    state.flights.remove(&key);
                    sender.send_replace(Some(Err(error)));
                }
                return;
            }
        };
        let mut changed = self.cache_change.subscribe();
        loop {
            let victim = {
                let mut state = self.state.lock().unwrap();
                if !state
                    .flights
                    .get(&key)
                    .is_some_and(|f| Arc::ptr_eq(&f.token, &token))
                {
                    return;
                }
                if state.entries.len() + state.retiring < self.max_entries
                    && state.bytes.saturating_add(output.size) <= self.max_cache
                {
                    state.clock = state.clock.wrapping_add(1);
                    let used = state.clock;
                    state.bytes += output.size;
                    state.entries.insert(
                        key.clone(),
                        Entry {
                            output: output.clone(),
                            used,
                        },
                    );
                    state.flights.remove(&key);
                    sender.send_replace(Some(Ok(output)));
                    return;
                }
                let victim = state
                    .entries
                    .iter()
                    .filter(|(_, entry)| Arc::strong_count(&entry.output) == 1)
                    .min_by_key(|(_, entry)| entry.used)
                    .map(|(key, _)| key.clone());
                if let Some(victim) = victim {
                    state.retiring += 1;
                    Some(state.entries.remove(&victim).unwrap())
                } else if state.retiring > 0 {
                    None
                } else {
                    state.flights.remove(&key);
                    sender.send_replace(Some(Err(Status::resource_exhausted(
                        "compatibility cache is busy",
                    ))));
                    return;
                }
            };
            if let Some(victim) = victim {
                let worker = self.clone();
                tokio::task::spawn_blocking(move || {
                    let size = victim.output.size;
                    drop(victim);
                    let mut state = worker.state.lock().unwrap();
                    state.bytes -= size;
                    state.retiring -= 1;
                    worker.cache_change.send_replace(());
                });
            }
            tokio::select! {
                biased;
                _ = cancelled.changed() => return,
                _ = changed.changed() => {},
            }
            let checked = tokio::select! {
                biased;
                _ = cancelled.changed() => return,
                result = self.check(&root, &key, None, output.clone(), Some(permit.clone()), true) => result,
            };
            if let Err(error) = checked {
                let mut state = self.state.lock().unwrap();
                if state
                    .flights
                    .get(&key)
                    .is_some_and(|f| Arc::ptr_eq(&f.token, &token))
                {
                    state.flights.remove(&key);
                    sender.send_replace(Some(Err(error)));
                }
                return;
            }
        }
    }

    pub async fn read_at(
        &self,
        output: Arc<Output>,
        offset: u64,
        count: usize,
    ) -> Result<Vec<u8>, Status> {
        let permit = self
            .read_slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| Status::resource_exhausted("compatibility reads are busy"))?;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let mut buffer = vec![0; count];
            let n = output
                .file
                .read_at(&mut buffer, offset)
                .map_err(|_| Status::unavailable("compatibility storage unavailable"))?;
            buffer.truncate(n);
            Ok(buffer)
        })
        .await
        .map_err(|_| Status::internal("compatibility read failed"))?
    }

    async fn convert(
        &self,
        source: File,
        format: ConvertedFormat,
        permit: Arc<OwnedSemaphorePermit>,
        cancelled: &mut watch::Receiver<bool>,
    ) -> ConversionResult {
        let input = source.try_clone().map_err(file_error)?;
        let directory = self
            .directory
            .try_clone()
            .map_err(|_| Status::unavailable("compatibility storage unavailable"))?;
        let temporary_permit = permit.clone();
        let temporary = tokio::task::spawn_blocking(move || {
            Self::temporary(&directory).map(|file| Temporary {
                file,
                _permit: temporary_permit,
            })
        });
        let temporary = tokio::select! {
            biased;
            _ = cancelled.changed() => return Err(Status::cancelled("compatibility conversion cancelled")),
            result = temporary => result
                .map_err(|_| Status::internal("compatibility storage failed"))?
                .map_err(|_| Status::unavailable("compatibility storage unavailable"))?,
        };
        let Temporary {
            file,
            _permit: temporary_permit,
        } = temporary;
        let output = Arc::new(file);
        drop(temporary_permit);
        let parent = unsafe { libc::getpid() };
        let mut command = Command::new(&self.ffmpeg);
        command
            .env_clear()
            .args([
                "-hide_banner",
                "-nostdin",
                "-v",
                "error",
                "-threads",
                "1",
                "-filter_threads",
                "1",
                "-protocol_whitelist",
                "pipe",
                "-i",
                "pipe:0",
                "-map",
                "0:a:0",
                "-vn",
                "-map_metadata",
                "-1",
                "-threads",
                "1",
            ])
            .args(encoding(format))
            .arg("pipe:1")
            .stdin(Stdio::from(input))
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        // A crash cannot run the cooperative reaper; terminate the direct child
        // if its spawning process dies, including the fork-to-prctl race.
        unsafe {
            command.pre_exec(move || {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                    return Err(io::Error::last_os_error());
                }
                if libc::getppid() != parent {
                    return Err(io::Error::from_raw_os_error(libc::ESRCH));
                }
                Ok(())
            });
        }
        let mut child = command
            .spawn()
            .map_err(|_| Status::unavailable("compatibility converter unavailable"))?;
        let mut stdout = child
            .stdout
            .take()
            .ok_or_else(|| Status::internal("converter failed"))?;
        let work = async {
            let mut size = 0u64;
            let mut buffer = vec![0u8; 64 * 1024];
            loop {
                let n = stdout
                    .read(&mut buffer)
                    .await
                    .map_err(|_| Status::internal("compatibility conversion failed"))?;
                if n == 0 {
                    break;
                }
                size += n as u64;
                if size > self.max_output {
                    return Err(Status::resource_exhausted(
                        "compatibility output exceeds limit",
                    ));
                }
                let file = output.clone();
                let permit = permit.clone();
                let data = buffer[..n].to_vec();
                let offset = size - n as u64;
                tokio::task::spawn_blocking(move || {
                    let writing = Writing {
                        file,
                        _permit: permit,
                    };
                    let mut written = 0;
                    while written < data.len() {
                        let count = writing
                            .file
                            .write_at(&data[written..], offset + written as u64)
                            .map_err(|_| {
                                Status::unavailable("compatibility storage unavailable")
                            })?;
                        if count == 0 {
                            return Err(Status::unavailable("compatibility storage unavailable"));
                        }
                        written += count;
                    }
                    Ok(())
                })
                .await
                .map_err(|_| Status::internal("compatibility storage failed"))??;
            }
            let status = child
                .wait()
                .await
                .map_err(|_| Status::internal("compatibility conversion failed"))?;
            if !status.success() || size == 0 {
                return Err(Status::failed_precondition("audio could not be converted"));
            }
            Ok(size)
        };
        let result = tokio::select! {
            biased;
            _ = cancelled.changed() => Err(Status::cancelled("compatibility conversion cancelled")),
            result = tokio::time::timeout(TIMEOUT, work) => {
                result.map_err(|_| Status::deadline_exceeded("compatibility conversion timed out")).and_then(|result| result)
            }
        };
        let size = match result {
            Ok(size) => size,
            Err(error) => {
                let _ = child.start_kill();
                let _ = child.wait().await;
                return Err(error);
            }
        };
        Ok(Arc::new(Output {
            file: output,
            source,
            size,
        }))
    }
}

fn validate(root: &Root, key: &Key, source: &File) -> Result<(), Status> {
    let after = source.metadata().map_err(file_error)?;
    let (current, _) = root.file(&key.id).map_err(file_error)?;
    if Identity::from(&after) != key.identity
        || Identity::from(&current.metadata().map_err(file_error)?) != key.identity
    {
        return Err(Status::failed_precondition(
            "source changed during conversion",
        ));
    }
    Ok(())
}
