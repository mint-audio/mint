//! mint-dsp-v3 measurements layered on the v2 descriptors.
//!
//! Tier 0 (always on, pure Rust): beats/downbeats/meter, sections, hook,
//! visualizer timeline and Chromaprint. Tier 1 (`ml` feature plus an
//! installed model pack): learned embedding, genre/mood/instrument tags and
//! model-backed attributes. Without the model tier, learned fields are null or
//! empty and attributes are labelled `dsp`.

pub mod frontend;
#[cfg(feature = "ml")]
pub mod ml;
pub mod rhythm;
pub mod sections;

use crate::dsp::{DspError, TemporalDescriptors};
use base64::{engine::general_purpose::STANDARD, Engine};
pub use frontend::{Frontend, BLOCK_SEC};
pub use rhythm::Rhythm;
pub use sections::{Hook, Section};

pub const DSP_TIER: &str = "mint-dsp-v3.0";
pub const MAX_TAGS: usize = 64;

#[derive(Clone, Debug, PartialEq)]
pub struct Tag {
    pub name: String,
    pub kind: &'static str,
    pub score: f64,
    pub source: String,
}

/// Learned outputs from the optional model tier.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModelOutput {
    pub model: String,
    pub embedding: Vec<f32>,
    pub tags: Vec<Tag>,
    pub danceability: Option<f64>,
    pub instrumental: Option<f64>,
    pub acoustic: Option<f64>,
    pub happy: Option<f64>,
    pub sad: Option<f64>,
    pub aggressive: Option<f64>,
    pub relaxed: Option<f64>,
    pub party: Option<f64>,
}

/// A loaded learned tier. Implementations must be cheap to share across
/// analysis slots and must honour `cancel` between model invocations.
pub trait ModelTier: Send + Sync {
    fn id(&self) -> &str;
    fn infer(
        &self,
        excerpts: &[frontend::Excerpt],
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<ModelOutput, String>;
}

#[derive(Clone, Debug, PartialEq)]
pub struct Attributes {
    pub energy: f64,
    pub valence: f64,
    pub danceability: f64,
    pub acousticness: f64,
    pub instrumentalness: f64,
    pub speechiness: f64,
    pub liveness: f64,
    pub source: &'static str,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Timeline {
    pub hop_sec: f64,
    pub loudness: String,
    pub low: String,
    pub mid: String,
    pub high: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Chromaprint {
    pub duration_sec: f64,
    pub fingerprint: String,
}

#[derive(Debug)]
pub struct V3Measurements {
    pub rhythm: Rhythm,
    /// Key from the high-resolution (4096-point) chroma.
    pub key: crate::dsp::Key,
    pub sections: Vec<Section>,
    pub hook: Option<Hook>,
    pub timeline: Option<Timeline>,
    pub chromaprint: Option<Chromaprint>,
    /// Retained for the model tier; dropped after inference.
    pub excerpts: Vec<frontend::Excerpt>,
}

/// Streaming tier-0 analyzer, fed the same PCM as the v2 descriptors.
pub struct Analyzer {
    frontend: Frontend,
}

impl Analyzer {
    pub fn new(channels: usize, duration_hint: f64, max_duration: f64) -> Result<Self, DspError> {
        Ok(Self {
            frontend: Frontend::new(channels, duration_hint, max_duration)?,
        })
    }

    pub fn push(&mut self, bytes: &[u8]) -> Result<(), DspError> {
        self.frontend.push(bytes)
    }

