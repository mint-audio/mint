//! Pure assembly of v2 results from already-measured PCM and FFmpeg diagnostics.
//!
//! The caller must supply a fingerprint verified against the same stable source,
//! and the actual sample rate used to produce the descriptors. The descriptor
//! type does not retain its rate, so assembly cannot independently verify it.

use crate::dsp::{TemporalDescriptors, SAMPLE_RATE};
use crate::v3::{self, ModelOutput, V3Measurements};
use crate::ValidatedAnalysis;
use serde_json::{json, Value};
use std::fmt;

/// Maximum accepted UTF-8 diagnostic bytes. The caller must bound the log;
/// assembly rejects rather than silently truncating it. This is a byte limit,
/// unlike Node's 16,384 UTF-16-code-unit diagnostic tail.
pub const MAX_EBUR128_LOG_BYTES: usize = 16_384;
const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

/// Caller-verified metadata for the same stable source that produced the PCM.
#[derive(Clone, Copy, Debug)]
pub struct VerifiedFingerprint<'a> {
    /// Full-file SHA-256, encoded as 64 lowercase hexadecimal characters.
    pub sha256: &'a str,
    /// Nonzero byte count, at most JavaScript's maximum safe integer.
    pub bytes: u64,
    /// Finite, nonnegative source mtime in milliseconds.
    pub mtime_ms: f64,
}

/// Measurements and externally verified metadata for one source.
pub struct AssemblyInput<'a> {
    /// Finished `MultichannelDescriptors` output.
    pub descriptors: TemporalDescriptors,
    /// Bounded FFmpeg ebur128 stderr; never used as public diagnostics.
    pub ebur128_log: &'a str,
    pub fingerprint: VerifiedFingerprint<'a>,
    /// UTC datetime accepted by the Node analysis schema.
    pub measured_at: &'a str,
    /// Actual rate supplied to `MultichannelDescriptors::new`.
    pub dsp_sample_rate: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssemblyError {
    InvalidFingerprint,
    InvalidSampleRate,
    LogTooLong,
    NonFiniteMeasurement,
    SchemaValidation,
}

impl fmt::Display for AssemblyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidFingerprint => "invalid source fingerprint",
            Self::InvalidSampleRate => "descriptors must be measured at 16000 Hz",
            Self::LogTooLong => "FFmpeg diagnostic log exceeds 16384 bytes",
            Self::NonFiniteMeasurement => "non-finite analysis measurement",
            Self::SchemaValidation => "assembled analysis failed schema validation",
        })
    }
}

impl std::error::Error for AssemblyError {}

struct Loudness {
    integrated_lufs: Option<f64>,
    true_peak_dbtp: Option<f64>,
    lra_lu: Option<f64>,
    short_term_max_lufs: Option<f64>,
}

// ECMAScript's \s includes BOM but not Unicode NEL.
fn js_whitespace(c: char) -> bool {
    matches!(
        c,
        '\u{0009}'..='\u{000d}'
            | '\u{0020}'
            | '\u{00a0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200a}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202f}'
            | '\u{205f}'
            | '\u{3000}'
            | '\u{feff}'
    )
}

fn skip_whitespace(text: &str) -> &str {
    text.trim_start_matches(js_whitespace)
}

// The Node regexes deliberately accept runs such as "1..2"; Number then
// converts those to NaN. Keep that distinction from a missing regex match.
fn numeric_token(text: &str) -> Option<(&str, &str)> {
    let text = skip_whitespace(text);
    let bytes = text.as_bytes();
    let mut end = usize::from(bytes.first() == Some(&b'-'));
    let digits_start = end;
    while end < bytes.len() && (bytes[end].is_ascii_digit() || bytes[end] == b'.') {
        end += 1;
    }
    (end > digits_start).then(|| (&text[..end], &text[end..]))
}

fn field<'a>(text: &'a str, prefix: &str, suffix: &str) -> Option<&'a str> {
    text.match_indices(prefix).find_map(|(index, _)| {
        let (token, rest) = numeric_token(&text[index + prefix.len()..])?;
        skip_whitespace(rest).starts_with(suffix).then_some(token)
    })
}

