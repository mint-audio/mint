use decoder::{Limits, Tools};
use mint_analysis_lease::{
    assembly, decoder, dsp,
    engine::{analyze, analyze_v3, EngineError, SourceFingerprint},
    ValidatedAnalysis,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::fs::{self, File, FileTimes};
use std::io::{Seek, SeekFrom, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant, UNIX_EPOCH};

const MTIME_MS: u64 = 1_700_000_000_123;

struct TestDir(PathBuf);
impl TestDir {
    fn new() -> Self {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join(format!("engine-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn file(&self, name: &str, data: &[u8]) -> File {
        let path = self.0.join(name);
        fs::write(&path, data).unwrap();
        let file = File::open(path).unwrap();
        file.set_times(FileTimes::new().set_modified(UNIX_EPOCH + Duration::from_millis(MTIME_MS)))
            .unwrap();
        file
    }

    fn script(&self, name: &str, script: &str) -> PathBuf {
        let path = self.0.join(name);
        fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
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
    let tools = Tools {
        ffmpeg: ffmpeg.into(),
        ffprobe: ffprobe.into(),
    };
    if !tools.ffmpeg.is_file() || !tools.ffprobe.is_file() {
        eprintln!("Skipping: explicit test FFmpeg/ffprobe paths are absent");
        return None;
    }
    Some(tools)
}

fn limits() -> Limits {
    Limits {
        max_input_bytes: 2_000_000,
        max_pcm_bytes: 2_000_000,
        max_probe_bytes: 32_000,
        max_stderr_bytes: 100_000,
        max_duration: Duration::from_secs(3),
        timeout: Duration::from_secs(15),
    }
}

fn fingerprint(bytes: &[u8]) -> SourceFingerprint {
    SourceFingerprint {
        bytes: bytes.len() as u64,
        mtime_ms: MTIME_MS as f64,
    }
}

fn wav(channels: u16, seconds: u32, kind: &str) -> Vec<u8> {
    wav_at_rate(channels, seconds, kind, 16_000)
}

fn wav_at_rate(channels: u16, seconds: u32, kind: &str, rate: u32) -> Vec<u8> {
    let frames = rate * seconds;
    let bytes = frames * u32::from(channels) * 2;
    let mut out = Vec::with_capacity(bytes as usize + 44);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + bytes).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16_u32.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * u32::from(channels) * 2).to_le_bytes());
    out.extend_from_slice(&(channels * 2).to_le_bytes());
    out.extend_from_slice(&16_u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&bytes.to_le_bytes());
    for i in 0..frames {
        let sample = if kind == "silence" {
            0
        } else {
            ((i as f64 * 440.0 * std::f64::consts::TAU / f64::from(rate)).sin() * 12_000.0) as i16
        };
        for channel in 0..channels {
            let value = if kind == "antiphase" && channel % 2 == 1 {
                -sample
            } else {
                sample
            };
            out.extend_from_slice(&value.to_le_bytes());
        }
    }
    out
}

fn nine_channel_wav() -> Vec<u8> {
    let channels = 9_u16;
    let rate = 16_000_u32;
    let bytes = 1600_u32 * u32::from(channels) * 2;
    let mut out = Vec::new();
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(60 + bytes).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&40_u32.to_le_bytes());
    out.extend_from_slice(&0xfffe_u16.to_le_bytes());
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * u32::from(channels) * 2).to_le_bytes());
    out.extend_from_slice(&(channels * 2).to_le_bytes());
    out.extend_from_slice(&16_u16.to_le_bytes());
    out.extend_from_slice(&22_u16.to_le_bytes());
    out.extend_from_slice(&16_u16.to_le_bytes());
    out.extend_from_slice(&0x1ff_u32.to_le_bytes());
    out.extend_from_slice(&[
        1, 0, 0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0xaa, 0, 0x38, 0x9b, 0x71,
    ]);
    out.extend_from_slice(b"data");
    out.extend_from_slice(&bytes.to_le_bytes());
    out.resize(out.len() + bytes as usize, 0);
    out
}

