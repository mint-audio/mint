//! Measure the v3 engine on real files: wall time, CPU time and peak RSS.
//!
//! Usage: cargo run --release --features ml --example v3_bench -- [--models DIR] FILE...
//! Set FFMPEG_PATH/FFPROBE_PATH to trusted binaries. Prints one JSON line per
//! file; never commit outputs derived from private libraries.

use mint_analysis_lease::decoder::{Limits, Tools};
use mint_analysis_lease::engine::{analyze_v3, SourceFingerprint};
use mint_analysis_lease::v3::ModelTier;
use std::fs::File;
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

fn cpu_seconds() -> f64 {
    let stat = std::fs::read_to_string("/proc/self/stat").unwrap_or_default();
    let fields: Vec<&str> = stat
        .rsplit(')')
        .next()
        .unwrap_or("")
        .split_whitespace()
        .collect();
    let ticks = |i: usize| {
        fields
            .get(i)
            .and_then(|v| v.parse::<f64>().ok())
            .unwrap_or(0.0)
    };
    (ticks(11) + ticks(12)) / 100.0
}

fn peak_rss_mb() -> f64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    status
        .lines()
        .find(|l| l.starts_with("VmHWM:"))
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|v| v.parse::<f64>().ok())
        .map_or(0.0, |kb| kb / 1024.0)
}

#[cfg(feature = "ml")]
fn load_models(dir: &std::path::Path) -> Box<dyn ModelTier> {
    let start = Instant::now();
    let pack = mint_analysis_lease::v3::ml::EffnetPack::load(dir).expect("model pack");
    eprintln!(
        "models loaded in {:.2}s, rss {:.0} MB",
        start.elapsed().as_secs_f64(),
        peak_rss_mb()
    );
    Box::new(pack)
}

#[cfg(not(feature = "ml"))]
fn load_models(dir: &std::path::Path) -> Box<dyn ModelTier> {
    panic!("built without the ml feature: {}", dir.display())
}

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let models: Option<Box<dyn ModelTier>> = if args.first().map(String::as_str) == Some("--models")
    {
        let dir = PathBuf::from(args.get(1).expect("--models DIR"));
        args.drain(..2);
        Some(load_models(&dir))
    } else {
        None
    };
    let tools = Tools {
        ffmpeg: std::env::var_os("FFMPEG_PATH")
            .unwrap_or("/usr/bin/ffmpeg".into())
            .into(),
        ffprobe: std::env::var_os("FFPROBE_PATH")
            .unwrap_or("/usr/bin/ffprobe".into())
            .into(),
    };
    let limits = Limits {
        max_input_bytes: 2 << 30,
        max_pcm_bytes: 1 << 30,
        max_probe_bytes: 1 << 20,
        max_stderr_bytes: 1 << 20,
        max_duration: Duration::from_secs(3600),
        timeout: Duration::from_secs(600),
    };
    for path in args {
        let file = File::open(&path).expect("open");
        let meta = file.metadata().expect("metadata");
        let source = SourceFingerprint {
            bytes: meta.len(),
            mtime_ms: (meta.mtime() * 1000) as f64,
        };
        let (wall, cpu) = (Instant::now(), cpu_seconds());
        let outcome = analyze_v3(
            &file,
            &tools,
            &limits,
            source,
            &AtomicBool::new(false),
            models.as_deref(),
        );
        let (wall, cpu) = (wall.elapsed().as_secs_f64(), cpu_seconds() - cpu);
        match outcome {
            Ok((result, model_error)) => {
                let v = result.as_json();
                let beats: Vec<f64> = v["rhythm"]["beats"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|b| b.as_f64().unwrap())
                    .collect();
                let mut gaps: Vec<f64> = beats.windows(2).map(|w| w[1] - w[0]).collect();
                gaps.sort_by(f64::total_cmp);
                let rhythm_bpm = gaps.get(gaps.len() / 2).map(|g| (600.0 / g).round() / 10.0);
                let tags: Vec<String> = v["tags"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .take(8)
                    .map(|t| format!("{}:{}", t["name"].as_str().unwrap(), t["score"]))
                    .collect();
                println!(
                    "{}",
                    serde_json::json!({
                        "file": PathBuf::from(&path).file_name().unwrap().to_string_lossy(),
                        "durationSec": v["durationSec"], "wallSec": (wall * 100.0).round() / 100.0,
                        "cpuSec": (cpu * 100.0).round() / 100.0, "peakRssMb": peak_rss_mb().round(),
                        "bpm": v["tempo"]["bpm"], "v2Bpm": v["tempo"]["bpm"], "rhythmBpm": rhythm_bpm, "beats": v["rhythm"]["beats"].as_array().unwrap().len(),
                        "beatsPerBar": v["rhythm"]["beatsPerBar"], "rhythmConfidence": v["rhythm"]["confidence"],
                        "sections": v["sections"].as_array().unwrap().iter().map(|s| s["label"].as_str().unwrap()).collect::<String>(),
                        "hook": v["hook"], "key": v["key"]["camelot"], "attributes": v["attributes"],
                        "tags": tags, "embeddingDim": v["embedding"]["dim"], "modelError": model_error,
                        "resultBytes": serde_json::to_string(v).unwrap().len(),
                    })
                );
            }
            Err(error) => println!(
                "{}",
                serde_json::json!({ "file": path, "error": error.to_string() })
            ),
        }
    }
}
