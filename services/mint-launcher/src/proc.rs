use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};

use crate::report::Reporter;

/// Runs a command, streaming its output to the reporter and optionally a log file.
pub fn run_logged(cmd: &mut Command, reporter: &Reporter, log: Option<&Path>) -> Result<()> {
    let status = run_watched(cmd, reporter, log, || ())?;
    if !status.success() {
        bail!("{} failed ({status})", cmd.get_program().to_string_lossy());
    }
    Ok(())
}

/// [`run_logged`] for a caller that wants to know how it ended.
/// `ended` runs before waiting for the rest of the output, which processes left behind can hold open.
pub fn run_watched(
    cmd: &mut Command,
    reporter: &Reporter,
    log: Option<&Path>,
    ended: impl FnOnce(),
) -> Result<ExitStatus> {
    let program = cmd.get_program().to_string_lossy().to_string();
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("cannot run {program}"))?;
    let file = match log {
        Some(path) => Some(Arc::new(Mutex::new(
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .with_context(|| format!("cannot open {}", path.display()))?,
        ))),
        None => None,
    };
    let mut threads = Vec::new();
    let out: Box<dyn Read + Send> = Box::new(child.stdout.take().unwrap());
    let err: Box<dyn Read + Send> = Box::new(child.stderr.take().unwrap());
    for stream in [out, err] {
        let reporter = reporter.clone();
        let file = file.clone();
        threads.push(std::thread::spawn(move || {
            for line in BufReader::new(stream).lines().map_while(Result::ok) {
                if let Some(file) = &file {
                    let _ = writeln!(file.lock().unwrap(), "{line}");
                }
                reporter.line(format!("    {line}"));
            }
        }));
    }
    let status = child.wait()?;
    ended();
    for thread in threads {
        let _ = thread.join();
    }
    Ok(status)
}

/// Runs a command and returns trimmed stdout; stderr is included in the error.
pub fn capture(cmd: &mut Command) -> Result<String> {
    let program = cmd.get_program().to_string_lossy().to_string();
    let output = cmd
        .stdin(Stdio::null())
        .output()
        .with_context(|| format!("cannot run {program}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let detail = if stderr.trim().is_empty() {
            stdout
        } else {
            stderr
        };
        bail!("{program} failed: {}", detail.trim());
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

fn children() -> &'static Mutex<Vec<Child>> {
    static CHILDREN: OnceLock<Mutex<Vec<Child>>> = OnceLock::new();
    CHILDREN.get_or_init(|| {
        std::thread::spawn(|| loop {
            std::thread::sleep(Duration::from_millis(500));
            reap();
        });
        Mutex::new(Vec::new())
    })
}

/// Collects exit statuses of detached services started by this process.
pub fn reap() {
    let mut list = children().lock().unwrap();
    list.retain_mut(|child| !matches!(child.try_wait(), Ok(Some(_)) | Err(_)));
}

/// Starts a long-running service in its own session, logging to `log`.
pub fn spawn_service(cmd: &mut Command, log: &Path, pid_file: &Path) -> Result<u32> {
    rotate_log(log);
    let out = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log)
        .with_context(|| format!("cannot open {}", log.display()))?;
    let err = out.try_clone()?;
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    cmd.stdin(Stdio::null()).stdout(out).stderr(err);
    let mut tries = 0;
    let child = loop {
        match cmd.spawn() {
            // Just unpacked, and something that was started at that moment still holds it open.
            Err(error) if error.kind() == std::io::ErrorKind::ExecutableFileBusy && tries < 20 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(50));
            }
            done => break done.with_context(|| format!("cannot start {}", cmd.get_program().to_string_lossy()))?,
        }
    };
    let pid = child.id();
    write_pid(pid_file, pid)?;
    children().lock().unwrap().push(child);
    Ok(pid)
}

const MAX_LOG: u64 = 20 * 1024 * 1024;

/// Before its service starts, a log that grew too long becomes the one older log that is kept.
fn rotate_log(log: &Path) {
    if std::fs::metadata(log).is_ok_and(|m| m.len() > MAX_LOG) {
        let _ = std::fs::rename(log, log.with_extension("log.1"));
    }
}

