#[path = "../src/assembly.rs"]
#[allow(dead_code)]
mod assembly;
#[path = "../src/dsp.rs"]
#[allow(dead_code)]
mod dsp;
#[path = "../src/v3/mod.rs"]
#[allow(dead_code)]
mod v3;

use assembly::{
    assemble_analysis, AssemblyError, AssemblyInput, VerifiedFingerprint, MAX_EBUR128_LOG_BYTES,
};
use dsp::{MultichannelDescriptors, TemporalDescriptors, SAMPLE_RATE};
use mint_analysis_lease::ValidatedAnalysis;
use serde_json::{json, Value};
use std::io::Write;
use std::process::{Command, Output, Stdio};
use std::thread;

const HASH: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const DATE: &str = "2024-02-29T12:34:56.123Z";

fn pcm(kind: &str, channels: usize, seconds: usize) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(seconds * SAMPLE_RATE as usize * channels * 4);
    for i in 0..seconds * SAMPLE_RATE as usize {
        let t = i as f64 / f64::from(SAMPLE_RATE);
        for channel in 0..channels {
            let value = match kind {
                "silence" => 0.0,
                "tone" => {
                    if (0.2..0.8).contains(&t) {
                        0.5 * (std::f64::consts::TAU * 1000.0 * t).sin()
                    } else {
                        0.0
                    }
                }
                "antiphase" => {
                    (if channel == 0 { 1.0 } else { -1.0 })
                        * 0.4
                        * (std::f64::consts::TAU * 440.0 * t).sin()
                }
                "pulses" => {
                    if i % 8000 < 1280 {
                        0.5 * (std::f64::consts::TAU * 1000.0 * t).sin()
                    } else {
                        0.0
                    }
                }
                _ => panic!("unknown PCM fixture"),
            } as f32;
            bytes.extend_from_slice(&value.to_le_bytes());
        }
    }
    bytes
}

fn measure(bytes: &[u8], channels: usize, seconds: usize) -> TemporalDescriptors {
    let mut analyzer =
        MultichannelDescriptors::new(channels, seconds as f64, seconds as f64 + 1.0, SAMPLE_RATE)
            .unwrap();
    for part in bytes.chunks(701) {
        analyzer.push(part).unwrap();
    }
    analyzer.finish().unwrap()
}

fn measured(kind: &str) -> TemporalDescriptors {
    measure(&pcm(kind, 1, 1), 1, 1)
}

fn input<'a>(descriptors: TemporalDescriptors, log: &'a str) -> AssemblyInput<'a> {
    AssemblyInput {
        descriptors,
        ebur128_log: log,
        fingerprint: VerifiedFingerprint {
            sha256: HASH,
            bytes: 42,
            mtime_ms: 1234.5,
        },
        measured_at: DATE,
        dsp_sample_rate: SAMPLE_RATE,
    }
}