fn nonfinite_wav() -> Vec<u8> {
    let rate = 16_000_u32;
    let bytes = 1600_u32 * 4;
    let mut out = Vec::new();
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + bytes).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16_u32.to_le_bytes());
    out.extend_from_slice(&3_u16.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * 4).to_le_bytes());
    out.extend_from_slice(&4_u16.to_le_bytes());
    out.extend_from_slice(&32_u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&bytes.to_le_bytes());
    out.extend_from_slice(&f32::NAN.to_le_bytes());
    out.resize(44 + bytes as usize, 0);
    out
}

fn wav_with_many_tags(wav: &[u8]) -> Vec<u8> {
    let value = format!("{}a\0", "🦀".repeat(58)).into_bytes();
    let mut list = b"INFO".to_vec();
    for i in 0..110 {
        list.extend_from_slice(format!("I{i:03}").as_bytes());
        list.extend_from_slice(&(value.len() as u32).to_le_bytes());
        list.extend_from_slice(&value);
        if value.len() % 2 != 0 {
            list.push(0);
        }
    }
    let mut output = b"RIFF".to_vec();
    output.extend_from_slice(&(wav.len() as u32 - 8 + 8 + list.len() as u32).to_le_bytes());
    output.extend_from_slice(b"WAVELIST");
    output.extend_from_slice(&(list.len() as u32).to_le_bytes());
    output.extend_from_slice(&list);
    output.extend_from_slice(&wav[12..]);
    output
}

fn assert_close(actual: &Value, expected: &Value, path: &str) {
    match (actual, expected) {
        (Value::Number(a), Value::Number(b)) => {
            let (a, b) = (a.as_f64().unwrap(), b.as_f64().unwrap());
            assert!((a - b).abs() <= 0.000002, "{path}: {a} != {b}");
        }
        (Value::Array(a), Value::Array(b)) => {
            assert_eq!(a.len(), b.len(), "{path}");
            for (i, (a, b)) in a.iter().zip(b).enumerate() {
                assert_close(a, b, &format!("{path}[{i}]"));
            }
        }
        (Value::Object(a), Value::Object(b)) => {
            assert_eq!(a.len(), b.len(), "{path}: {a:?} != {b:?}");
            for (key, a) in a {
                assert_close(
                    a,
                    b.get(key)
                        .unwrap_or_else(|| panic!("{path}: missing key {key}")),
                    &format!("{path}.{key}"),
                );
            }
        }
        _ => assert_eq!(actual, expected, "{path}"),
    }
}

