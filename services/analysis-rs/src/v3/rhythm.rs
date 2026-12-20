//! Beat, downbeat and meter tracking from the shared onset envelope.
//!
//! Tempo comes from the prior-weighted autocorrelation of the normalised
//! onset strength. Beats are placed by dynamic programming with a
//! log-interval tightness penalty (Ellis 2007), so tempo drift is tolerated.
//! Downbeats choose the meter (3 or 4) and phase whose beats carry the most
//! low-band onset and harmonic change.

use super::frontend::{frame_time, Block, BLOCK_SEC, FRAME_RATE};

const MIN_BPM: f64 = 40.0;
const MAX_BPM: f64 = 220.0;
const TIGHTNESS: f64 = 100.0;
pub const MAX_BEATS: usize = 16_384;
pub const MAX_DOWNBEATS: usize = 4_096;

#[derive(Clone, Debug, PartialEq)]
pub struct Rhythm {
    pub bpm: Option<f64>,
    /// 0..1 regularity of inter-beat intervals.
    pub stability: f64,
    pub beats: Vec<f64>,
    pub downbeats: Vec<f64>,
    pub beats_per_bar: u8,
    pub confidence: f64,
}

impl Rhythm {
    fn empty() -> Self {
        Self {
            bpm: None,
            stability: 0.0,
            beats: Vec::new(),
            downbeats: Vec::new(),
            beats_per_bar: 4,
            confidence: 0.0,
        }
    }
}

fn mean(values: &[f64]) -> f64 {
    if values.is_empty() {
        0.0
    } else {
        values.iter().sum::<f64>() / values.len() as f64
    }
}

fn std_dev(values: &[f64], mean: f64) -> f64 {
    if values.len() < 2 {
        return 0.0;
    }
    (values.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / values.len() as f64).sqrt()
}

/// Detrended, half-wave rectified, unit-variance onset strength.
fn normalise(onset: &[f32]) -> Vec<f64> {
    let half = (FRAME_RATE / 2.0) as usize;
    let mut prefix = vec![0.0; onset.len() + 1];
    for (i, &v) in onset.iter().enumerate() {
        prefix[i + 1] = prefix[i] + f64::from(v);
    }
    let detrended: Vec<f64> = (0..onset.len())
        .map(|i| {
            let (a, b) = (i.saturating_sub(half), (i + half + 1).min(onset.len()));
            (f64::from(onset[i]) - (prefix[b] - prefix[a]) / (b - a) as f64).max(0.0)
        })
        .collect();
    let m = mean(&detrended);
    let s = std_dev(&detrended, m);
    if s <= 1e-12 {
        return vec![0.0; onset.len()];
    }
    detrended.iter().map(|v| v / s).collect()
}

/// Returns the best beat period in frames (fractional) and a 0..1 clarity.
fn period(o: &[f64]) -> Option<(f64, f64)> {
    let min_lag = (60.0 * FRAME_RATE / MAX_BPM).floor() as usize;
    let max_lag = (60.0 * FRAME_RATE / MIN_BPM).ceil() as usize;
    if o.len() < max_lag * 4 {
        return None;
    }
    let ac_len = (max_lag * 2 + 2).min(o.len() - 1);
    let ac: Vec<f64> = (0..=ac_len)
        .map(|lag| {
            let n = o.len() - lag;
            o[..n]
                .iter()
                .zip(&o[lag..])
                .map(|(a, b)| a * b)
                .sum::<f64>()
                / n as f64
        })
        .collect();
    let zero = ac[0].max(1e-12);
    let score = |lag: usize| {
        let bpm = 60.0 * FRAME_RATE / lag as f64;
        let prior = (-0.5 * ((bpm / 120.0).log2() / 0.9).powi(2)).exp();
        let harmonic = ac.get(lag * 2).copied().unwrap_or(0.0);
        prior * (ac[lag] + 0.5 * harmonic)
    };
    let (best, best_score) = (min_lag..=max_lag.min(ac_len))
        .map(|lag| (lag, score(lag)))
        .max_by(|a, b| a.1.total_cmp(&b.1))?;
    if best_score <= 0.0 {
        return None;
    }
    let refine = if best > min_lag && best < ac_len {
        let (l, c, r) = (score(best - 1), best_score, score(best + 1));
        let denom = l - 2.0 * c + r;
        if denom.abs() > 1e-12 {
            (0.5 * (l - r) / denom).clamp(-0.5, 0.5)
        } else {
            0.0
        }
    } else {
        0.0
    };
    let values: Vec<f64> = (min_lag..=max_lag.min(ac_len)).map(|l| ac[l]).collect();
    let m = mean(&values);
    let clarity = ((ac[best] - m) / zero * 2.0).clamp(0.0, 1.0);
    Some((best as f64 + refine, clarity))
}