#[test]
fn silence_defaults_are_deterministic_and_round_trip() {
    let log = "Summary:\n I: -70.0 LUFS\n LRA: 0.0 LU\n True peak:\n Peak: -inf dBFS\n";
    let descriptors = measured("silence");
    let result = assemble_analysis(input(descriptors.clone(), log)).unwrap();
    let value = result.as_json();
    assert_eq!(
        value["fingerprint"],
        json!({ "sha256": HASH, "bytes": 42, "mtimeMs": 1234.5 })
    );
    assert_eq!(value["version"], 2);
    assert_eq!(value["algorithm"], "mint-dsp-v2");
    assert_eq!(value["measuredAt"], DATE);
    assert_eq!(value["integratedLufs"], Value::Null);
    assert_eq!(value["truePeakDbtp"], Value::Null);
    assert_eq!(value["lraLu"], 0);
    assert_eq!(value["shortTermMaxLufs"], Value::Null);
    assert_eq!(value["crestFactorDb"], Value::Null);
    assert_eq!(value["tempo"]["bpm"], Value::Null);
    assert_eq!(value["tempo"]["firstDownbeatSec"], 0);
    assert_eq!(value["tempo"]["beatIntervalSec"], Value::Null);
    assert_eq!(value["tempo"]["timeSignature"], "4/4");
    assert_eq!(value["key"]["name"], Value::Null);
    assert_eq!(value["key"]["camelot"], Value::Null);
    assert_eq!(value["key"]["openKey"], Value::Null);
    assert_eq!(value["key"]["scale"], Value::Null);
    assert_eq!(value["classification"]["genres"], json!([]));
    assert_eq!(value["classification"]["moods"], json!([]));
    assert_eq!(
        value["classification"]["voiceInstrumental"]["label"],
        "instrumental"
    );
    assert_eq!(value["waveform"].as_array().unwrap().len(), 256);
    assert_eq!(value["similarity"]["method"], "audio-embedding-v2");
    assert_eq!(value["similarity"]["vector"].as_array().unwrap().len(), 64);
    assert_eq!(value["provenance"]["engine"], "ffmpeg+mint-dsp-v2");
    assert_eq!(value["provenance"]["sampleRate"], 16000);
    assert_eq!(value["provenance"]["notes"].as_array().unwrap().len(), 7);
    assert_eq!(
        value["provenance"]["notes"][6],
        "Integrated loudness unavailable or below EBU gating floor."
    );
    assert_eq!(result, assemble_analysis(input(descriptors, log)).unwrap());
    assert_eq!(
        result,
        ValidatedAnalysis::from_json_str(&serde_json::to_string(value).unwrap()).unwrap()
    );
}

#[test]
fn loudness_gate_summary_precedence_and_measured_fallback() {
    let d = measured("tone");
    let measured_short = d.short_term_max_lufs.unwrap();
    let log = concat!(
        "frame S: -70.0 S: -30.0 S: -11.405\n",
        "Summary: I: -30 LUFS True peak: Peak: -10 dBFS LRA: 9 LU\n",
        "Summary: I: -69.999 LUFS LRA: 6.4 LU True peak: Peak: -0.8 dBFS\n"
    );
    let result = assemble_analysis(input(d.clone(), log)).unwrap();
    let value = result.as_json();
    assert_eq!(value["integratedLufs"], json!(-69.999));
    assert_eq!(value["truePeakDbtp"], json!(-0.8));
    assert_eq!(value["lraLu"], json!(6.4));
    assert_eq!(value["shortTermMaxLufs"], json!(-11.4));
    assert_eq!(value["provenance"]["notes"].as_array().unwrap().len(), 6);

    let fallback = assemble_analysis(input(
        d.clone(),
        "S: -70 Summary: I: -70 LUFS LRA: -1 LU True peak: Peak: -inf dBFS",
    ))
    .unwrap();
    assert_eq!(fallback.as_json()["integratedLufs"], Value::Null);
    assert_eq!(fallback.as_json()["lraLu"], Value::Null);
    assert_eq!(fallback.as_json()["truePeakDbtp"], Value::Null);
    assert_eq!(
        fallback.as_json()["shortTermMaxLufs"],
        json!(measured_short)
    );
    assert_eq!(
        fallback.as_json()["crestFactorDb"],
        json!(d.crest_factor_db)
    );
    assert!(!fallback.as_json()["classification"]["genres"]
        .as_array()
        .unwrap()
        .is_empty());
    let rounded_floor = assemble_analysis(input(d, "S: -69.999 Summary: I: -70 LUFS")).unwrap();
    assert_eq!(rounded_floor.as_json()["integratedLufs"], Value::Null);
    assert_eq!(rounded_floor.as_json()["shortTermMaxLufs"], -70);
}