/// Keeps the logs of running services short too. They hold the file open to append, so a log is
/// copied aside and emptied rather than renamed.
pub fn trim_logs(dir: &Path) {
    trim_logs_over(dir, MAX_LOG);
}

fn trim_logs_over(dir: &Path, max: u64) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let log = entry.path();
        if log.extension().is_none_or(|ext| ext != "log")
            || !entry.metadata().is_ok_and(|m| m.is_file() && m.len() > max)
        {
            continue;
        }
        let older = log.with_extension("log.1");
        if std::fs::copy(&log, &older).is_err() {
            // Most likely a full disk: freeing it matters more than old log lines.
            let _ = std::fs::remove_file(&older);
        }
        let _ = std::fs::OpenOptions::new().write(true).truncate(true).open(&log);
    }
}

pub fn write_pid(pid_file: &Path, pid: u32) -> Result<()> {
    let start = start_time(pid).unwrap_or(0);
    let boot = boot_id().unwrap_or_else(|| "-".into());
    let exe = exe(pid)
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    crate::paths::write_private(
        pid_file,
        format!("{pid} {start} {boot} {exe}\n").as_bytes(),
        0o600,
    )?;
    Ok(())
}

/// What /proc says about a live process, for identity checks before adopting or signalling it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProcInfo {
    pub alive: bool,
    /// The kernel confirmed no such process exists (ESRCH); unreadable or ambiguous is not gone.
    pub gone: bool,
    pub mine: bool,
    pub start_ticks: Option<u64>,
    pub exe: Option<PathBuf>,
    pub cwd: Option<PathBuf>,
}

pub fn proc_info(pid: u32) -> ProcInfo {
    ProcInfo {
        alive: process_alive(pid),
        gone: process_gone(pid),
        mine: owned_by_me(pid),
        start_ticks: start_time(pid),
        exe: exe(pid),
        cwd: std::fs::read_link(format!("/proc/{pid}/cwd")).ok(),
    }
}

/// Returns the pid recorded in a pid file if that exact process is still alive.
pub fn read_live_pid(pid_file: &Path) -> Option<u32> {
    let text = std::fs::read_to_string(pid_file).ok()?;
    let pid: u32 = text.split_whitespace().next()?.parse().ok()?;
    pid_file_matches(&text, boot_id().as_deref(), &proc_info(pid)).then_some(pid)
}

/// The same for a program that may be a script: one that begins with `#!/usr/bin/env` becomes
/// another executable a moment after its start.
pub fn read_live_script(pid_file: &Path) -> Option<u32> {
    let text = std::fs::read_to_string(pid_file).ok()?;
    let pid: u32 = text.split_whitespace().next()?.parse().ok()?;
    same_process(&text, boot_id().as_deref(), &proc_info(pid)).then_some(pid)
}

/// A pid file (`pid start-ticks boot-id exe`) names our process only if it was written
/// in this boot (kernel boot id, immune to clock changes) and the start ticks since boot,
/// executable and owner all still match; anything ambiguous counts as not ours.
pub fn pid_file_matches(text: &str, boot_id: Option<&str>, info: &ProcInfo) -> bool {
    let recorded_exe = text.trim().splitn(4, ' ').nth(3).map(str::trim).filter(|e| !e.is_empty());
    same_process(text, boot_id, info) && recorded_exe.is_some_and(|e| info.exe.as_deref() == Some(Path::new(e)))
}

/// All of that but the executable.
fn same_process(text: &str, boot_id: Option<&str>, info: &ProcInfo) -> bool {
    let mut parts = text.trim().splitn(4, ' ');
    let _pid = parts.next();
    let recorded: u64 = parts.next().and_then(|v| v.parse().ok()).unwrap_or(0);
    let boot = parts.next().map(str::trim);
    boot_id.is_some_and(|id| boot == Some(id.trim()))
        && info.alive
        && info.mine
        && recorded != 0
        && info.start_ticks == Some(recorded)
}

