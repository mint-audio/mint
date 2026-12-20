//! Unwired port of Mint's streaming PCM descriptor engine.

pub const SAMPLE_RATE: u32 = 16_000;
const FFT: usize = 1024;
const BINS: usize = FFT / 2;
const MEL: usize = 26;
const MFCC: usize = 13;
const BARK_EDGES: [f64; 12] = [
    100., 200., 300., 400., 510., 630., 770., 920., 1080., 1270., 1720., 2700.,
];
const CONTRAST_EDGES: [f64; 7] = [60., 150., 350., 700., 1400., 2800., 8000.];

fn rounded(n: f64) -> f64 {
    (n * 1_000_000.0 + 0.5).floor() / 1_000_000.0
}
fn clamp(n: f64, min: f64, max: f64) -> f64 {
    n.max(min).min(max)
}
fn unit(n: f64) -> f64 {
    clamp(n, 0.0, 1.0)
}
fn normalize<const N: usize>(values: &[f64; N]) -> [f64; N] {
    let sum: f64 = values.iter().sum();
    values.map(|n| if sum == 0.0 { 0.0 } else { n / sum })
}

#[derive(Debug, Clone, PartialEq)]
pub struct Tempo {
    pub bpm: Option<f64>,
    pub confidence: f64,
    pub tempo_stability: f64,
    pub first_downbeat_sec: f64,
    pub beat_interval_sec: Option<f64>,
    pub time_signature: &'static str,
}

