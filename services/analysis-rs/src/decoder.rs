//! Standalone, deliberately unintegrated Linux decoder.
//!
//! The caller owns an already-open, immutable regular file and trusted absolute
//! executable paths. Each child receives an independently reopened, seekable
//! descriptor as stdin; no media path or parent environment is passed. Linux
//! procfs must be mounted, and reopening the input descriptor must be permitted.
//! The protocol whitelist is not an OS sandbox: deploy with an unprivileged
//! user, resource limits and network/filesystem isolation. No cache protocol or
//! temporary scratch files are used. External references remain unsupported.
//! Unknown durations are rejected. Multi-stream selection, EBU filter,
//! resampling and channel layout follow the Node worker; bytes are interleaved
//! f32le at 16 kHz, without a downmix.
//!
//! The exact flags and filters have been exercised with FFmpeg 8.0.1 and the
//! 2023 static ffprobe N-66595-gc2b38619c0. Both tools must support the `fd`
//! protocol. The previously tested 2018 FFmpeg N-47683-g0e8eb07980 does not;
//! unsupported builds fail closed. No general version or format parity is claimed.
//!
//! The caller must not modify the opened file during analysis. Size and other
//! metadata are monitored, but unlike a capped pipe, a concurrently growing
//! input could be read beyond the initial byte limit before detection.
//!
//! Callbacks run synchronously and must return promptly; they must not block.
//! Chunks may split a sample/frame. A failed operation invalidates all previously
//! delivered chunks. The timeout covers probe and decode, but cannot preempt a
//! blocking callback or kernel regular-file read.
//! The caller must not ignore SIGCHLD or reap these children from another thread
//! or signal handler: exclusive child wait ownership keeps the PID reserved until
//! group termination. Descendants that leave the process group are not controlled.

use serde::Deserialize;
use std::fmt;
use std::fs::{File, Metadata};
use std::io::{self, Read};
use std::os::unix::fs::MetadataExt;
use std::os::unix::io::AsRawFd;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const SAMPLE_RATE: u64 = 16_000;
const CHUNK: usize = 64 * 1024;
const MAX_CHANNELS: u32 = 64;

// Linux close_range(CLOSE_RANGE_CLOEXEC), fcntl and kill. Fail closed on older
// kernels rather than accidentally leaking arbitrary inherited descriptors.
unsafe extern "C" {
    fn syscall(number: isize, ...) -> isize;
    fn fcntl(fd: i32, command: i32, ...) -> i32;
    fn kill(pid: i32, signal: i32) -> i32;
    fn waitid(idtype: i32, id: u32, info: *mut WaitInfo, options: i32) -> i32;
    fn poll(fds: *mut PollFd, count: u64, timeout_ms: i32) -> i32;
}

#[repr(C)]
struct PollFd {
    fd: i32,
    events: i16,
    revents: i16,
}

/// Wait for the next output rather than sleeping a fixed time: a full pipe holds under a
/// millisecond of PCM, so a blind sleep leaves the decoder idle for most of each tick.
fn wait_readable(open: [Option<i32>; 2]) {
    const POLLIN: i16 = 1;
    let mut fds = open.map(|fd| PollFd {
        // poll() ignores negative descriptors, and with none left simply waits out the tick.
        fd: fd.unwrap_or(-1),
        events: POLLIN,
        revents: 0,
    });
    unsafe { poll(fds.as_mut_ptr(), fds.len() as u64, 2) };
}

// Linux siginfo_t is 128 bytes; only si_signo is needed. A zeroed result
// remains zero when WNOHANG finds no exited child.
#[repr(C, align(8))]
struct WaitInfo([u8; 128]);

#[derive(Debug, Clone)]
pub struct Tools {
    pub ffprobe: PathBuf,
    pub ffmpeg: PathBuf,
}