/// Identifies the running postmaster for `data_dir`: same owner, working directory = the
/// cluster, a postgres executable, and the launcher's marker for this exact lock written
/// in this boot with the process's start ticks (wall-clock times are not trusted).
pub fn postmaster_matches(
    text: &str,
    data_dir: &Path,
    info: &ProcInfo,
    marker: Option<&str>,
    boot_id: Option<&str>,
) -> Option<u32> {
    let mut lines = text.lines();
    let pid: u32 = lines.next()?.trim().parse().ok()?;
    let raw = Path::new(lines.next()?.trim());
    let dir = std::fs::canonicalize(raw).unwrap_or_else(|_| raw.to_path_buf());
    let marker = parse_marker(marker?)?;
    let is_postgres = info
        .exe
        .as_ref()
        .and_then(|e| e.file_name())
        .is_some_and(|n| n.to_string_lossy().starts_with("postgres"));
    let ok = info.alive
        && info.mine
        && is_postgres
        && dir == data_dir
        && info.cwd.as_deref() == Some(data_dir)
        && boot_id.is_some_and(|id| id.trim() == marker.boot)
        && postmaster_identity(text) == Some((marker.pid, marker.started))
        && info.start_ticks == Some(marker.ticks);
    ok.then_some(pid)
}

struct Marker<'a> {
    boot: &'a str,
    pid: u32,
    started: u64,
    ticks: u64,
}

fn parse_marker(text: &str) -> Option<Marker<'_>> {
    let mut lines = text.lines();
    let boot = lines.next()?.trim();
    let mut ids = lines.next()?.split_whitespace();
    let marker = Marker {
        boot,
        pid: ids.next()?.parse().ok()?,
        started: ids.next()?.parse().ok()?,
        ticks: ids.next()?.parse().ok()?,
    };
    (!boot.is_empty()).then_some(marker)
}

/// Identity of a postmaster lock as recorded by the launcher: pid and start epoch
/// (lines 1 and 3 of `postmaster.pid`).
pub fn postmaster_identity(text: &str) -> Option<(u32, u64)> {
    let mut lines = text.lines();
    let pid = lines.next()?.trim().parse().ok()?;
    let started = lines.nth(1)?.trim().parse().ok()?;
    Some((pid, started))
}

/// The marker written after the launcher starts PostgreSQL: the kernel boot id plus the
/// lock identity. Unlike the wall-clock boot time, the boot id cannot be shifted by a
/// clock change, so a mismatch proves the lock is from an earlier boot.
pub fn postmaster_marker(boot_id: &str, lock: &str, ticks: u64) -> Option<String> {
    let (pid, started) = postmaster_identity(lock)?;
    Some(format!("{}\n{pid} {started} {ticks}\n", boot_id.trim()))
}

/// True only when `postmaster.pid`'s process provably no longer exists. A live pid,
/// even one that failed identity checks or predates a reboot by the clock, is never stale.
pub fn postmaster_is_stale(text: &str, info: &ProcInfo) -> bool {
    postmaster_identity(text).is_some() && info.gone
}

/// `kill(pid, 0)` failing with ESRCH is the only proof a pid is free; EPERM means it exists.
pub fn process_gone(pid: u32) -> bool {
    let Ok(pid) = i32::try_from(pid) else {
        return false;
    };
    if pid <= 0 {
        return false;
    }
    let result = unsafe { libc::kill(pid, 0) };
    result != 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}

/// The launcher identifies its services through Linux `/proc` (boot id, process start ticks,
/// executables), so it refuses to run, before creating or installing anything, where that is
/// unavailable.
pub fn linux_preflight() -> anyhow::Result<()> {
    linux_preflight_at(std::env::consts::OS, Path::new("/proc"), std::process::id())
}

pub fn linux_preflight_at(os: &str, proc_root: &Path, pid: u32) -> anyhow::Result<()> {
    let unsupported = |why: String| {
        anyhow::anyhow!(
            "the Mint launcher runs on Linux only: it tracks its services through /proc ({why}). \
             Use a Linux host or VM"
        )
    };
    if os != "linux" {
        return Err(unsupported(format!("this system is {os}")));
    }
    let own = std::fs::read_link(proc_root.join("self"))
        .ok()
        .is_some_and(|target| target == Path::new(&pid.to_string()));
    if !own {
        return Err(unsupported(format!(
            "{} is missing or belongs to another pid namespace",
            proc_root.display()
        )));
    }
    for file in ["self/stat", "sys/kernel/random/boot_id"] {
        let path = proc_root.join(file);
        if !std::fs::read_to_string(&path).is_ok_and(|text| !text.trim().is_empty()) {
            return Err(unsupported(format!("cannot read {}", path.display())));
        }
    }
    Ok(())
}