fn dynamic_beats(o: &[f64], period: f64) -> Vec<usize> {
    let n = o.len();
    let mut score = vec![0.0; n];
    let mut back = vec![usize::MAX; n];
    let (min_back, max_back) = (
        (period / 2.0).round() as usize,
        (period * 2.0).round() as usize,
    );
    for t in 0..n {
        let mut best = 0.0;
        let mut from = usize::MAX;
        if t >= min_back.max(1) {
            let lo = t.saturating_sub(max_back);
            for (offset, &previous) in score[lo..=(t - min_back.max(1))].iter().enumerate() {
                let tau = lo + offset;
                let gap = (t - tau) as f64;
                let value = previous - TIGHTNESS * (gap / period).ln().powi(2);
                if from == usize::MAX || value > best {
                    best = value;
                    from = tau;
                }
            }
        }
        if from != usize::MAX && best > 0.0 {
            score[t] = o[t] + best;
            back[t] = from;
        } else {
            score[t] = o[t];
        }
    }
    let tail = n.saturating_sub(period.ceil() as usize);
    let Some(mut t) = (tail..n).max_by(|&a, &b| score[a].total_cmp(&score[b])) else {
        return Vec::new();
    };
    let mut beats = vec![t];
    while back[t] != usize::MAX {
        t = back[t];
        beats.push(t);
    }
    beats.reverse();
    beats
}

fn accent(beat_frames: &[usize], low: &[f64], blocks: &[Block]) -> Vec<f64> {
    let chroma_at = |frame: usize| {
        let block = ((frame_time(frame) / BLOCK_SEC) as usize).min(blocks.len().saturating_sub(1));
        blocks.get(block).map(|b| b.chroma)
    };
    beat_frames
        .iter()
        .enumerate()
        .map(|(k, &f)| {
            let a = f.saturating_sub(2);
            let b = (f + 3).min(low.len());
            let bass = low[a..b].iter().copied().fold(0.0, f64::max);
            let change = match (k.checked_sub(1).map(|p| beat_frames[p]), chroma_at(f)) {
                (Some(prev), Some(now)) => chroma_at(prev).map_or(0.0, |before| {
                    let dot: f32 = now.iter().zip(before).map(|(x, y)| x * y).sum();
                    let na: f32 = now.iter().map(|x| x * x).sum::<f32>().sqrt();
                    let nb: f32 = before.iter().map(|x| x * x).sum::<f32>().sqrt();
                    if na * nb > 1e-9 {
                        f64::from(1.0 - dot / (na * nb))
                    } else {
                        0.0
                    }
                }),
                _ => 0.0,
            };
            bass + 2.0 * change
        })
        .collect()
}

fn meter_phase(accent: &[f64], meter: usize) -> (usize, f64) {
    (0..meter)
        .map(|phase| {
            let (mut on, mut off) = (Vec::new(), Vec::new());
            for (k, &a) in accent.iter().enumerate() {
                if k % meter == phase {
                    on.push(a);
                } else {
                    off.push(a);
                }
            }
            (phase, mean(&on) - mean(&off))
        })
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .unwrap_or((0, 0.0))
}