#[derive(Debug, Clone)]
pub struct Limits {
    pub max_input_bytes: u64,
    pub max_pcm_bytes: u64,
    pub max_probe_bytes: usize,
    pub max_stderr_bytes: usize,
    pub max_duration: Duration,
    pub timeout: Duration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    InvalidLimits,
    InvalidInput,
    InputLimit,
    InputChanged,
    Duration,
    OutputLimit,
    DiagnosticLimit,
    Cancelled,
    Timeout,
    Spawn,
    Process,
    Io,
    Callback,
    InvalidOutput,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidLimits => "Invalid audio analysis limits",
            Self::InvalidInput => "Analysis requires a nonempty regular audio file",
            Self::InputLimit => "Audio input exceeds the byte limit",
            Self::InputChanged => "Audio input changed during analysis",
            Self::Duration => "Audio duration is unavailable or exceeds the limit",
            Self::OutputLimit => "Audio output exceeds the limit",
            Self::DiagnosticLimit => "Audio diagnostics exceed the limit",
            Self::Cancelled => "Audio analysis cancelled",
            Self::Timeout => "Audio analysis timed out",
            Self::Spawn => "Audio subprocess could not be started",
            Self::Process => "Audio subprocess failed",
            Self::Io => "Audio subprocess I/O failed",
            Self::Callback => "Audio consumer rejected data",
            Self::InvalidOutput => "Audio subprocess returned invalid output",
        })
    }
}

impl std::error::Error for Error {}

#[derive(Debug, Clone, Copy)]
pub struct Probe {
    pub duration_seconds: f64,
    pub channels: u32,
}

#[derive(Debug)]
pub struct Decoded {
    pub probe: Probe,
    pub pcm_bytes: u64,
    /// Raw bounded FFmpeg stderr for the Node-compatible EBU parser. Treat as
    /// private diagnostics: it is not sanitized for public display.
    pub ebur128_log: String,
}

#[derive(Deserialize)]
struct ProbeJson {
    format: Option<ProbeFormat>,
    streams: Option<Vec<ProbeStream>>,
}
#[derive(Deserialize)]
struct ProbeFormat {
    duration: Option<String>,
}
#[derive(Deserialize)]
struct ProbeStream {
    duration: Option<String>,
    channels: Option<u32>,
}