#[test]
fn genuine_classification_omits_missing_subgenres_and_preserves_embedding() {
    let bytes = pcm("pulses", 1, 4);
    let descriptors = measure(&bytes, 1, 4);
    let no_subgenre = descriptors
        .classification
        .genres
        .iter()
        .position(|genre| genre.subgenre.is_none())
        .unwrap();
    let result = assemble_analysis(input(descriptors.clone(), "")).unwrap();
    let value = result.as_json();
    let genre = value["classification"]["genres"][no_subgenre]
        .as_object()
        .unwrap();
    assert!(!genre.contains_key("subgenre"));
    assert_eq!(
        genre["name"],
        descriptors.classification.genres[no_subgenre].name
    );
    assert_eq!(
        value["classification"]["moods"].as_array().unwrap().len(),
        descriptors.classification.moods.len()
    );
    let vector = value["similarity"]["vector"].as_array().unwrap();
    assert_eq!(vector.len(), 64);
    for (value, measured) in vector.iter().zip(descriptors.similarity.vector) {
        assert_eq!(value.as_f64().unwrap(), measured);
    }
}

#[test]
fn rejects_invalid_fingerprint_rate_time_and_unrepresentable_measurements() {
    let d = measured("tone");
    let oversize_hash = "a".repeat(65);
    for hash in [
        "",
        "abc",
        oversize_hash.as_str(),
        "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdeF",
        "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdeg",
    ] {
        let mut candidate = input(d.clone(), "");
        candidate.fingerprint.sha256 = hash;
        assert_eq!(
            assemble_analysis(candidate).unwrap_err(),
            AssemblyError::InvalidFingerprint
        );
    }
    for bytes in [0, 9_007_199_254_740_992, u64::MAX] {
        let mut candidate = input(d.clone(), "");
        candidate.fingerprint.bytes = bytes;
        assert_eq!(
            assemble_analysis(candidate).unwrap_err(),
            AssemblyError::InvalidFingerprint
        );
    }
    let mut candidate = input(d.clone(), "");
    candidate.fingerprint.bytes = 9_007_199_254_740_991;
    candidate.fingerprint.mtime_ms = 0.0;
    assert!(assemble_analysis(candidate).is_ok());
    for mtime in [-1.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let mut candidate = input(d.clone(), "");
        candidate.fingerprint.mtime_ms = mtime;
        assert_eq!(
            assemble_analysis(candidate).unwrap_err(),
            AssemblyError::InvalidFingerprint
        );
    }
    let mut candidate = input(d.clone(), "");
    candidate.dsp_sample_rate = 22050;
    assert_eq!(
        assemble_analysis(candidate).unwrap_err(),
        AssemblyError::InvalidSampleRate
    );
    for date in [
        "",
        "2023-02-29T12:34:56Z",
        "2024-01-01T12:00:60Z",
        "2024-01-01T12:00:00+00:00",
        "2024-01-01",
    ] {
        let mut candidate = input(d.clone(), "");
        candidate.measured_at = date;
        assert_eq!(
            assemble_analysis(candidate).unwrap_err(),
            AssemblyError::SchemaValidation,
            "{date}"
        );
    }
    for date in ["0000-02-29T23:59:59Z", "2000-02-29T00:00:00.123456789Z"] {
        let mut candidate = input(d.clone(), "");
        candidate.measured_at = date;
        assert!(assemble_analysis(candidate).is_ok(), "{date}");
    }
    let mut invalid = d.clone();
    invalid.short_term_max_lufs = Some(f64::NAN);
    assert_eq!(
        assemble_analysis(input(invalid, "S: -1")).unwrap_err(),
        AssemblyError::NonFiniteMeasurement
    );
    let mut invalid = d.clone();
    invalid.similarity.vector[3] = f64::INFINITY;
    assert_eq!(
        assemble_analysis(input(invalid, "")).unwrap_err(),
        AssemblyError::NonFiniteMeasurement
    );
    let mut invalid = d.clone();
    invalid.duration_sec = 0.0;
    assert_eq!(
        assemble_analysis(input(invalid, "")).unwrap_err(),
        AssemblyError::SchemaValidation
    );
    let mut invalid = d.clone();
    invalid.structure.fade_out_contour_db.clear();
    assert_eq!(
        assemble_analysis(input(invalid, "")).unwrap_err(),
        AssemblyError::SchemaValidation
    );
    let mut invalid = d.clone();
    invalid.waveform[0] = 1.01;
    assert_eq!(
        assemble_analysis(input(invalid, "")).unwrap_err(),
        AssemblyError::SchemaValidation
    );
    let mut invalid = d;
    invalid.classification.voice_instrumental.label = "unknown";
    assert_eq!(
        assemble_analysis(input(invalid, "")).unwrap_err(),
        AssemblyError::SchemaValidation
    );
}