pub fn track(onset: &[f32], low_onset: &[f32], blocks: &[Block]) -> Rhythm {
    let o = normalise(onset);
    let Some((period, clarity)) = period(&o) else {
        return Rhythm::empty();
    };
    let mut frames = dynamic_beats(&o, period);
    if frames.len() < 8 {
        return Rhythm::empty();
    }
    frames.truncate(MAX_BEATS);
    let beats: Vec<f64> = frames.iter().map(|&f| round3(frame_time(f))).collect();
    let mut intervals: Vec<f64> = beats.windows(2).map(|w| w[1] - w[0]).collect();
    intervals.sort_by(f64::total_cmp);
    let median = intervals[intervals.len() / 2];
    // Average the near-median intervals: beat times are quantised to 16 ms frames.
    let steady: Vec<f64> = intervals
        .iter()
        .copied()
        .filter(|i| (i - median).abs() <= median * 0.2)
        .collect();
    let beat_sec = if steady.is_empty() {
        median
    } else {
        mean(&steady)
    };
    let bpm = (beat_sec > 0.0)
        .then(|| 60.0 / beat_sec)
        .filter(|bpm| (MIN_BPM..=MAX_BPM).contains(bpm))
        .map(|bpm| (bpm * 100.0).round() / 100.0);
    let at_beats = mean(&frames.iter().map(|&f| o[f]).collect::<Vec<_>>());
    let overall = mean(&o);
    let salience = ((at_beats - overall) / 2.0).clamp(0.0, 1.0);
    let regularity = {
        let m = mean(&intervals);
        (1.0 - std_dev(&intervals, m) / m.max(1e-9) * 4.0).clamp(0.0, 1.0)
    };
    let confidence = round3((0.4 * salience + 0.3 * clarity + 0.3 * regularity).clamp(0.0, 1.0));

    let low = normalise(low_onset);
    let accents = accent(&frames, &low, blocks);
    let (phase4, score4) = meter_phase(&accents, 4);
    let (phase3, score3) = meter_phase(&accents, 3);
    let (meter, phase) = if score3 > score4 * 1.15 + 0.02 {
        (3, phase3)
    } else {
        (4, phase4)
    };
    let downbeats = beats
        .iter()
        .enumerate()
        .filter(|(k, _)| k % meter == phase)
        .map(|(_, &t)| t)
        .take(MAX_DOWNBEATS)
        .collect();
    Rhythm {
        bpm,
        stability: round3(regularity),
        beats,
        downbeats,
        beats_per_bar: meter as u8,
        confidence,
    }
}

pub fn round3(value: f64) -> f64 {
    (value * 1000.0).round() / 1000.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn click_onset(bpm: f64, seconds: f64, accent_every: usize) -> (Vec<f32>, Vec<f32>) {
        let n = (seconds * FRAME_RATE) as usize;
        let period = 60.0 * FRAME_RATE / bpm;
        let (mut onset, mut low) = (vec![0.01_f32; n], vec![0.01_f32; n]);
        let mut k = 0;
        loop {
            let f = (k as f64 * period + 10.0).round() as usize;
            if f >= n {
                break;
            }
            onset[f] = 1.0;
            if k % accent_every == 0 {
                low[f] = 1.0;
            }
            k += 1;
        }
        (onset, low)
    }

    #[test]
    fn tracks_steady_tempo_and_meter() {
        for (bpm, meter) in [(128.0, 4), (90.0, 4), (150.0, 3)] {
            let (onset, low) = click_onset(bpm, 60.0, meter);
            let rhythm = track(&onset, &low, &[]);
            let measured = rhythm.bpm.expect("tempo");
            assert!((measured - bpm).abs() < 2.0, "{bpm} measured {measured}");
            assert_eq!(rhythm.beats_per_bar as usize, meter, "{bpm}");
            assert!(rhythm.confidence > 0.5, "{bpm} {}", rhythm.confidence);
            let expected = rhythm.beats.len().div_ceil(meter);
            assert!(rhythm.downbeats.len().abs_diff(expected) <= 1);
        }
    }

    #[test]
    fn silence_has_no_beats() {
        let rhythm = track(&vec![0.0; 4000], &vec![0.0; 4000], &[]);
        assert_eq!(rhythm, Rhythm::empty());
    }
}
