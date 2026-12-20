//! Section segmentation, repetition labels and hook selection.
//!
//! Units are beat-synchronous when the beat grid is usable, otherwise ~1 s.
//! A Gaussian checkerboard kernel over the cosine self-similarity of chroma
//! and timbre gives a novelty curve whose peaks are section boundaries
//! (Foote 2000). Sections are labelled by greedy centroid similarity, so a
//! repeated chorus shares a letter. The hook is a heuristic: the loudest,
//! most-repeated section after the intro. It is not a verified chorus.

use super::frontend::{Block, BLOCK_SEC, TIMBRE};
use super::rhythm::round3;

pub const MAX_SECTIONS: usize = 64;
const MAX_UNITS: usize = 1_500;
const MIN_SECTION_SEC: f64 = 8.0;
const LABEL_SIMILARITY: f64 = 0.85;
/// Typical songs have one section per ~20 s; cap boundaries accordingly.
const SEC_PER_SECTION: f64 = 20.0;
pub const HOOK_SEC: f64 = 20.0;

#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    pub start_sec: f64,
    pub end_sec: f64,
    pub label: char,
    pub energy: f64,
    pub loudness_db: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Hook {
    pub start_sec: f64,
    pub end_sec: f64,
    pub confidence: f64,
}

fn power_db(power: f64) -> f64 {
    if power > 1e-10 {
        (10.0 * power.log10()).clamp(-96.0, 6.0)
    } else {
        -96.0
    }
}

fn normalise(v: &mut [f64]) {
    let norm = v.iter().map(|x| x * x).sum::<f64>().sqrt();
    if norm > 1e-12 {
        for x in v {
            *x /= norm;
        }
    }
}

