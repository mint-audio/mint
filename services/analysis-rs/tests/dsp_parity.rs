#[path = "../src/dsp.rs"]
#[allow(dead_code)]
mod dsp;

use dsp::{AudioDescriptors, DspError, MultichannelDescriptors, TemporalDescriptors, SAMPLE_RATE};
use serde_json::Value;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static MAX_DIFFERENCE: AtomicU64 = AtomicU64::new(0);

fn sample(fixture: &str, i: usize, channel: usize, rate: u32) -> f32 {
    let t = i as f64 / f64::from(rate);
    let value = match fixture {
        "silence" => 0.0,
        "tone" => {
            if !(0.2..0.8).contains(&t) {
                0.0
            } else {
                0.5 * (2.0 * std::f64::consts::PI * 1000.0 * t).sin()
            }
        }
        "antiphase" => {
            (if channel == 0 { 1.0 } else { -1.0 })
                * 0.4
                * (2.0 * std::f64::consts::PI * 1000.0 * t).sin()
        }
        "pulses" => {
            if i % 8000 < 1280 {
                0.5 * (2.0 * std::f64::consts::PI * 1000.0 * t).sin()
            } else {
                0.0
            }
        }
        "short" => 0.25,
        "rate-tone" => {
            0.5 * (2.0 * std::f64::consts::PI * 440.0 * i as f64 / f64::from(rate)).sin()
        }
        "vocal" | "spoken" => {
            let envelope = (0.5 + 0.5 * (2.0 * std::f64::consts::PI * 4.0 * t).sin()).powi(2);
            envelope
                * (0.14 * (2.0 * std::f64::consts::PI * 640.0 * t).sin()
                    + 0.14 * (2.0 * std::f64::consts::PI * 800.0 * t).sin()
                    + 0.14 * (2.0 * std::f64::consts::PI * 1000.0 * t).sin()
                    + 0.14 * (2.0 * std::f64::consts::PI * 1150.0 * t).sin()
                    + 0.14 * (2.0 * std::f64::consts::PI * 1450.0 * t).sin())
        }
        "chord" => {
            let envelope = 0.55 + 0.4 * (2.0 * std::f64::consts::PI * 4.0 * t).sin();
            envelope
                * (0.18 * (2.0 * std::f64::consts::PI * 261.63 * t).sin()
                    + 0.16 * (2.0 * std::f64::consts::PI * 329.63 * t).sin()
                    + 0.14 * (2.0 * std::f64::consts::PI * 392.0 * t).sin())
        }
        "noise" => {
            let x = (i as u32)
                .wrapping_mul(1_664_525)
                .wrapping_add(1_013_904_223);
            (f64::from(x) / 4294967295.0 - 0.5) * 0.6
        }
        "metal" | "metal-pulses" => {
            let mut x = (i as u32).wrapping_add(0x9e3779b9);
            x = (x ^ (x >> 16)).wrapping_mul(0x7feb352d);
            x = (x ^ (x >> 15)).wrapping_mul(0x846ca68b);
            x ^= x >> 16;
            (f64::from(x) / 4294967295.0 - 0.5)
                * 1.6
                * if fixture == "metal-pulses" && i % 8000 >= 2500 {
                    0.1
                } else {
                    1.0
                }
        }
        "transition" => {
            if i < 2048 {
                0.0
            } else {
                0.3 * (2.0 * std::f64::consts::PI * 93.75 * t).sin()
            }
        }
        "asymmetric" => {
            if channel == 0 {
                if i < 3000 {
                    0.0
                } else {
                    0.25 * (2.0 * std::f64::consts::PI * 300.0 * t).sin()
                }
            } else if i > 14000 {
                0.0
            } else {
                0.5 * (2.0 * std::f64::consts::PI * 600.0 * t).sin()
            }
        }
        _ => unreachable!(),
    };
    value as f32
}
fn run(fixture: &str, seconds: f64, channels: usize, chunk: usize) -> TemporalDescriptors {
    run_config(fixture, seconds, channels, chunk, SAMPLE_RATE, seconds)
}
fn run_config(
    fixture: &str,
    seconds: f64,
    channels: usize,
    chunk: usize,
    rate: u32,
    duration: f64,
) -> TemporalDescriptors {
    let count = (seconds * f64::from(rate)) as usize;
    let mut bytes = Vec::new();
    for i in 0..count {
        for channel in 0..channels {
            bytes.extend_from_slice(&sample(fixture, i, channel, rate).to_le_bytes());
        }
    }
    let mut d = MultichannelDescriptors::new(channels, duration, seconds + 1.0, rate).unwrap();
    for part in bytes.chunks(chunk) {
        d.push(part).unwrap();
    }
    d.finish().unwrap()
}
fn close(actual: f64, expected: &Value, path: &str) {
    let expected = expected
        .as_f64()
        .unwrap_or_else(|| panic!("{path} is not a number: {expected}"));
    let difference = (actual - expected).abs();
    MAX_DIFFERENCE.fetch_max(difference.to_bits(), Ordering::Relaxed);
    assert!(
        difference <= 0.000002,
        "{path}: Rust {actual}, Node {expected}"
    );
}
fn optional(actual: Option<f64>, expected: &Value, path: &str) {
    match actual {
        Some(value) => close(value, expected, path),
        None => assert!(expected.is_null(), "{path}: expected null, got {expected}"),
    }
}
fn compare(r: &TemporalDescriptors, n: &Value) {
    for (name, value) in [
        ("durationSec", r.duration_sec),
        ("leadingSilenceSec", r.leading_silence_sec),
        ("trailingSilenceSec", r.trailing_silence_sec),
    ] {
        close(value, &n[name], name);
    }
    optional(r.crest_factor_db, &n["crestFactorDb"], "crestFactorDb");
    optional(
        r.short_term_max_lufs,
        &n["shortTermMaxLufs"],
        "shortTermMaxLufs",
    );
    for (name, value) in [
        ("rms", r.rms),
        ("peak", r.peak),
        ("dynamicRangeDb", r.dynamic_range_db),
        ("zeroCrossingRate", r.zero_crossing_rate),
        ("spectralCentroidHz", r.spectral_centroid_hz),
        ("spectralRolloffHz", r.spectral_rolloff_hz),
        ("spectralFlux", r.spectral_flux),
        ("spectralFlatness", r.spectral_flatness),
    ] {
        close(value, &n["energy"][name], name);
    }
    for (i, &v) in r.waveform.iter().enumerate() {
        close(v, &n["waveform"][i], "waveform");
    }
    let t = &n["tempo"];
    optional(r.tempo.bpm, &t["bpm"], "bpm");
    optional(
        r.tempo.beat_interval_sec,
        &t["beatIntervalSec"],
        "beatIntervalSec",
    );
    close(r.tempo.confidence, &t["confidence"], "tempo confidence");
    close(
        r.tempo.tempo_stability,
        &t["tempoStability"],
        "tempo stability",
    );
    close(
        r.tempo.first_downbeat_sec,
        &t["firstDownbeatSec"],
        "downbeat",
    );
    assert_eq!(r.tempo.time_signature, t["timeSignature"].as_str().unwrap());
    let k = &n["key"];
    assert_eq!(r.key.name.as_deref(), k["name"].as_str());
    assert_eq!(r.key.camelot.as_deref(), k["camelot"].as_str());
    assert_eq!(r.key.open_key.as_deref(), k["openKey"].as_str());
    assert_eq!(r.key.scale, k["scale"].as_str());
    close(r.key.confidence, &k["confidence"], "key confidence");
    let s = &n["structure"];
    for (name, value) in [
        ("introEndSec", r.structure.intro_end_sec),
        ("outroStartSec", r.structure.outro_start_sec),
        ("firstPeakSec", r.structure.first_peak_sec),
    ] {
        close(value, &s[name], name);
    }
    for (name, values) in [
        ("fadeInContourDb", &r.structure.fade_in_contour_db),
        ("fadeOutContourDb", &r.structure.fade_out_contour_db),
    ] {
        assert_eq!(values.len(), s[name].as_array().unwrap().len());
        for (i, &v) in values.iter().enumerate() {
            close(v, &s[name][i], name);
        }
        let c = &n["classification"];
        for (name, value) in [
            ("valence", r.classification.valence),
            ("arousal", r.classification.arousal),
            ("danceability", r.classification.danceability),
        ] {
            close(value, &c[name], name);
        }
        let voice = &r.classification.voice_instrumental;
        assert_eq!(
            voice.label,
            c["voiceInstrumental"]["label"].as_str().unwrap()
        );
        close(
            voice.vocal_presence,
            &c["voiceInstrumental"]["vocalPresence"],
            "vocal presence",
        );
        close(
            voice.confidence,
            &c["voiceInstrumental"]["confidence"],
            "voice confidence",
        );
        assert_eq!(
            r.classification.genres.len(),
            c["genres"].as_array().unwrap().len()
        );
        for (i, genre) in r.classification.genres.iter().enumerate() {
            assert_eq!(genre.name, c["genres"][i]["name"].as_str().unwrap());
            assert_eq!(genre.subgenre, c["genres"][i]["subgenre"].as_str());
            close(
                genre.confidence,
                &c["genres"][i]["confidence"],
                "genre confidence",
            );
        }
        assert_eq!(
            r.classification.moods.len(),
            c["moods"].as_array().unwrap().len()
        );
        for (i, mood) in r.classification.moods.iter().enumerate() {
            assert_eq!(mood.name, c["moods"][i]["name"].as_str().unwrap());
            close(
                mood.confidence,
                &c["moods"][i]["confidence"],
                "mood confidence",
            );
        }
        assert_eq!(
            r.similarity.method,
            n["similarity"]["method"].as_str().unwrap()
        );
        close(
            r.similarity.confidence,
            &n["similarity"]["confidence"],
            "similarity confidence",
        );
        let expected_vector = n["similarity"]["vector"].as_array().unwrap();
        assert_eq!(r.similarity.vector.len(), expected_vector.len());
        for (i, &v) in r.similarity.vector.iter().enumerate() {
            close(v, &expected_vector[i], &format!("vector[{i}]"));
        }
    }
}