    pub fn finish(self) -> Result<V3Measurements, DspError> {
        let out = self.frontend.finish()?;
        let rhythm = rhythm::track(&out.onset, &out.low_onset, &out.blocks);
        let sections = sections::segment(
            &out.blocks,
            &rhythm.beats,
            &rhythm.downbeats,
            out.duration_sec,
        );
        let hook = sections::hook(&sections, out.duration_sec);
        let mut chroma = [0.0_f64; 12];
        let loudest = out.blocks.iter().map(|b| b.power).fold(0.0_f32, f32::max);
        for block in out.blocks.iter().filter(|b| b.power > loudest * 0.01) {
            for (sum, value) in chroma.iter_mut().zip(block.chroma) {
                *sum += f64::from(value);
            }
        }
        Ok(V3Measurements {
            key: crate::dsp::estimate_key(&chroma),
            timeline: timeline(&out.blocks),
            chromaprint: out.chromaprint.as_ref().map(|fp| Chromaprint {
                duration_sec: rhythm::round3(out.chromaprint_sec),
                fingerprint: encode_u32(fp),
            }),
            rhythm,
            sections,
            hook,
            excerpts: out.excerpts,
        })
    }
}

fn to_db(power: f32) -> f64 {
    if power > 1e-12 {
        10.0 * f64::from(power).log10()
    } else {
        -120.0
    }
}

/// u8 curves: loudness is absolute (-60..0 dBFS), bands are relative to the
/// track's own band maximum (50 dB range) so visualizers stay expressive.
pub fn timeline(blocks: &[frontend::Block]) -> Option<Timeline> {
    if blocks.is_empty() {
        return None;
    }
    let absolute = |db: f64| (((db + 60.0) / 60.0).clamp(0.0, 1.0) * 255.0).round() as u8;
    let relative = |values: Vec<f64>| {
        let max = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let bytes: Vec<u8> = values
            .iter()
            .map(|db| (((db - (max - 50.0)) / 50.0).clamp(0.0, 1.0) * 255.0).round() as u8)
            .collect();
        STANDARD.encode(bytes)
    };
    Some(Timeline {
        hop_sec: BLOCK_SEC,
        loudness: STANDARD.encode(
            blocks
                .iter()
                .map(|b| absolute(to_db(b.power)))
                .collect::<Vec<_>>(),
        ),
        low: relative(blocks.iter().map(|b| to_db(b.low)).collect()),
        mid: relative(blocks.iter().map(|b| to_db(b.mid)).collect()),
        high: relative(blocks.iter().map(|b| to_db(b.high)).collect()),
    })
}

pub fn encode_u32(values: &[u32]) -> String {
    let bytes: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
    STANDARD.encode(bytes)
}

pub fn decode_u32(value: &str) -> Option<Vec<u32>> {
    let bytes = STANDARD.decode(value).ok()?;
    (bytes.len() % 4 == 0).then(|| {
        bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| u32::from_le_bytes(*c))
            .collect()
    })
}

/// IEEE 754 binary16, round-to-nearest-even; non-finite inputs become 0.
pub fn f32_to_f16(value: f32) -> u16 {
    if !value.is_finite() {
        return 0;
    }
    let bits = value.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exp = ((bits >> 23) & 0xff) as i32 - 127 + 15;
    let mant = bits & 0x7f_ffff;
    if exp >= 31 {
        return sign | 0x7bff;
    }
    if exp <= 0 {
        if exp < -10 {
            return sign;
        }
        let m = mant | 0x80_0000;
        let shift = (14 - exp) as u32;
        let half = m >> shift;
        let rem = m & ((1 << shift) - 1);
        let mid = 1 << (shift - 1);
        let rounded = if rem > mid || (rem == mid && half & 1 == 1) {
            half + 1
        } else {
            half
        };
        return sign | rounded as u16;
    }
    let half = ((exp as u32) << 10) | (mant >> 13);
    let rem = mant & 0x1fff;
    let rounded = if rem > 0x1000 || (rem == 0x1000 && half & 1 == 1) {
        half + 1
    } else {
        half
    };
    if rounded >= 0x7c00 {
        sign | 0x7bff
    } else {
        sign | rounded as u16
    }
}

pub fn f16_to_f32(h: u16) -> f32 {
    let sign = if h & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exp = i32::from((h >> 10) & 0x1f);
    let frac = f32::from(h & 0x3ff);
    match exp {
        0 => sign * 2f32.powi(-14) * (frac / 1024.0),
        31 => f32::NAN,
        _ => sign * 2f32.powi(exp - 15) * (1.0 + frac / 1024.0),
    }
}

pub fn encode_f16(values: &[f32]) -> String {
    let bytes: Vec<u8> = values
        .iter()
        .flat_map(|v| f32_to_f16(*v).to_le_bytes())
        .collect();
    STANDARD.encode(bytes)
}

pub fn decode_f16(value: &str, dim: usize) -> Option<Vec<f32>> {
    let bytes = STANDARD.decode(value).ok()?;
    if bytes.len() != dim * 2 {
        return None;
    }
    let out: Vec<f32> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| f16_to_f32(u16::from_le_bytes(*c)))
        .collect();
    out.iter().all(|v| v.is_finite()).then_some(out)
}