fn checked_metadata(file: &File, limits: &Limits) -> Result<Metadata, Error> {
    let m = file.metadata().map_err(|_| Error::InvalidInput)?;
    if !m.is_file() || m.len() == 0 {
        return Err(Error::InvalidInput);
    }
    if m.len() > limits.max_input_bytes {
        return Err(Error::InputLimit);
    }
    Ok(m)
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

fn validate(limits: &Limits) -> Result<(), Error> {
    if limits.max_input_bytes == 0
        || limits.max_pcm_bytes == 0
        || limits.max_probe_bytes == 0
        || limits.max_stderr_bytes == 0
        || limits.max_duration.is_zero()
        || limits.timeout.is_zero()
        || Instant::now().checked_add(limits.timeout).is_none()
    {
        return Err(Error::InvalidLimits);
    }
    Ok(())
}

struct Guard {
    child: Option<Child>,
    #[cfg(test)]
    signals: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

impl Guard {
    fn new(child: Child) -> Self {
        Self {
            child: Some(child),
            #[cfg(test)]
            signals: std::sync::Arc::default(),
        }
    }

    fn exited(&mut self) -> io::Result<bool> {
        let Some(child) = self.child.as_ref() else {
            return Err(io::Error::from_raw_os_error(10)); // ECHILD
        };
        loop {
            let mut info = WaitInfo([0; 128]);
            // P_PID, WEXITED | WNOHANG | WNOWAIT: observe without reaping.
            let result = unsafe { waitid(1, child.id(), &mut info, 4 | 1 | 0x01000000) };
            if result == 0 {
                return Ok(info.0[..4] != [0; 4]);
            }
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            if error.raw_os_error() == Some(10) {
                // Already reaped elsewhere: never signal a possibly recycled PID.
                self.child = None;
            }
            return Err(error);
        }
    }

    fn terminate_and_reap(&mut self) -> io::Result<Option<ExitStatus>> {
        if self.child.is_none() {
            return Ok(None);
        }
        let exited = self.exited()?;
        // Take ownership before signalling so no return path or Drop can signal
        // this process group twice, including after wait() reaps its leader.
        let mut child = self.child.take().expect("checked above");
        #[cfg(test)]
        self.signals.fetch_add(1, Ordering::Relaxed);
        let result = unsafe { kill(-(child.id() as i32), 9) };
        if result < 0 && !exited {
            // The child might have left its original group.
            if let Err(error) = child.kill() {
                // Do not block forever if neither signal could be delivered.
                let _ = child.try_wait();
                return Err(error);
            }
        }
        child.wait().map(Some)
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.terminate_and_reap();
    }
}

fn nonblocking(fd: i32) -> Result<(), Error> {
    // F_GETFL / F_SETFL / O_NONBLOCK are Linux constants.
    let flags = unsafe { fcntl(fd, 3) };
    if flags < 0 || unsafe { fcntl(fd, 4, flags | 0o4000) } < 0 {
        return Err(Error::Io);
    }
    Ok(())
}

fn interrupted(cancel: &AtomicBool, deadline: Instant) -> Result<(), Error> {
    if cancel.load(Ordering::Acquire) {
        Err(Error::Cancelled)
    } else if Instant::now() >= deadline {
        Err(Error::Timeout)
    } else {
        Ok(())
    }
}

struct Run<'a> {
    file: &'a File,
    original: &'a Metadata,
    limits: &'a Limits,
    cancel: &'a AtomicBool,
    deadline: Instant,
}

impl Run<'_> {
    fn process(
        &self,
        executable: &PathBuf,
        args: &[&str],
        stdout_limit: u64,
        mut output: impl FnMut(&[u8]) -> Result<(), Error>,
    ) -> Result<(u64, Vec<u8>), Error> {
        interrupted(self.cancel, self.deadline)?;
        if !executable.is_absolute() {
            return Err(Error::Spawn);
        }
        let input = File::open(format!("/proc/self/fd/{}", self.file.as_raw_fd()))
            .map_err(|_| Error::Io)?;
        let metadata = input.metadata().map_err(|_| Error::Io)?;
        if !same_file(self.original, &metadata) {
            return Err(Error::InputChanged);
        }
        let mut command = Command::new(executable);
        command
            .args(args)
            .env_clear()
            .current_dir("/")
            .stdin(Stdio::from(input))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0);
        unsafe {
            command.pre_exec(|| {
                if syscall(436, 3_u32, u32::MAX, 4_u32) < 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child = Guard::new(command.spawn().map_err(|_| Error::Spawn)?);
        drop(command);
        let process = child.child.as_mut().ok_or(Error::Io)?;
        let mut stdout = process.stdout.take().ok_or(Error::Io)?;
        let mut stderr = process.stderr.take().ok_or(Error::Io)?;
        nonblocking(stdout.as_raw_fd())?;
        nonblocking(stderr.as_raw_fd())?;
        let mut stdout_open = true;
        let mut stderr_open = true;
        let mut status = None;
        let mut out_bytes = 0_u64;
        let mut log = Vec::new();
        let mut buffer = [0_u8; CHUNK];
        loop {
            interrupted(self.cancel, self.deadline)?;
            let metadata = self.file.metadata().map_err(|_| Error::Io)?;
            if !same_file(self.original, &metadata) {
                return Err(Error::InputChanged);
            }
            let mut progress = false;
            if stdout_open {
                progress |= drain_stdout(
                    &mut stdout,
                    &mut buffer,
                    &mut stdout_open,
                    &mut out_bytes,
                    stdout_limit,
                    &mut output,
                )?;
            }
            if stderr_open {
                progress |= drain_stderr(
                    &mut stderr,
                    &mut buffer,
                    &mut stderr_open,
                    &mut log,
                    self.limits.max_stderr_bytes,
                )?;
            }
            if status.is_none() && child.exited().map_err(|_| Error::Io)? {
                status = child.terminate_and_reap().map_err(|_| Error::Io)?;
            }
            if let Some(exit) = status {
                if !stdout_open && !stderr_open {
                    return if exit.success() {
                        Ok((out_bytes, log))
                    } else {
                        Err(Error::Process)
                    };
                }
            }
            if !progress {
                wait_readable([
                    stdout_open.then(|| stdout.as_raw_fd()),
                    stderr_open.then(|| stderr.as_raw_fd()),
                ]);
            }
        }
    }
}

fn drain_stdout(
    stdout: &mut impl Read,
    buffer: &mut [u8],
    open: &mut bool,
    total: &mut u64,
    limit: u64,
    output: &mut impl FnMut(&[u8]) -> Result<(), Error>,
) -> Result<bool, Error> {
    match stdout.read(buffer) {
        Ok(0) => {
            *open = false;
            Ok(true)
        }
        Ok(n) => {
            *total = total.checked_add(n as u64).ok_or(Error::OutputLimit)?;
            if *total > limit {
                return Err(Error::OutputLimit);
            }
            output(&buffer[..n])?;
            Ok(true)
        }
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
            ) =>
        {
            Ok(false)
        }
        Err(_) => Err(Error::Io),
    }
}

fn drain_stderr(
    stderr: &mut impl Read,
    buffer: &mut [u8],
    open: &mut bool,
    log: &mut Vec<u8>,
    limit: usize,
) -> Result<bool, Error> {
    match stderr.read(buffer) {
        Ok(0) => {
            *open = false;
            Ok(true)
        }
        Ok(n) => {
            if n > limit.saturating_sub(log.len()) {
                return Err(Error::DiagnosticLimit);
            }
            log.extend_from_slice(&buffer[..n]);
            Ok(true)
        }
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
            ) =>
        {
            Ok(false)
        }
        Err(_) => Err(Error::Io),
    }
}