fn cosine(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

/// Unit boundaries in seconds: beats (merged until under the unit cap) or ~1 s.
fn unit_bounds(beats: &[f64], duration: f64) -> Vec<f64> {
    let mut bounds: Vec<f64> = if beats.len() >= 32 {
        let mut b = vec![0.0];
        b.extend(beats.iter().copied().filter(|&t| t > 0.0 && t < duration));
        b.push(duration);
        b
    } else {
        let n = duration.ceil().max(1.0) as usize;
        (0..=n).map(|i| (i as f64).min(duration)).collect()
    };
    bounds.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
    while bounds.len() > MAX_UNITS + 1 {
        bounds = bounds
            .iter()
            .enumerate()
            .filter(|(i, _)| i % 2 == 0)
            .map(|(_, &t)| t)
            .chain(std::iter::once(duration))
            .collect();
        bounds.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
    }
    bounds
}

fn unit_features(blocks: &[Block], bounds: &[f64]) -> (Vec<Vec<f64>>, Vec<f64>) {
    let mut chroma = Vec::new();
    let mut timbre = Vec::new();
    let mut power = Vec::new();
    for w in bounds.windows(2) {
        let a = ((w[0] / BLOCK_SEC) as usize).min(blocks.len().saturating_sub(1));
        let b = ((w[1] / BLOCK_SEC).ceil() as usize).clamp(a + 1, blocks.len().max(1));
        let slice = &blocks[a.min(blocks.len())..b.min(blocks.len())];
        let n = slice.len().max(1) as f64;
        let mut c = vec![0.0; 12];
        let mut t = vec![0.0; TIMBRE - 1];
        let mut p = 0.0;
        for block in slice {
            for i in 0..12 {
                c[i] += f64::from(block.chroma[i]) / n;
            }
            for i in 1..TIMBRE {
                t[i - 1] += f64::from(block.timbre[i]) / n;
            }
            p += f64::from(block.power) / n;
        }
        normalise(&mut c);
        chroma.push(c);
        timbre.push(t);
        power.push(p);
    }
    // Standardise timbre per dimension so no coefficient dominates.
    let dims = TIMBRE - 1;
    for d in 0..dims {
        let values: Vec<f64> = timbre.iter().map(|t| t[d]).collect();
        let m = values.iter().sum::<f64>() / values.len().max(1) as f64;
        let s = (values.iter().map(|v| (v - m).powi(2)).sum::<f64>() / values.len().max(1) as f64)
            .sqrt()
            .max(1e-9);
        for t in &mut timbre {
            t[d] = (t[d] - m) / s;
        }
    }
    let features = chroma
        .into_iter()
        .zip(timbre)
        .map(|(c, mut t)| {
            normalise(&mut t);
            let mut f: Vec<f64> = c.iter().map(|v| v * 0.6).collect();
            f.extend(t.iter().map(|v| v * 0.8));
            normalise(&mut f);
            f
        })
        .collect();
    (features, power)
}

fn novelty(features: &[Vec<f64>], half: usize) -> Vec<f64> {
    let n = features.len();
    let sigma = half as f64 / 2.0;
    let mut out = vec![0.0; n];
    for (i, value) in out.iter_mut().enumerate().take(n.saturating_sub(1)).skip(1) {
        let mut sum = 0.0;
        for a in 1..=half {
            for b in 1..=half {
                let (Some(l1), Some(l2)) = (i.checked_sub(a), i.checked_sub(b)) else {
                    continue;
                };
                let (r1, r2) = (i + a - 1, i + b - 1);
                if r1 >= n || r2 >= n {
                    continue;
                }
                let g = (-((a * a + b * b) as f64) / (2.0 * sigma * sigma)).exp();
                sum += g
                    * (cosine(&features[l1], &features[l2]) + cosine(&features[r1], &features[r2])
                        - cosine(&features[l1], &features[r2])
                        - cosine(&features[r1], &features[l2]));
            }
        }
        *value = sum.max(0.0);
    }
    out
}

fn snap(time: f64, downbeats: &[f64]) -> f64 {
    downbeats
        .iter()
        .copied()
        .min_by(|a, b| (a - time).abs().total_cmp(&(b - time).abs()))
        .filter(|d| (d - time).abs() <= 2.0)
        .unwrap_or(time)
}

pub fn segment(blocks: &[Block], beats: &[f64], downbeats: &[f64], duration: f64) -> Vec<Section> {
    if blocks.is_empty() || duration <= 0.0 {
        return Vec::new();
    }
    let bounds = unit_bounds(beats, duration);
    let (features, power) = unit_features(blocks, &bounds);
    let n = features.len();
    let unit_sec = duration / n.max(1) as f64;
    let half = ((8.0 / unit_sec).round() as usize).clamp(2, 32);
    let mut cuts = vec![0.0];
    if n > half * 2 {
        let curve = novelty(&features, half);
        let m = curve.iter().sum::<f64>() / n as f64;
        let s = (curve.iter().map(|v| (v - m).powi(2)).sum::<f64>() / n as f64).sqrt();
        let mut peaks: Vec<(usize, f64)> = (1..n - 1)
            .filter(|&i| {
                curve[i] > m + 0.6 * s && curve[i] >= curve[i - 1] && curve[i] >= curve[i + 1]
            })
            .map(|i| (i, curve[i]))
            .collect();
        peaks.sort_by(|a, b| b.1.total_cmp(&a.1));
        let mut chosen: Vec<f64> = Vec::new();
        for (i, _) in peaks {
            let t = snap(bounds[i], downbeats);
            if t >= MIN_SECTION_SEC
                && duration - t >= MIN_SECTION_SEC
                && chosen.iter().all(|c| (c - t).abs() >= MIN_SECTION_SEC)
            {
                chosen.push(t);
                let budget = ((duration / SEC_PER_SECTION).ceil() as usize).clamp(2, MAX_SECTIONS);
                if chosen.len() + 1 >= budget {
                    break;
                }
            }
        }
        chosen.sort_by(f64::total_cmp);
        cuts.extend(chosen);
    }
    cuts.push(duration);

    let unit_of = |t: f64| {
        bounds
            .partition_point(|&b| b <= t)
            .saturating_sub(1)
            .min(n - 1)
    };
    let mut centroids: Vec<(char, Vec<f64>)> = Vec::new();
    let sections: Vec<Section> = cuts
        .windows(2)
        .map(|w| {
            let (a, b) = (unit_of(w[0]), unit_of(w[1] - 1e-6).max(unit_of(w[0])));
            let mut centroid = vec![0.0; features[0].len()];
            let mut p = 0.0;
            for u in a..=b {
                for (c, f) in centroid.iter_mut().zip(&features[u]) {
                    *c += f;
                }
                p += power[u];
            }
            p /= (b - a + 1) as f64;
            normalise(&mut centroid);
            let label = match centroids
                .iter()
                .map(|(l, c)| (*l, cosine(c, &centroid)))
                .max_by(|x, y| x.1.total_cmp(&y.1))
            {
                Some((l, sim)) if sim >= LABEL_SIMILARITY || centroids.len() >= 12 => l,
                _ => {
                    let l = (b'A' + centroids.len() as u8) as char;
                    centroids.push((l, centroid));
                    l
                }
            };
            let db = power_db(p);
            Section {
                start_sec: round3(w[0]),
                end_sec: round3(w[1]),
                label,
                energy: round3(((db + 45.0) / 40.0).clamp(0.0, 1.0)),
                loudness_db: round3(db),
            }
        })
        .collect();
    merge_repeats(sections)
}

/// Adjacent sections that received the same label are one section.
fn merge_repeats(sections: Vec<Section>) -> Vec<Section> {
    let mut out: Vec<Section> = Vec::with_capacity(sections.len());
    for section in sections {
        match out.last_mut() {
            Some(last) if last.label == section.label => {
                let (a, b) = (
                    last.end_sec - last.start_sec,
                    section.end_sec - section.start_sec,
                );
                let total = (a + b).max(1e-9);
                let power = (10f64.powf(last.loudness_db / 10.0) * a
                    + 10f64.powf(section.loudness_db / 10.0) * b)
                    / total;
                last.end_sec = section.end_sec;
                last.loudness_db = round3(power_db(power));
                last.energy = round3(((last.loudness_db + 45.0) / 40.0).clamp(0.0, 1.0));
            }
            _ => out.push(section),
        }
    }
    out
}

pub fn hook(sections: &[Section], duration: f64) -> Option<Hook> {
    if sections.is_empty() || duration < HOOK_SEC + 5.0 {
        return None;
    }
    let count = |label: char| sections.iter().filter(|s| s.label == label).count();
    let max_count = sections.iter().map(|s| count(s.label)).max().unwrap_or(1);
    let max_db = sections
        .iter()
        .map(|s| s.loudness_db)
        .fold(f64::NEG_INFINITY, f64::max);
    let scored: Vec<(f64, &Section)> = sections
        .iter()
        .enumerate()
        .filter(|(_, s)| s.start_sec + HOOK_SEC <= duration + 0.001)
        .map(|(i, s)| {
            let repetition = if max_count > 1 {
                (count(s.label) - 1) as f64 / (max_count - 1) as f64
            } else {
                0.0
            };
            let loudness = (1.0 - (max_db - s.loudness_db) / 12.0).clamp(0.0, 1.0);
            let placement = if i > 0 && s.start_sec >= duration * 0.1 {
                1.0
            } else {
                0.0
            };
            (0.45 * repetition + 0.4 * loudness + 0.15 * placement, s)
        })
        .collect();
    let (best, section) = scored.iter().copied().max_by(|a, b| a.0.total_cmp(&b.0))?;
    let runner_up = scored
        .iter()
        .filter(|(_, s)| s.label != section.label)
        .map(|(v, _)| *v)
        .fold(0.0, f64::max);
    Some(Hook {
        start_sec: section.start_sec,
        end_sec: round3((section.start_sec + HOOK_SEC).min(duration)),
        confidence: round3((0.25 + 0.5 * best + (best - runner_up).max(0.0)).clamp(0.0, 1.0)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(pc: usize, timbre: f32, power: f32) -> Block {
        let mut chroma = [0.05; 12];
        chroma[pc] = 1.0;
        chroma[(pc + 4) % 12] = 0.8;
        chroma[(pc + 7) % 12] = 0.7;
        let mut t = [0.0; TIMBRE];
        for (i, v) in t.iter_mut().enumerate() {
            *v = timbre * (i as f32 + 1.0).sin();
        }
        Block {
            chroma,
            timbre: t,
            power,
            low: power / 3.0,
            mid: power / 3.0,
            high: power / 3.0,
        }
    }

    #[test]
    fn verse_chorus_structure_repeats_labels_and_picks_loud_chorus() {
        // A (verse, quiet) B (chorus, loud) A B, 24 s each.
        let per = (24.0 / BLOCK_SEC) as usize;
        let mut blocks = Vec::new();
        for (pc, timbre, power) in [
            (0, 1.0, 0.002),
            (5, -2.0, 0.05),
            (0, 1.0, 0.002),
            (5, -2.0, 0.05),
        ] {
            blocks.extend(std::iter::repeat_n(block(pc, timbre, power), per));
        }
        let duration = blocks.len() as f64 * BLOCK_SEC;
        let sections = segment(&blocks, &[], &[], duration);
        let labels: String = sections.iter().map(|s| s.label).collect();
        assert_eq!(labels, "ABAB", "{sections:?}");
        let hook = hook(&sections, duration).expect("hook");
        assert_eq!(
            sections
                .iter()
                .find(|s| s.start_sec == hook.start_sec)
                .unwrap()
                .label,
            'B'
        );
        assert!(hook.end_sec - hook.start_sec <= HOOK_SEC + 1e-9);
    }

    #[test]
    fn short_or_empty_input_is_safe() {
        assert!(segment(&[], &[], &[], 0.0).is_empty());
        let blocks = vec![block(0, 0.0, 0.01); 20];
        let sections = segment(&blocks, &[], &[], 20.0 * BLOCK_SEC);
        assert_eq!(sections.len(), 1);
        assert!(hook(&sections, 20.0 * BLOCK_SEC).is_none());
    }
}