fn unit(v: f64) -> f64 {
    if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// Spotify-style 0..1 descriptors. DSP-only values are transparent heuristics
/// over measured features; model outputs replace them where a head exists.
pub fn attributes(
    d: &TemporalDescriptors,
    integrated_lufs: Option<f64>,
    rhythm: &Rhythm,
    model: Option<&ModelOutput>,
) -> Attributes {
    let c = &d.classification;
    let loud = integrated_lufs.map_or_else(|| unit(d.rms * 4.0), |l| unit((l + 30.0) / 25.0));
    let crest = d.crest_factor_db.unwrap_or(d.dynamic_range_db);
    let dsp_energy = unit(0.5 * c.arousal + 0.3 * loud + 0.2 * (1.0 - crest / 24.0));
    let tempo_fit = rhythm.bpm.map_or(0.0, |bpm| {
        unit(1.0 - ((bpm - 118.0).abs() - 18.0).max(0.0) / 50.0)
    });
    let dsp_dance = unit(0.6 * c.danceability + 0.4 * rhythm.confidence * tempo_fit);
    let acoustic_mood = c
        .moods
        .iter()
        .find(|m| m.name == "acoustic")
        .map(|m| m.confidence);
    let dsp_acoustic = acoustic_mood.unwrap_or_else(|| {
        unit(
            0.5 * (1.0 - (d.spectral_centroid_hz - 1200.0) / 2500.0).clamp(0.0, 1.0)
                + 0.3 * unit(crest / 20.0)
                + 0.2 * (1.0 - d.spectral_flatness * 3.0).clamp(0.0, 1.0),
        )
    });
    let vi = &c.voice_instrumental;
    let spoken = vi.label == "spoken-word";
    let speechiness = if spoken {
        unit(0.66 + 0.34 * vi.confidence)
    } else {
        unit(0.04 + 0.2 * vi.vocal_presence * d.zero_crossing_rate * 4.0)
    };
    let liveness = unit(0.08 + 0.25 * d.spectral_flatness + 0.1 * unit(crest / 30.0));
    let mut out = Attributes {
        energy: dsp_energy,
        valence: unit(c.valence),
        danceability: dsp_dance,
        acousticness: dsp_acoustic,
        instrumentalness: unit(1.0 - vi.vocal_presence),
        speechiness,
        liveness,
        source: "dsp",
    };
    if let Some(m) = model {
        out.source = "model";
        if let Some(v) = m.danceability {
            out.danceability = unit(0.8 * v + 0.2 * dsp_dance);
        }
        if let Some(v) = m.instrumental {
            out.instrumentalness = unit(v);
        }
        if let Some(v) = m.acoustic {
            out.acousticness = unit(v);
        }
        if let (Some(happy), Some(sad)) = (m.happy, m.sad) {
            out.valence = unit(0.7 * (0.5 + 0.5 * (happy - sad)) + 0.3 * c.valence);
        }
        if let (Some(aggressive), Some(relaxed)) = (m.aggressive, m.relaxed) {
            let party = m.party.unwrap_or(0.5);
            let learned = unit(0.5 + 0.5 * (0.6 * aggressive + 0.4 * party - relaxed));
            out.energy = unit(0.6 * learned + 0.4 * dsp_energy);
        }
    }
    for value in [
        &mut out.energy,
        &mut out.valence,
        &mut out.danceability,
        &mut out.acousticness,
        &mut out.instrumentalness,
        &mut out.speechiness,
        &mut out.liveness,
    ] {
        *value = rhythm::round3(*value);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn f16_round_trips_typical_embedding_values() {
        for v in [
            0.0_f32, 1.0, -1.0, 0.333, 1e-3, -2.5e-5, 65504.0, 1e6, -7.25,
        ] {
            let back = f16_to_f32(f32_to_f16(v));
            let tolerance = (v.abs() * 1e-3).max(6e-8);
            let expected = v.clamp(-65504.0, 65504.0);
            assert!(
                (back - expected).abs() <= tolerance.max(expected.abs() * 1e-3),
                "{v} -> {back}"
            );
        }
        let encoded = encode_f16(&[0.5, -0.25, 0.125, 1.0]);
        assert_eq!(
            decode_f16(&encoded, 4).unwrap(),
            vec![0.5, -0.25, 0.125, 1.0]
        );
        assert!(decode_f16(&encoded, 3).is_none());
    }

    #[test]
    fn u32_round_trip() {
        let values = [0, 1, u32::MAX, 3_086_176_501];
        assert_eq!(decode_u32(&encode_u32(&values)).unwrap(), values);
    }
}