/// Decode the whole first audio stream of a seekable file and return how many seconds really
/// came out. Any decoding error fails. Much cheaper than [`decode`], which also measures
/// loudness, and long songs are decoded in up to four parts at once.
pub fn verify(
    file: &File,
    duration_seconds: f64,
    tools: &Tools,
    limits: &Limits,
    cancel: &AtomicBool,
) -> Result<f64, Error> {
    const RATE: f64 = 48_000.0;
    const PART: f64 = 45.0;
    validate(limits)?;
    if !duration_seconds.is_finite()
        || duration_seconds <= 0.0
        || duration_seconds > limits.max_duration.as_secs_f64()
    {
        return Err(Error::Duration);
    }
    let deadline = Instant::now()
        .checked_add(limits.timeout)
        .ok_or(Error::InvalidLimits)?;
    let original = checked_metadata(file, limits)?;
    let run = Run {
        file,
        original: &original,
        limits,
        cancel,
        deadline,
    };
    let limit = ((limits.max_duration.as_secs_f64() * RATE) as u64)
        .saturating_mul(2)
        .min(limits.max_pcm_bytes);
    let parts = (duration_seconds / PART).clamp(1.0, 4.0) as u32;
    let length = format!("{:.3}", duration_seconds / f64::from(parts));
    let decode = |part: u32| {
        let start = format!("{:.3}", duration_seconds / f64::from(parts) * f64::from(part));
        let mut args = vec![
            "-nostdin", "-xerror", "-v", "error", "-threads", "1", "-max_alloc", "67108864",
            "-protocol_whitelist", "fd,pipe", "-fd", "0",
        ];
        if part > 0 {
            args.extend(["-ss", &start]);
        }
        // The last part runs to wherever the file really ends.
        if part + 1 < parts {
            args.extend(["-t", &length]);
        }
        args.extend([
            "-i", "fd:", "-map", "0:a:0", "-ac", "1", "-ar", "48000", "-f", "s16le", "pipe:1",
        ]);
        let (bytes, _) = run.process(&tools.ffmpeg, &args, limit, |_| Ok(()))?;
        if bytes == 0 || bytes % 2 != 0 {
            return Err(Error::InvalidOutput);
        }
        Ok((bytes / 2) as f64 / RATE)
    };
    std::thread::scope(|scope| {
        let others: Vec<_> = (1..parts)
            .map(|part| {
                let decode = &decode;
                scope.spawn(move || decode(part))
            })
            .collect();
        let mut seconds = decode(0);
        for other in others {
            let part = other.join().map_err(|_| Error::Process).and_then(|part| part);
            seconds = seconds.and_then(|seconds| Ok(seconds + part?));
        }
        seconds
    })
}