fn number(token: &str) -> f64 {
    token.parse().unwrap_or(f64::NAN)
}

fn js_round(value: f64) -> f64 {
    let floor = value.floor();
    if value - floor < 0.5 {
        floor
    } else {
        floor + 1.0
    }
}

fn loudness(log: &str) -> Result<Loudness, AssemblyError> {
    let summary = log.rfind("Summary:").map_or(log, |index| &log[index..]);
    let integrated = field(summary, "I:", "LUFS").map(number);
    let integrated_lufs = integrated.filter(|value| *value > -70.0);
    let true_peak_dbtp = summary.find("True peak:").and_then(|index| {
        field(&summary[index + "True peak:".len()..], "Peak:", "dBFS").map(number)
    });
    let lra_lu = field(summary, "LRA:", "LU")
        .map(number)
        .filter(|value| value.is_finite() && *value >= 0.0);

    let mut short_term_max: Option<f64> = None;
    for (index, _) in log.match_indices("S:") {
        if index > 0 {
            let previous = log.as_bytes()[index - 1];
            if previous.is_ascii_alphanumeric() || previous == b'_' {
                continue;
            }
        }
        if let Some((token, _)) = numeric_token(&log[index + 2..]) {
            let value = number(token);
            if value.is_finite()
                && value > -70.0
                && short_term_max.is_none_or(|current| value > current)
            {
                short_term_max = Some(value);
            }
        }
    }
    let short_term_max_lufs = short_term_max.map(|value| js_round(value * 100.0) / 100.0);
    if integrated_lufs.is_some_and(|v| !v.is_finite())
        || true_peak_dbtp.is_some_and(|v| !v.is_finite())
        || short_term_max_lufs.is_some_and(|v| !v.is_finite())
    {
        return Err(AssemblyError::NonFiniteMeasurement);
    }
    Ok(Loudness {
        integrated_lufs,
        true_peak_dbtp,
        lra_lu,
        short_term_max_lufs,
    })
}

fn finite_descriptors(d: &TemporalDescriptors) -> bool {
    let scalars = [
        d.duration_sec,
        d.leading_silence_sec,
        d.trailing_silence_sec,
        d.rms,
        d.peak,
        d.dynamic_range_db,
        d.zero_crossing_rate,
        d.spectral_centroid_hz,
        d.spectral_rolloff_hz,
        d.spectral_flatness,
        d.spectral_flux,
        d.tempo.confidence,
        d.tempo.tempo_stability,
        d.tempo.first_downbeat_sec,
        d.key.confidence,
        d.structure.intro_end_sec,
        d.structure.outro_start_sec,
        d.structure.first_peak_sec,
        d.classification.valence,
        d.classification.arousal,
        d.classification.danceability,
        d.classification.voice_instrumental.vocal_presence,
        d.classification.voice_instrumental.confidence,
        d.similarity.confidence,
    ];
    scalars
        .iter()
        .chain(d.waveform.iter())
        .chain(d.structure.fade_in_contour_db.iter())
        .chain(d.structure.fade_out_contour_db.iter())
        .chain(d.similarity.vector.iter())
        .chain(d.crest_factor_db.iter())
        .chain(d.short_term_max_lufs.iter())
        .chain(d.tempo.bpm.iter())
        .chain(d.tempo.beat_interval_sec.iter())
        .chain(d.classification.genres.iter().map(|g| &g.confidence))
        .chain(d.classification.moods.iter().map(|m| &m.confidence))
        .all(|value| value.is_finite())
}

/// Assemble a schema-validated v2 result without reading files or running tools.
///
/// The log may contain unavailable measurements (as with FFmpeg's silence
/// floor). Missing or unparsable fields follow Node's null/fallback semantics.
/// The source hash, size, mtime and descriptor sample rate are caller-verified.
pub fn assemble_analysis(input: AssemblyInput<'_>) -> Result<ValidatedAnalysis, AssemblyError> {
    let (result, _) = assemble_value(input)?;
    let text = serde_json::to_string(&result).map_err(|_| AssemblyError::SchemaValidation)?;
    ValidatedAnalysis::from_json_str(&text).map_err(|_| AssemblyError::SchemaValidation)
}

