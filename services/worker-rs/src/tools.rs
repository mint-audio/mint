use crate::api::download_client;
use std::fs::{self, File};
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

const FFMPEG_ARCHIVE_MAX_BYTES: u64 = 200 << 20;

#[derive(Debug, Clone, Default)]
pub struct Tools {
    pub ffmpeg: Option<PathBuf>,
    pub ffprobe: Option<PathBuf>,
    pub ffmpeg_version: Option<String>,
    pub ffmpeg_note: Option<String>,
}

fn exe(name: &str) -> String {
    if cfg!(windows) { format!("{name}.exe") } else { name.to_string() }
}

pub fn bin_dir(data: &Path) -> PathBuf {
    data.join("bin")
}

pub fn which(name: &str) -> Option<PathBuf> {
    let file = exe(name);
    std::env::split_paths(&std::env::var_os("PATH")?).map(|dir| dir.join(&file)).find(|p| p.is_file())
}

fn run_output(path: &Path, args: &[&str]) -> Option<String> {
    let mut child = Command::new(path).args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = (&mut stdout).take(1 << 20).read_to_string(&mut text);
        text
    });
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success().then(|| reader.join().unwrap_or_default()),
            Ok(None) if std::time::Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

fn ffmpeg_info(ffmpeg: &Path) -> Option<String> {
    let banner = run_output(ffmpeg, &["-hide_banner", "-version"])?;
    let version = banner.lines().next()?.split_whitespace().nth(2)?.to_string();
    let protocols = run_output(ffmpeg, &["-hide_banner", "-protocols"])?;
    protocols.lines().any(|l| l.trim() == "fd").then_some(version)
}

fn download_to(url: &str, dest: &Path, limit: u64) -> Result<(), String> {
    let client = download_client()?;
    let response = client.get(url).send().map_err(|e| format!("download failed: {e}"))?;
    if !response.status().is_success() {
        return Err(format!("download failed: HTTP {}", response.status().as_u16()));
    }
    let mut out = File::create(dest).map_err(|e| format!("cannot write {}: {e}", dest.display()))?;
    let copied = std::io::copy(&mut response.take(limit + 1), &mut out).map_err(|e| format!("download interrupted: {e}"))?;
    if copied > limit {
        return Err("download is unexpectedly large".into());
    }
    out.flush().map_err(|e| e.to_string())
}

#[cfg(unix)]
fn make_executable(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o755));
}

#[cfg(not(unix))]
fn make_executable(_: &Path) {}

fn ffmpeg_target() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => Some("amd64"),
        ("linux", "aarch64") => Some("arm64"),
        _ => None,
    }
}

fn install_ffmpeg(data: &Path) -> Result<(), String> {
    let arch = ffmpeg_target().ok_or("no automatic ffmpeg download for this system")?;
    let dir = bin_dir(data);
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let archive = dir.join("ffmpeg.tar.xz.part");
    let tarball = dir.join("ffmpeg.tar.part");
    download_to(&format!("https://johnvansickle.com/ffmpeg/releases/ffmpeg-release-{arch}-static.tar.xz"), &archive, FFMPEG_ARCHIVE_MAX_BYTES)?;
    let unpacked = (|| -> Result<(), String> {
        let mut input = BufReader::new(File::open(&archive).map_err(|e| e.to_string())?);
        let mut output = File::create(&tarball).map_err(|e| e.to_string())?;
        lzma_rs::xz_decompress(&mut input, &mut output).map_err(|e| format!("could not unpack ffmpeg: {e}"))?;
        let mut tar = tar::Archive::new(File::open(&tarball).map_err(|e| e.to_string())?);
        for entry in tar.entries().map_err(|e| e.to_string())? {
            let mut entry = entry.map_err(|e| e.to_string())?;
            let name = entry.path().map_err(|e| e.to_string())?.file_name().and_then(|n| n.to_str()).map(str::to_string);
            if let Some(name @ ("ffmpeg" | "ffprobe")) = name.as_deref() {
                if entry.header().entry_type().is_file() {
                    let target = dir.join(name);
                    entry.unpack(&target).map_err(|e| e.to_string())?;
                    make_executable(&target);
                }
            }
        }
        Ok(())
    })();
    let _ = fs::remove_file(&archive);
    let _ = fs::remove_file(&tarball);
    unpacked
}

fn find_ffmpeg(data: &Path, download: bool) -> (Option<PathBuf>, Option<PathBuf>, Option<String>, Option<String>) {
    let dir = bin_dir(data);
    let candidates = [
        (dir.join(exe("ffmpeg")), dir.join(exe("ffprobe"))),
        (which("ffmpeg").unwrap_or_default(), which("ffprobe").unwrap_or_default()),
    ];
    let pick = || {
        candidates.iter().find_map(|(ffmpeg, ffprobe)| {
            if !ffmpeg.is_file() || !ffprobe.is_file() {
                return None;
            }
            ffmpeg_info(ffmpeg).map(|v| (ffmpeg.clone(), ffprobe.clone(), v))
        })
    };
    if let Some((ffmpeg, ffprobe, version)) = pick() {
        return (Some(ffmpeg), Some(ffprobe), Some(version), None);
    }
    let mut note = "ffmpeg/ffprobe not found on PATH".to_string();
    if download {
        match install_ffmpeg(data) {
            Ok(()) => {
                if let Some((ffmpeg, ffprobe, version)) = pick() {
                    return (Some(ffmpeg), Some(ffprobe), Some(version), None);
                }
                note = "the downloaded ffmpeg does not run here".into();
            }
            Err(error) => note = format!("{note}; automatic download failed: {error}"),
        }
    }
    (None, None, None, Some(note))
}

pub fn ensure(data: &Path) -> Tools {
    find(data, crate::analysis::SUPPORTED)
}

pub fn detect(data: &Path) -> Tools {
    find(data, false)
}

fn find(data: &Path, download: bool) -> Tools {
    let (ffmpeg, ffprobe, ffmpeg_version, ffmpeg_note) = find_ffmpeg(data, download);
    Tools { ffmpeg, ffprobe, ffmpeg_version, ffmpeg_note }
}

/// Whether this installation is from when the worker downloaded songs by itself. Takes the program it
/// used for that away, so this is true only once.
pub fn forget_downloader(data: &Path) -> bool {
    fs::remove_file(bin_dir(data).join(exe("yt-dlp"))).is_ok()
}

impl Tools {
    pub fn analysis_ready(&self) -> bool {
        crate::analysis::SUPPORTED && self.ffmpeg.is_some() && self.ffprobe.is_some()
    }

    pub fn analysis_reason(&self) -> Option<String> {
        if !crate::analysis::SUPPORTED {
            return Some(crate::analysis::UNSUPPORTED_REASON.to_string());
        }
        (!self.analysis_ready()).then(|| self.ffmpeg_note.clone().unwrap_or_else(|| "ffmpeg is unavailable".into()))
    }
}