/// Probe and decode the first audio stream, delivering bounded interleaved PCM.
/// The caller must discard delivered PCM unless this returns `Ok`.
pub fn decode(
    file: &File,
    tools: &Tools,
    limits: &Limits,
    cancel: &AtomicBool,
    mut on_pcm: impl FnMut(&[u8]) -> Result<(), ()>,
) -> Result<Decoded, Error> {
    decode_with_probe(file, tools, limits, cancel, |_, bytes| on_pcm(bytes))
}

/// Like [`decode`], but supplies the validated probe with every PCM chunk so
/// consumers can initialize their streaming state on the first callback.
/// The probe and all PCM are tentative until this returns `Ok`; discard any
/// derived state on error. Chunks may split a sample or frame.
pub fn decode_with_probe(
    file: &File,
    tools: &Tools,
    limits: &Limits,
    cancel: &AtomicBool,
    mut on_pcm: impl FnMut(Probe, &[u8]) -> Result<(), ()>,
) -> Result<Decoded, Error> {
    validate(limits)?;
    let deadline = Instant::now()
        .checked_add(limits.timeout)
        .ok_or(Error::InvalidLimits)?;
    interrupted(cancel, deadline)?;
    let original = checked_metadata(file, limits)?;
    let run = Run {
        file,
        original: &original,
        limits,
        cancel,
        deadline,
    };
    let mut json = Vec::new();
    run.process(
        &tools.ffprobe,
        &[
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
            "format=duration:stream=duration,channels",
            "-of",
            "json",
            "fd:",
        ],
        limits.max_probe_bytes as u64,
        |bytes| {
            json.extend_from_slice(bytes);
            Ok(())
        },
    )?;
    let parsed: ProbeJson = serde_json::from_slice(&json).map_err(|_| Error::InvalidOutput)?;
    let stream = parsed
        .streams
        .as_ref()
        .and_then(|s| s.first())
        .ok_or(Error::InvalidOutput)?;
    let duration = parsed
        .format
        .as_ref()
        .and_then(|f| f.duration.as_ref())
        .or(stream.duration.as_ref())
        .and_then(|s| s.parse::<f64>().ok())
        .ok_or(Error::Duration)?;
    if !duration.is_finite() || duration <= 0.0 || duration > limits.max_duration.as_secs_f64() {
        return Err(Error::Duration);
    }
    let channels = stream
        .channels
        .filter(|n| *n > 0 && *n <= MAX_CHANNELS)
        .ok_or(Error::InvalidOutput)?;
    let probe = Probe {
        duration_seconds: duration,
        channels,
    };
    let max_frames = (limits.max_duration.as_secs_f64() * SAMPLE_RATE as f64).floor();
    if !max_frames.is_finite() || max_frames > u64::MAX as f64 {
        return Err(Error::InvalidLimits);
    }
    let duration_bytes = (max_frames as u64)
        .checked_mul(channels as u64)
        .and_then(|n| n.checked_mul(4))
        .ok_or(Error::InvalidLimits)?;
    let limit = limits.max_pcm_bytes.min(duration_bytes);
    let (pcm_bytes, log) = run.process(&tools.ffmpeg, &[
        "-nostdin", "-xerror", "-hide_banner", "-nostats", "-loglevel", "info", "-threads", "1",
        "-filter_threads", "1", "-filter_complex_threads", "1", "-max_alloc", "67108864",
        "-protocol_whitelist", "fd,pipe", "-fd", "0", "-i", "fd:",
        "-filter_complex", "[0:a:0]asplit=2[a][b];[a]ebur128=peak=true:framelog=verbose[l];[b]aresample=16000,aformat=sample_fmts=flt[p]",
        "-map", "[l]", "-f", "null", "-", "-map", "[p]", "-f", "f32le", "pipe:1",
    ], limit, |bytes| on_pcm(probe, bytes).map_err(|_| Error::Callback))?;
    if pcm_bytes == 0 || pcm_bytes % (u64::from(channels) * 4) != 0 {
        return Err(Error::InvalidOutput);
    }
    let ebur128_log = String::from_utf8_lossy(&log).into_owned();
    let summary = ebur128_log.rsplit_once("Summary:").map(|(_, s)| s);
    if !summary.is_some_and(|s| s.contains("Integrated loudness:") && s.contains("True peak:")) {
        return Err(Error::InvalidOutput);
    }
    let after = checked_metadata(file, limits)?;
    if !same_file(&original, &after) {
        return Err(Error::InputChanged);
    }
    interrupted(cancel, deadline)?;
    Ok(Decoded {
        probe,
        pcm_bytes,
        ebur128_log,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::thread;

    #[test]
    fn verification_hears_every_part_and_notices_damage() {
        let tools = Tools {
            ffprobe: "/usr/bin/ffprobe".into(),
            ffmpeg: "/usr/bin/ffmpeg".into(),
        };
        if !tools.ffmpeg.is_file() {
            return;
        }
        let path = std::env::temp_dir().join(format!("mint-verify-{}.ogg", std::process::id()));
        let made = Command::new(&tools.ffmpeg)
            .args(["-y", "-v", "error", "-f", "lavfi", "-i", "sine=f=300:d=200", "-c:a", "libopus"])
            .arg(&path)
            .status()
            .unwrap();
        assert!(made.success());
        let limits = Limits {
            max_input_bytes: 1 << 26,
            max_pcm_bytes: 1 << 30,
            max_probe_bytes: 1 << 16,
            max_stderr_bytes: 1 << 16,
            max_duration: Duration::from_secs(600),
            timeout: Duration::from_secs(30),
        };
        let cancel = AtomicBool::new(false);
        let check = |path: &Path| {
            verify(&File::open(path).unwrap(), 200.0, &tools, &limits, &cancel)
        };
        let heard = check(&path).unwrap();
        assert!((heard - 200.0).abs() < 0.1, "{heard}");
        // Half the file missing, then nonsense in the middle of it.
        let whole = std::fs::read(&path).unwrap();
        std::fs::write(&path, &whole[..whole.len() / 2]).unwrap();
        assert!(check(&path).map_or(true, |heard| heard < 150.0));
        let mut damaged = whole;
        let middle = damaged.len() / 2;
        damaged[middle..middle + 60_000].fill(0x55);
        std::fs::write(&path, &damaged).unwrap();
        assert!(check(&path).map_or(true, |heard| heard < 195.0));
        std::fs::remove_file(&path).unwrap();
    }

    fn child(command: &str) -> Guard {
        Guard::new(
            Command::new("/bin/sh")
                .args(["-c", command])
                .process_group(0)
                .spawn()
                .unwrap(),
        )
    }

    #[test]
    fn group_is_signalled_once_before_reap_and_never_after() {
        for code in [0, 7] {
            let mut guard = child(&format!("exit {code}"));
            let pid = guard.child.as_ref().unwrap().id();
            let signals = guard.signals.clone();
            let deadline = Instant::now() + Duration::from_secs(2);
            while !guard.exited().unwrap() {
                assert!(Instant::now() < deadline);
                thread::sleep(Duration::from_millis(2));
            }
            assert!(Path::new(&format!("/proc/{pid}")).exists());
            assert_eq!(
                guard.terminate_and_reap().unwrap().unwrap().code(),
                Some(code)
            );
            assert!(!Path::new(&format!("/proc/{pid}")).exists());
            assert!(guard.terminate_and_reap().unwrap().is_none());
            drop(guard);
            assert_eq!(signals.load(Ordering::Relaxed), 1);
        }

        let guard = child("exec /bin/sleep 30");
        let pid = guard.child.as_ref().unwrap().id();
        let signals = guard.signals.clone();
        drop(guard); // Same cleanup path used on timeout, cancellation and errors.
        assert!(!Path::new(&format!("/proc/{pid}")).exists());
        assert_eq!(signals.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn externally_reaped_child_is_never_signalled() {
        let mut guard = child("exit 0");
        let signals = guard.signals.clone();
        guard.child.as_mut().unwrap().wait().unwrap();
        assert_eq!(
            guard.terminate_and_reap().unwrap_err().raw_os_error(),
            Some(10)
        );
        drop(guard);
        assert_eq!(signals.load(Ordering::Relaxed), 0);
    }
}