fn compare_node(tools: &Tools, path: &Path, result: &ValidatedAnalysis) {
    let Some(node) = std::env::var_os("MINT_NODE_ORACLE") else {
        eprintln!("Skipping Node oracle: MINT_NODE_ORACLE is not set");
        return;
    };
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    let script = r#"
import { readFileSync } from 'node:fs';
import { analyzeAudio } from './services/analysis-rs/tests/fixtures/node/analysis-engine.mts';
import { analysisSchema } from './packages/core/src/analysis.ts';
const input = JSON.parse(readFileSync(0, 'utf8'));
const parsed = analysisSchema.parse(input.result);
const measured = await analyzeAudio(input.path, {maxDurationSec: 3, timeoutSec: 15, maxBytes: 2000000});
process.stdout.write(JSON.stringify({parsed, measured}));
"#;
    let mut child = Command::new(node)
        .current_dir(root)
        .env_clear()
        .env("TSX_DISABLE_CACHE", "1")
        .env("FFMPEG_PATH", &tools.ffmpeg)
        .env("FFPROBE_PATH", &tools.ffprobe)
        .args(["--import", "tsx", "--input-type=module", "-e", script])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let request = json!({ "path": path, "result": result.as_json() });
    child
        .stdin
        .take()
        .unwrap()
        .write_all(serde_json::to_string(&request).unwrap().as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "Node oracle failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let oracle: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_close(result.as_json(), &oracle["parsed"], "schema");
    let mut actual = result.as_json().clone();
    let mut expected = oracle["measured"].clone();
    actual.as_object_mut().unwrap().remove("measuredAt");
    expected.as_object_mut().unwrap().remove("measuredAt");
    assert_close(&actual, &expected, "node");
}

#[test]
fn real_wav_measurements_and_node_schema() {
    let Some(tools) = tools() else { return };
    let dir = TestDir::new();
    for (name, channels, kind, rate) in [
        ("mono.wav", 1, "tone", 16_000),
        ("stereo.wav", 2, "antiphase", 16_000),
        ("silence.wav", 1, "silence", 16_000),
        ("resampled.wav", 1, "tone", 44_100),
    ] {
        let bytes = wav_at_rate(channels, 1, kind, rate);
        let mut file = dir.file(name, &bytes);
        file.seek(SeekFrom::Start(13)).unwrap();
        let before = chrono::Utc::now().timestamp_millis();
        let result = analyze(
            &file,
            &tools,
            &limits(),
            fingerprint(&bytes),
            &AtomicBool::new(false),
        )
        .unwrap();
        let after = chrono::Utc::now().timestamp_millis();
        assert_eq!(file.stream_position().unwrap(), 13);
        let value = result.as_json();
        assert_eq!(value["version"], 2);
        assert_eq!(value["algorithm"], "mint-dsp-v2");
        assert_eq!(value["durationSec"], 1.0);
        assert_eq!(value["fingerprint"]["bytes"], bytes.len());
        assert_eq!(value["fingerprint"]["mtimeMs"], MTIME_MS as f64);
        assert_eq!(
            value["fingerprint"]["sha256"],
            format!("{:x}", Sha256::digest(&bytes))
        );
        assert_eq!(value["provenance"]["sampleRate"], 16_000);
        let measured_at =
            chrono::DateTime::parse_from_rfc3339(value["measuredAt"].as_str().unwrap()).unwrap();
        assert!(value["measuredAt"].as_str().unwrap().ends_with('Z'));
        assert!((before..=after).contains(&measured_at.timestamp_millis()));
        if kind == "silence" {
            assert_eq!(value["energy"]["rms"], 0);
            assert_eq!(value["integratedLufs"], Value::Null);
        } else {
            assert!(value["energy"]["rms"].as_f64().unwrap() > 0.2);
            assert!(value["energy"]["peak"].as_f64().unwrap() > 0.3);
            assert!(value["integratedLufs"].as_f64().unwrap() < 0.0);
        }
        compare_node(&tools, &dir.0.join(name), &result);
    }
}

#[test]
fn six_second_anonymous_wav_is_measured() {
    let Some(tools) = tools() else { return };
    let dir = TestDir::new();
    let bytes = wav(1, 6, "tone");
    let mut file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .mode(0o600)
        .custom_flags(0o20200000) // Linux O_TMPFILE
        .open(&dir.0)
        .unwrap();
    file.write_all(&bytes).unwrap();
    file.seek(SeekFrom::Start(123)).unwrap();
    let mut limited = limits();
    limited.max_duration = Duration::from_secs(7);
    let result = analyze(
        &file,
        &tools,
        &limited,
        fingerprint(&bytes),
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(result.as_json()["durationSec"], 6.0);
    assert_eq!(
        result.as_json()["fingerprint"]["sha256"],
        format!("{:x}", Sha256::digest(&bytes))
    );
    assert_eq!(file.stream_position().unwrap(), 123);
}

#[test]
fn rejects_invalid_sources_limits_and_cancellation() {
    let Some(tools) = tools() else { return };
    let dir = TestDir::new();
    let bytes = wav(1, 1, "tone");
    let file = dir.file("tone.wav", &bytes);
    let source = fingerprint(&bytes);
    let cancel = AtomicBool::new(false);

    for mtime in [-1.0, f64::NAN, f64::INFINITY] {
        assert_eq!(
            analyze(
                &file,
                &tools,
                &limits(),
                SourceFingerprint {
                    mtime_ms: mtime,
                    ..source
                },
                &cancel
            )
            .unwrap_err(),
            EngineError::InvalidFingerprint
        );
    }
    for bytes in [0, 9_007_199_254_740_992] {
        assert_eq!(
            analyze(
                &file,
                &tools,
                &limits(),
                SourceFingerprint { bytes, ..source },
                &cancel
            )
            .unwrap_err(),
            EngineError::InvalidFingerprint
        );
    }
    assert_eq!(
        analyze(
            &file,
            &tools,
            &limits(),
            SourceFingerprint {
                bytes: source.bytes + 1,
                ..source
            },
            &cancel
        )
        .unwrap_err(),
        EngineError::SourceSizeMismatch
    );
    let original_source = SourceFingerprint {
        mtime_ms: 1234.5,
        ..source
    };
    let result = analyze(&file, &tools, &limits(), original_source, &cancel).unwrap();
    assert_eq!(result.as_json()["fingerprint"]["mtimeMs"], 1234.5);

    let mut limited = limits();
    limited.max_input_bytes = source.bytes - 1;
    assert_eq!(
        analyze(&file, &tools, &limited, source, &cancel).unwrap_err(),
        EngineError::InputLimit
    );
    limited = limits();
    limited.max_pcm_bytes = 8;
    assert_eq!(
        analyze(&file, &tools, &limited, source, &cancel).unwrap_err(),
        EngineError::Decoder(decoder::Error::OutputLimit)
    );
    limited = limits();
    limited.max_duration = Duration::from_millis(500);
    assert_eq!(
        analyze(&file, &tools, &limited, source, &cancel).unwrap_err(),
        EngineError::Decoder(decoder::Error::Duration)
    );
    limited = limits();
    limited.timeout = Duration::ZERO;
    assert_eq!(
        analyze(&file, &tools, &limited, source, &cancel).unwrap_err(),
        EngineError::InvalidLimits
    );
    limited.timeout = Duration::from_nanos(1);
    assert_eq!(
        analyze(&file, &tools, &limited, source, &cancel).unwrap_err(),
        EngineError::Timeout
    );
    assert_eq!(
        analyze(&file, &tools, &limits(), source, &AtomicBool::new(true)).unwrap_err(),
        EngineError::Cancelled
    );
    let directory = File::open(&dir.0).unwrap();
    assert_eq!(
        analyze(&directory, &tools, &limits(), source, &cancel).unwrap_err(),
        EngineError::InvalidInput
    );

    let mut failing_tools = tools.clone();
    failing_tools.ffprobe = dir.0.join("private-missing-executable");
    let error = analyze(&file, &failing_tools, &limits(), source, &cancel).unwrap_err();
    assert_eq!(error, EngineError::Decoder(decoder::Error::Spawn));
    assert!(!format!("{error} {error:?}").contains(dir.0.to_str().unwrap()));
    failing_tools.ffprobe = dir.script(
        "failing-probe",
        &format!(
            "/bin/cat >/dev/null\nprintf '%s' 'private diagnostics {}' >&2\nexit 1",
            dir.0.display()
        ),
    );
    let error = analyze(&file, &failing_tools, &limits(), source, &cancel).unwrap_err();
    assert_eq!(error, EngineError::Decoder(decoder::Error::Process));
    let public = format!("{error} {error:?}");
    assert!(!public.contains(dir.0.to_str().unwrap()));
    assert!(!public.contains("private diagnostics"));
}

#[test]
fn changed_input_and_unsupported_channels_fail_closed() {
    let Some(mut tools) = tools() else { return };
    let dir = TestDir::new();
    let real_probe = tools.ffprobe.clone();
    let multichannel = nine_channel_wav();
    let file = dir.file("nine.wav", &multichannel);
    assert_eq!(
        analyze(
            &file,
            &tools,
            &limits(),
            fingerprint(&multichannel),
            &AtomicBool::new(false)
        )
        .unwrap_err(),
        EngineError::UnsupportedChannels
    );

    let nonfinite = nonfinite_wav();
    let file = dir.file("nonfinite.wav", &nonfinite);
    assert_eq!(
        analyze(
            &file,
            &tools,
            &limits(),
            fingerprint(&nonfinite),
            &AtomicBool::new(false)
        )
        .unwrap_err(),
        EngineError::Dsp(dsp::DspError::NonFiniteSample)
    );

    let bytes = wav(1, 1, "tone");
    let file = dir.file("changing.wav", &bytes);
    tools.ffprobe = dir.script(
        "changing-probe",
        &format!(
            "printf x >> '{}'\nexec '{}' \"$@\"",
            dir.0.join("changing.wav").display(),
            tools.ffprobe.display()
        ),
    );
    assert_eq!(
        analyze(
            &file,
            &tools,
            &limits(),
            fingerprint(&bytes),
            &AtomicBool::new(false)
        )
        .unwrap_err(),
        EngineError::InputChanged
    );

    let same_size = dir.file("same-size.wav", &bytes);
    let original = same_size.metadata().unwrap();
    let path = dir.0.join("same-size.wav");
    tools.ffprobe = dir.script(
        "same-size-probe",
        &format!(
            "printf '\\001' | /bin/dd of='{}' bs=1 seek=44 count=1 conv=notrunc status=none\nexec '{}' \"$@\"",
            path.display(),
            real_probe.display()
        ),
    );
    assert_eq!(
        analyze(
            &same_size,
            &tools,
            &limits(),
            fingerprint(&bytes),
            &AtomicBool::new(false)
        )
        .unwrap_err(),
        EngineError::InputChanged
    );
    let after = same_size.metadata().unwrap();
    assert_eq!(original.len(), after.len());
    assert_ne!(
        (original.ctime(), original.ctime_nsec()),
        (after.ctime(), after.ctime_nsec())
    );
}

#[test]
fn large_real_diagnostics_are_trimmed_for_assembly() {
    let Some(tools) = tools() else { return };
    let dir = TestDir::new();
    let original = wav(1, 1, "tone");
    let tagged = wav_with_many_tags(&original);
    let original_file = dir.file("original.wav", &original);
    let tagged_file = dir.file("tagged.wav", &tagged);
    let mut limits = limits();
    limits.max_stderr_bytes = 500_000;
    let cancel = AtomicBool::new(false);
    let raw =
        decoder::decode_with_probe(&tagged_file, &tools, &limits, &cancel, |_, _| Ok(())).unwrap();
    assert!(raw.ebur128_log.len() > assembly::MAX_EBUR128_LOG_BYTES);
    let baseline = analyze(
        &original_file,
        &tools,
        &limits,
        fingerprint(&original),
        &cancel,
    )
    .unwrap();
    let result = analyze(&tagged_file, &tools, &limits, fingerprint(&tagged), &cancel).unwrap();
    for field in [
        "integratedLufs",
        "truePeakDbtp",
        "lraLu",
        "energy",
        "waveform",
    ] {
        assert_close(&result.as_json()[field], &baseline.as_json()[field], field);
    }
}

#[test]
fn hash_obeys_timeout_and_cancellation_without_starting_probe() {
    let Some(mut tools) = tools() else { return };
    let dir = TestDir::new();
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .read(true)
        .write(true)
        .open(dir.0.join("sparse"))
        .unwrap();
    let size = 256 * 1024 * 1024;
    file.set_len(size).unwrap();
    file.seek(SeekFrom::Start(17)).unwrap();
    let mut limits = limits();
    limits.max_input_bytes = size;
    limits.timeout = Duration::from_millis(5);
    tools.ffprobe = dir.0.join("must-not-run");
    assert_eq!(
        analyze(
            &file,
            &tools,
            &limits,
            SourceFingerprint {
                bytes: size,
                mtime_ms: 0.0,
            },
            &AtomicBool::new(false),
        )
        .unwrap_err(),
        EngineError::Timeout
    );
    assert_eq!(file.stream_position().unwrap(), 17);

    limits.timeout = Duration::from_secs(15);
    let cancel = AtomicBool::new(false);
    thread::scope(|scope| {
        scope.spawn(|| {
            thread::sleep(Duration::from_millis(5));
            cancel.store(true, Ordering::Release);
        });
        assert_eq!(
            analyze(
                &file,
                &tools,
                &limits,
                SourceFingerprint {
                    bytes: size,
                    mtime_ms: 0.0,
                },
                &cancel,
            )
            .unwrap_err(),
            EngineError::Cancelled
        );
    });
    assert_eq!(file.stream_position().unwrap(), 17);
}

#[test]
fn cancellation_interrupts_decoder_process() {
    let Some(mut tools) = tools() else { return };
    let dir = TestDir::new();
    let bytes = wav(1, 1, "tone");
    let file = dir.file("tone.wav", &bytes);
    let marker = dir.0.join("probe-started");
    let release = dir.0.join("probe-release");
    tools.ffprobe = dir.script(
        "paused-probe",
        &format!(
            ": > '{}'\nwhile [ ! -f '{}' ]; do :; done\nexec '{}' \"$@\"",
            marker.display(),
            release.display(),
            tools.ffprobe.display()
        ),
    );
    let cancel = AtomicBool::new(false);
    thread::scope(|scope| {
        scope.spawn(|| {
            let deadline = Instant::now() + Duration::from_secs(3);
            while !marker.exists() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(1));
            }
            cancel.store(true, Ordering::Release);
        });
        let started = Instant::now();
        let error = analyze(&file, &tools, &limits(), fingerprint(&bytes), &cancel).unwrap_err();
        assert!(
            marker.exists(),
            "analysis did not reach the probe subprocess"
        );
        assert_eq!(error, EngineError::Cancelled);
        assert!(started.elapsed() < Duration::from_secs(3));
    });

    fs::remove_file(&marker).unwrap();
    let mut limited = limits();
    limited.timeout = Duration::from_millis(500);
    let started = Instant::now();
    let error = analyze(
        &file,
        &tools,
        &limited,
        fingerprint(&bytes),
        &AtomicBool::new(false),
    )
    .unwrap_err();
    assert!(
        marker.exists(),
        "analysis did not reach the probe subprocess"
    );
    assert_eq!(error, EngineError::Timeout);
    assert!(started.elapsed() < Duration::from_secs(3));
}

