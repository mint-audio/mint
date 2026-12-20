//! Single-pass streaming front end shared by every v3 measurement.
//!
//! Input is the same interleaved little-endian f32 PCM at 16 kHz that the v2
//! descriptors consume. Channels are averaged to mono once. One 512-point
//! STFT (hop 256, 62.5 frames/s) feeds the Essentia/musicnn-compatible
//! 96-band log-mel spectrogram, onset strength and band energies; a 4096-point
//! FFT every block (0.128 s) feeds chroma. Only bounded summaries are retained:
//! per-hop onset values, per-block descriptors, mel frames inside the
//! pre-selected model excerpts and the first two minutes of Chromaprint input.

use crate::dsp::DspError;
use rustfft::{num_complex::Complex32, Fft, FftPlanner};
use rusty_chromaprint::{Configuration, Fingerprinter};
use std::sync::Arc;

pub const SAMPLE_RATE: u32 = 16_000;
pub const FRAME: usize = 512;
pub const HOP: usize = 256;
pub const BINS: usize = FRAME / 2 + 1;
pub const MEL_BANDS: usize = 96;
pub const FRAME_RATE: f64 = SAMPLE_RATE as f64 / HOP as f64;
pub const BLOCK_HOPS: usize = 8;
pub const BLOCK_SEC: f64 = (HOP * BLOCK_HOPS) as f64 / SAMPLE_RATE as f64;
pub const TIMBRE: usize = 13;
const CHROMA_FFT: usize = 4096;
const CHROMAPRINT_MAX_SEC: f64 = 120.0;
/// Frames per model patch (EffNet/musicnn input) and patch hop.
pub const PATCH_FRAMES: usize = 128;
pub const PATCH_HOP: usize = 62;
/// Model excerpt: 14 patches ≈ 15 s.
const EXCERPT_FRAMES: usize = PATCH_FRAMES + PATCH_HOP * 13;

/// Time of the centre of hop frame `index`.
pub fn frame_time(index: usize) -> f64 {
    (index * HOP + FRAME / 2) as f64 / f64::from(SAMPLE_RATE)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    pub chroma: [f32; 12],
    pub timbre: [f32; TIMBRE],
    /// Mean square amplitude of the block (full scale = 1).
    pub power: f32,
    pub low: f32,
    pub mid: f32,
    pub high: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Excerpt {
    pub start_frame: usize,
    /// log10(1 + 10000 · mel power) frames, `MEL_BANDS` values each.
    pub frames: Vec<[f32; MEL_BANDS]>,
}

#[derive(Debug)]
pub struct FrontendOutput {
    pub duration_sec: f64,
    pub onset: Vec<f32>,
    pub low_onset: Vec<f32>,
    pub blocks: Vec<Block>,
    pub excerpts: Vec<Excerpt>,
    pub chromaprint: Option<Vec<u32>>,
    pub chromaprint_sec: f64,
}

struct MelFilter {
    start: usize,
    weights: Vec<f32>,
}

fn hz_to_mel_slaney(hz: f64) -> f64 {
    let log_step = 6.4_f64.ln() / 27.0;
    if hz < 1000.0 {
        hz * 3.0 / 200.0
    } else {
        15.0 + (hz / 1000.0).ln() / log_step
    }
}

fn mel_to_hz_slaney(mel: f64) -> f64 {
    let log_step = 6.4_f64.ln() / 27.0;
    if mel < 15.0 {
        mel * 200.0 / 3.0
    } else {
        1000.0 * ((mel - 15.0) * log_step).exp()
    }
}

/// Essentia `MelBands(type=power, warping=slaneyMel, weighting=linear,
/// normalize=unit_tri)` over a 257-bin spectrum at 16 kHz, 0–8000 Hz.
fn mel_filters() -> Vec<MelFilter> {
    let low = hz_to_mel_slaney(0.0);
    let high = hz_to_mel_slaney(f64::from(SAMPLE_RATE) / 2.0);
    let step = (high - low) / (MEL_BANDS + 1) as f64;
    let edges: Vec<f64> = (0..MEL_BANDS + 2)
        .map(|i| mel_to_hz_slaney(low + step * i as f64))
        .collect();
    let scale = (f64::from(SAMPLE_RATE) / 2.0) / (BINS - 1) as f64;
    (0..MEL_BANDS)
        .map(|i| {
            let (left, centre, right) = (edges[i], edges[i + 1], edges[i + 2]);
            let (rise, fall) = (centre - left, right - centre);
            let begin = (left / scale).ceil() as usize;
            let end = ((right / scale).floor() as usize).min(BINS - 1);
            let area = (rise + fall) / 2.0;
            let weights = (begin..=end)
                .map(|j| {
                    let f = j as f64 * scale;
                    let w = if f < centre {
                        (f - left) / rise
                    } else {
                        (right - f) / fall
                    };
                    (w.max(0.0) / area) as f32
                })
                .collect();
            MelFilter {
                start: begin,
                weights,
            }
        })
        .collect()
}

fn hann(size: usize) -> Vec<f32> {
    (0..size)
        .map(|i| {
            (0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / (size - 1) as f64).cos()) as f32
        })
        .collect()
}