#[test]
fn log_bounds_and_malformed_fields_do_not_fabricate_measurements() {
    let d = measured("silence");
    let at_limit = "x".repeat(MAX_EBUR128_LOG_BYTES);
    assert!(assemble_analysis(input(d.clone(), &at_limit)).is_ok());
    let over_limit = "x".repeat(MAX_EBUR128_LOG_BYTES + 1);
    assert_eq!(
        assemble_analysis(input(d.clone(), &over_limit)).unwrap_err(),
        AssemblyError::LogTooLong
    );
    let unicode_boundary = "é".repeat(MAX_EBUR128_LOG_BYTES / 2);
    assert!(assemble_analysis(input(d.clone(), &unicode_boundary)).is_ok());
    let unicode_over_limit = format!("{unicode_boundary}é");
    assert_eq!(
        assemble_analysis(input(d.clone(), &unicode_over_limit)).unwrap_err(),
        AssemblyError::LogTooLong
    );
    let malformed = "Summary: I: garbage LUFS LRA: 1..2 LU True peak: Peak: -inf dBFS S: ..";
    let result = assemble_analysis(input(d.clone(), malformed)).unwrap();
    for key in [
        "integratedLufs",
        "truePeakDbtp",
        "lraLu",
        "shortTermMaxLufs",
    ] {
        assert_eq!(result.as_json()[key], Value::Null, "{key}");
    }
    assert_eq!(
        assemble_analysis(input(d.clone(), "Summary: True peak: Peak: 1..2 dBFS")).unwrap_err(),
        AssemblyError::NonFiniteMeasurement
    );
    for log in [
        "Summary: I: 20.01 LUFS",
        "Summary: True peak: Peak: -150.01 dBFS",
        "Summary: True peak: Peak: 30.01 dBFS",
        "Summary: LRA: 100.01 LU",
        "S: 20.01",
    ] {
        assert_eq!(
            assemble_analysis(input(d.clone(), log)).unwrap_err(),
            AssemblyError::SchemaValidation,
            "{log}"
        );
    }
}