/// Inputs measured only by the v3 engine.
pub struct V3AssemblyInput<'a> {
    pub base: AssemblyInput<'a>,
    pub measurements: &'a V3Measurements,
    pub model: Option<&'a ModelOutput>,
}

/// Assemble a schema-validated `mint-dsp-v3` result: every v2 field plus
/// rhythm, sections, hook, timeline, attributes, fingerprint and learned fields.
pub fn assemble_analysis_v3(
    input: V3AssemblyInput<'_>,
) -> Result<ValidatedAnalysis, AssemblyError> {
    let descriptors = input.base.descriptors.clone();
    let (mut result, integrated_lufs) = assemble_value(input.base)?;
    let m = input.measurements;
    let model = input.model.filter(|m| !m.embedding.is_empty());
    let finite = |values: &[f64]| values.iter().all(|v| v.is_finite());
    if !finite(&m.rhythm.beats)
        || !finite(&m.rhythm.downbeats)
        || !m.rhythm.confidence.is_finite()
        || model.is_some_and(|m| m.embedding.iter().any(|v| !v.is_finite()))
    {
        return Err(AssemblyError::NonFiniteMeasurement);
    }
    let attributes = v3::attributes(&descriptors, integrated_lufs, &m.rhythm, model);
    let object = result
        .as_object_mut()
        .ok_or(AssemblyError::SchemaValidation)?;
    // v3's beat tracker and high-resolution chroma replace the v2 estimates so
    // existing consumers (Smart Fades, smart rules) get the better values.
    if let (Some(bpm), true) = (m.rhythm.bpm, m.rhythm.confidence >= 0.3) {
        object.insert(
            "tempo".into(),
            json!({
                "bpm": bpm,
                "confidence": m.rhythm.confidence,
                "tempoStability": m.rhythm.stability,
                "firstDownbeatSec": m.rhythm.downbeats.first().copied().unwrap_or(0.0),
                "beatIntervalSec": v3::rhythm::round3(60.0 / bpm),
                "timeSignature": if m.rhythm.beats_per_bar == 3 { "3/4" } else { "4/4" },
            }),
        );
    }
    if m.key.name.is_some() || m.key.confidence > 0.0 {
        object.insert(
            "key".into(),
            json!({
                "name": m.key.name,
                "camelot": m.key.camelot,
                "openKey": m.key.open_key,
                "scale": m.key.scale,
                "confidence": m.key.confidence,
            }),
        );
    }
    object.insert("version".into(), json!(3));
    object.insert("algorithm".into(), json!("mint-dsp-v3"));
    if let Some(provenance) = object.get_mut("provenance") {
        provenance["engine"] = json!("ffmpeg+mint-dsp-v3");
        if let Some(notes) = provenance["notes"].as_array_mut() {
            for note in [
                "v3 beats use dynamic-programming tracking over 62.5 Hz log-mel onset strength and replace the v2 tempo; downbeats pick the meter/phase with the strongest bass and harmonic change.",
                "v3 key uses 4096-point chroma (80-4000 Hz) against Krumhansl-Kessler profiles and replaces the v2 key.",
                "v3 sections use checkerboard novelty over chroma/timbre self-similarity; the hook is a loudness/repetition heuristic, not a verified chorus.",
                if model.is_some() {
                    "v3 learned tier: Essentia Discogs-EffNet embedding and classifier heads on up to three 15 s excerpts."
                } else {
                    "v3 learned tier not installed: embedding/tags omitted and attributes derived from DSP heuristics."
                },
            ] {
                if notes.len() < 16 {
                    notes.push(json!(note));
                }
            }
        }
    }
    object.insert(
        "rhythm".into(),
        json!({
            "beats": m.rhythm.beats,
            "downbeats": m.rhythm.downbeats,
            "beatsPerBar": m.rhythm.beats_per_bar,
            "confidence": m.rhythm.confidence,
        }),
    );
    object.insert(
        "sections".into(),
        json!(m
            .sections
            .iter()
            .map(|s| json!({
                "startSec": s.start_sec,
                "endSec": s.end_sec,
                "label": s.label.to_string(),
                "energy": s.energy,
                "loudnessDb": s.loudness_db,
            }))
            .collect::<Vec<_>>()),
    );
    object.insert(
        "hook".into(),
        m.hook.as_ref().map_or(
            Value::Null,
            |h| json!({ "startSec": h.start_sec, "endSec": h.end_sec, "confidence": h.confidence }),
        ),
    );
    object.insert(
        "timeline".into(),
        m.timeline.as_ref().map_or(Value::Null, |t| {
            json!({ "hopSec": t.hop_sec, "loudness": t.loudness, "low": t.low, "mid": t.mid, "high": t.high })
        }),
    );
    object.insert(
        "attributes".into(),
        json!({
            "energy": attributes.energy,
            "valence": attributes.valence,
            "danceability": attributes.danceability,
            "acousticness": attributes.acousticness,
            "instrumentalness": attributes.instrumentalness,
            "speechiness": attributes.speechiness,
            "liveness": attributes.liveness,
            "source": attributes.source,
        }),
    );
    object.insert(
        "chromaprint".into(),
        m.chromaprint.as_ref().map_or(Value::Null, |c| {
            json!({ "algorithm": 2, "durationSec": c.duration_sec, "fingerprint": c.fingerprint })
        }),
    );
    object.insert(
        "embedding".into(),
        model.map_or(Value::Null, |m| {
            json!({
                "model": m.model,
                "dim": m.embedding.len(),
                "encoding": "f16le-base64",
                "vector": v3::encode_f16(&m.embedding),
            })
        }),
    );
    object.insert(
        "tags".into(),
        json!(model
            .map(|m| m
                .tags
                .iter()
                .take(v3::MAX_TAGS)
                .map(|t| json!({
                    "name": t.name, "kind": t.kind, "score": t.score, "source": t.source,
                }))
                .collect::<Vec<_>>())
            .unwrap_or_default()),
    );
    object.insert(
        "tiers".into(),
        json!({ "dsp": v3::DSP_TIER, "ml": model.map(|m| m.model.clone()) }),
    );
    let text = serde_json::to_string(&result).map_err(|_| AssemblyError::SchemaValidation)?;
    ValidatedAnalysis::from_json_str(&text).map_err(|_| AssemblyError::SchemaValidation)
}