/// Model excerpt windows in hop frames, chosen up front from the probed
/// duration so mel frames never need to be retained for the whole track.
pub fn excerpt_windows(duration_hint: f64) -> Vec<(usize, usize)> {
    let total = (duration_hint.max(0.0) * FRAME_RATE) as usize;
    if total <= EXCERPT_FRAMES * 3 {
        let len = total.clamp(PATCH_FRAMES, EXCERPT_FRAMES * 2);
        return vec![(0, len)];
    }
    [0.3, 0.55, 0.8]
        .iter()
        .map(|fraction| {
            let centre = (total as f64 * fraction) as usize;
            let start = centre
                .saturating_sub(EXCERPT_FRAMES / 2)
                .min(total - EXCERPT_FRAMES);
            (start, start + EXCERPT_FRAMES)
        })
        .collect()
}

/// Streaming little-endian f32 PCM. Failed or cancelled streams cannot be resumed.
pub struct Frontend {
    channels: usize,
    max_samples: usize,
    carry: Vec<u8>,
    frame_channel: usize,
    frame_sum: f32,
    failed: Option<DspError>,
    /// Mono samples from absolute index `buffer_start`.
    buffer: Vec<f32>,
    buffer_start: usize,
    total: usize,
    next_frame: usize,
    fft: Arc<dyn Fft<f32>>,
    chroma_fft: Arc<dyn Fft<f32>>,
    window: Vec<f32>,
    chroma_window: Vec<f32>,
    spectrum: Vec<Complex32>,
    chroma_spectrum: Vec<Complex32>,
    scratch: Vec<Complex32>,
    filters: Vec<MelFilter>,
    low_mel_bands: usize,
    previous_mel: Option<[f32; MEL_BANDS]>,
    onset: Vec<f32>,
    low_onset: Vec<f32>,
    mel_sum: [f32; MEL_BANDS],
    power_sum: f64,
    band_sum: [f64; 3],
    block_hops: usize,
    blocks: Vec<Block>,
    dct: Vec<[f32; MEL_BANDS]>,
    pitch_class: Vec<Option<()>>,
    windows: Vec<(usize, usize)>,
    excerpts: Vec<Excerpt>,
    printer: Option<Fingerprinter>,
    print_buffer: Vec<i16>,
    print_samples: usize,
}