pub fn estimate_tempo(levels: &[f64], onset_flux: Option<&[f64]>) -> Tempo {
    let mut empty = Tempo {
        bpm: None,
        confidence: 0.0,
        tempo_stability: 0.0,
        first_downbeat_sec: 0.0,
        beat_interval_sec: None,
        time_signature: "4/4",
    };
    if levels.len() < 60 {
        return empty;
    }
    let onset: Vec<_> = levels
        .iter()
        .enumerate()
        .map(|(i, &v)| {
            (v - if i == 0 { v } else { levels[i - 1] }).max(0.0)
                + onset_flux.and_then(|f| f.get(i)).copied().unwrap_or(0.0) * 0.35
        })
        .collect();
    if onset.iter().map(|v| v * v).sum::<f64>() < 1e-8 {
        return empty;
    }
    let corr = |start: usize, end: usize, lag: usize| {
        let (mut dot, mut a, mut b) = (0.0, 0.0, 0.0);
        for i in start + lag..end {
            dot += onset[i] * onset[i - lag];
            a += onset[i] * onset[i];
            b += onset[i - lag] * onset[i - lag];
        }
        let denominator = (a * b).sqrt();
        dot / if denominator == 0.0 { 1.0 } else { denominator }
    };
    let mut raw = [0.0; 33];
    for (lag, value) in raw.iter_mut().enumerate().skip(5) {
        *value = corr(0, onset.len(), lag);
    }
    let (mut best_lag, mut best_score) = (6, f64::NEG_INFINITY);
    for lag in 6..=30 {
        let double = if lag * 2 <= 32 { raw[lag * 2] } else { 0.0 };
        let half = if lag % 2 == 0 { raw[lag / 2] } else { 0.0 };
        let score = (raw[lag] + 0.12 * double + 0.06 * half) * (1.0 - lag as f64 * 0.002);
        if score > best_score {
            best_lag = lag;
            best_score = score;
        }
    }
    let confidence = clamp(raw[best_lag] * 0.78, 0.0, 1.0);
    if confidence < 0.2 {
        empty.confidence = rounded(confidence);
        return empty;
    }
    let bpm = rounded(1200.0 / best_lag as f64);
    let mid = onset.len() / 2;
    let c1 = corr(0, mid, best_lag);
    let c2 = corr(mid, onset.len(), best_lag);
    let stability = clamp(
        raw[best_lag] * 0.6 + c1.min(c2) / 1e-6_f64.max(c1.max(c2)) * 0.4,
        0.0,
        1.0,
    );
    let (mut best_phase, mut best_phase_score) = (0, -1.0);
    for phase in 0..best_lag {
        let mut sum = 0.0;
        let mut count = 0;
        for &value in onset.iter().skip(phase).step_by(best_lag) {
            sum += value;
            count += 1;
        }
        let avg = if count == 0 { 0.0 } else { sum / count as f64 };
        if avg > best_phase_score {
            best_phase = phase;
            best_phase_score = avg;
        }
    }
    let max_onset = onset.iter().copied().fold(1e-6_f64, f64::max);
    let mut first = best_phase;
    for i in (best_phase..onset.len().min(best_phase + best_lag * 16)).step_by(best_lag) {
        if onset[i] >= max_onset * 0.25 {
            first = i;
            break;
        }
    }
    let meter3 = if best_lag * 3 <= 32 {
        raw[best_lag * 3]
    } else {
        0.0
    };
    let meter4 = if best_lag * 2 <= 32 {
        raw[best_lag * 2]
    } else {
        0.0
    };
    Tempo {
        bpm: Some(bpm),
        confidence: rounded(confidence),
        tempo_stability: rounded(stability),
        first_downbeat_sec: rounded(first as f64 * 0.05),
        beat_interval_sec: Some(rounded(60.0 / bpm)),
        time_signature: if meter3 > meter4 * 1.22 && meter3 > 0.35 {
            "3/4"
        } else {
            "4/4"
        },
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Key {
    pub name: Option<String>,
    pub camelot: Option<String>,
    pub open_key: Option<String>,
    pub scale: Option<&'static str>,
    pub confidence: f64,
}

pub fn estimate_key(chroma: &[f64; 12]) -> Key {
    let mut empty = Key {
        name: None,
        camelot: None,
        open_key: None,
        scale: None,
        confidence: 0.0,
    };
    let sum: f64 = chroma.iter().sum();
    let normalized = chroma.map(|v| if sum != 0.0 { v / sum } else { 0.0 });
    if normalized.iter().filter(|&&v| v > 0.07).count() < 4 {
        return empty;
    }
    let profiles = [
        [
            6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88,
        ],
        [
            6.33, 2.68, 3.52, 5.38, 2.6, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17,
        ],
    ];
    let mut candidates = Vec::with_capacity(24);
    for (scale, profile) in profiles.iter().enumerate() {
        let mean = profile.iter().sum::<f64>() / 12.0;
        for root in 0..12 {
            let (mut dot, mut a, mut b) = (0.0, 0.0, 0.0);
            for i in 0..12 {
                let x = normalized[i] - 1.0 / 12.0;
                let y = profile[(i + 12 - root) % 12] - mean;
                dot += x * y;
                a += x * x;
                b += y * y;
            }
            let denominator = (a * b).sqrt();
            candidates.push((
                dot / if denominator == 0.0 { 1.0 } else { denominator },
                scale,
                root,
            ));
        }
    }
    candidates.sort_by(|a, b| b.0.total_cmp(&a.0));
    let best = candidates[0];
    let confidence = clamp((best.0 - candidates[1].0) * 2.0, 0.0, 1.0) * best.0.max(0.0);
    if confidence < 0.08 {
        empty.confidence = rounded(confidence.min(0.65));
        return empty;
    }
    let pitches = [
        "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
    ];
    let camelot = [
        [8, 3, 10, 5, 12, 7, 2, 9, 4, 11, 6, 1],
        [5, 12, 7, 2, 9, 4, 11, 6, 1, 8, 3, 10],
    ][best.1][best.2];
    let open = (camelot + 4) % 12 + 1;
    let scale = if best.1 == 0 { "major" } else { "minor" };
    Key {
        name: Some(format!("{} {scale}", pitches[best.2])),
        camelot: Some(format!("{camelot}{}", if best.1 == 0 { 'B' } else { 'A' })),
        open_key: Some(format!("{open}{}", if best.1 == 0 { 'd' } else { 'm' })),
        scale: Some(scale),
        confidence: rounded((confidence * 1.15).min(0.85)),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DspError {
    InvalidConfig,
    NonFiniteSample,
    DurationLimit,
    EmptyOrIncompleteAudio,
    IncompleteChannelFrame,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Structure {
    pub intro_end_sec: f64,
    pub outro_start_sec: f64,
    pub first_peak_sec: f64,
    pub fade_in_contour_db: Vec<f64>,
    pub fade_out_contour_db: Vec<f64>,
}
#[derive(Debug, Clone, PartialEq)]
pub struct TemporalDescriptors {
    pub duration_sec: f64,
    pub leading_silence_sec: f64,
    pub trailing_silence_sec: f64,
    pub crest_factor_db: Option<f64>,
    pub short_term_max_lufs: Option<f64>,
    pub rms: f64,
    pub peak: f64,
    pub dynamic_range_db: f64,
    pub zero_crossing_rate: f64,
    pub spectral_centroid_hz: f64,
    pub spectral_rolloff_hz: f64,
    pub spectral_flatness: f64,
    pub spectral_flux: f64,
    pub waveform: [f64; 256],
    pub tempo: Tempo,
    pub key: Key,
    pub structure: Structure,
    pub classification: Classification,
    pub similarity: Similarity,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Similarity {
    pub method: &'static str,
    pub vector: [f64; 64],
    pub confidence: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Genre {
    pub name: &'static str,
    pub subgenre: Option<&'static str>,
    pub confidence: f64,
}
#[derive(Debug, Clone, PartialEq)]
pub struct Mood {
    pub name: &'static str,
    pub confidence: f64,
}
#[derive(Debug, Clone, PartialEq)]
pub struct VoiceInstrumental {
    pub label: &'static str,
    pub vocal_presence: f64,
    pub confidence: f64,
}
#[derive(Debug, Clone, PartialEq)]
pub struct Classification {
    pub genres: Vec<Genre>,
    pub moods: Vec<Mood>,
    pub valence: f64,
    pub arousal: f64,
    pub danceability: f64,
    pub voice_instrumental: VoiceInstrumental,
}

struct SpectralState {
    input: [f64; FFT],
    stride: usize,
    filters: Vec<Vec<f64>>,
    previous: Option<[f64; BINS]>,
    chroma: [f64; 12],
    bark: [f64; 12],
    contrast: [f64; 6],
    mfcc_mean: [f64; MFCC],
    mfcc_m2: [f64; MFCC],
    frames: usize,
    centroid: f64,
    rolloff: f64,
    flatness: f64,
    flux: f64,
    low_flux: f64,
}
impl SpectralState {
    fn new(duration: f64, rate: u32) -> Self {
        let rate = f64::from(rate);
        let total = (duration * rate).round().max(FFT as f64);
        let stride =
            ((total / 450.0 / FFT as f64).floor() * FFT as f64).max((FFT * 2) as f64) as usize;
        let hz_to_mel = |hz: f64| 2595.0 * (1.0 + hz / 700.0).log10();
        let min_mel = hz_to_mel(40.0);
        let max_mel = hz_to_mel(7600.0_f64.min(rate * 0.48));
        let points: [f64; MEL + 2] = std::array::from_fn(|i| {
            let mel = min_mel + (i as f64 / (MEL + 1) as f64) * (max_mel - min_mel);
            700.0 * (10.0_f64.powf(mel / 2595.0) - 1.0)
        });
        let mut filters = vec![vec![0.0; BINS]; MEL];
        for m in 0..MEL {
            let (left, center, right) = (points[m], points[m + 1], points[m + 2]);
            for (k, weight) in filters[m].iter_mut().enumerate().skip(1) {
                let f = k as f64 * rate / FFT as f64;
                *weight = if f >= left && f <= center && center > left {
                    (f - left) / (center - left)
                } else if f > center && f <= right && right > center {
                    (right - f) / (right - center)
                } else {
                    0.0
                };
            }
        }
        Self {
            input: [0.0; FFT],
            stride,
            filters,
            previous: None,
            chroma: [0.0; 12],
            bark: [0.0; 12],
            contrast: [0.0; 6],
            mfcc_mean: [0.0; MFCC],
            mfcc_m2: [0.0; MFCC],
            frames: 0,
            centroid: 0.0,
            rolloff: 0.0,
            flatness: 0.0,
            flux: 0.0,
            low_flux: 0.0,
        }
    }

    fn add(&mut self, rate: u32) {
        use std::f64::consts::PI;
        let mut real = [0.0; FFT];
        let mut imag = [0.0; FFT];
        for (i, &input) in self.input.iter().enumerate() {
            let j = i.reverse_bits() >> (usize::BITS - 10);
            real[j] = input * (0.5 - 0.5 * (2.0 * PI * i as f64 / (FFT - 1) as f64).cos());
        }
        let mut size = 2;
        while size <= FFT {
            for start in (0..FFT).step_by(size) {
                for j in 0..size / 2 {
                    let angle = -2.0 * PI * j as f64 / size as f64;
                    let (a, b) = (start + j, start + j + size / 2);
                    let r = real[b] * angle.cos() - imag[b] * angle.sin();
                    let im = real[b] * angle.sin() + imag[b] * angle.cos();
                    real[b] = real[a] - r;
                    imag[b] = imag[a] - im;
                    real[a] += r;
                    imag[a] += im;
                }
            }
            size *= 2;
        }
        let bins: [f64; BINS] = std::array::from_fn(|i| real[i] * real[i] + imag[i] * imag[i]);
        let (mut mag_sum, mut weighted, mut power_sum, mut log_sum, mut flux, mut low_flux) =
            (0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
        let mut log_mag = [0.0; BINS];
        for i in 1..BINS {
            let frequency = i as f64 * f64::from(rate) / FFT as f64;
            let power = bins[i];
            let mag = power.sqrt();
            mag_sum += mag;
            weighted += frequency * mag;
            power_sum += power;
            log_sum += (power + 1e-12).ln();
            let lm = (10.0 * mag).ln_1p();
            log_mag[i] = lm;
            if let Some(previous) = &self.previous {
                let diff = (lm - previous[i]).max(0.0);
                flux += diff;
                if frequency <= 200.0 {
                    low_flux += diff;
                }
            }
            let bark = BARK_EDGES
                .iter()
                .position(|&edge| frequency <= edge)
                .unwrap_or(11);
            self.bark[bark] += power;
            if (55.0..=4000.0).contains(&frequency) {
                let next = bins.get(i + 1).copied().unwrap_or(0.0);
                let weight = if power >= bins[i - 1] && power >= next {
                    1.35
                } else {
                    0.65
                };
                let midi = (69.0 + 12.0 * (frequency / 440.0).log2() + 0.5).floor() as i32;
                self.chroma[(midi + 120).rem_euclid(12) as usize] += power * weight;
            }
        }
        self.previous = Some(log_mag);
        if power_sum <= 1e-12 {
            return;
        }
        self.frames += 1;
        self.centroid += if mag_sum > 0.0 {
            weighted / mag_sum
        } else {
            0.0
        };
        let mut cumulative = 0.0;
        for (i, &power) in bins.iter().enumerate().skip(1) {
            cumulative += power;
            if cumulative >= power_sum * 0.85 {
                self.rolloff += i as f64 * f64::from(rate) / FFT as f64;
                break;
            }
        }
        let arithmetic = power_sum / (BINS - 1) as f64;
        self.flatness += unit(if arithmetic > 0.0 {
            (log_sum / (BINS - 1) as f64).exp() / arithmetic
        } else {
            0.0
        });
        self.flux += flux / (BINS - 1) as f64;
        self.low_flux += low_flux / (BINS - 1) as f64;
        for c in 0..6 {
            let mut sub = Vec::new();
            for (i, &power) in bins.iter().enumerate().skip(1) {
                let f = i as f64 * f64::from(rate) / FFT as f64;
                if f >= CONTRAST_EDGES[c] && f < CONTRAST_EDGES[c + 1] {
                    sub.push(power);
                }
            }
            if !sub.is_empty() {
                sub.sort_by(f64::total_cmp);
                let valley = sub[(sub.len() as f64 * 0.15).floor() as usize];
                let peak = sub[(sub.len() as f64 * 0.85).floor() as usize];
                self.contrast[c] += unit(((peak + 1e-10) / (valley + 1e-10)).log10() / 4.0);
            }
        }
        let mut log_mel = [0.0; MEL];
        for (m, value) in log_mel.iter_mut().enumerate() {
            let mut sum = 0.0;
            for (k, &power) in bins.iter().enumerate().skip(1) {
                sum += self.filters[m][k] * power;
            }
            *value = sum.max(1e-10).ln();
        }
        for n in 0..MFCC {
            let mut coeff = 0.0;
            for (m, &value) in log_mel.iter().enumerate() {
                coeff += (PI * n as f64 * (m as f64 + 0.5) / MEL as f64).cos() * value;
            }
            coeff /= MEL as f64;
            let delta = coeff - self.mfcc_mean[n];
            self.mfcc_mean[n] += delta / self.frames as f64;
            self.mfcc_m2[n] += delta * (coeff - self.mfcc_mean[n]);
        }
    }
}

/// Streaming little-endian f32 PCM. Failed or cancelled streams cannot be resumed.
pub struct AudioDescriptors {
    duration: f64,
    max_duration: f64,
    rate: u32,
    count: usize,
    carry: Vec<u8>,
    cancelled: bool,
    failed: Option<DspError>,
    sum: f64,
    peak: f64,
    first: Option<usize>,
    last: Option<usize>,
    crossings: usize,
    previous: f64,
    frame_sum: f64,
    half_sec_sum: f64,
    frame_samples: usize,
    half_sec_samples: usize,
    levels: Vec<f64>,
    half_sec_rms: Vec<f64>,
    waveform: [f64; 256],
    spectral: SpectralState,
}
impl AudioDescriptors {
    pub fn new(duration: f64, max_duration: f64, rate: u32) -> Result<Self, DspError> {
        if !duration.is_finite()
            || duration < 0.0
            || !max_duration.is_finite()
            || max_duration <= 0.0
            || rate == 0
            || duration * f64::from(rate) >= usize::MAX as f64
            || max_duration * f64::from(rate) >= usize::MAX as f64
        {
            return Err(DspError::InvalidConfig);
        }
        Ok(Self {
            duration,
            max_duration,
            rate,
            count: 0,
            carry: Vec::with_capacity(4),
            cancelled: false,
            failed: None,
            sum: 0.0,
            peak: 0.0,
            first: None,
            last: None,
            crossings: 0,
            previous: 0.0,
            frame_sum: 0.0,
            half_sec_sum: 0.0,
            frame_samples: ((f64::from(rate) / 20.0).round() as usize).max(1),
            half_sec_samples: ((f64::from(rate) / 2.0).round() as usize).max(1),
            levels: Vec::new(),
            half_sec_rms: Vec::new(),
            waveform: [0.0; 256],
            spectral: SpectralState::new(duration, rate),
        })
    }
    pub fn cancel(&mut self) {
        self.cancelled = true;
    }
    fn sample(&mut self, sample: f32) -> Result<(), DspError> {
        if self.cancelled {
            return Err(DspError::Cancelled);
        }
        if let Some(error) = self.failed {
            return Err(error);
        }
        if !sample.is_finite() {
            return Err(DspError::NonFiniteSample);
        }
        if self.count as f64 >= self.max_duration * f64::from(self.rate) {
            return Err(DspError::DurationLimit);
        }
        let s = f64::from(sample);
        let amplitude = s.abs();
        if amplitude >= 0.001 {
            if self.first.is_none() {
                self.first = Some(self.count);
            }
            self.last = Some(self.count);
        }
        self.peak = self.peak.max(amplitude);
        self.sum += s * s;
        self.frame_sum += s * s;
        self.half_sec_sum += s * s;
        if (s >= 0.0) != (self.previous >= 0.0) {
            self.crossings += 1;
        }
        self.previous = s;
        let bin = ((self.count as f64 / (self.duration * f64::from(self.rate)).max(1.0)) * 256.0)
            .floor()
            .min(255.0) as usize;
        self.waveform[bin] = self.waveform[bin].max(amplitude.min(1.0));
        let offset = self.count % self.spectral.stride;
        if offset < FFT {
            self.spectral.input[offset] = s;
            if offset == FFT - 1 {
                self.spectral.add(self.rate);
            }
        }
        self.count += 1;
        if self.count.is_multiple_of(self.frame_samples) {
            self.levels
                .push((self.frame_sum / self.frame_samples as f64).sqrt());
            self.frame_sum = 0.0;
        }
        if self.count.is_multiple_of(self.half_sec_samples) {
            self.half_sec_rms
                .push((self.half_sec_sum / self.half_sec_samples as f64).sqrt());
            self.half_sec_sum = 0.0;
        }
        Ok(())
    }
    pub fn push(&mut self, bytes: &[u8]) -> Result<(), DspError> {
        if self.cancelled {
            return Err(DspError::Cancelled);
        }
        if let Some(error) = self.failed {
            return Err(error);
        }
        for &byte in bytes {
            self.carry.push(byte);
            if self.carry.len() == 4 {
                let sample = f32::from_le_bytes([
                    self.carry[0],
                    self.carry[1],
                    self.carry[2],
                    self.carry[3],
                ]);
                self.carry.clear();
                if let Err(error) = self.sample(sample) {
                    self.failed = Some(error);
                    return Err(error);
                }
            }
        }
        Ok(())
    }
    pub fn finish(mut self) -> Result<TemporalDescriptors, DspError> {
        if self.cancelled {
            return Err(DspError::Cancelled);
        }
        if let Some(error) = self.failed {
            return Err(error);
        }
        if !self.carry.is_empty() || self.count == 0 {
            return Err(DspError::EmptyOrIncompleteAudio);
        }
        if self.half_sec_sum > 0.0 && self.half_sec_rms.is_empty() {
            self.half_sec_rms
                .push((self.half_sec_sum / self.count as f64).sqrt());
        }
        let duration = self.count as f64 / f64::from(self.rate);
        let rms = (self.sum / self.count as f64).sqrt();
        let dynamic = if rms > 0.0 {
            (20.0 * (self.peak / rms).log10()).max(0.0)
        } else {
            0.0
        };
        let leading = rounded(
            self.first
                .map_or(duration, |n| n as f64 / f64::from(self.rate)),
        );
        let trailing = rounded(self.last.map_or(duration, |n| {
            (self.count - 1 - n) as f64 / f64::from(self.rate)
        }));
        let structure = self.structure(duration, leading, trailing, rms);
        let sf = self.spectral.frames.max(1) as f64;
        let centroid = rounded(self.spectral.centroid / sf);
        let rolloff = rounded(self.spectral.rolloff / sf);
        let flatness = rounded(unit(self.spectral.flatness / sf));
        let flux = rounded((self.spectral.flux / sf).max(0.0));
        let crossings = rounded(unit(self.crossings as f64 / self.count as f64));
        let tempo = estimate_tempo(&self.levels, None);
        let key = estimate_key(&self.spectral.chroma);
        let mfcc_std = self.spectral.mfcc_m2.map(|m2| (m2 / sf).sqrt());
        let contrast = self.spectral.contrast.map(|c| unit(c / sf));
        let active_ratio = if self.levels.is_empty() {
            0.0
        } else {
            self.levels
                .iter()
                .filter(|&&v| v >= rms * 0.25 && v >= 0.002)
                .count() as f64
                / self.levels.len() as f64
        };
        let syllabic = if self.levels.len() < 20 {
            0.0
        } else {
            let mean = self.levels.iter().sum::<f64>() / self.levels.len() as f64;
            if mean < 1e-4 {
                0.0
            } else {
                let mut energy = 0.0;
                for i in 2..self.levels.len() {
                    let band = self.levels[i] - 0.5 * (self.levels[i - 1] + self.levels[i - 2]);
                    energy += band * band;
                }
                unit((energy / (self.levels.len() - 2) as f64).sqrt() / (mean * 1.5))
            }
        };
        let classification = classify(&ClassificationInput {
            rms,
            dynamic_range_db: dynamic,
            bark: &self.spectral.bark,
            centroid,
            flatness,
            flux,
            zero_crossing: crossings,
            mfcc_std: &mfcc_std,
            chroma: &self.spectral.chroma,
            tempo: &tempo,
            key: &key,
            active_ratio,
            syllabic,
            low_flux: self.spectral.low_flux / sf,
        });
        let mut vector = [0.0; 64];
        vector[..12].copy_from_slice(&normalize(&self.spectral.chroma));
        vector[12..24].copy_from_slice(&normalize(&self.spectral.bark));
        for i in 0..MFCC {
            vector[24 + i] = unit((self.spectral.mfcc_mean[i] + 15.0) / 30.0);
            vector[37 + i] = unit(mfcc_std[i] / 5.0);
        }
        vector[50..56].copy_from_slice(&contrast);
        vector[56] = tempo.bpm.map_or(0.0, |bpm| unit(bpm / 220.0));
        vector[57] = tempo.tempo_stability;
        vector[58] = classification.danceability;
        vector[59] = classification.valence;
        vector[60] = classification.arousal;
        vector[61] = classification.voice_instrumental.vocal_presence;
        vector[62] = unit(rms);
        vector[63] = unit(dynamic / 40.0);
        let similarity = Similarity {
            method: "audio-embedding-v2",
            vector: vector.map(rounded),
            confidence: if rms > 0.0001 { 0.78 } else { 0.0 },
        };
        let mut max_short: f64 = 0.0;
        for i in 0..self.half_sec_rms.len() {
            let slice = &self.half_sec_rms[i..(i + 6).min(self.half_sec_rms.len())];
            let st = (slice.iter().map(|v| v * v).sum::<f64>() / slice.len() as f64).sqrt();
            max_short = max_short.max(st);
        }
        Ok(TemporalDescriptors {
            duration_sec: rounded(duration),
            leading_silence_sec: leading,
            trailing_silence_sec: trailing,
            crest_factor_db: (rms > 1e-4).then(|| rounded(dynamic)),
            short_term_max_lufs: (max_short > 1e-4)
                .then(|| rounded(clamp(-0.691 + 20.0 * max_short.log10(), -70.0, 6.0))),
            rms: rounded(rms),
            peak: rounded(self.peak),
            dynamic_range_db: rounded(dynamic),
            zero_crossing_rate: crossings,
            spectral_centroid_hz: centroid,
            spectral_rolloff_hz: rolloff,
            spectral_flatness: flatness,
            spectral_flux: flux,
            waveform: self.waveform.map(rounded),
            tempo,
            key,
            structure,
            classification,
            similarity,
        })
    }
    fn structure(&self, duration: f64, leading: f64, trailing: f64, rms: f64) -> Structure {
        let fallback = [rms];
        let buckets = if self.half_sec_rms.is_empty() {
            &fallback[..]
        } else {
            &self.half_sec_rms
        };
        let to_db = |r: &f64| {
            rounded(if *r > 1e-5 {
                clamp(20.0 * r.log10(), -96.0, 6.0)
            } else {
                -96.0
            })
        };
        let mut active: Vec<f64> = buckets.iter().copied().filter(|r| *r >= 0.002).collect();
        active.sort_by(f64::total_cmp);
        let median = active.get(active.len() / 2).copied().unwrap_or(0.0);
        let peak90 = active
            .get((active.len() as f64 * 0.9).floor() as usize)
            .copied()
            .unwrap_or(0.0);
        let mut intro = leading;
        if median > 0.0 {
            let max = (buckets.len() - 1).min(((duration * 0.35).min(45.0) * 2.0).ceil() as usize);
            for (i, &bucket) in buckets
                .iter()
                .enumerate()
                .take(max + 1)
                .skip((leading * 2.0).floor() as usize)
            {
                if bucket >= median * 0.6 {
                    intro = i as f64 * 0.5;
                    break;
                }
            }
        }
        let active_end = intro.max(duration - trailing);
        let mut outro = active_end;
        if median > 0.0 {
            let min = ((intro * 2.0).ceil() as usize)
                .max(((duration * 0.65).max(duration - 45.0) * 2.0).floor() as usize);
            let max = (buckets.len() - 1).min((active_end * 2.0).floor() as usize);
            if min <= max {
                for i in (min..=max).rev() {
                    if buckets[i] >= median * 0.55 {
                        outro = duration.min((i + 1) as f64 * 0.5);
                        break;
                    }
                }
            }
        }
        let mut first_peak = intro;
        if peak90 > 0.0 {
            for (i, &r) in buckets
                .iter()
                .enumerate()
                .skip((intro * 2.0).floor() as usize)
            {
                if r >= peak90 * 0.85 {
                    first_peak = i as f64 * 0.5;
                    break;
                }
            }
        }
        Structure {
            intro_end_sec: rounded(clamp(intro, 0.0, duration)),
            outro_start_sec: rounded(clamp(outro, intro, duration)),
            first_peak_sec: rounded(clamp(first_peak, 0.0, duration)),
            fade_in_contour_db: buckets.iter().take(30).map(to_db).collect(),
            fade_out_contour_db: buckets
                .iter()
                .skip(buckets.len().saturating_sub(30))
                .map(to_db)
                .collect(),
        }
    }
}

/// Interleaved PCM; channel count and retained envelope size are bounded by configuration.
pub struct MultichannelDescriptors {
    analyzers: Vec<AudioDescriptors>,
    carry: Vec<u8>,
    cancelled: bool,
    failed: Option<DspError>,
}
impl MultichannelDescriptors {
    pub fn new(
        channels: usize,
        duration: f64,
        max_duration: f64,
        rate: u32,
    ) -> Result<Self, DspError> {
        if !(1..=8).contains(&channels) {
            return Err(DspError::InvalidConfig);
        }
        let analyzers = (0..channels)
            .map(|_| AudioDescriptors::new(duration, max_duration, rate))
            .collect::<Result<_, _>>()?;
        Ok(Self {
            analyzers,
            carry: Vec::with_capacity(channels * 4),
            cancelled: false,
            failed: None,
        })
    }
    pub fn cancel(&mut self) {
        self.cancelled = true;
    }
    pub fn push(&mut self, bytes: &[u8]) -> Result<(), DspError> {
        if self.cancelled {
            return Err(DspError::Cancelled);
        }
        if let Some(error) = self.failed {
            return Err(error);
        }
        for &byte in bytes {
            self.carry.push(byte);
            if self.carry.len() == self.analyzers.len() * 4 {
                for (i, analyzer) in self.analyzers.iter_mut().enumerate() {
                    let p = i * 4;
                    let result = analyzer.sample(f32::from_le_bytes([
                        self.carry[p],
                        self.carry[p + 1],
                        self.carry[p + 2],
                        self.carry[p + 3],
                    ]));
                    if let Err(error) = result {
                        self.carry.clear();
                        self.failed = Some(error);
                        return Err(error);
                    }
                }
                self.carry.clear();
            }
        }
        Ok(())
    }
    pub fn finish(self) -> Result<TemporalDescriptors, DspError> {
        if self.cancelled {
            return Err(DspError::Cancelled);
        }
        if let Some(error) = self.failed {
            return Err(error);
        }
        if !self.carry.is_empty() {
            return Err(DspError::IncompleteChannelFrame);
        }
        let channels = self
            .analyzers
            .into_iter()
            .map(AudioDescriptors::finish)
            .collect::<Result<Vec<_>, _>>()?;
        let mut representative = channels[0].clone();
        for channel in &channels[1..] {
            if channel.rms > representative.rms {
                representative = channel.clone();
            }
        }
        let rms =
            (channels.iter().map(|c| c.rms * c.rms).sum::<f64>() / channels.len() as f64).sqrt();
        let peak = channels.iter().map(|c| c.peak).fold(0.0, f64::max);
        let dynamic = if rms != 0.0 {
            (20.0 * (peak / rms).log10()).max(0.0)
        } else {
            0.0
        };
        representative.leading_silence_sec = channels
            .iter()
            .map(|c| c.leading_silence_sec)
            .fold(f64::INFINITY, f64::min);
        representative.trailing_silence_sec = channels
            .iter()
            .map(|c| c.trailing_silence_sec)
            .fold(f64::INFINITY, f64::min);
        representative.crest_factor_db = (rms > 1e-4).then(|| rounded(dynamic));
        representative.rms = rounded(rms);
        representative.peak = peak;
        representative.dynamic_range_db = rounded(dynamic);
        representative.similarity.vector[62] = rounded(unit(rms));
        representative.similarity.vector[63] = rounded(unit(dynamic / 40.0));
        for i in 0..256 {
            representative.waveform[i] = channels.iter().map(|c| c.waveform[i]).fold(0.0, f64::max);
        }
        Ok(representative)
    }
}

struct ClassificationInput<'a> {
    rms: f64,
    dynamic_range_db: f64,
    bark: &'a [f64; 12],
    centroid: f64,
    flatness: f64,
    flux: f64,
    zero_crossing: f64,
    mfcc_std: &'a [f64; MFCC],
    chroma: &'a [f64; 12],
    tempo: &'a Tempo,
    key: &'a Key,
    active_ratio: f64,
    syllabic: f64,
    low_flux: f64,
}
fn classify(input: &ClassificationInput<'_>) -> Classification {
    if input.rms < 1e-4 {
        return Classification {
            genres: vec![],
            moods: vec![],
            valence: 0.0,
            arousal: 0.0,
            danceability: 0.0,
            voice_instrumental: VoiceInstrumental {
                label: "instrumental",
                vocal_presence: 0.0,
                confidence: 1.0,
            },
        };
    }
    let bark = normalize(input.bark);
    let sub_bass = bark[0] + bark[1];
    let bass = bark[2] + bark[3];
    let low_mid = bark[4] + bark[5];
    let vocal_band = bark[6] + bark[7] + bark[8];
    let high_mid = bark[9];
    let presence = bark[10] + bark[11];
    let active_vocal = bark[5..10].iter().filter(|&&v| v > 0.04).count();
    let mfcc_var = input.mfcc_std[1..8].iter().sum::<f64>() / 7.0;
    let formant = unit((active_vocal as f64 - 1.0) / 3.0) * unit(mfcc_var / 1.5);
    let raw_vocal = unit(vocal_band * 0.42 + unit(input.syllabic * 2.2) * 0.38 + formant * 0.20)
        * if input.active_ratio > 0.45 { 1.0 } else { 0.35 };
    let vocal = rounded(if active_vocal >= 2 && input.syllabic > 0.08 {
        unit(raw_vocal * 1.25)
    } else {
        unit(raw_vocal * 0.35)
    });
    let spoken = vocal >= 0.55
        && (input.tempo.confidence < 0.28 || input.key.confidence < 0.1)
        && input.syllabic > 0.22;
    let label = if spoken {
        "spoken-word"
    } else if vocal >= 0.5 {
        "vocal"
    } else {
        "instrumental"
    };
    let voice_confidence = rounded(if label == "instrumental" {
        clamp(1.0 - vocal * 0.9, 0.55, 0.98)
    } else {
        clamp(0.5 + (vocal - 0.5) * 0.95, 0.52, 0.95)
    });
    let bpm = input.tempo.bpm.unwrap_or(0.0);
    let suitability = if (85.0..=145.0).contains(&bpm) {
        1.0 - (bpm - 120.0).abs() / 80.0
    } else if bpm > 145.0 && bpm <= 180.0 {
        0.65
    } else if (65.0..85.0).contains(&bpm) {
        0.55
    } else {
        0.15
    };
    let dance = rounded(unit(
        input.tempo.confidence * 0.38
            + input.tempo.tempo_stability * 0.27
            + suitability
                * if input.tempo.confidence > 0.2 {
                    0.25
                } else {
                    0.05
                }
            + unit(input.low_flux * 3.0 + input.flux * 1.5) * 0.10,
    ));
    let norm_centroid = unit(input.centroid / 3200.0);
    let norm_rms = unit(input.rms / 0.35);
    let norm_flux = unit(input.flux * 4.0);
    let tempo_energy = if bpm != 0.0 {
        unit((bpm - 60.0) / 120.0)
    } else {
        0.2
    };
    let arousal = rounded(unit(
        norm_rms * 0.32
            + norm_flux * 0.28
            + norm_centroid * 0.18
            + tempo_energy * 0.14
            + presence * 0.08,
    ));
    let scale_bonus = match input.key.scale {
        Some("major") => 0.68,
        Some("minor") => 0.32,
        _ => 0.5,
    };
    let valence = rounded(unit(
        scale_bonus * 0.34
            + norm_centroid * 0.24
            + dance * 0.24
            + (1.0 - unit(input.flatness * 2.0)) * 0.18,
    ));
    let electronic = unit(
        input.tempo.tempo_stability * 0.35
            + input.tempo.confidence * 0.30
            + (sub_bass + bass + presence) * 0.20
            + (1.0 - vocal * 0.4) * 0.15,
    ) * if input.tempo.confidence >= 0.35 {
        1.15
    } else {
        0.45
    };
    let electronic_sub = if bpm >= 155.0 {
        "Drum & Bass"
    } else if bpm >= 127.0 && norm_centroid < 0.55 {
        "Techno"
    } else if vocal >= 0.48 {
        "Synthpop"
    } else {
        "House"
    };
    let ambient = unit(
        (1.0 - norm_flux) * 0.38
            + (1.0 - input.tempo.confidence) * 0.32
            + input.active_ratio * 0.18
            + (1.0 - arousal) * 0.12,
    ) * if input.tempo.confidence < 0.4 {
        1.15
    } else {
        0.35
    };
    let pop = unit(vocal * 0.35 + dance * 0.28 + valence * 0.22 + (vocal_band + high_mid) * 0.15)
        * if vocal >= 0.45 { 1.1 } else { 0.6 };
    let hip_hop_tempo = if (68.0..=102.0).contains(&bpm) || (136.0..=165.0).contains(&bpm) {
        0.9
    } else {
        0.35
    };
    let hip_hop = unit(
        (sub_bass + bass) * 0.32
            + vocal * 0.28
            + hip_hop_tempo * 0.22
            + input.tempo.confidence * 0.18,
    ) * if sub_bass + bass > 0.22 || vocal > 0.45 {
        1.0
    } else {
        0.55
    };
    let rock = unit(
        (low_mid + vocal_band + high_mid) * 0.32
            + arousal * 0.28
            + unit(input.flatness * 2.5 + input.zero_crossing * 2.0) * 0.22
            + norm_flux * 0.18,
    ) * if arousal > 0.45 && high_mid + vocal_band > 0.25 {
        1.05
    } else {
        0.5
    };
    let mut genres = vec![
        ("Electronic", Some(electronic_sub), electronic),
        (
            "Ambient",
            Some(if norm_centroid < 0.35 {
                "Drone"
            } else {
                "Chamber"
            }),
            ambient,
        ),
        (
            "Pop",
            if electronic > 0.55 {
                Some("Synthpop")
            } else {
                None
            },
            pop,
        ),
        (
            "Hip-Hop",
            Some(if bpm >= 132.0 {
                "Trap"
            } else if arousal < 0.45 {
                "Lo-Fi"
            } else {
                "Boom Bap"
            }),
            hip_hop,
        ),
        (
            "Rock",
            Some(if vocal >= 0.45 {
                "Indie Rock"
            } else {
                "Post-Rock"
            }),
            rock,
        ),
    ];
    if arousal > 0.65 && input.flatness > 0.18 && high_mid + presence > 0.25 {
        genres.push((
            "Metal",
            None,
            unit(arousal * 0.45 + input.flatness * 1.4 + norm_flux * 0.25),
        ));
    }
    let rnb = unit(
        vocal * 0.38
            + (bass + low_mid) * 0.30
            + (1.0 - unit((bpm - 88.0).abs() / 50.0)) * 0.18
            + (1.0 - input.flatness) * 0.14,
    ) * if vocal >= 0.45 { 1.02 } else { 0.5 };
    let active_chroma = normalize(input.chroma)
        .iter()
        .filter(|&&v| v > 0.065)
        .count();
    let harmonic = unit((active_chroma as f64 - 3.0) / 6.0);
    let dynamic = unit(input.dynamic_range_db / 22.0);
    let jazz = unit(
        harmonic * 0.38
            + dynamic * 0.30
            + (low_mid + vocal_band) * 0.20
            + (1.0 - input.tempo.tempo_stability * 0.5) * 0.12,
    ) * 0.85;
    let classical = unit(
        dynamic * 0.38
            + (1.0 - input.tempo.confidence) * 0.25
            + (1.0 - input.flatness) * 0.22
            + harmonic * 0.15,
    ) * if input.tempo.confidence < 0.45 && vocal < 0.5 {
        0.95
    } else {
        0.45
    };
    let folk =
        unit(vocal_band * 0.34 + (1.0 - sub_bass) * 0.22 + dynamic * 0.22 + vocal * 0.22) * 0.78;
    genres.extend([
        ("R&B", Some("Neo-Soul"), rnb),
        (
            "Jazz",
            if dance > 0.5 {
                Some("Bossa Nova")
            } else {
                None
            },
            jazz,
        ),
        ("Classical", Some("Chamber"), classical),
        ("Folk & Country", None, folk),
    ]);
    genres.sort_by(|a, b| b.2.total_cmp(&a.2));
    let genres = genres
        .into_iter()
        .filter(|v| v.2 >= 0.2)
        .take(3)
        .map(|(name, subgenre, score)| Genre {
            name,
            subgenre,
            confidence: rounded(clamp(score, 0.2, 0.96)),
        })
        .collect();
    let mut moods = [
        (
            "energetic",
            unit(arousal * 0.55 + dance * 0.30 + norm_flux * 0.15),
        ),
        (
            "party",
            unit(dance * 0.55 + arousal * 0.25 + valence * 0.20),
        ),
        (
            "chill",
            unit((1.0 - arousal) * 0.55 + (1.0 - norm_flux) * 0.25 + (1.0 - input.flatness) * 0.20),
        ),
        (
            "focus",
            unit((1.0 - vocal) * 0.45 + (1.0 - norm_flux * 0.6) * 0.30 + input.active_ratio * 0.25),
        ),
        (
            "uplifting",
            unit(valence * 0.55 + arousal * 0.25 + norm_centroid * 0.20),
        ),
        (
            "dark",
            unit((1.0 - valence) * 0.45 + (1.0 - norm_centroid) * 0.35 + (sub_bass + bass) * 0.20),
        ),
        (
            "melancholic",
            unit(
                (1.0 - valence) * 0.50
                    + (1.0 - arousal) * 0.35
                    + if input.key.scale == Some("minor") {
                        0.15
                    } else {
                        0.0
                    },
            ),
        ),
        (
            "aggressive",
            unit(arousal * 0.50 + unit(input.flatness * 2.0) * 0.30 + norm_flux * 0.20)
                * if arousal > 0.6 { 1.0 } else { 0.4 },
        ),
        (
            "acoustic",
            unit(
                (1.0 - sub_bass) * 0.35
                    + unit(input.dynamic_range_db / 20.0) * 0.35
                    + (low_mid + vocal_band) * 0.30,
            ),
        ),
    ];
    moods.sort_by(|a, b| b.1.total_cmp(&a.1));
    let moods = moods
        .into_iter()
        .filter(|v| v.1 >= 0.35)
        .take(3)
        .map(|(name, score)| Mood {
            name,
            confidence: rounded(clamp(score, 0.25, 0.96)),
        })
        .collect();
    Classification {
        genres,
        moods,
        valence,
        arousal,
        danceability: dance,
        voice_instrumental: VoiceInstrumental {
            label,
            vocal_presence: vocal,
            confidence: voice_confidence,
        },
    }
}
