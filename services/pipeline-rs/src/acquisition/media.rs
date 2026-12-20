use std::{
    ffi::CString,
    fs::{File, Metadata},
    io::{self, Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::{fs::MetadataExt, process::CommandExt},
    },
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};

use anyhow::{anyhow, bail, Result};
use mint_analysis_lease::decoder::{self, Limits, Tools};
use mint_plugin::catalog::Quality as Facts;
use serde_json::Value;

use super::{
    import_match,
    provider::{duration_matches, same_text, Candidate},
    Failure, Identity,
};

const CHUNK: usize = 64 * 1024;
const MAX_PROBE_OUTPUT: usize = 256 * 1024;
const MAX_STDERR: usize = 256 * 1024;

#[derive(Clone)]
pub(crate) struct Root {
    path: PathBuf,
    fd: Arc<OwnedFd>,
}

fn valid_absolute(path: &Path) -> bool {
    let Some(value) = path.to_str() else {
        return false;
    };
    let Some(rest) = value.strip_prefix('/') else {
        return false;
    };
    !rest.is_empty()
        && value.len() <= 4096
        && !value.contains('\\')
        && !value.chars().any(char::is_control)
        && rest
            .split('/')
            .all(|p| !p.is_empty() && p != "." && p != ".." && p.len() <= 255)
}