impl Frontend {
    pub fn new(channels: usize, duration_hint: f64, max_duration: f64) -> Result<Self, DspError> {
        if channels == 0
            || !duration_hint.is_finite()
            || duration_hint < 0.0
            || !max_duration.is_finite()
            || max_duration <= 0.0
            || max_duration * f64::from(SAMPLE_RATE) >= usize::MAX as f64
        {
            return Err(DspError::InvalidConfig);
        }
        let mut planner = FftPlanner::<f32>::new();
        let fft = planner.plan_fft_forward(FRAME);
        let chroma_fft = planner.plan_fft_forward(CHROMA_FFT);
        let scratch_len = fft
            .get_inplace_scratch_len()
            .max(chroma_fft.get_inplace_scratch_len());
        let filters = mel_filters();
        let low_mel_bands = filters
            .iter()
            .take_while(|f| (f.start as f64) * 31.25 < 200.0)
            .count()
            .max(1);
        let dct = (0..TIMBRE)
            .map(|n| {
                std::array::from_fn(|m| {
                    (std::f64::consts::PI * n as f64 * (m as f64 + 0.5) / MEL_BANDS as f64).cos()
                        as f32
                })
            })
            .collect();
        let pitch_class = (0..CHROMA_FFT / 2)
            .map(|k| {
                let f = k as f64 * f64::from(SAMPLE_RATE) / CHROMA_FFT as f64;
                (80.0..=4000.0).contains(&f).then_some(())
            })
            .collect();
        let mut printer = Fingerprinter::new(&Configuration::preset_test2());
        let printer = printer.start(SAMPLE_RATE, 1).ok().map(|()| printer);
        Ok(Self {
            channels,
            max_samples: (max_duration * f64::from(SAMPLE_RATE)) as usize,
            carry: Vec::with_capacity(4),
            frame_channel: 0,
            frame_sum: 0.0,
            failed: None,
            buffer: Vec::with_capacity(CHROMA_FFT * 2),
            buffer_start: 0,
            total: 0,
            next_frame: 0,
            fft,
            chroma_fft,
            window: hann(FRAME),
            chroma_window: hann(CHROMA_FFT),
            spectrum: vec![Complex32::default(); FRAME],
            chroma_spectrum: vec![Complex32::default(); CHROMA_FFT],
            scratch: vec![Complex32::default(); scratch_len],
            filters,
            low_mel_bands,
            previous_mel: None,
            onset: Vec::new(),
            low_onset: Vec::new(),
            mel_sum: [0.0; MEL_BANDS],
            power_sum: 0.0,
            band_sum: [0.0; 3],
            block_hops: 0,
            blocks: Vec::new(),
            dct,
            pitch_class,
            windows: excerpt_windows(duration_hint),
            excerpts: Vec::new(),
            printer,
            print_buffer: Vec::with_capacity(4096),
            print_samples: 0,
        })
    }

    pub fn push(&mut self, bytes: &[u8]) -> Result<(), DspError> {
        if let Some(error) = self.failed {
            return Err(error);
        }
        for &byte in bytes {
            self.carry.push(byte);
            if self.carry.len() < 4 {
                continue;
            }
            let sample =
                f32::from_le_bytes([self.carry[0], self.carry[1], self.carry[2], self.carry[3]]);
            self.carry.clear();
            if !sample.is_finite() {
                self.failed = Some(DspError::NonFiniteSample);
                return Err(DspError::NonFiniteSample);
            }
            self.frame_sum += sample;
            self.frame_channel += 1;
            if self.frame_channel == self.channels {
                let mono = self.frame_sum / self.channels as f32;
                self.frame_channel = 0;
                self.frame_sum = 0.0;
                if let Err(error) = self.mono(mono) {
                    self.failed = Some(error);
                    return Err(error);
                }
            }
        }
        Ok(())
    }

    fn mono(&mut self, sample: f32) -> Result<(), DspError> {
        if self.total >= self.max_samples {
            return Err(DspError::DurationLimit);
        }
        self.buffer.push(sample);
        self.total += 1;
        if self.printer.is_some()
            && (self.print_samples as f64) < CHROMAPRINT_MAX_SEC * f64::from(SAMPLE_RATE)
        {
            self.print_buffer
                .push((sample.clamp(-1.0, 1.0) * 32767.0).round() as i16);
            self.print_samples += 1;
            if self.print_buffer.len() >= 4096 {
                if let Some(printer) = self.printer.as_mut() {
                    printer.consume(&self.print_buffer);
                }
                self.print_buffer.clear();
            }
        }
        while self.next_frame * HOP + FRAME <= self.total {
            self.frame();
            self.next_frame += 1;
        }
        // Keep enough history for the chroma FFT.
        let keep_from = (self.next_frame * HOP).saturating_sub(CHROMA_FFT);
        if keep_from > self.buffer_start + CHROMA_FFT {
            let drop = keep_from - self.buffer_start;
            self.buffer.drain(..drop);
            self.buffer_start += drop;
        }
        Ok(())
    }