/// 16 kHz mono: kick every 0.5 s (120 BPM) accented each bar, over 16 s
/// sections alternating a quiet C-major and a loud F-major chord.
fn groove_wav(seconds: u32) -> Vec<u8> {
    let rate = 16_000_u32;
    let frames = rate * seconds;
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
    let tau = std::f64::consts::TAU;
    for i in 0..frames {
        let t = f64::from(i) / f64::from(rate);
        let beat = (t / 0.5).floor();
        let since = t - beat * 0.5;
        let gain = if (beat as i64) % 4 == 0 { 0.9 } else { 0.45 };
        let kick = gain
            * (-since * 30.0).exp()
            * (tau * (55.0 + 90.0 * (-since * 40.0).exp()) * since).sin();
        let section = (t / 16.0).floor() as i64 % 2;
        let (notes, level): (&[f64], f64) = if section == 0 {
            (&[261.63, 329.63, 392.0], 0.04)
        } else {
            (&[349.23, 440.0, 523.25], 0.16)
        };
        let chord: f64 = notes.iter().map(|f| (tau * f * t).sin()).sum::<f64>() * level / 3.0;
        let value = ((kick + chord).clamp(-1.0, 1.0) * 30_000.0) as i16;
        out.extend_from_slice(&value.to_le_bytes());
    }
    out
}

