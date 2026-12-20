#[path = "../src/decoder.rs"]
mod decoder;

use decoder::{decode, decode_with_probe, Error, Limits, Probe, Tools};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::net::TcpListener;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

struct TestDir(PathBuf);
impl TestDir {
    fn new() -> Self {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join(format!("decoder-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn file(&self, name: &str, data: &[u8]) -> File {
        let path = self.0.join(name);
        fs::write(&path, data).unwrap();
        File::open(path).unwrap()
    }
    fn script(&self, name: &str, body: &str) -> PathBuf {
        let path = self.0.join(name);
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        path
    }
}
impl Drop for TestDir {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn tools() -> Option<Tools> {
    let (Some(ffmpeg), Some(ffprobe)) = (
        std::env::var_os("MINT_TEST_FFMPEG"),
        std::env::var_os("MINT_TEST_FFPROBE"),
    ) else {
        eprintln!("Skipping: MINT_TEST_FFMPEG and MINT_TEST_FFPROBE are required");
        return None;
    };
    let ffmpeg = PathBuf::from(ffmpeg);
    let ffprobe = PathBuf::from(ffprobe);
    if !ffmpeg.is_file() || !ffprobe.is_file() {
        eprintln!("Skipping: explicit test FFmpeg/ffprobe paths are absent");
        return None;
    }
    Some(Tools { ffmpeg, ffprobe })
}

fn limits() -> Limits {
    Limits {
        max_input_bytes: 2_000_000,
        max_pcm_bytes: 2_000_000,
        max_probe_bytes: 32_000,
        max_stderr_bytes: 100_000,
        max_duration: Duration::from_secs(3),
        timeout: Duration::from_secs(10),
    }
}

fn wav() -> Vec<u8> {
    let rate = 44_100_u32;
    let samples = rate;
    let bytes = samples * 4;
    let mut out = Vec::new();
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + bytes).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16_u32.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&2_u16.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * 4).to_le_bytes());
    out.extend_from_slice(&4_u16.to_le_bytes());
    out.extend_from_slice(&16_u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&bytes.to_le_bytes());
    for i in 0..samples {
        let sample =
            ((i as f64 * 440.0 * std::f64::consts::TAU / f64::from(rate)).sin() * 12_000.0) as i16;
        out.extend_from_slice(&sample.to_le_bytes());
        out.extend_from_slice(&(-sample / 2).to_le_bytes());
    }
    out
}

fn six_second_wav() -> Vec<u8> {
    let rate = 16_000_u32;
    let frames = 6 * rate;
    let bytes = frames * 2;
    let mut out = Vec::with_capacity(bytes as usize + 44);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + bytes).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16_u32.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * 2).to_le_bytes());
    out.extend_from_slice(&2_u16.to_le_bytes());
    out.extend_from_slice(&16_u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&bytes.to_le_bytes());
    for i in 0..frames {
        let value =
            ((i as f64 * 440.0 * std::f64::consts::TAU / f64::from(rate)).sin() * 12_000.0) as i16;
        out.extend_from_slice(&value.to_le_bytes());
    }
    out
}