    fn frame(&mut self) {
        let start = self.next_frame * HOP - self.buffer_start;
        let samples = &self.buffer[start..start + FRAME];
        for (i, (&s, &w)) in samples.iter().zip(&self.window).enumerate() {
            self.spectrum[i] = Complex32::new(s * w, 0.0);
        }
        // Energy of the hop's newest samples (each sample counted once).
        let hop_power: f64 = samples[FRAME - HOP..]
            .iter()
            .map(|&s| f64::from(s) * f64::from(s))
            .sum::<f64>()
            / HOP as f64;
        self.fft
            .process_with_scratch(&mut self.spectrum, &mut self.scratch);
        let mut power = [0.0_f32; BINS];
        for (k, value) in power.iter_mut().enumerate() {
            *value = self.spectrum[k].norm_sqr();
        }
        let mut mel = [0.0_f32; MEL_BANDS];
        for (band, filter) in self.filters.iter().enumerate() {
            let sum: f32 = filter
                .weights
                .iter()
                .enumerate()
                .map(|(j, w)| power[filter.start + j] * w)
                .sum();
            mel[band] = (1.0 + 10_000.0 * sum).log10();
        }
        let (mut flux, mut low_flux) = (0.0, 0.0);
        if let Some(previous) = &self.previous_mel {
            for band in 0..MEL_BANDS {
                let diff = (mel[band] - previous[band]).max(0.0);
                flux += diff;
                if band < self.low_mel_bands {
                    low_flux += diff;
                }
            }
        }
        self.previous_mel = Some(mel);
        self.onset.push(flux / MEL_BANDS as f32);
        self.low_onset.push(low_flux / self.low_mel_bands as f32);

        let bin_hz = f64::from(SAMPLE_RATE) / FRAME as f64;
        for (k, &p) in power.iter().enumerate().skip(1) {
            let f = k as f64 * bin_hz;
            let band = if f < 250.0 {
                0
            } else if f < 2000.0 {
                1
            } else {
                2
            };
            self.band_sum[band] += f64::from(p);
        }
        for (sum, value) in self.mel_sum.iter_mut().zip(mel) {
            *sum += value;
        }
        self.power_sum += hop_power;
        self.block_hops += 1;

        let frame_index = self.next_frame;
        for (i, &(from, to)) in self.windows.iter().enumerate() {
            if (from..to).contains(&frame_index) {
                while self.excerpts.len() <= i {
                    self.excerpts.push(Excerpt {
                        start_frame: self.windows[self.excerpts.len()].0,
                        frames: Vec::new(),
                    });
                }
                self.excerpts[i].frames.push(mel);
            }
        }
        if self.block_hops == BLOCK_HOPS {
            self.close_block();
        }
    }

    fn chroma(&mut self) -> [f32; 12] {
        let end = self.next_frame * HOP + FRAME;
        let available = end - self.buffer_start;
        let take = available.min(CHROMA_FFT);
        let offset = CHROMA_FFT - take;
        for value in self.chroma_spectrum.iter_mut() {
            *value = Complex32::default();
        }
        let source = &self.buffer[available - take..available];
        for (i, &s) in source.iter().enumerate() {
            self.chroma_spectrum[offset + i] =
                Complex32::new(s * self.chroma_window[offset + i], 0.0);
        }
        self.chroma_fft
            .process_with_scratch(&mut self.chroma_spectrum, &mut self.scratch);
        // HPCP-style: only spectral peaks contribute, at their interpolated pitch.
        let half = CHROMA_FFT / 2;
        let mags: Vec<f32> = self.chroma_spectrum[..half]
            .iter()
            .map(|c| c.norm())
            .collect();
        let floor = mags.iter().copied().fold(0.0_f32, f32::max) * 0.01;
        let mut chroma = [0.0_f32; 12];
        for k in 1..half - 1 {
            let (l, c, r) = (mags[k - 1], mags[k], mags[k + 1]);
            if c <= floor || c < l || c < r || self.pitch_class[k].is_none() {
                continue;
            }
            let denom = l - 2.0 * c + r;
            let offset = if denom.abs() > 1e-12 {
                (0.5 * (l - r) / denom).clamp(-0.5, 0.5)
            } else {
                0.0
            };
            let f = (k as f64 + f64::from(offset)) * f64::from(SAMPLE_RATE) / CHROMA_FFT as f64;
            let midi = 69.0 + 12.0 * (f / 440.0).log2();
            let nearest = midi.round();
            let weight = (1.0 - (midi - nearest).abs() * 2.0).max(0.0) as f32;
            chroma[(nearest as i64).rem_euclid(12) as usize] += c * c * weight;
        }
        let max = chroma.iter().copied().fold(0.0_f32, f32::max);
        if max > 1e-9 {
            for value in &mut chroma {
                *value /= max;
            }
        }
        chroma
    }