fn open_at(dir: i32, name: &str, directory: bool) -> io::Result<OwnedFd> {
    let name = CString::new(name).map_err(|_| io::ErrorKind::InvalidInput)?;
    let flags = libc::O_RDONLY
        | libc::O_CLOEXEC
        | libc::O_NOFOLLOW
        | libc::O_NONBLOCK
        | if directory { libc::O_DIRECTORY } else { 0 };
    let fd = unsafe { libc::openat(dir, name.as_ptr(), flags) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

impl Root {
    pub(crate) fn new(path: &Path) -> Result<Self> {
        if !valid_absolute(path) {
            bail!("Invalid acquisition media root");
        }
        let slash = CString::new("/")?;
        let fd = unsafe {
            libc::open(
                slash.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW,
            )
        };
        if fd < 0 {
            bail!("Acquisition media root is unavailable");
        }
        let mut dir = unsafe { OwnedFd::from_raw_fd(fd) };
        for component in path.to_str().expect("validated UTF-8")[1..].split('/') {
            dir = open_at(dir.as_raw_fd(), component, true).map_err(|_| {
                anyhow!("Acquisition media root is unavailable or contains a symlink")
            })?;
        }
        Ok(Self {
            path: path.to_owned(),
            fd: Arc::new(dir),
        })
    }

    fn open_file(&self, path: &Path) -> Result<File, Failure> {
        if !valid_absolute(path) {
            return Err(Failure::review(
                "The source path is invalid or outside its configured root.",
            ));
        }
        let relative = path.strip_prefix(&self.path).map_err(|_| {
            Failure::review("The source path is invalid or outside its configured root.")
        })?;
        let name = relative.to_str().filter(|s| !s.is_empty()).ok_or_else(|| {
            Failure::review("The source path is invalid or outside its configured root.")
        })?;
        let parts: Vec<_> = name.split('/').collect();
        let mut dir = open_at(self.fd.as_raw_fd(), ".", true)
            .map_err(|_| Failure::retry("The configured source directory is unavailable."))?;
        for part in &parts[..parts.len() - 1] {
            dir = open_at(dir.as_raw_fd(), part, true).map_err(source_error)?;
        }
        let file = File::from(
            open_at(dir.as_raw_fd(), parts[parts.len() - 1], false).map_err(source_error)?,
        );
        let metadata = file.metadata().map_err(source_error)?;
        if !metadata.is_file() || metadata.len() == 0 {
            return Err(Failure::review(
                "The authorized source is not a nonempty regular file.",
            ));
        }
        Ok(file)
    }

    fn create(&self, name: &str) -> Result<File, Failure> {
        let name = CString::new(name).map_err(|_| Failure::review("Invalid destination."))?;
        let fd = unsafe {
            libc::openat(
                self.fd.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDWR | libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_CREAT | libc::O_EXCL,
                0o600,
            )
        };
        if fd < 0 {
            return Err(Failure::retry(
                "The acquisition destination is unavailable.",
            ));
        }
        Ok(unsafe { File::from_raw_fd(fd) })
    }

    fn remove(&self, name: &str) {
        if let Ok(name) = CString::new(name) {
            unsafe { libc::unlinkat(self.fd.as_raw_fd(), name.as_ptr(), 0) };
        }
    }

    fn rename_new(&self, old: &str, new: &str) -> Result<(), Failure> {
        let old = CString::new(old).map_err(|_| Failure::review("Invalid destination."))?;
        let new = CString::new(new).map_err(|_| Failure::review("Invalid destination."))?;
        let result = unsafe {
            libc::renameat2(
                self.fd.as_raw_fd(),
                old.as_ptr(),
                self.fd.as_raw_fd(),
                new.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        };
        if result < 0 {
            return Err(Failure::retry(
                "The acquisition destination could not be published.",
            ));
        }
        if unsafe { libc::fsync(self.fd.as_raw_fd()) } < 0 {
            return Err(Failure::retry(
                "The acquisition destination could not be synchronized.",
            ));
        }
        Ok(())
    }

    fn unchanged(&self) -> bool {
        let Ok(current) = Self::new(&self.path) else {
            return false;
        };
        let old = File::from(match self.fd.as_ref().try_clone() {
            Ok(fd) => fd,
            Err(_) => return false,
        });
        let new = File::from(match current.fd.as_ref().try_clone() {
            Ok(fd) => fd,
            Err(_) => return false,
        });
        match (old.metadata(), new.metadata()) {
            (Ok(a), Ok(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
            _ => false,
        }
    }
}

fn source_error(error: io::Error) -> Failure {
    if error.kind() == io::ErrorKind::NotFound {
        Failure::retry("The authorized source is not available yet.")
    } else {
        Failure::review("The authorized source is inaccessible or contains a symlink.")
    }
}

pub(crate) fn disjoint(a: &Path, b: &Path) -> bool {
    !a.starts_with(b) && !b.starts_with(a)
}

pub(crate) struct Roots {
    source: Option<Root>,
    output: Root,
    original: Option<Root>,
}

impl Roots {
    pub(crate) fn new(
        source: Option<&Path>,
        output: &Path,
        original: Option<&Path>,
    ) -> Result<Self> {
        if source.is_some_and(|root| !disjoint(root, output))
            || original.is_some_and(|root| !disjoint(root, output))
        {
            bail!("Acquisition output must be separate from source and original roots");
        }
        let source = source.map(Root::new).transpose()?;
        let output = Root::new(output)?;
        let original = original.map(Root::new).transpose()?;
        let output_stat = File::from(output.fd.as_ref().try_clone()?).metadata()?;
        for root in source.iter().chain(original.iter()) {
            let stat = File::from(root.fd.as_ref().try_clone()?).metadata()?;
            if stat.dev() == output_stat.dev() && stat.ino() == output_stat.ino() {
                bail!("Acquisition output must be separate from source and original roots");
            }
        }
        Ok(Self {
            source,
            output,
            original,
        })
    }
}

impl Roots {
    pub(crate) fn output(&self) -> &Path {
        &self.output.path
    }

    /// Whether that path still leads to the folder this worker writes to.
    pub(crate) fn output_unchanged(&self) -> bool {
        self.output.unchanged()
    }

    /// Deletes an acquired file that better audio has replaced. Anything outside the acquired
    /// directory is left alone.
    pub(crate) fn discard(&self, path: &str) {
        let path = Path::new(path);
        if path.parent() == Some(self.output.path.as_path()) {
            if let Some(name) = path.file_name().and_then(|name| name.to_str()) {
                self.output.remove(name);
            }
        }
    }
}

impl Roots {
    /// Puts a music video's picture and soundtrack in one file, as they are. The index goes first,
    /// so playback can start from the first bytes.
    pub(crate) async fn join_video(
        &self,
        picture: &File,
        soundtrack: &File,
        name: &str,
        tools: &Tools,
    ) -> Result<String, Failure> {
        let failed = || Failure::review("The video could not be put together.");
        let partial = format!("{name}.partial");
        let scratch = Scratch {
            root: &self.output,
            name: partial.clone(),
        };
        let output = self.output.create(&partial)?;
        let held = |file: &File| format!("/proc/{}/fd/{}", std::process::id(), file.as_raw_fd());
        let status = tokio::time::timeout(
            Duration::from_secs(120),
            tokio::process::Command::new(&tools.ffmpeg)
                .args(["-nostdin", "-v", "error", "-xerror", "-y"])
                .args(["-protocol_whitelist", "file", "-i", &held(picture)])
                .args(["-protocol_whitelist", "file", "-i", &held(soundtrack)])
                .args(["-map", "0:v:0", "-map", "1:a:0", "-c", "copy", "-map_metadata", "-1"])
                .args(["-movflags", "+faststart", "-f", "mp4"])
                .arg(self.output.path.join(&partial))
                .env_clear()
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .kill_on_drop(true)
                .status(),
        )
        .await;
        if !matches!(status, Ok(Ok(status)) if status.success()) {
            return Err(failed());
        }
        if unsafe { libc::fchmod(output.as_raw_fd(), 0o444) } < 0 {
            return Err(failed());
        }
        self.output.rename_new(&partial, name)?;
        drop(scratch);
        let path = self.output.path.join(name);
        path.to_str().map(str::to_owned).ok_or_else(failed)
    }
}

pub(crate) struct Original {
    file: File,
    fingerprint: Metadata,
    pub path: String,
    pub bytes: i64,
    pub codec: String,
    pub duration: i32,
}

impl Original {
    pub(crate) fn unchanged(&self, roots: &Roots) -> bool {
        roots.original.as_ref().is_some_and(Root::unchanged)
            && self
                .file
                .metadata()
                .is_ok_and(|m| same_file(&m, &self.fingerprint))
            && roots
                .original
                .as_ref()
                .and_then(|root| root.open_file(Path::new(&self.path)).ok())
                .and_then(|f| f.metadata().ok())
                .is_some_and(|m| same_file(&m, &self.fingerprint))
    }
}

pub(crate) struct Prepared {
    file: File,
    fingerprint: Metadata,
    root: Root,
    name: String,
    pub path: String,
    pub bytes: i64,
    pub codec: String,
    pub duration: i32,
    /// What the file really is, whatever its source said.
    pub quality: Facts,
    pub original: Option<Original>,
}

impl Prepared {
    pub(crate) fn unchanged(&self) -> bool {
        self.root.unchanged()
            && self
                .file
                .metadata()
                .is_ok_and(|m| same_file(&m, &self.fingerprint))
            && self
                .root
                .open_file(Path::new(&self.path))
                .ok()
                .and_then(|f| f.metadata().ok())
                .is_some_and(|m| same_file(&m, &self.fingerprint))
    }

    pub(crate) fn remove(self) {
        self.root.remove(&self.name);
    }
}

struct Scratch<'a> {
    root: &'a Root,
    name: String,
}
impl Drop for Scratch<'_> {
    fn drop(&mut self) {
        self.root.remove(&self.name);
    }
}

fn same_file(a: &Metadata, b: &Metadata) -> bool {
    a.dev() == b.dev()
        && a.ino() == b.ino()
        && a.len() == b.len()
        && a.mtime() == b.mtime()
        && a.mtime_nsec() == b.mtime_nsec()
        && a.ctime() == b.ctime()
        && a.ctime_nsec() == b.ctime_nsec()
}

fn check_cancel(cancel: &AtomicBool) -> Result<(), Failure> {
    if cancel.load(Ordering::Acquire) {
        Err(Failure::cancelled())
    } else {
        Ok(())
    }
}

pub(crate) fn original(
    roots: &Roots,
    path: &str,
    tools: &Tools,
    limits: &Limits,
    cancel: &AtomicBool,
) -> Result<Original, Failure> {
    let root = roots
        .original
        .as_ref()
        .ok_or_else(|| Failure::review("The original library root is not configured."))?;
    let file = root.open_file(Path::new(path))?;
    let fingerprint = file.metadata().map_err(source_error)?;
    if fingerprint.len() > limits.max_input_bytes {
        return Err(Failure::review(
            "The original audio exceeds the configured size limit.",
        ));
    }
    let info = probe(&file, tools, limits, cancel, false)?;
    if !file.metadata().is_ok_and(|m| same_file(&fingerprint, &m)) {
        return Err(Failure::review(
            "The original audio changed while being inspected.",
        ));
    }
    Ok(Original {
        file,
        fingerprint,
        path: path.into(),
        bytes: info_size_to_i64(info.size)?,
        codec: info.codec,
        duration: rounded_duration(info.duration)?,
    })
}

fn info_size_to_i64(size: u64) -> Result<i64, Failure> {
    i64::try_from(size).map_err(|_| Failure::review("The audio file is too large."))
}

/// Whether every word of a song's name is in `tag`, as in "01 - Night Bus" or "Night Bus (2011 Remaster)".
fn names(tag: &str, title: &str) -> bool {
    let words = import_match::fold(tag);
    let words: Vec<&str> = words.split(' ').collect();
    import_match::core_title(title).split(' ').filter(|word| !word.is_empty()).all(|word| words.contains(&word))
}

pub(crate) enum Input {
    Imported(Candidate),
    Downloaded { file: File, bytes: u64 },
    /// From another source than the one the song was asked from.
    Supplied { file: File, bytes: u64 },
}

pub(crate) fn prepare(
    roots: &Roots,
    input: Input,
    identity: &Identity,
    token: &str,
    tools: &Tools,
    limits: &Limits,
    cancel: &AtomicBool,
) -> Result<Prepared, Failure> {
    check_cancel(cancel)?;
    let supplied = matches!(input, Input::Supplied { .. });
    let (input, expected_size, source_check) = match input {
        Input::Imported(candidate) => {
            if identity.video_id.is_some() {
                return Err(Failure::review(
                    "The selected acquisition sources conflict.",
                ));
            }
            let source = roots.source.as_ref().ok_or_else(|| {
                Failure::review("No authorized acquisition source is configured.")
            })?;
            (
                source.open_file(&candidate.path)?,
                candidate.size,
                Some((source, candidate.path)),
            )
        }
        Input::Downloaded { file, bytes } => {
            if identity.video_id.is_none() {
                return Err(Failure::review(
                    "The downloaded source is not explicitly verified.",
                ));
            }
            (file, bytes, None)
        }
        Input::Supplied { file, bytes } => (file, bytes, None),
    };
    let before = input.metadata().map_err(source_error)?;
    if !before.is_file()
        || before.len() == 0
        || before.len() != expected_size
        || before.len() > limits.max_input_bytes
    {
        return Err(Failure::review(
            "The authorized source size does not match the provider or exceeds the limit.",
        ));
    }
    let mut original = match identity.original_path.as_deref() {
        Some(path) => Some(original(roots, path, tools, limits, cancel)?),
        None => None,
    };
    let recording_match = source_check.is_some();
    // A download is already a private unnamed file, so WebM goes straight into its Ogg
    // container; everything else is copied into the library first.
    let remux = !recording_match && webm(&probe(&input, tools, limits, cancel, false)?);
    let partial = format!("{}-{token}.partial", identity.track_id);
    let scratch = Scratch {
        root: &roots.output,
        name: partial.clone(),
    };
    let output = roots.output.create(&partial)?;
    if remux {
        // WebM is not a library format; copy its Opus stream into Ogg without re-encoding.
        remux_ogg(&input, &output, tools, limits, cancel)?;
    } else {
        copy(&input, &output, &before, limits, cancel)?;
    }
    if !input.metadata().is_ok_and(|m| same_file(&before, &m))
        || source_check.is_some_and(|(source, path)| {
            !source.unchanged()
                || !source
                    .open_file(&path)
                    .ok()
                    .and_then(|file| file.metadata().ok())
                    .is_some_and(|metadata| same_file(&before, &metadata))
        })
    {
        return Err(Failure::review(
            "The authorized source changed during acquisition.",
        ));
    }
    let info = probe(&output, tools, limits, cancel, recording_match)?;
    if !duration_matches(identity.duration as f64, info.duration)
        || (recording_match
            && (!info
                .title
                .as_deref()
                .is_some_and(|v| same_text(v, &identity.title))
                || !info
                    .artist
                    .as_deref()
                    .is_some_and(|v| same_text(v, &identity.artist))
                || !info
                    .album
                    .as_deref()
                    .is_some_and(|v| same_text(v, &identity.album))
                || info
                    .recording_id
                    .as_deref()
                    .is_some_and(|v| !v.eq_ignore_ascii_case(&identity.recording_id))
                || info
                    .release_group_id
                    .as_deref()
                    .is_some_and(|v| !v.eq_ignore_ascii_case(&identity.release_group_id))
                || info
                    .artist_id
                    .as_deref()
                    .is_some_and(|v| !v.eq_ignore_ascii_case(&identity.artist_id))))
    {
        return Err(Failure::review(
            "The downloaded audio conflicts with the requested recording.",
        ));
    }
    // A file from another source that names a different song is one, whatever that source said before.
    if supplied
        && !identity.title.is_empty()
        && probe(&output, tools, limits, cancel, true)
            .ok()
            .and_then(|tagged| tagged.title)
            .is_some_and(|title| !names(&title, &identity.title) && !names(&identity.title, &title))
    {
        return Err(Failure::review("The file is of another song than the one asked for."));
    }
    if let Some(original) = &original {
        if quality(&original.codec) != Quality::Lossy
            || quality(&info.codec) != Quality::Lossless
            || !duration_matches(original.duration as f64, info.duration)
            || !duration_matches(identity.duration as f64, original.duration as f64)
        {
            return Err(Failure::keep_original(
                "The candidate is not a verified lossless-format upgrade.",
            ));
        }
    }
    // Decode the finished file once, all the way through: this is the copy that gets played.
    let decoded = decoder::verify(&output, info.duration, tools, limits, cancel).map_err(|error| {
        if matches!(error, decoder::Error::Cancelled) {
            Failure::cancelled()
        } else {
            Failure::review("The authorized source is invalid, incomplete or exceeds audio limits.")
        }
    })?;
    if !duration_matches(info.duration, decoded) {
        return Err(Failure::review(
            "The decoded audio duration is inconsistent.",
        ));
    }
    check_cancel(cancel)?;
    if let Some(current) = &original {
        if !current.unchanged(roots) {
            return Err(Failure::review(
                "The original audio changed during acquisition.",
            ));
        }
    }
    let extension = extension(&info)?;
    let quality = facts(&output, &info, tools, limits, cancel);
    let name = format!("{}-{token}.{extension}", identity.track_id);
    // The destination is never a source file and is never replaced.
    if unsafe { libc::fchmod(output.as_raw_fd(), 0o444) } < 0 {
        return Err(Failure::retry(
            "The acquisition destination could not be protected.",
        ));
    }
    output
        .sync_all()
        .map_err(|_| Failure::retry("The acquisition destination could not be synchronized."))?;
    roots.output.rename_new(&partial, &name)?;
    drop(scratch);
    let fingerprint = output
        .metadata()
        .map_err(|_| Failure::retry("The acquisition destination is unavailable."))?;
    let path = roots
        .output
        .path
        .join(&name)
        .to_str()
        .ok_or_else(|| Failure::review("Invalid acquisition destination."))?
        .to_owned();
    Ok(Prepared {
        file: output,
        fingerprint,
        root: roots.output.clone(),
        name,
        path,
        bytes: info_size_to_i64(info.size)?,
        codec: info.codec,
        duration: rounded_duration(info.duration)?,
        quality,
        original: original.take(),
    })
}

fn webm(info: &Probe) -> bool {
    matches!(info.codec.as_str(), "opus" | "vorbis") && info.format.split(',').any(|f| f == "webm")
}

fn copy(
    input: &File,
    mut output: &File,
    before: &Metadata,
    limits: &Limits,
    cancel: &AtomicBool,
) -> Result<(), Failure> {
    let mut reader =
        File::open(format!("/proc/self/fd/{}", input.as_raw_fd())).map_err(source_error)?;
    if !reader
        .metadata()
        .is_ok_and(|metadata| same_file(before, &metadata))
    {
        return Err(Failure::review(
            "The authorized source changed before acquisition.",
        ));
    }
    let mut buffer = vec![0_u8; CHUNK];
    let mut total = 0_u64;
    loop {
        check_cancel(cancel)?;
        let count = reader.read(&mut buffer).map_err(source_error)?;
        if count == 0 {
            break;
        }
        total = total
            .checked_add(count as u64)
            .filter(|n| *n <= limits.max_input_bytes)
            .ok_or_else(|| Failure::review("The authorized source exceeds the size limit."))?;
        output
            .write_all(&buffer[..count])
            .map_err(|_| Failure::retry("The acquisition destination could not be written."))?;
    }
    if total != before.len() {
        return Err(Failure::review(
            "The authorized source changed during acquisition.",
        ));
    }
    Ok(())
}

#[derive(PartialEq, Eq)]
enum Quality {
    Lossy,
    Lossless,
    Unknown,
}

fn quality(codec: &str) -> Quality {
    match codec {
        "mp3" | "aac" | "opus" | "vorbis" | "mp2" | "ac3" | "eac3" | "wma" | "wmav2" => {
            Quality::Lossy
        }
        "flac" | "alac" | "wavpack" | "ape" | "tta" | "truehd" => Quality::Lossless,
        value if value.starts_with("pcm_") => Quality::Lossless,
        _ => Quality::Unknown,
    }
}

/// A codec's name as plugins write it.
fn family(codec: &str) -> &str {
    if codec.starts_with("pcm_") { "pcm" } else { codec }
}

fn facts(file: &File, info: &Probe, tools: &Tools, limits: &Limits, cancel: &AtomicBool) -> Facts {
    let lossless = quality(&info.codec) == Quality::Lossless;
    let whole = (info.size as f64 * 8.0 / info.duration / 1000.0).round();
    Facts {
        codec: Some(family(&info.codec).to_owned()),
        // What was compressed before stays as it was, also in a larger file.
        // Unproven when the sound couldn't be looked at: such a file never counts as lossless.
        lossless: if lossless { cut_off(file, info, tools, limits, cancel).ok().map(|cut| !cut) } else { Some(false) },
        sample_rate: info.sample_rate,
        bit_depth: info.bit_depth.filter(|_| lossless),
        // The whole file's counts a large cover too, so the stream's goes first.
        bitrate: info.bitrate.or((whole >= 1.0).then_some(whole as u32)),
        bytes: Some(info.size),
    }
}

/// Whether the sound of a lossless file breaks off at some height below 19 kHz: lossy codecs drop
/// what is above, and it never comes back. A quiet or old recording fades out instead, so only a
/// cliff counts. Ten seconds from the middle tell. Not for low sample rates.
fn cut_off(file: &File, info: &Probe, tools: &Tools, limits: &Limits, cancel: &AtomicBool) -> Result<bool, Failure> {
    const RATE: f64 = 44_100.0;
    if info.sample_rate.is_none_or(|rate| f64::from(rate) < RATE) {
        return Ok(false);
    }
    let start = (info.duration / 2.0 - 5.0).max(0.0);
    let mut command = Command::new(&tools.ffmpeg);
    command
        .args(["-nostdin", "-v", "error", "-max_alloc", "67108864", "-protocol_whitelist", "fd,pipe"])
        .args(["-fd", "0", "-i", "fd:", "-map", "0:a:0", "-af"])
        .arg(format!("atrim=start={start:.2}:duration=10"))
        .args(["-ac", "1", "-ar", "44100", "-f", "f32le", "pipe:1"]);
    let pcm = run(command, file, limits, cancel, 4 << 20, "The audio could not be looked at.")?;
    let samples: Vec<f64> = pcm.as_chunks::<4>().0.iter().map(|four| f64::from(f32::from_le_bytes(*four))).collect();
    let steps: Vec<f64> = (9_500..20_000).step_by(125).map(|hz| loudness(&samples, f64::from(hz) / RATE)).collect();
    let level = |part: &[f64]| part.iter().sum::<f64>() / part.len() as f64;
    // 500 Hz below and 1000 Hz above a gap of 500 Hz, ten times (20 dB) apart.
    Ok(steps.windows(16).any(|part| level(&part[..4]) > 1e-7 && level(&part[..4]) > 10.0 * level(&part[8..])))
}

const WINDOW: usize = 4096;

/// How loud one tone is on average, 1 being as loud as possible (Goertzel, with a Hann window).
fn loudness(samples: &[f64], tone: f64) -> f64 {
    let turn = std::f64::consts::TAU / WINDOW as f64;
    let factor = 2.0 * (std::f64::consts::TAU * tone).cos();
    let pieces = samples.as_chunks::<WINDOW>().0.iter();
    let count = pieces.len().max(1) as f64;
    pieces
        .map(|piece| {
            let (mut last, mut before) = (0.0, 0.0);
            for (at, sample) in piece.iter().enumerate() {
                let next = sample * (0.5 - 0.5 * (turn * at as f64).cos()) + factor * last - before;
                (before, last) = (last, next);
            }
            (last * last + before * before - factor * last * before).max(0.0).sqrt() * 4.0 / WINDOW as f64
        })
        .sum::<f64>()
        / count
}

fn rounded_duration(duration: f64) -> Result<i32, Failure> {
    if !duration.is_finite() || duration < 0.5 || duration > i32::MAX as f64 {
        return Err(Failure::review("The audio duration is unavailable."));
    }
    Ok(duration.round() as i32)
}

struct Probe {
    size: u64,
    sample_rate: Option<u32>,
    bit_depth: Option<u32>,
    /// In kbit/s.
    bitrate: Option<u32>,
    duration: f64,
    codec: String,
    format: String,
    title: Option<String>,
    artist: Option<String>,
    album: Option<String>,
    recording_id: Option<String>,
    release_group_id: Option<String>,
    artist_id: Option<String>,
}

fn extension(info: &Probe) -> Result<&'static str, Failure> {
    let formats: Vec<_> = info.format.split(',').collect();
    let ext = if formats.contains(&"flac") && info.codec == "flac" {
        "flac"
    } else if formats.contains(&"mp3") && info.codec == "mp3" {
        "mp3"
    } else if formats.contains(&"ogg") && info.codec == "opus" {
        "opus"
    } else if formats.contains(&"ogg") && matches!(info.codec.as_str(), "vorbis" | "flac") {
        "ogg"
    } else if formats.contains(&"m4a") && matches!(info.codec.as_str(), "aac" | "alac") {
        "m4a"
    } else if formats.contains(&"wav") && info.codec.starts_with("pcm_") {
        "wav"
    } else if formats.contains(&"ape") && info.codec == "ape" {
        "ape"
    } else if formats.contains(&"wv") && info.codec == "wavpack" {
        "wv"
    } else {
        return Err(Failure::review("The audio container is not supported."));
    };
    Ok(ext)
}

fn tag(
    tags: Option<&serde_json::Map<String, Value>>,
    key: &str,
) -> Result<Option<String>, Failure> {
    let mut result: Option<String> = None;
    for (name, value) in tags
        .into_iter()
        .flatten()
        .filter(|(name, _)| name.eq_ignore_ascii_case(key))
    {
        let _ = name;
        let text = value
            .as_str()
            .filter(|v| !v.is_empty() && v.len() <= 4096 && !v.chars().any(char::is_control))
            .ok_or_else(|| Failure::review("The audio metadata is invalid."))?;
        if result.as_deref().is_some_and(|old| old != text) {
            return Err(Failure::review("The audio contains conflicting metadata."));
        }
        result = Some(text.to_owned());
    }
    Ok(result)
}

fn probe(
    file: &File,
    tools: &Tools,
    limits: &Limits,
    cancel: &AtomicBool,
    need_tags: bool,
) -> Result<Probe, Failure> {
    check_cancel(cancel)?;
    let original = file.metadata().map_err(source_error)?;
    if !original.is_file() || original.len() == 0 || original.len() > limits.max_input_bytes {
        return Err(Failure::review(
            "The audio file is invalid or exceeds the size limit.",
        ));
    }
    let mut command = Command::new(&tools.ffprobe);
    command
        .args([
            "-v",
            "error",
            "-max_alloc",
            "67108864",
            "-protocol_whitelist",
            "fd,pipe",
            "-fd",
            "0",
            "-select_streams",
            "a:0",
            "-show_entries",
            "format=duration,format_name:format_tags:stream=codec_name,duration,channels,sample_rate,bits_per_raw_sample,bits_per_sample,bit_rate",
            "-of",
            "json",
            "fd:",
        ]);
    let out = run(command, file, limits, cancel, MAX_PROBE_OUTPUT, "The audio probe failed.")?;
    let value: Value = serde_json::from_slice(&out)
        .map_err(|_| Failure::review("The audio probe returned invalid metadata."))?;
    let format = value
        .get("format")
        .and_then(Value::as_object)
        .ok_or_else(|| Failure::review("The source has no audio container."))?;
    let stream = value
        .get("streams")
        .and_then(Value::as_array)
        .filter(|v| v.len() == 1)
        .and_then(|v| v.first())
        .and_then(Value::as_object)
        .ok_or_else(|| Failure::review("The source has no playable audio stream."))?;
    let duration = format
        .get("duration")
        .and_then(Value::as_str)
        .or_else(|| stream.get("duration").and_then(Value::as_str))
        .and_then(|v| v.parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v > 0.0 && *v <= limits.max_duration.as_secs_f64())
        .ok_or_else(|| {
            Failure::review("The source duration is unavailable or exceeds the limit.")
        })?;
    let codec = stream
        .get("codec_name")
        .and_then(Value::as_str)
        .filter(|v| {
            !v.is_empty()
                && v.len() <= 64
                && v.bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
        })
        .ok_or_else(|| Failure::review("The source codec is unavailable."))?;
    let channels = stream.get("channels").and_then(Value::as_u64).unwrap_or(0);
    if !(1..=8).contains(&channels) {
        return Err(Failure::review(
            "The source has an unsupported channel count.",
        ));
    }
    let format_name = format
        .get("format_name")
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty() && v.len() <= 128)
        .ok_or_else(|| Failure::review("The source container is unavailable."))?;
    let tags = format.get("tags").and_then(Value::as_object);
    let number = |name: &str| {
        let value = stream.get(name)?;
        value.as_u64().or_else(|| value.as_str()?.parse().ok()).filter(|n| *n > 0).and_then(|n| u32::try_from(n).ok())
    };
    Ok(Probe {
        size: original.len(),
        sample_rate: number("sample_rate"),
        bit_depth: number("bits_per_raw_sample").or_else(|| number("bits_per_sample")),
        bitrate: number("bit_rate").map(|bits| (bits + 500) / 1000).filter(|kbits| *kbits > 0),
        duration,
        codec: codec.to_owned(),
        format: format_name.to_owned(),
        title: if need_tags { tag(tags, "title")? } else { None },
        artist: if need_tags {
            tag(tags, "artist")?
        } else {
            None
        },
        album: if need_tags { tag(tags, "album")? } else { None },
        recording_id: if need_tags {
            tag(tags, "musicbrainz_trackid")?
        } else {
            None
        },
        release_group_id: if need_tags {
            tag(tags, "musicbrainz_releasegroupid")?
        } else {
            None
        },
        artist_id: if need_tags {
            tag(tags, "musicbrainz_artistid")?
        } else {
            None
        },
    })
}

/// Runs a tool with the file as its input and returns what it prints.
fn run(
    mut command: Command,
    file: &File,
    limits: &Limits,
    cancel: &AtomicBool,
    most: usize,
    failed: &'static str,
) -> Result<Vec<u8>, Failure> {
    let original = file.metadata().map_err(source_error)?;
    let input = File::open(format!("/proc/self/fd/{}", file.as_raw_fd()))
        .map_err(|_| Failure::review("The audio file cannot be inspected safely."))?;
    if !input.metadata().is_ok_and(|m| same_file(&m, &original)) {
        return Err(Failure::review("The audio file changed before inspection."));
    }
    command
        .env_clear()
        .current_dir("/")
        .stdin(Stdio::from(input))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    unsafe {
        command.pre_exec(|| {
            if libc::syscall(libc::SYS_close_range, 3_u32, u32::MAX, 4_u32) < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child =
        ChildGuard(Some(command.spawn().map_err(|_| {
            Failure::review("The audio probe could not be started.")
        })?));
    drop(command);
    let process = child.0.as_mut().expect("child exists");
    let mut stdout = process
        .stdout
        .take()
        .ok_or_else(|| Failure::review(failed))?;
    let mut stderr = process
        .stderr
        .take()
        .ok_or_else(|| Failure::review(failed))?;
    nonblocking(stdout.as_raw_fd())?;
    nonblocking(stderr.as_raw_fd())?;
    let deadline = Instant::now()
        .checked_add(limits.timeout)
        .ok_or_else(|| Failure::review("Invalid audio timeout."))?;
    let mut out = Vec::new();
    let mut err = Vec::new();
    let mut out_open = true;
    let mut err_open = true;
    let mut status = None;
    loop {
        check_cancel(cancel)?;
        if Instant::now() >= deadline {
            return Err(Failure::review("The audio probe timed out."));
        }
        if !file.metadata().is_ok_and(|m| same_file(&m, &original)) {
            return Err(Failure::review("The audio file changed during inspection."));
        }
        let mut progress = false;
        if out_open {
            progress |= drain(&mut stdout, &mut out, &mut out_open, most)?;
        }
        if err_open {
            progress |= drain(&mut stderr, &mut err, &mut err_open, MAX_STDERR)?;
        }
        if status.is_none() {
            status = child
                .0
                .as_mut()
                .expect("child exists")
                .try_wait()
                .map_err(|_| Failure::review(failed))?;
            if status.is_some() {
                child.0.take();
            }
        }
        if let Some(exit) = status {
            if !out_open && !err_open {
                if !exit.success() {
                    return Err(Failure::review("The audio probe rejected the source."));
                }
                break;
            }
        }
        if !progress {
            thread::sleep(Duration::from_millis(5));
        }
    }
    Ok(out)
}

/// The tools and limits of the API, which checks files of its own.
fn usual() -> (Tools, Limits) {
    let tool = |name: &str, usual: &str| std::env::var_os(name).map_or_else(|| PathBuf::from(usual), PathBuf::from);
    (
        Tools { ffmpeg: tool("FFMPEG_PATH", "/usr/bin/ffmpeg"), ffprobe: tool("FFPROBE_PATH", "/usr/bin/ffprobe") },
        Limits {
            max_input_bytes: mint_plugin::catalog::MAX_AUDIO,
            max_pcm_bytes: 2 << 30,
            max_probe_bytes: 1 << 20,
            max_stderr_bytes: 16 << 20,
            max_duration: Duration::from_secs(3600),
            timeout: Duration::from_secs(300),
        },
    )
}

/// A checked file among the downloads, ready to be a song.
pub struct Kept {
    pub path: String,
    pub bytes: i64,
    pub codec: String,
    pub seconds: i32,
    pub quality: Facts,
}

/// Checks a file from any source and puts it in `folder`: it has to be whole, of a kind that Mint
/// plays and as long as the song. The reason of a failure is for people. `token` makes its name new.
pub async fn keep(folder: &Path, file: File, bytes: u64, track: &str, token: &str, title: &str, seconds: i32) -> Result<Kept, &'static str> {
    let (folder, token) = (folder.to_owned(), token.to_owned());
    let identity = Identity {
        track_id: track.to_owned(),
        title: title.to_owned(),
        artist: String::new(),
        album: String::new(),
        duration: seconds,
        recording_id: String::new(),
        release_group_id: String::new(),
        artist_id: String::new(),
        original_path: None,
        video_id: None,
    };
    tokio::task::spawn_blocking(move || {
        let roots = Roots::new(None, &folder, None).map_err(|_| "Mint couldn’t save the song.")?;
        let (tools, limits) = usual();
        let prepared = prepare(&roots, Input::Supplied { file, bytes }, &identity, &token, &tools, &limits, &AtomicBool::new(false))
            .map_err(|failure| match failure.message {
                std::borrow::Cow::Borrowed(message) => message,
                std::borrow::Cow::Owned(_) => "Mint couldn’t save the song.",
            })?;
        Ok(Kept { path: prepared.path, bytes: prepared.bytes, codec: prepared.codec, seconds: prepared.duration, quality: prepared.quality })
    })
    .await
    .unwrap_or(Err("Mint couldn’t save the song."))
}

/// What a file is like. None for one that isn't music.
pub async fn inspect(file: File) -> Option<Facts> {
    tokio::task::spawn_blocking(move || {
        let ((tools, limits), cancel) = (usual(), AtomicBool::new(false));
        let info = probe(&file, &tools, &limits, &cancel, false).ok()?;
        Some(facts(&file, &info, &tools, &limits, &cancel))
    })
    .await
    .ok()?
}

fn remux_ogg(
    input: &File,
    output: &File,
    tools: &Tools,
    limits: &Limits,
    cancel: &AtomicBool,
) -> Result<(), Failure> {
    check_cancel(cancel)?;
    let failed = || Failure::review("The audio could not be converted safely.");
    let source =
        File::open(format!("/proc/self/fd/{}", input.as_raw_fd())).map_err(|_| failed())?;
    let target = output.try_clone().map_err(|_| failed())?;
    let mut command = Command::new(&tools.ffmpeg);
    command
        .args([
            "-nostdin",
            "-v",
            "error",
            "-max_alloc",
            "67108864",
            "-protocol_whitelist",
            "fd,pipe",
            "-fd",
            "0",
            "-i",
            "fd:",
            "-map",
            "0:a:0",
            "-c:a",
            "copy",
            "-map_metadata",
            "-1",
            "-f",
            "ogg",
            "-fd",
            "1",
            "fd:",
        ])
        .env_clear()
        .current_dir("/")
        .stdin(Stdio::from(source))
        .stdout(Stdio::from(target))
        .stderr(Stdio::null())
        .process_group(0);
    unsafe {
        command.pre_exec(|| {
            if libc::syscall(libc::SYS_close_range, 3_u32, u32::MAX, 4_u32) < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = ChildGuard(Some(command.spawn().map_err(|_| failed())?));
    drop(command);
    let deadline = Instant::now()
        .checked_add(limits.timeout)
        .ok_or_else(failed)?;
    loop {
        check_cancel(cancel)?;
        if Instant::now() >= deadline {
            return Err(Failure::review("The audio conversion timed out."));
        }
        if output
            .metadata()
            .map_or(true, |m| m.len() > limits.max_input_bytes)
        {
            return Err(failed());
        }
        let process = child.0.as_mut().expect("child exists");
        if let Some(status) = process.try_wait().map_err(|_| failed())? {
            child.0.take();
            if !status.success() || output.metadata().map_or(true, |m| m.len() == 0) {
                return Err(failed());
            }
            return Ok(());
        }
        thread::sleep(Duration::from_millis(10));
    }
}

struct ChildGuard(Option<Child>);
impl Drop for ChildGuard {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn nonblocking(fd: i32) -> Result<(), Failure> {
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(Failure::review("The audio probe failed."));
    }
    Ok(())
}

fn drain(
    reader: &mut impl Read,
    output: &mut Vec<u8>,
    open: &mut bool,
    limit: usize,
) -> Result<bool, Failure> {
    let mut buffer = [0_u8; 8192];
    match reader.read(&mut buffer) {
        Ok(0) => {
            *open = false;
            Ok(true)
        }
        Ok(n) if n <= limit.saturating_sub(output.len()) => {
            output.extend_from_slice(&buffer[..n]);
            Ok(true)
        }
        Ok(_) => Err(Failure::review(
            "The audio probe response exceeded its limit.",
        )),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
            ) =>
        {
            Ok(false)
        }
        Err(_) => Err(Failure::review("The audio probe failed.")),
    }
}

#[cfg(test)]
mod tests {
    use super::names;

    #[test]
    fn a_tag_names_the_song_or_another() {
        let same = |tag: &str, title: &str| names(tag, title) || names(title, tag);
        assert!(same("01 - Night Bus", "Night Bus"));
        assert!(same("Night Bus (2011 Remaster)", "Night Bus"));
        assert!(same("Night Bus", "Night Bus (feat. Guest)"));
        assert!(!same("Day Train", "Night Bus"));
        assert!(!same("Variation 2", "Variation 1"));
    }
}