fn assemble_value(input: AssemblyInput<'_>) -> Result<(Value, Option<f64>), AssemblyError> {
    let fingerprint = input.fingerprint;
    if fingerprint.sha256.len() != 64
        || !fingerprint
            .sha256
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        || !(1..=MAX_SAFE_INTEGER).contains(&fingerprint.bytes)
        || !fingerprint.mtime_ms.is_finite()
        || fingerprint.mtime_ms < 0.0
    {
        return Err(AssemblyError::InvalidFingerprint);
    }
    if input.dsp_sample_rate != SAMPLE_RATE {
        return Err(AssemblyError::InvalidSampleRate);
    }
    if input.ebur128_log.len() > MAX_EBUR128_LOG_BYTES {
        return Err(AssemblyError::LogTooLong);
    }
    let d = input.descriptors;
    if !finite_descriptors(&d) {
        return Err(AssemblyError::NonFiniteMeasurement);
    }
    let loudness = loudness(input.ebur128_log)?;

    let genres: Vec<_> = d
        .classification
        .genres
        .iter()
        .map(|genre| {
            let mut value = json!({ "name": genre.name, "confidence": genre.confidence });
            if let Some(subgenre) = genre.subgenre {
                value["subgenre"] = json!(subgenre);
            }
            value
        })
        .collect();
    let moods: Vec<_> = d
        .classification
        .moods
        .iter()
        .map(|mood| json!({ "name": mood.name, "confidence": mood.confidence }))
        .collect();

    let mut notes = vec![
        "Full-file SHA-256; EBU R128 integrated loudness, loudness range (LRA), short-term max, and oversampled true peak from ffmpeg.",
        "Silence threshold -60 dBFS; all-channel peak waveform, RMS energy, and MixRamp fade contours at 16000 Hz.",
        "Spectral/rhythm estimates use the strongest channel, avoiding phase-cancellation false silence.",
        "Tempo uses multi-band spectral flux onset autocorrelation with beatgrid phase alignment and stability scoring.",
        "Key uses harmonic-weighted HPCP correlation against Krumhansl-Kessler profiles with Camelot and Open Key notation.",
        "Timbre, 12-band Bark energy, 13 MFCCs, and genre/mood classification sample frames across intro, body, and outro.",
    ];
    if loudness.integrated_lufs.is_none() {
        notes.push("Integrated loudness unavailable or below EBU gating floor.");
    }

    let result = json!({
        "version": 2,
        "algorithm": "mint-dsp-v2",
        "fingerprint": {
            "sha256": fingerprint.sha256,
            "bytes": fingerprint.bytes,
            "mtimeMs": fingerprint.mtime_ms,
        },
        "measuredAt": input.measured_at,
        "durationSec": d.duration_sec,
        "integratedLufs": loudness.integrated_lufs,
        "truePeakDbtp": loudness.true_peak_dbtp,
        "lraLu": loudness.lra_lu,
        "shortTermMaxLufs": loudness.short_term_max_lufs.or(d.short_term_max_lufs),
        "crestFactorDb": d.crest_factor_db,
        "leadingSilenceSec": d.leading_silence_sec,
        "trailingSilenceSec": d.trailing_silence_sec,
        "energy": {
            "rms": d.rms,
            "peak": d.peak,
            "dynamicRangeDb": d.dynamic_range_db,
            "spectralCentroidHz": d.spectral_centroid_hz,
            "spectralRolloffHz": d.spectral_rolloff_hz,
            "spectralFlux": d.spectral_flux,
            "spectralFlatness": d.spectral_flatness,
            "zeroCrossingRate": d.zero_crossing_rate,
        },
        "waveform": d.waveform.as_slice(),
        "tempo": {
            "bpm": d.tempo.bpm,
            "confidence": d.tempo.confidence,
            "tempoStability": d.tempo.tempo_stability,
            "firstDownbeatSec": d.tempo.first_downbeat_sec,
            "beatIntervalSec": d.tempo.beat_interval_sec,
            "timeSignature": d.tempo.time_signature,
        },
        "key": {
            "name": d.key.name,
            "camelot": d.key.camelot,
            "openKey": d.key.open_key,
            "scale": d.key.scale,
            "confidence": d.key.confidence,
        },
        "structure": {
            "introEndSec": d.structure.intro_end_sec,
            "outroStartSec": d.structure.outro_start_sec,
            "firstPeakSec": d.structure.first_peak_sec,
            "fadeInContourDb": d.structure.fade_in_contour_db,
            "fadeOutContourDb": d.structure.fade_out_contour_db,
        },
        "classification": {
            "genres": genres,
            "moods": moods,
            "valence": d.classification.valence,
            "arousal": d.classification.arousal,
            "danceability": d.classification.danceability,
            "voiceInstrumental": {
                "label": d.classification.voice_instrumental.label,
                "vocalPresence": d.classification.voice_instrumental.vocal_presence,
                "confidence": d.classification.voice_instrumental.confidence,
            },
        },
        "similarity": {
            "method": d.similarity.method,
            "vector": d.similarity.vector.as_slice(),
            "confidence": d.similarity.confidence,
        },
        "provenance": {
            "engine": "ffmpeg+mint-dsp-v2",
            "sampleRate": SAMPLE_RATE,
            "notes": notes,
        },
    });
    Ok((result, loudness.integrated_lufs))
}