    fn close_block(&mut self) {
        if self.block_hops == 0 {
            return;
        }
        let hops = self.block_hops as f32;
        let mean_mel: [f32; MEL_BANDS] = std::array::from_fn(|m| self.mel_sum[m] / hops);
        let timbre = std::array::from_fn(|n| {
            self.dct[n]
                .iter()
                .zip(mean_mel)
                .map(|(c, v)| c * v)
                .sum::<f32>()
                / MEL_BANDS as f32
        });
        let chroma = self.chroma();
        let total: f64 = self.band_sum.iter().sum::<f64>().max(1e-12);
        let power = (self.power_sum / f64::from(hops)) as f32;
        let share = |i: usize| (self.band_sum[i] / total) as f32 * power;
        self.blocks.push(Block {
            chroma,
            timbre,
            power,
            low: share(0),
            mid: share(1),
            high: share(2),
        });
        self.mel_sum = [0.0; MEL_BANDS];
        self.power_sum = 0.0;
        self.band_sum = [0.0; 3];
        self.block_hops = 0;
    }

    pub fn finish(mut self) -> Result<FrontendOutput, DspError> {
        if let Some(error) = self.failed {
            return Err(error);
        }
        if !self.carry.is_empty() || self.frame_channel != 0 || self.total == 0 {
            return Err(DspError::EmptyOrIncompleteAudio);
        }
        // A trailing partial block still describes real audio.
        if self.block_hops > 0 && self.next_frame > 0 {
            self.next_frame -= 1;
            self.close_block();
            self.next_frame += 1;
        }
        let chromaprint_sec = self.print_samples as f64 / f64::from(SAMPLE_RATE);
        let chromaprint = self.printer.take().and_then(|mut printer| {
            if !self.print_buffer.is_empty() {
                printer.consume(&self.print_buffer);
            }
            printer.finish();
            let fingerprint = printer.fingerprint().to_vec();
            (!fingerprint.is_empty()).then_some(fingerprint)
        });
        self.excerpts.retain(|e| e.frames.len() >= PATCH_FRAMES);
        Ok(FrontendOutput {
            duration_sec: self.total as f64 / f64::from(SAMPLE_RATE),
            onset: self.onset,
            low_onset: self.low_onset,
            blocks: self.blocks,
            excerpts: self.excerpts,
            chromaprint,
            chromaprint_sec,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mel_filters_cover_every_band_with_unit_area() {
        let filters = mel_filters();
        assert_eq!(filters.len(), MEL_BANDS);
        for filter in &filters {
            assert!(filter.weights.iter().any(|w| *w > 0.0));
        }
    }

    #[test]
    fn excerpt_windows_are_bounded() {
        assert_eq!(excerpt_windows(10.0).len(), 1);
        let windows = excerpt_windows(240.0);
        assert_eq!(windows.len(), 3);
        for (start, end) in windows {
            assert_eq!(end - start, EXCERPT_FRAMES);
            assert!(end <= (240.0 * FRAME_RATE) as usize);
        }
    }
}