pub fn boot_id() -> Option<String> {
    std::fs::read_to_string("/proc/sys/kernel/random/boot_id")
        .ok()
        .map(|id| id.trim().to_string())
        .filter(|id| !id.is_empty())
}

fn exe(pid: u32) -> Option<PathBuf> {
    let path = std::fs::read_link(format!("/proc/{pid}/exe")).ok()?;
    let text = path.to_string_lossy();
    Some(match text.strip_suffix(" (deleted)") {
        Some(stripped) => PathBuf::from(stripped),
        None => path,
    })
}

fn owned_by_me(pid: u32) -> bool {
    let euid = unsafe { libc::geteuid() };
    std::fs::read_to_string(format!("/proc/{pid}/status"))
        .ok()
        .and_then(|status| {
            status
                .lines()
                .find_map(|l| l.strip_prefix("Uid:"))
                .and_then(|ids| ids.split_whitespace().nth(1)?.parse::<u32>().ok())
        })
        == Some(euid)
}

/// Process start time in clock ticks since boot (from /proc), used to detect pid reuse.
pub fn start_time(pid: u32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let rest = stat.rsplit_once(')')?.1;
    rest.split_whitespace().nth(19)?.parse().ok()
}

pub fn process_alive(pid: u32) -> bool {
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(stat) => stat
            .rsplit_once(')')
            .and_then(|(_, rest)| rest.split_whitespace().next())
            .map(|state| state != "Z" && state != "X")
            .unwrap_or(false),
        Err(_) => false,
    }
}

/// Seconds the process has been running.
pub fn uptime(pid: u32) -> Option<u64> {
    let start = start_time(pid)?;
    let ticks = unsafe { libc::sysconf(libc::_SC_CLK_TCK) }.max(1) as u64;
    let boot: f64 = std::fs::read_to_string("/proc/uptime")
        .ok()?
        .split_whitespace()
        .next()?
        .parse()
        .ok()?;
    Some((boot as u64).saturating_sub(start / ticks))
}

/// SIGTERM, wait up to `grace`, then SIGKILL the whole session.
pub fn terminate(pid: u32, grace: Duration) -> bool {
    let signal_group = |signal| unsafe {
        if libc::kill(-(pid as i32), signal) != 0 {
            libc::kill(pid as i32, signal);
        }
    };
    signal_group(libc::SIGTERM);
    let deadline = Instant::now() + grace;
    while Instant::now() < deadline {
        reap();
        if !process_alive(pid) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    signal_group(libc::SIGKILL);
    std::thread::sleep(Duration::from_millis(300));
    reap();
    !process_alive(pid)
}

pub fn which(name: &str) -> Option<PathBuf> {
    if name.contains('/') {
        let path = PathBuf::from(name);
        return is_executable(&path).then_some(path);
    }
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|candidate| is_executable(candidate))
}

pub fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

pub fn port_open(port: u16) -> bool {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    TcpStream::connect_timeout(&addr, Duration::from_millis(400)).is_ok()
}

/// Minimal HTTP/1.1 GET against a loopback port; returns the status code.
pub fn http_status(port: u16, path: &str, host: &str) -> Option<u16> {
    http_status_at(SocketAddr::from(([127, 0, 0, 1], port)), path, host)
}

pub fn http_status_at(addr: SocketAddr, path: &str, host: &str) -> Option<u16> {
    http_status_with(addr, path, host, "")
}

/// `headers` are whole lines, each with its `\r\n`.
pub fn http_status_with(addr: SocketAddr, path: &str, host: &str, headers: &str) -> Option<u16> {
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_millis(800)).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(3))).ok()?;
    stream
        .set_write_timeout(Some(Duration::from_secs(3)))
        .ok()?;
    write!(
        stream,
        "GET {path} HTTP/1.1\r\nHost: {host}\r\nUser-Agent: mint-launcher\r\n{headers}Connection: close\r\n\r\n"
    )
    .ok()?;
    let mut buffer = [0u8; 64];
    let read = stream.read(&mut buffer).ok()?;
    let head = std::str::from_utf8(&buffer[..read]).ok()?;
    head.strip_prefix("HTTP/1.")?.get(2..5)?.trim().parse().ok()
}