#[test]
fn v3_real_wav_measures_rhythm_structure_timeline_and_fingerprint() {
    let Some(tools) = tools() else { return };
    let dir = TestDir::new();
    let bytes = groove_wav(64);
    let file = dir.file("groove.wav", &bytes);
    let limits = Limits {
        max_input_bytes: 4_000_000,
        max_pcm_bytes: 16_000_000,
        max_duration: Duration::from_secs(120),
        timeout: Duration::from_secs(60),
        ..limits()
    };
    let (result, model_error) = analyze_v3(
        &file,
        &tools,
        &limits,
        fingerprint(&bytes),
        &AtomicBool::new(false),
        None,
    )
    .unwrap();
    assert!(model_error.is_none());
    let v = result.as_json();
    assert_eq!(v["version"], 3);
    assert_eq!(v["algorithm"], "mint-dsp-v3");
    assert_eq!(result.version(), 3);
    // v2 fields stay populated for existing consumers.
    assert!(!v["structure"]["fadeInContourDb"]
        .as_array()
        .unwrap()
        .is_empty());
    let beats = v["rhythm"]["beats"].as_array().unwrap();
    let intervals: Vec<f64> = beats
        .windows(2)
        .map(|w| w[1].as_f64().unwrap() - w[0].as_f64().unwrap())
        .collect();
    let mut sorted = intervals.clone();
    sorted.sort_by(f64::total_cmp);
    let median = sorted[sorted.len() / 2];
    assert!((median - 0.5).abs() < 0.02, "median beat interval {median}");
    assert!(beats.len() >= 110, "beats {}", beats.len());
    assert_eq!(v["rhythm"]["beatsPerBar"], 4);
    let downbeats: Vec<f64> = v["rhythm"]["downbeats"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d.as_f64().unwrap())
        .collect();
    let on_bar = downbeats
        .iter()
        .filter(|d| ((*d / 2.0) - (*d / 2.0).round()).abs() < 0.05)
        .count();
    assert!(
        on_bar * 10 >= downbeats.len() * 8,
        "downbeats {downbeats:?}"
    );
    let sections = v["sections"].as_array().unwrap();
    let labels: String = sections
        .iter()
        .map(|s| s["label"].as_str().unwrap())
        .collect();
    assert_eq!(labels, "ABAB", "{sections:?}");
    for (s, expected) in sections.iter().zip([0.0, 16.0, 32.0, 48.0]) {
        assert!(
            (s["startSec"].as_f64().unwrap() - expected).abs() <= 1.0,
            "{sections:?}"
        );
    }
    let hook_start = v["hook"]["startSec"].as_f64().unwrap();
    assert!((hook_start - 16.0).abs() <= 1.0 || (hook_start - 48.0).abs() <= 1.0);
    assert!(v["timeline"]["loudness"].as_str().unwrap().len() > 600);
    assert_eq!(v["chromaprint"]["algorithm"], 2);
    assert!(v["chromaprint"]["fingerprint"].as_str().unwrap().len() > 100);
    assert_eq!(v["attributes"]["source"], "dsp");
    assert_eq!(v["embedding"], Value::Null);
    assert_eq!(v["tags"], json!([]));
    assert_eq!(v["tiers"]["ml"], Value::Null);
    assert!(serde_json::to_string(v).unwrap().len() < 256 * 1024);
}