// Run with --ignored and MINT_NODE_ORACLE set to the Node 22+ executable.
#[test]
#[ignore = "requires Node 22+ with --experimental-transform-types"]
fn actual_node_temporal_parity() {
    let node = std::env::var("MINT_NODE_ORACLE").unwrap_or_else(|_| "node".to_string());
    let root_override = std::env::var_os("MINT_REPO_ROOT");
    let root = root_override
        .as_deref()
        .map(std::path::Path::new)
        .unwrap_or_else(|| {
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .unwrap()
                .parent()
                .unwrap()
        });
    let script = r#"
import { MultichannelDescriptors, estimateKey, estimateTempo } from './services/analysis-rs/tests/fixtures/node/analysis-dsp.mts';
function sample(name,i,ch) {
 const t=i/16000;
 switch(name) {
 case 'silence': return 0;
 case 'tone': return t<0.2||t>=0.8 ? 0 : 0.5*Math.sin(2*Math.PI*1000*t);
 case 'antiphase': return (ch===0?1:-1)*0.4*Math.sin(2*Math.PI*1000*t);
 case 'pulses': return i%8000<1280 ? 0.5*Math.sin(2*Math.PI*1000*t) : 0;
 case 'short': return 0.25;
 case 'vocal': case 'spoken': return (0.5+0.5*Math.sin(2*Math.PI*4*t))**2*(0.14*Math.sin(2*Math.PI*640*t)+0.14*Math.sin(2*Math.PI*800*t)+0.14*Math.sin(2*Math.PI*1000*t)+0.14*Math.sin(2*Math.PI*1150*t)+0.14*Math.sin(2*Math.PI*1450*t));
 case 'chord': return (0.55+0.4*Math.sin(2*Math.PI*4*t))*(0.18*Math.sin(2*Math.PI*261.63*t)+0.16*Math.sin(2*Math.PI*329.63*t)+0.14*Math.sin(2*Math.PI*392*t));
 case 'noise': return ((Math.imul(i,1664525)+1013904223)>>>0)/4294967295*0.6-0.3;
 case 'metal': case 'metal-pulses': {let x=(i+0x9e3779b9)>>>0; x=Math.imul(x^(x>>>16),0x7feb352d); x=Math.imul(x^(x>>>15),0x846ca68b); x=(x^(x>>>16))>>>0; return (x/4294967295-0.5)*1.6*(name==='metal-pulses'&&i%8000>=2500?0.1:1);}
 case 'transition': return i<2048?0:0.3*Math.sin(2*Math.PI*93.75*t);
 case 'asymmetric': return ch===0 ? (i<3000?0:0.25*Math.sin(2*Math.PI*300*t)) : (i>14000?0:0.5*Math.sin(2*Math.PI*600*t));
 }
}
const cases=[['silence',1,1],['tone',1,1],['antiphase',1,2],['pulses',4,1],['short',0.1,1],['asymmetric',1,2],['chord',4,1],['noise',2,1],['transition',1,1],['vocal',4,1],['spoken',2,1],['short',0.01,1],['metal',4,1],['metal-pulses',4,1]];
const results=cases.map(([name,sec,channels])=>{
 const b=Buffer.alloc(sec*16000*channels*4);
 for(let i=0;i<sec*16000;i++) for(let c=0;c<channels;c++) b.writeFloatLE(sample(name,i,c),(i*channels+c)*4);
 const d=new MultichannelDescriptors(channels,sec,sec+1);
 for(let i=0;i<b.length;i+=701) d.push(b.subarray(i,i+701));
 return d.finish();
});
const chroma=[1,.05,.4,.05,.8,.35,.05,.9,.05,.3,.05,.25];
const profiles=[[6.35,2.23,3.48,2.33,4.38,4.09,2.52,5.19,2.39,3.66,2.29,2.88],
 [6.33,2.68,3.52,5.38,2.6,3.53,2.54,4.75,3.98,2.69,3.34,3.17]];
const keys=profiles.flatMap(p=>Array.from({length:12},(_,root)=>estimateKey(p.map((_,i)=>p[(i+12-root)%12]))));
const levels=Array.from({length:600},(_,i)=>i%10===0?1:0);
const flux=levels.map((_,i)=>i%13===0?0.25:0);
const rateCases=[[8000,1,1],[11025,1,1],[16000,1,120]];
const rateResults=rateCases.map(([rate,sec,duration])=>{
 const b=Buffer.alloc(sec*rate*4);
 for(let i=0;i<sec*rate;i++) b.writeFloatLE(0.5*Math.sin(2*Math.PI*440*i/rate),i*4);
 const d=new MultichannelDescriptors(1,duration,sec+1,rate);
 for(let i=0;i<b.length;i+=701) d.push(b.subarray(i,i+701));
 return d.finish();
});
console.log(JSON.stringify({results,rateResults,key:estimateKey(chroma),keys,tempo:estimateTempo(levels,flux)}));
"#;
    let output = Command::new(node)
        .current_dir(root)
        .args([
            "--experimental-transform-types",
            "--input-type=module",
            "-e",
            script,
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "Node oracle failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let oracle: Value = serde_json::from_slice(&output.stdout).unwrap();
    for (i, (name, seconds, channels)) in [
        ("silence", 1.0, 1),
        ("tone", 1.0, 1),
        ("antiphase", 1.0, 2),
        ("pulses", 4.0, 1),
        ("short", 0.1, 1),
        ("asymmetric", 1.0, 2),
        ("chord", 4.0, 1),
        ("noise", 2.0, 1),
        ("transition", 1.0, 1),
        ("vocal", 4.0, 1),
        ("spoken", 2.0, 1),
        ("short", 0.01, 1),
        ("metal", 4.0, 1),
        ("metal-pulses", 4.0, 1),
    ]
    .into_iter()
    .enumerate()
    {
        let result = run(name, seconds, channels, 701);
        compare(&result, &oracle["results"][i]);
    }
    for (i, (rate, duration)) in [(8000, 1.0), (11025, 1.0), (16000, 120.0)]
        .into_iter()
        .enumerate()
    {
        compare(
            &run_config("rate-tone", 1.0, 1, 701, rate, duration),
            &oracle["rateResults"][i],
        );
    }
    assert_eq!(
        oracle["results"][9]["classification"]["voiceInstrumental"]["label"],
        "vocal"
    );
    assert_eq!(
        oracle["results"][10]["classification"]["voiceInstrumental"]["label"],
        "spoken-word"
    );
    assert_eq!(
        oracle["results"][12]["classification"]["genres"][0]["name"],
        "Metal"
    );
    let key = dsp::estimate_key(&[
        1.0, 0.05, 0.4, 0.05, 0.8, 0.35, 0.05, 0.9, 0.05, 0.3, 0.05, 0.25,
    ]);
    let n = &oracle["key"];
    assert_eq!(key.name.as_deref(), n["name"].as_str());
    assert_eq!(key.camelot.as_deref(), n["camelot"].as_str());
    assert_eq!(key.open_key.as_deref(), n["openKey"].as_str());
    assert_eq!(key.scale, n["scale"].as_str());
    close(key.confidence, &n["confidence"], "key confidence");
    let profiles = [
        [
            6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88,
        ],
        [
            6.33, 2.68, 3.52, 5.38, 2.6, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17,
        ],
    ];
    for (profile_index, profile) in profiles.iter().enumerate() {
        for root in 0..12 {
            let chroma = std::array::from_fn(|i| profile[(i + 12 - root) % 12]);
            let key = dsp::estimate_key(&chroma);
            let n = &oracle["keys"][profile_index * 12 + root];
            assert_eq!(key.name.as_deref(), n["name"].as_str());
            assert_eq!(key.camelot.as_deref(), n["camelot"].as_str());
            assert_eq!(key.open_key.as_deref(), n["openKey"].as_str());
            assert_eq!(key.scale, n["scale"].as_str());
            close(key.confidence, &n["confidence"], "key confidence");
        }
    }
    let levels: Vec<f64> = (0..600)
        .map(|i| if i % 10 == 0 { 1.0 } else { 0.0 })
        .collect();
    let flux: Vec<f64> = (0..600)
        .map(|i| if i % 13 == 0 { 0.25 } else { 0.0 })
        .collect();
    let tempo = dsp::estimate_tempo(&levels, Some(&flux));
    let n = &oracle["tempo"];
    optional(tempo.bpm, &n["bpm"], "flux bpm");
    optional(
        tempo.beat_interval_sec,
        &n["beatIntervalSec"],
        "flux interval",
    );
    close(tempo.confidence, &n["confidence"], "flux confidence");
    close(
        tempo.tempo_stability,
        &n["tempoStability"],
        "flux stability",
    );
    close(
        tempo.first_downbeat_sec,
        &n["firstDownbeatSec"],
        "flux downbeat",
    );
    assert_eq!(tempo.time_signature, n["timeSignature"].as_str().unwrap());
    eprintln!(
        "Maximum absolute Node/Rust difference: {}",
        f64::from_bits(MAX_DIFFERENCE.load(Ordering::Relaxed))
    );
}

#[test]
fn chunking_tempo_and_phase_inversion() {
    let tone = run("tone", 1.0, 1, 1);
    assert_eq!(tone, run("tone", 1.0, 1, 65536));
    assert!((tone.leading_silence_sec - 0.2).abs() < 0.001);
    assert!(tone.rms > 0.27 && tone.rms < 0.28);
    let phase = run("antiphase", 1.0, 2, 7);
    assert!(phase.rms > 0.28 && phase.waveform.iter().copied().fold(0.0, f64::max) >= 0.4);
    let pulse = run("pulses", 4.0, 1, 701);
    assert_eq!(pulse.tempo.bpm, Some(120.0));
    assert_eq!(
        dsp::estimate_key(&[1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]).name,
        None
    );
}
#[test]
fn input_limits_incomplete_and_cancellation() {
    assert!(matches!(
        AudioDescriptors::new(f64::NAN, 1.0, SAMPLE_RATE),
        Err(DspError::InvalidConfig)
    ));
    assert!(matches!(
        AudioDescriptors::new(f64::MAX, 1.0, SAMPLE_RATE),
        Err(DspError::InvalidConfig)
    ));
    assert!(matches!(
        MultichannelDescriptors::new(9, 1.0, 1.0, SAMPLE_RATE),
        Err(DspError::InvalidConfig)
    ));
    let mut d = AudioDescriptors::new(1.0, 1.0, SAMPLE_RATE).unwrap();
    assert_eq!(
        d.push(&f32::NAN.to_le_bytes()),
        Err(DspError::NonFiniteSample)
    );
    assert_eq!(d.push(&[]), Err(DspError::NonFiniteSample));
    assert!(matches!(d.finish(), Err(DspError::NonFiniteSample)));
    let mut d = AudioDescriptors::new(1.0, 1.0, SAMPLE_RATE).unwrap();
    d.push(&[0, 0, 0]).unwrap();
    assert!(matches!(d.finish(), Err(DspError::EmptyOrIncompleteAudio)));
    let mut d = MultichannelDescriptors::new(2, 1.0, 1.0, SAMPLE_RATE).unwrap();
    d.push(&[0; 7]).unwrap();
    assert!(matches!(d.finish(), Err(DspError::IncompleteChannelFrame)));
    let mut d = AudioDescriptors::new(1.0, 0.001, SAMPLE_RATE).unwrap();
    d.push(&[0; 64]).unwrap();
    assert_eq!(d.push(&[0; 4]), Err(DspError::DurationLimit));
    assert!(matches!(d.finish(), Err(DspError::DurationLimit)));
    let mut d = MultichannelDescriptors::new(2, 1.0, 1.0, SAMPLE_RATE).unwrap();
    let mut frame = [0; 8];
    frame[4..].copy_from_slice(&f32::INFINITY.to_le_bytes());
    assert_eq!(d.push(&frame), Err(DspError::NonFiniteSample));
    assert_eq!(d.push(&[0; 32]), Err(DspError::NonFiniteSample));
    assert!(matches!(d.finish(), Err(DspError::NonFiniteSample)));
    let mut d = MultichannelDescriptors::new(2, 1.0, 1.0, SAMPLE_RATE).unwrap();
    d.push(&[0; 7]).unwrap();
    d.cancel();
    assert_eq!(d.push(&[0; 8]), Err(DspError::Cancelled));
    assert!(matches!(d.finish(), Err(DspError::Cancelled)));

    let mut d = MultichannelDescriptors::new(8, 0.1, 0.1, SAMPLE_RATE).unwrap();
    let frame = [0; 32];
    for _ in 0..1600 {
        d.push(&frame).unwrap();
    }
    assert_eq!(d.push(&frame), Err(DspError::DurationLimit));
    assert_eq!(d.push(&frame), Err(DspError::DurationLimit));
}