/// Sends `AUTH`/`PING` to Redis and expects PONG.
pub fn redis_ping(port: u16, password: &str) -> bool {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(500)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let mut request = String::new();
    if !password.is_empty() {
        request.push_str(&format!(
            "*2\r\n$4\r\nAUTH\r\n${}\r\n{}\r\n",
            password.len(),
            password
        ));
    }
    request.push_str("*1\r\n$4\r\nPING\r\n");
    if stream.write_all(request.as_bytes()).is_err() {
        return false;
    }
    let mut reply = Vec::new();
    let mut buffer = [0u8; 128];
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        match stream.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => {
                reply.extend_from_slice(&buffer[..n]);
                if String::from_utf8_lossy(&reply).contains("PONG") {
                    return true;
                }
                if String::from_utf8_lossy(&reply).contains("-ERR") {
                    return false;
                }
            }
            Err(_) => break,
        }
    }
    false
}

/// Last `max_lines` lines of a file (reads at most the final 256 KiB).
pub fn tail_file(path: &Path, max_lines: usize) -> Vec<String> {
    use std::io::{Seek, SeekFrom};
    let Ok(mut file) = std::fs::File::open(path) else {
        return Vec::new();
    };
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    let start = len.saturating_sub(256 * 1024);
    let _ = file.seek(SeekFrom::Start(start));
    let mut bytes = Vec::new();
    let _ = file.read_to_end(&mut bytes);
    let text = String::from_utf8_lossy(&bytes);
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    if start > 0 && !lines.is_empty() {
        lines.remove(0);
    }
    let skip = lines.len().saturating_sub(max_lines);
    lines.split_off(skip)
}

/// Exclusive lock on a file for the lifetime of the returned handle.
pub struct FileLock(std::fs::File);

impl Drop for FileLock {
    /// Closing alone isn't enough: a process being started right now still holds a copy.
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

pub fn try_lock(path: &Path) -> Result<Option<FileLock>> {
    use std::os::unix::fs::DirBuilderExt;
    use std::os::unix::io::AsRawFd;
    // Locks live in run/, which may not exist yet on a fresh home.
    if let Some(dir) = path.parent() {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
    }
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)?;
    let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    Ok((rc == 0).then(|| FileLock(file)))
}