fn reference(ffmpeg: &Path, file: &File) -> Vec<u8> {
    let input = File::open(format!("/proc/self/fd/{}", file.as_raw_fd())).unwrap();
    let output = Command::new(ffmpeg)
        .env_clear()
        .args([
            "-nostdin",
            "-v",
            "error",
            "-threads",
            "1",
            "-protocol_whitelist",
            "fd,pipe",
            "-fd",
            "0",
            "-i",
            "fd:",
            "-map",
            "0:a:0",
            "-af",
            "aresample=16000,aformat=sample_fmts=flt",
            "-f",
            "f32le",
            "pipe:1",
        ])
        .stdin(Stdio::from(input))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
        .wait_with_output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

#[test]
fn real_pcm_probe_and_limits() {
    let Some(tools) = tools() else { return };
    let dir = TestDir::new();
    let data = wav();
    let file = dir.file("stereo.wav", &data);
    let mut pcm = Vec::new();
    let result = decode(&file, &tools, &limits(), &AtomicBool::new(false), |chunk| {
        pcm.extend_from_slice(chunk);
        Ok(())
    })
    .unwrap();
    assert_eq!(result.probe.channels, 2);
    assert!((result.probe.duration_seconds - 1.0).abs() < 0.001);
    assert_eq!(result.pcm_bytes, 16_000 * 2 * 4);
    assert!(result.ebur128_log.contains("Summary:"));
    assert!(result.ebur128_log.contains("True peak:"));
    assert_eq!(pcm, reference(&tools.ffmpeg, &file));

    let mut limited = limits();
    limited.max_input_bytes = 100;
    assert_eq!(
        decode(&file, &tools, &limited, &AtomicBool::new(false), |_| Ok(())).unwrap_err(),
        Error::InputLimit
    );
    limited = limits();
    limited.max_duration = Duration::from_millis(900);
    assert_eq!(
        decode(&file, &tools, &limited, &AtomicBool::new(false), |_| Ok(())).unwrap_err(),
        Error::Duration
    );
    limited = limits();
    limited.max_pcm_bytes = 256;
    assert_eq!(
        decode(&file, &tools, &limited, &AtomicBool::new(false), |_| Ok(())).unwrap_err(),
        Error::OutputLimit
    );
    limited = limits();
    limited.max_probe_bytes = 8;
    assert_eq!(
        decode(&file, &tools, &limited, &AtomicBool::new(false), |_| Ok(())).unwrap_err(),
        Error::OutputLimit
    );
    limited = limits();
    limited.max_stderr_bytes = 8;
    assert_eq!(
        decode(&file, &tools, &limited, &AtomicBool::new(false), |_| Ok(())).unwrap_err(),
        Error::DiagnosticLimit
    );
    assert_eq!(
        decode(&file, &tools, &limits(), &AtomicBool::new(false), |_| Err(
            ()
        ))
        .unwrap_err(),
        Error::Callback
    );
    let bad = dir.file("bad", b"not audio");
    assert!(decode(&bad, &tools, &limits(), &AtomicBool::new(false), |_| Ok(())).is_err());
}

#[test]
fn probe_is_available_for_streaming_and_callback_failures() {
    let Some(tools) = tools() else { return };
    let dir = TestDir::new();
    let data = wav();
    let file = dir.file("stereo.wav", &data);
    let mut streaming: Option<(Probe, Vec<u8>)> = None;
    let decoded = decode_with_probe(
        &file,
        &tools,
        &limits(),
        &AtomicBool::new(false),
        |probe, chunk| {
            assert!(!chunk.is_empty());
            assert_eq!(probe.channels, 2);
            assert!((probe.duration_seconds - 1.0).abs() < 0.001);
            let state = streaming.get_or_insert_with(|| (probe, Vec::new()));
            assert_eq!(probe.channels, state.0.channels);
            assert_eq!(probe.duration_seconds, state.0.duration_seconds);
            state.1.extend_from_slice(chunk);
            Ok(())
        },
    )
    .unwrap();
    let (first_probe, pcm) = streaming.expect("first PCM callback");
    assert_eq!(first_probe.channels, decoded.probe.channels);
    assert_eq!(first_probe.duration_seconds, decoded.probe.duration_seconds);
    assert_eq!(pcm.len() as u64, decoded.pcm_bytes);
    assert_eq!(pcm, reference(&tools.ffmpeg, &file));

    let mut legacy_pcm = Vec::new();
    decode(&file, &tools, &limits(), &AtomicBool::new(false), |chunk| {
        legacy_pcm.extend_from_slice(chunk);
        Ok(())
    })
    .unwrap();
    assert_eq!(pcm, legacy_pcm);

    let mut callbacks = 0;
    let result = decode_with_probe(
        &file,
        &tools,
        &limits(),
        &AtomicBool::new(false),
        |probe, _| {
            assert_eq!(probe.channels, 2);
            assert!((probe.duration_seconds - 1.0).abs() < 0.001);
            callbacks += 1;
            Err(())
        },
    );
    assert_eq!(result.unwrap_err(), Error::Callback);
    assert_eq!(callbacks, 1);

    let cancel = AtomicBool::new(false);
    let mut callbacks = 0;
    let result = decode_with_probe(&file, &tools, &limits(), &cancel, |probe, _| {
        assert_eq!(probe.channels, 2);
        assert!((probe.duration_seconds - 1.0).abs() < 0.001);
        callbacks += 1;
        cancel.store(true, Ordering::Release);
        Ok(())
    });
    assert_eq!(result.unwrap_err(), Error::Cancelled);
    assert_eq!(callbacks, 1);
}

#[test]
fn six_second_anonymous_file_is_seekable_without_changing_caller_offset() {
    let Some(mut tools) = tools() else { return };
    let dir = TestDir::new();
    let mut file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .mode(0o600)
        .custom_flags(0o20200000) // Linux O_TMPFILE
        .open(&dir.0)
        .unwrap();
    file.write_all(&six_second_wav()).unwrap();
    file.seek(SeekFrom::Start(123)).unwrap();
    let reopened = File::open(format!("/proc/self/fd/{}", file.as_raw_fd())).unwrap();
    assert_eq!(
        (
            file.metadata().unwrap().dev(),
            file.metadata().unwrap().ino()
        ),
        (
            reopened.metadata().unwrap().dev(),
            reopened.metadata().unwrap().ino()
        )
    );
    drop(reopened);
    let ffmpeg = tools.ffmpeg.clone();
    let pid_path = dir.0.join("ffmpeg-pid");
    tools.ffmpeg = dir.script(
        "ffmpeg-observer",
        &format!(
            "printf '%s' $$ > '{}'\nexec '{}' \"$@\"",
            pid_path.display(),
            ffmpeg.display()
        ),
    );
    let mut bounded = limits();
    bounded.max_duration = Duration::from_secs(7);
    let mut pcm = Vec::new();
    let mut inspected = false;
    let decoded = decode_with_probe(
        &file,
        &tools,
        &bounded,
        &AtomicBool::new(false),
        |probe, chunk| {
            assert_eq!(probe.channels, 1);
            assert!((probe.duration_seconds - 6.0).abs() < 0.000001);
            if !inspected {
                let pid: u32 = fs::read_to_string(&pid_path).unwrap().parse().unwrap();
                let fds = fs::read_dir(format!("/proc/{pid}/fd")).unwrap();
                for entry in fds {
                    let target = match fs::read_link(entry.unwrap().path()) {
                        Ok(target) => target,
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                        Err(error) => panic!("cannot inspect child descriptor: {error}"),
                    };
                    let target = target.to_string_lossy();
                    assert!(!target.contains("ffcache"));
                    assert!(!target.starts_with("/tmp/"));
                    assert!(!target.starts_with("/var/tmp/"));
                }
                inspected = true;
            }
            pcm.extend_from_slice(chunk);
            Ok(())
        },
    )
    .unwrap();
    assert!(inspected);
    assert_eq!(decoded.pcm_bytes, 6 * 16_000 * 4);
    assert_eq!(file.stream_position().unwrap(), 123);
    assert_eq!(pcm, reference(&ffmpeg, &file));
    assert_eq!(file.stream_position().unwrap(), 123);
}

#[test]
fn legacy_ffmpeg_without_fd_protocol_fails_closed() {
    let Some(mut tools) = tools() else { return };
    let Some(path) = std::env::var_os("MINT_TEST_LEGACY_FFMPEG") else {
        eprintln!("Skipping: MINT_TEST_LEGACY_FFMPEG is not set");
        return;
    };
    if !Path::new(&path).is_file() {
        eprintln!("Skipping: legacy FFmpeg binary is absent");
        return;
    }
    tools.ffmpeg = path.into();
    let dir = TestDir::new();
    let file = dir.file("tone.wav", &wav());
    let mut callbacks = 0;
    assert_eq!(
        decode(&file, &tools, &limits(), &AtomicBool::new(false), |_| {
            callbacks += 1;
            Ok(())
        })
        .unwrap_err(),
        Error::Process
    );
    assert_eq!(callbacks, 0);
}

#[test]
fn subprocess_failures_timeout_cancel_and_cleanup() {
    let Some(mut tools) = tools() else { return };
    let dir = TestDir::new();
    let file = dir.file("input", &wav());
    let fd_count = || fs::read_dir("/proc/self/fd").unwrap().count();
    let before = fd_count();
    let original_probe = tools.ffprobe.clone();
    tools.ffprobe = dir.script("fail", "exit 7");
    assert!(matches!(
        decode(
            &file,
            &tools,
            &limits(),
            &AtomicBool::new(false),
            |_| Ok(())
        ),
        Err(Error::Process | Error::Io)
    ));
    tools.ffprobe = original_probe;
    tools.ffmpeg = dir.script(
        "no-measurement",
        "/bin/cat >/dev/null\nprintf '\\000\\000\\000\\000\\000\\000\\000\\000'",
    );
    assert_eq!(
        decode(
            &file,
            &tools,
            &limits(),
            &AtomicBool::new(false),
            |_| Ok(())
        )
        .unwrap_err(),
        Error::InvalidOutput
    );
    tools.ffmpeg = dir.script("early-success", "exit 0");
    assert!(matches!(
        decode(
            &file,
            &tools,
            &limits(),
            &AtomicBool::new(false),
            |_| Ok(())
        ),
        Err(Error::Process | Error::Io | Error::InvalidOutput)
    ));
    tools.ffmpeg = dir.script("fail-decoder", "exit 9");
    assert!(matches!(
        decode(
            &file,
            &tools,
            &limits(),
            &AtomicBool::new(false),
            |_| Ok(())
        ),
        Err(Error::Process | Error::Io)
    ));
    let pid_path = dir.0.join("child-pid");
    tools.ffprobe = dir.script(
        "hang",
        &format!("echo $$ > '{}'\nexec /bin/sleep 30", pid_path.display()),
    );
    let mut short = limits();
    short.timeout = Duration::from_millis(150);
    let start = Instant::now();
    assert_eq!(
        decode(&file, &tools, &short, &AtomicBool::new(false), |_| Ok(())).unwrap_err(),
        Error::Timeout
    );
    assert!(start.elapsed() < Duration::from_secs(2));
    let pid = fs::read_to_string(&pid_path).unwrap();
    assert!(!Path::new(&format!("/proc/{}", pid.trim())).exists());
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = cancel.clone();
    let timer = thread::spawn(move || {
        thread::sleep(Duration::from_millis(100));
        flag.store(true, Ordering::Release);
    });
    let start = Instant::now();
    assert_eq!(
        decode(&file, &tools, &limits(), &cancel, |_| Ok(())).unwrap_err(),
        Error::Cancelled
    );
    timer.join().unwrap();
    assert!(start.elapsed() < Duration::from_secs(2));
    assert_eq!(fd_count(), before);
}

#[test]
fn actual_output_duration_is_limited_and_input_mutation_rejected() {
    let Some(mut tools) = tools() else { return };
    let dir = TestDir::new();
    let file = dir.file("audio.wav", &wav());
    let real_probe = tools.ffprobe.clone();
    tools.ffprobe = dir.script(
        "lying-probe",
        "/bin/cat >/dev/null\nprintf '%s' '{\"format\":{\"duration\":\"0.1\"},\"streams\":[{\"channels\":2}]}'",
    );
    let mut limited = limits();
    limited.max_duration = Duration::from_millis(500);
    assert_eq!(
        decode(&file, &tools, &limited, &AtomicBool::new(false), |_| Ok(())).unwrap_err(),
        Error::OutputLimit
    );
    tools.ffprobe = real_probe;
    let mut changed = false;
    let result = decode(&file, &tools, &limits(), &AtomicBool::new(false), |_| {
        if !changed {
            let mut writer = fs::OpenOptions::new()
                .append(true)
                .open(dir.0.join("audio.wav"))
                .unwrap();
            writer.write_all(b"changed").unwrap();
            changed = true;
        }
        Ok(())
    });
    assert_eq!(result.unwrap_err(), Error::InputChanged);
}

#[test]
fn playlist_cannot_access_local_file_or_network() {
    let Some(tools) = tools() else { return };
    let dir = TestDir::new();
    let secret = dir.0.join("secret.wav");
    fs::write(&secret, wav()).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    for target in [
        format!("file://{}", secret.display()),
        format!("http://{}/secret.wav", listener.local_addr().unwrap()),
    ] {
        let playlist = format!("#EXTM3U\n#EXTINF:1,\n{target}\n#EXT-X-ENDLIST\n");
        let file = dir.file("playlist.m3u8", playlist.as_bytes());
        let mut bytes = Vec::new();
        let result = decode(&file, &tools, &limits(), &AtomicBool::new(false), |chunk| {
            bytes.extend_from_slice(chunk);
            Ok(())
        });
        assert!(result.is_err());
        assert!(bytes.is_empty());
    }
    assert!(matches!(listener.accept(), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock));
    let mut probe = File::open(secret).unwrap();
    let mut prefix = [0; 4];
    probe.read_exact(&mut prefix).unwrap();
    assert_eq!(&prefix, b"RIFF");
}