fn run_process(command: &mut Command, data: Vec<u8>) -> Output {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let feeder = thread::spawn(move || stdin.write_all(&data));
    let output = child.wait_with_output().unwrap();
    let feed = feeder.join().unwrap();
    assert!(
        output.status.success(),
        "subprocess failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    feed.expect("subprocess did not receive complete input");
    output
}

fn ffmpeg_log(ffmpeg: &str, pcm: &[u8], channels: usize, level: &str) -> String {
    let mut command = Command::new(ffmpeg);
    command.args([
        "-nostdin",
        "-hide_banner",
        "-nostats",
        "-loglevel",
        level,
        "-threads",
        "1",
        "-filter_threads",
        "1",
        "-f",
        "f32le",
        "-ar",
        "16000",
        "-ac",
        &channels.to_string(),
        "-i",
        "pipe:0",
        "-af",
        "ebur128=peak=true:framelog=verbose",
        "-f",
        "null",
        "-",
    ]);
    let log = String::from_utf8(run_process(&mut command, pcm.to_vec()).stderr).unwrap();
    assert!(log.contains("Summary:") && log.contains("True peak:"));
    if level == "verbose" {
        assert!(log.contains(" S:"));
    }
    assert!(log.len() <= MAX_EBUR128_LOG_BYTES);
    log
}

fn assert_close(actual: &Value, expected: &Value, path: &str) {
    match (actual, expected) {
        (Value::Number(a), Value::Number(b)) => {
            let (a, b) = (a.as_f64().unwrap(), b.as_f64().unwrap());
            assert!((a - b).abs() <= 0.000002, "{path}: {a} != {b}");
        }
        (Value::Array(a), Value::Array(b)) => {
            assert_eq!(a.len(), b.len(), "{path}");
            for (index, (a, b)) in a.iter().zip(b).enumerate() {
                assert_close(a, b, &format!("{path}[{index}]"));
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

// Run with --ignored and MINT_NODE_ORACLE and MINT_TEST_FFMPEG set.
#[test]
#[ignore = "requires Node 22+, installed tsx, and FFmpeg with ebur128"]
fn actual_node_and_ffmpeg_assembly_parity() {
    let node = std::env::var("MINT_NODE_ORACLE").expect("set MINT_NODE_ORACLE");
    let ffmpeg = std::env::var("MINT_TEST_FFMPEG").expect("set MINT_TEST_FFMPEG");
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    let script = r#"
import { readFileSync } from 'node:fs';
import { createHash } from 'node:crypto';
import { MultichannelDescriptors, SAMPLE_RATE } from './services/analysis-rs/tests/fixtures/node/analysis-dsp.mts';
import { parseLoudness } from './services/analysis-rs/tests/fixtures/node/analysis-engine.mts';
import { analysisSchema, ANALYSIS_VERSION, ANALYSIS_ALGORITHM } from './packages/core/src/analysis.ts';
const request = JSON.parse(readFileSync(0, 'utf8'));
const pcm = Buffer.from(request.pcm);
const descriptors = new MultichannelDescriptors(request.channels, request.seconds, request.seconds + 1);
for (let i = 0; i < pcm.length; i += 701) descriptors.push(pcm.subarray(i, i + 701));
const measured = descriptors.finish();
const fingerprint = {sha256: createHash('sha256').update(pcm).digest('hex'), bytes: pcm.length, mtimeMs: 1234.5};
const loudnesses = request.logs.map(parseLoudness);
const results = loudnesses.map(loudness => {
  const value = {
    version: ANALYSIS_VERSION, algorithm: ANALYSIS_ALGORITHM, fingerprint,
    measuredAt: '2024-02-29T12:34:56.123Z', ...measured,
    integratedLufs: loudness.integratedLufs,
    truePeakDbtp: loudness.truePeakDbtp,
    lraLu: loudness.lraLu ?? null,
    shortTermMaxLufs: loudness.shortTermMaxLufs ?? measured.shortTermMaxLufs ?? null,
    crestFactorDb: measured.crestFactorDb ?? null,
    provenance: {engine: 'ffmpeg+mint-dsp-v2', sampleRate: SAMPLE_RATE, notes: [
      'Full-file SHA-256; EBU R128 integrated loudness, loudness range (LRA), short-term max, and oversampled true peak from ffmpeg.',
      `Silence threshold -60 dBFS; all-channel peak waveform, RMS energy, and MixRamp fade contours at ${SAMPLE_RATE} Hz.`,
      'Spectral/rhythm estimates use the strongest channel, avoiding phase-cancellation false silence.',
      'Tempo uses multi-band spectral flux onset autocorrelation with beatgrid phase alignment and stability scoring.',
      'Key uses harmonic-weighted HPCP correlation against Krumhansl-Kessler profiles with Camelot and Open Key notation.',
      'Timbre, 12-band Bark energy, 13 MFCCs, and genre/mood classification sample frames across intro, body, and outro.',
      ...(loudness.integratedLufs === null ? ['Integrated loudness unavailable or below EBU gating floor.'] : []),
    ]},
  };
  const parsed = analysisSchema.safeParse(value);
  return parsed.success ? parsed.data : null;
});
console.log(JSON.stringify({fingerprint, loudnesses, results}));
"#;

    for (kind, channels, seconds) in [
        ("silence", 1, 1),
        ("tone", 1, 1),
        ("antiphase", 2, 1),
        ("pulses", 1, 4),
    ] {
        let bytes = pcm(kind, channels, seconds);
        let real_log = ffmpeg_log(&ffmpeg, &bytes, channels, "info");
        let verbose_log = ffmpeg_log(&ffmpeg, &bytes, channels, "verbose");
        let huge = "9".repeat(400);
        let finite_huge = format!("1{}", "0".repeat(308));
        let logs = vec![
            real_log,
            verbose_log,
            String::new(),
            "S: -70.0 Summary: I: -70 LUFS LRA: 0 LU True peak: Peak: -inf dBFS".into(),
            "frame S: -69.999 S: -11.405 S: -30 Summary: I: -14.2 LUFS LRA: 6.4 LU True peak: Peak: -0.8 dBFS".into(),
            "AS: -1 _S: -2 S: -40 Summary: I: -8 LUFS".into(),
            "Summary: I: -9 LUFS True peak: Peak: -3 dBFS\nSummary: I: -69.9 LUFS True peak: Peak: -1 dBFS".into(),
            "Summary: I: 1..2 LUFS I: -8 LUFS LRA: -1 LU".into(),
            "Summary: True peak: Peak: 1..2 dBFS Peak: -1 dBFS".into(),
            "Summary: I: .5 LUFS LRA: -0 LU True peak: Peak: -.5 dBFS".into(),
            "S: -0.015".into(),
            "S: -0.005".into(),
            "S: 0.005".into(),
            "S: -69.999 Summary: I: -70.000000000001 LUFS".into(),
            "Summary: I: -6 LUFS True peak: Peak: -1 dBFS\nSummary: missing".into(),
            "Summary: I: 20 LUFS LRA: 100 LU True peak: Peak: 30 dBFS S: 20".into(),
            "Summary: I: 20.01 LUFS".into(),
            "Summary: True peak: Peak: -150 dBFS".into(),
            "Summary: True peak: Peak: -150.01 dBFS".into(),
            "Summary: LRA: 100.01 LU".into(),
            "Summary: I:\u{feff}-2\u{2028}LUFS S:\u{a0}-4.5".into(),
            "Summary: I:\u{85}-2 LUFS S:\u{85}-4.5".into(),
            format!("Summary: I: {huge} LUFS"),
            format!("Summary: I: -{huge} LUFS LRA: {huge} LU S: {huge}"),
            format!("S: {finite_huge}"),
        ];
        let request = json!({"pcm": bytes, "channels": channels, "seconds": seconds, "logs": logs});
        let mut command = Command::new(&node);
        command
            .current_dir(root)
            .env("TSX_DISABLE_CACHE", "1")
            .args(["--import", "tsx", "--input-type=module", "-e", script]);
        let output = run_process(&mut command, serde_json::to_vec(&request).unwrap());
        let oracle: Value = serde_json::from_slice(&output.stdout).unwrap();
        if kind == "pulses" {
            assert!(oracle["loudnesses"][1]["shortTermMaxLufs"]
                .as_f64()
                .is_some_and(|value| value > -70.0));
        }
        let hash = oracle["fingerprint"]["sha256"].as_str().unwrap();
        let descriptors = measure(&bytes, channels, seconds);
        for (index, log) in logs.iter().enumerate() {
            let mut candidate = input(descriptors.clone(), log);
            candidate.fingerprint = VerifiedFingerprint {
                sha256: hash,
                bytes: bytes.len() as u64,
                mtime_ms: 1234.5,
            };
            let actual = assemble_analysis(candidate);
            let expected = &oracle["results"][index];
            if expected.is_null() {
                assert!(actual.is_err(), "{kind}, log {index}: expected rejection");
            } else {
                let result = actual.unwrap_or_else(|e| panic!("{kind}, log {index}: {e}"));
                let value = result.as_json();
                for key in [
                    "integratedLufs",
                    "truePeakDbtp",
                    "lraLu",
                    "shortTermMaxLufs",
                ] {
                    assert_eq!(value[key], expected[key], "{kind}, log {index}: {key}");
                }
                assert_close(value, expected, &format!("{kind}, log {index}"));
                assert_eq!(
                    result,
                    ValidatedAnalysis::from_json_str(&serde_json::to_string(value).unwrap())
                        .unwrap()
                );
            }
        }
    }
}