#[cfg(feature = "ml")]
#[test]
fn v3_learned_tier_adds_embedding_tags_and_model_attributes() {
    let Some(tools) = tools() else { return };
    let Some(models) = std::env::var_os("MINT_TEST_MODELS_DIR") else {
        eprintln!("Skipping: MINT_TEST_MODELS_DIR is required");
        return;
    };
    let pack = mint_analysis_lease::v3::ml::EffnetPack::load(Path::new(&models)).unwrap();
    let dir = TestDir::new();
    let bytes = groove_wav(64);
    let file = dir.file("groove.wav", &bytes);
    let limits = Limits {
        max_input_bytes: 4_000_000,
        max_pcm_bytes: 16_000_000,
        max_duration: Duration::from_secs(120),
        timeout: Duration::from_secs(120),
        ..limits()
    };
    let (result, model_error) = analyze_v3(
        &file,
        &tools,
        &limits,
        fingerprint(&bytes),
        &AtomicBool::new(false),
        Some(&pack),
    )
    .unwrap();
    assert!(model_error.is_none(), "{model_error:?}");
    let v = result.as_json();
    assert_eq!(v["embedding"]["dim"], 1280);
    assert_eq!(v["embedding"]["model"], "essentia-discogs-effnet-1");
    assert_eq!(v["tiers"]["ml"], "essentia-discogs-effnet-1");
    assert_eq!(v["attributes"]["source"], "model");
    let vector =
        mint_analysis_lease::v3::decode_f16(v["embedding"]["vector"].as_str().unwrap(), 1280)
            .unwrap();
    assert!(vector.iter().any(|x| *x != 0.0));
    assert!(!v["tags"].as_array().unwrap().is_empty());

    let cancelled = AtomicBool::new(true);
    assert_eq!(
        analyze_v3(
            &file,
            &tools,
            &limits,
            fingerprint(&bytes),
            &cancelled,
            Some(&pack)
        )
        .unwrap_err(),
        EngineError::Cancelled
    );
}