pub fn lock(path: &Path, what: &str) -> Result<FileLock> {
    match try_lock(path)? {
        Some(lock) => Ok(lock),
        None => bail!("another mint operation ({what}) is in progress; try again shortly"),
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn preflight_requires_linux_and_our_own_proc() {
        let root =
            std::env::temp_dir().join(format!("mint launcher's proc {}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("42")).unwrap();
        std::fs::create_dir_all(root.join("sys/kernel/random")).unwrap();
        std::fs::write(root.join("42/stat"), "42 (mint) S").unwrap();
        std::fs::write(root.join("sys/kernel/random/boot_id"), "b00t\n").unwrap();
        let message = |r: anyhow::Result<()>| r.unwrap_err().to_string();
        assert!(message(linux_preflight_at("macos", &root, 42)).contains("Linux only"));
        assert!(message(linux_preflight_at("linux", &root, 42)).contains("another pid namespace"));
        std::os::unix::fs::symlink("42", root.join("self")).unwrap();
        linux_preflight_at("linux", &root, 42).unwrap();
        assert!(linux_preflight_at("linux", &root, 7).is_err());
        std::fs::write(root.join("sys/kernel/random/boot_id"), "").unwrap();
        assert!(message(linux_preflight_at("linux", &root, 42)).contains("boot_id"));
        std::fs::remove_dir_all(&root).unwrap();
    }

    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn a_running_services_log_is_emptied_while_it_keeps_writing() {
        let dir = std::env::temp_dir().join(format!("mint-logs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let read = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap_or_default();
        std::fs::write(dir.join("caddy.log"), "short").unwrap();
        std::fs::write(dir.join("notes.txt"), "not a log, and long").unwrap();
        let mut service = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("mintd.log"))
            .unwrap();
        for line in ["first line", "second line"] {
            write!(service, "{line}").unwrap();
            trim_logs_over(&dir, 8);
        }
        write!(service, "third").unwrap();
        trim_logs_over(&dir, 8);
        assert_eq!((read("mintd.log"), read("mintd.log.1")), ("third".into(), "second line".into()));
        assert_eq!((read("caddy.log"), read("notes.txt")), ("short".into(), "not a log, and long".into()));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn lock_creates_a_missing_private_run_dir() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/test-scratch")
            .join(format!("lock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let run = root.join("home/run");
        let held = lock(&run.join("ops.lock"), "test").unwrap();
        assert_eq!(
            std::fs::metadata(&run).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert!(try_lock(&run.join("ops.lock")).unwrap().is_none());
        drop(held);
        std::fs::remove_dir_all(&root).unwrap();
    }

    fn live(exe: &str) -> ProcInfo {
        ProcInfo {
            alive: true,
            gone: false,
            mine: true,
            start_ticks: Some(500),
            exe: Some(exe.into()),
            cwd: Some("/srv/m/data/postgres".into()),
        }
    }

    #[test]
    fn pid_files_need_matching_identity() {
        let info = live("/srv/m/releases/a/bin/mintd");
        let file = "42 500 boot-a /srv/m/releases/a/bin/mintd\n";
        assert!(pid_file_matches(file, Some("boot-a"), &info));
        assert!(
            !pid_file_matches(file, Some("boot-b"), &info),
            "earlier boot"
        );
        assert!(!pid_file_matches(file, None, &info), "boot unknown");
        let cases = [
            "42 501 boot-a /srv/m/releases/a/bin/mintd",
            "42 500 boot-a /usr/bin/sleep",
            "42 0 boot-a /srv/m/releases/a/bin/mintd",
            "42 500 /srv/m/releases/a/bin/mintd",
            "42 500",
        ];
        for case in cases {
            assert!(!pid_file_matches(case, Some("boot-a"), &info), "{case}");
        }
        let foreign = ProcInfo {
            mine: false,
            ..info.clone()
        };
        assert!(!pid_file_matches(file, Some("boot-a"), &foreign));
    }

    #[test]
    fn postmaster_needs_cluster_owner_and_boot_marker() {
        let data = Path::new("/srv/m/data/postgres");
        let file = "77\n/srv/m/data/postgres\n1001\n54429\n";
        let marker = postmaster_marker("boot-a", file, 500).unwrap();
        let m = Some(marker.as_str());
        let boot = Some("boot-a");
        let pg = live("/usr/lib/postgresql/18/bin/postgres");
        assert_eq!(postmaster_matches(file, data, &pg, m, boot), Some(77));
        assert_eq!(postmaster_matches(file, data, &pg, None, boot), None);
        assert_eq!(postmaster_matches(file, data, &pg, m, Some("boot-b")), None);
        let wrong = [
            live("/usr/bin/bash"),
            ProcInfo {
                cwd: Some("/var/lib/postgresql".into()),
                ..pg.clone()
            },
            ProcInfo {
                start_ticks: Some(501),
                ..pg.clone()
            },
            ProcInfo {
                mine: false,
                ..pg.clone()
            },
        ];
        for info in &wrong {
            assert_eq!(
                postmaster_matches(file, data, info, m, boot),
                None,
                "{info:?}"
            );
        }
        let restarted = "77\n/srv/m/data/postgres\n1999\n54429\n";
        assert_eq!(postmaster_matches(restarted, data, &pg, m, boot), None);
        assert_eq!(postmaster_matches("77\n", data, &pg, m, boot), None);
    }

    #[test]
    fn only_provably_dead_postmaster_locks_are_stale() {
        let file = "77\n/srv/m/data/postgres\n1001\n";
        let gone = ProcInfo {
            gone: true,
            ..Default::default()
        };
        assert!(postmaster_is_stale(file, &gone));
        // Alive but unverifiable (reused pid after a reboot, other owner, or /proc unreadable).
        assert!(!postmaster_is_stale(file, &live("/usr/bin/bash")));
        assert!(
            !postmaster_is_stale(file, &ProcInfo::default()),
            "status unknown"
        );
        assert!(!postmaster_is_stale("garbage", &gone));
    }

    #[test]
    fn process_gone_needs_esrch() {
        assert!(!process_gone(std::process::id()));
        assert!(!process_gone(1), "EPERM or alive is not gone");
        assert!(!process_gone(0));
        assert!(process_gone(i32::MAX as u32));
    }
}
