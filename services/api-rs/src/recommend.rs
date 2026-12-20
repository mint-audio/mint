//! Content-based recommendation over stored analysis: learned v3 embeddings when
//! both tracks share a model, otherwise the v2/v3 DSP similarity vector. Pure
//! functions with bounded inputs; callers cap candidate scans.
use serde::Deserialize;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

/// Diversity weight for maximal marginal relevance (1.0 = pure similarity).
const MMR_LAMBDA: f64 = 0.75;
const MAX_PER_ARTIST: usize = 2;
const MIN_SIMILARITY_CONFIDENCE: f64 = 0.1;

#[derive(Clone, Debug)]
pub struct Profile {
    pub id: Uuid,
    pub artist: String,
    embedding: Option<(String, Vec<f32>)>,
    vector: Option<Vec<f64>>,
    pub bpm: Option<f64>,
    pub camelot: Option<(u8, char)>,
    pub energy: Option<f64>,
}

fn unit(mut values: Vec<f32>) -> Option<Vec<f32>> {
    let norm = values
        .iter()
        .map(|v| f64::from(*v) * f64::from(*v))
        .sum::<f64>()
        .sqrt();
    if norm.is_nan() || norm <= 1e-9 {
        return None;
    }
    values
        .iter_mut()
        .for_each(|v| *v = (f64::from(*v) / norm) as f32);
    Some(values)
}

fn camelot(value: &str) -> Option<(u8, char)> {
    let (number, letter) = value.split_at(value.len().checked_sub(1)?);
    let number: u8 = number.parse().ok()?;
    let letter = letter.chars().next()?;
    ((1..=12).contains(&number) && matches!(letter, 'A' | 'B')).then_some((number, letter))
}

impl Profile {
    /// Builds a profile from projected analysis fields; invalid data is dropped, not trusted.
    pub fn new(
        id: Uuid,
        artist: String,
        similarity: Option<&Value>,
        embedding: Option<&Value>,
        bpm: Option<f64>,
        key: Option<&str>,
        energy: Option<f64>,
    ) -> Self {
        let vector = similarity
            .filter(|s| {
                s.get("confidence")
                    .and_then(Value::as_f64)
                    .is_some_and(|c| c >= MIN_SIMILARITY_CONFIDENCE)
            })
            .and_then(|s| s.get("vector")?.as_array())
            .and_then(|values| {
                values
                    .iter()
                    .map(|v| v.as_f64().filter(|f| f.is_finite()))
                    .collect::<Option<Vec<_>>>()
            })
            .filter(|v| !v.is_empty() && v.len() <= 256);
        let embedding = embedding.and_then(|e| {
            let model = e.get("model")?.as_str()?.to_owned();
            let dim = usize::try_from(e.get("dim")?.as_u64()?).ok()?;
            let values = mint_analysis_lease::v3::decode_f16(e.get("vector")?.as_str()?, dim)?;
            Some((model, unit(values)?))
        });
        Self {
            id,
            artist,
            embedding,
            vector,
            bpm: bpm.filter(|b| b.is_finite() && *b > 0.0),
            camelot: key.and_then(camelot),
            energy: energy.filter(|e| e.is_finite()),
        }
    }

    pub fn learned(&self) -> bool {
        self.embedding.is_some()
    }
}

/// Lower is closer, in [0, ~2]; `None` when the pair has no comparable representation.
pub fn distance(a: &Profile, b: &Profile) -> Option<f64> {
    if let (Some((ma, va)), Some((mb, vb))) = (&a.embedding, &b.embedding) {
        if ma == mb && va.len() == vb.len() {
            let dot: f64 = va
                .iter()
                .zip(vb)
                .map(|(x, y)| f64::from(*x) * f64::from(*y))
                .sum();
            return Some((1.0 - dot).max(0.0));
        }
    }
    let (va, vb) = (a.vector.as_ref()?, b.vector.as_ref()?);
    if va.len() != vb.len() {
        return None;
    }
    let n = va.len() as f64;
    let euclidean = (va.iter().zip(vb).map(|(x, y)| (x - y).powi(2)).sum::<f64>() / n).sqrt();
    let (mut dot, mut na, mut nb) = (0.0, 0.0, 0.0);
    for (x, y) in va.iter().zip(vb) {
        dot += x * y;
        na += x * x;
        nb += y * y;
    }
    let denom = (na * nb).sqrt();
    let cosine = if denom > 1e-9 {
        (1.0 - dot / denom).max(0.0)
    } else {
        1.0
    };
    Some(0.6 * euclidean + 0.4 * cosine.sqrt())
}

/// DJ-style transition cost: timbre distance plus tempo ratio and Camelot-wheel clash.
pub fn transition_cost(from: &Profile, to: &Profile) -> f64 {
    let timbre = distance(from, to).unwrap_or(1.0);
    let tempo = match (from.bpm, to.bpm) {
        (Some(a), Some(b)) => {
            // Half/double time mixes cleanly.
            let ratio = [b / a, 2.0 * b / a, b / (2.0 * a)]
                .into_iter()
                .map(|r| (r.ln()).abs())
                .fold(f64::INFINITY, f64::min);
            (ratio / 0.08).min(1.0)
        }
        _ => 0.5,
    };
    let key = match (from.camelot, to.camelot) {
        (Some((na, la)), Some((nb, lb))) => {
            let step = (i16::from(na) - i16::from(nb)).rem_euclid(12);
            let step = step.min(12 - step);
            match (step, la == lb) {
                (0, _) | (1, true) => 0.0,
                (2, true) => 0.5,
                _ => 1.0,
            }
        }
        _ => 0.5,
    };
    let energy = match (from.energy, to.energy) {
        (Some(a), Some(b)) => (a - b).abs(),
        _ => 0.25,
    };
    timbre + 0.25 * tempo + 0.2 * key + 0.15 * energy
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pick {
    pub id: Uuid,
    pub distance: f64,
    pub learned: bool,
}

/// Ranks candidates by their closest seed, then diversifies with MMR and a per-artist cap.
pub fn rank(
    seeds: &[Profile],
    candidates: &[Profile],
    limit: usize,
    artist_bonus: f64,
) -> Vec<Pick> {
    let seed_artists: Vec<&str> = seeds.iter().map(|s| s.artist.as_str()).collect();
    let mut scored: Vec<(usize, f64, bool)> = candidates
        .iter()
        .enumerate()
        .filter(|(_, c)| !seeds.iter().any(|s| s.id == c.id))
        .filter_map(|(index, c)| {
            let mut learned = false;
            let best = seeds
                .iter()
                .filter_map(|s| {
                    let d = distance(s, c)?;
                    learned |= s.learned() && c.learned();
                    Some(d)
                })
                .fold(None, |acc: Option<f64>, d| {
                    Some(acc.map_or(d, |a| a.min(d)))
                })?;
            let bonus = if seed_artists.contains(&c.artist.as_str()) {
                artist_bonus
            } else {
                0.0
            };
            Some((index, (best - bonus).max(0.0), learned))
        })
        .collect();
    scored.sort_by(|a, b| {
        a.1.total_cmp(&b.1)
            .then(candidates[a.0].id.cmp(&candidates[b.0].id))
    });
    scored.truncate(limit.saturating_mul(4).max(limit));

    let mut picked: Vec<(usize, f64, bool)> = Vec::with_capacity(limit);
    let mut per_artist = HashMap::<&str, usize>::new();
    while picked.len() < limit {
        let best = scored
            .iter()
            .enumerate()
            .filter(|(_, (i, _, _))| {
                per_artist
                    .get(candidates[*i].artist.as_str())
                    .is_none_or(|n| *n < MAX_PER_ARTIST)
            })
            .map(|(slot, (i, d, _))| {
                let redundancy = picked
                    .iter()
                    .filter_map(|(p, _, _)| distance(&candidates[*p], &candidates[*i]))
                    .map(|x| 1.0 - x.min(1.0))
                    .fold(0.0, f64::max);
                let relevance = 1.0 - d.min(1.0);
                (
                    slot,
                    MMR_LAMBDA * relevance - (1.0 - MMR_LAMBDA) * redundancy,
                )
            })
            .max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0)));
        let Some((slot, _)) = best else { break };
        let chosen = scored.remove(slot);
        *per_artist
            .entry(candidates[chosen.0].artist.as_str())
            .or_default() += 1;
        picked.push(chosen);
    }
    picked
        .into_iter()
        .map(|(i, distance, learned)| Pick {
            id: candidates[i].id,
            distance,
            learned,
        })
        .collect()
}

/// What playing the same artist twice in a row costs, so an album's songs don't stay together.
const SAME_ARTIST: f64 = 0.3;

/// Greedy nearest-transition ordering starting from the first seed (radio/automix order).
pub fn sequence(start: &Profile, picks: Vec<Pick>, profiles: &[Profile]) -> Vec<Pick> {
    let known: HashMap<Uuid, &Profile> = profiles.iter().map(|p| (p.id, p)).collect();
    let mut remaining = picks;
    let mut ordered = Vec::with_capacity(remaining.len());
    let mut current = start;
    while !remaining.is_empty() {
        let next = remaining
            .iter()
            .enumerate()
            .map(|(slot, pick)| {
                let cost = known.get(&pick.id).map_or(f64::INFINITY, |p| {
                    let again = if p.artist == current.artist { SAME_ARTIST } else { 0.0 };
                    transition_cost(current, p) + again
                });
                (slot, cost)
            })
            .min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)))
            .map(|(slot, _)| slot)
            .unwrap_or(0);
        let pick = remaining.remove(next);
        if let Some(profile) = known.get(&pick.id) {
            current = profile;
        }
        ordered.push(pick);
    }
    ordered
}

/// How the sound of a DJ set moves from song to song.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Flow {
    Smooth,
    Calm,
    Build,
    Workout,
}

/// How lively a song is: its measured energy, with its tempo (60 to 180 BPM) telling similar ones apart.
fn drive(profile: &Profile) -> Option<f64> {
    let tempo = profile
        .bpm
        .map_or(0.5, |bpm| ((bpm - 60.0) / 120.0).clamp(0.0, 1.0));
    Some(0.8 * profile.energy? + 0.2 * tempo)
}

/// Orders `ids` and keeps `size` of them. Smooth starts with the first song and moves on to the closest
/// match each time, with songs it can't place, and repeats, at the end; workout does the same between its
/// four calmest songs, two to warm up and two to cool down; calm keeps the calmest songs, livelier ones
/// first; build climbs from the calmest to the liveliest. Songs that were never measured fill up what is missing, where they disturb the least.
pub fn arrange(ids: &[Uuid], profiles: &[Profile], flow: Flow, size: usize) -> Vec<Uuid> {
    let lookup = |id: &Uuid| profiles.iter().find(|profile| profile.id == *id);
    let mut order: Vec<Uuid> = match flow {
        Flow::Smooth => {
            let Some(start) = ids.iter().find_map(lookup) else {
                return ids.iter().copied().take(size).collect();
            };
            let mut seen = HashSet::from([ids[0]]);
            let (rest, repeats): (Vec<Uuid>, Vec<Uuid>) = ids[1..].iter().partition(|id| seen.insert(**id));
            let rest = rest
                .into_iter()
                .map(|id| Pick { id, distance: 0.0, learned: false })
                .collect();
            std::iter::once(ids[0])
                .chain(sequence(start, rest, profiles).into_iter().map(|pick| pick.id))
                .chain(repeats)
                .collect()
        }
        Flow::Workout => {
            let mut easy: Vec<(f64, Uuid)> = ids.iter().filter_map(|id| Some((drive(lookup(id)?)?, *id))).collect();
            easy.sort_by(|a, b| a.0.total_cmp(&b.0));
            if easy.len() < 6 {
                return arrange(ids, profiles, Flow::Smooth, size);
            }
            let [first, last, second, winding] = [0, 1, 2, 3].map(|at| easy[at].1);
            let mut main = vec![second];
            main.extend(ids.iter().copied().filter(|id| ![first, last, second, winding].contains(id)));
            let main = arrange(&main, profiles, Flow::Smooth, main.len());
            std::iter::once(first).chain(main).chain([winding, last]).collect()
        }
        Flow::Calm | Flow::Build => {
            let mut measured: Vec<(f64, Uuid)> = ids
                .iter()
                .filter_map(|id| Some((drive(lookup(id)?)?, *id)))
                .collect();
            measured.sort_by(|a, b| a.0.total_cmp(&b.0));
            let known: Vec<Uuid> = measured.into_iter().map(|(_, id)| id).collect();
            let keep = size.min(known.len());
            let chosen: Vec<Uuid> = if matches!(flow, Flow::Calm) {
                known[..keep].iter().rev().copied().collect()
            } else {
                (0..keep)
                    .map(|step| known[step * (known.len() - 1) / (keep - 1).max(1)])
                    .collect()
            };
            let unknown = ids.iter().copied().filter(|id| !known.contains(id));
            unknown.take(size - keep).chain(chosen).collect()
        }
    };
    order.truncate(size);
    order
}

/// The mood of a DJ mix.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Vibe {
    Smooth,
    Build,
    Party,
    Wind,
    Keep,
}

/// Beats can only be put on top of each other when the tempos are about the same, so for a mix that counts the most.
fn mix_cost(from: &Profile, to: &Profile) -> f64 {
    let apart = match (from.bpm, to.bpm) {
        (Some(a), Some(b)) => [b / a, 2.0 * b / a, b / (2.0 * a)].into_iter().map(|r| r.ln().abs()).fold(f64::INFINITY, f64::min),
        _ => 0.1,
    };
    let tempo = if apart <= 0.03 { apart * 2.0 } else { 0.06 + (apart - 0.03) * 8.0 };
    let again = if from.artist == to.artist { 0.2 } else { 0.0 };
    transition_cost(from, to) + tempo.min(0.9) + again
}

/// How lively the mix should be at a share of its length, from 0 for the calmest song to 1 for the liveliest.
fn curve(vibe: Vibe, at: f64) -> Option<f64> {
    match vibe {
        Vibe::Smooth | Vibe::Keep => None,
        Vibe::Build => Some(at),
        Vibe::Wind => Some(1.0 - at),
        // Warms up quickly, then goes up and down so that people can breathe, and ends high.
        Vibe::Party => Some(if at < 0.2 { 0.3 + at * 3.0 } else { 0.62 - 0.33 * ((at - 0.2) / 0.8 * 2.5 * std::f64::consts::TAU).cos() * -1.0 }),
    }
}

/// The songs of a long list that make one good set together: the first one and those nearest to it. Without a first
/// one, `pick` chooses it, so that another number makes another set. Songs never measured come last.
pub fn choose(ids: &[Uuid], profiles: &[Profile], size: usize, first: bool, pick: usize) -> Vec<Uuid> {
    let mut seen = HashSet::new();
    let ids: Vec<Uuid> = ids.iter().copied().filter(|id| seen.insert(*id)).collect();
    if ids.len() <= size {
        return ids;
    }
    let known: HashMap<Uuid, &Profile> = profiles.iter().map(|p| (p.id, p)).collect();
    let measured: Vec<&Profile> = ids.iter().filter_map(|id| known.get(id).copied()).filter(|p| p.bpm.is_some()).collect();
    let Some(start) = (if first { known.get(&ids[0]).copied() } else { measured.get(pick % measured.len().max(1)).copied() }) else {
        return ids[..size].to_vec();
    };
    let mut near: Vec<(f64, &Profile)> = measured.into_iter().filter(|p| p.id != start.id).map(|p| (mix_cost(start, p), p)).collect();
    near.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.id.cmp(&b.1.id)));
    let mut artists: HashMap<&str, usize> = HashMap::from([(start.artist.as_str(), 1)]);
    let mut chosen = vec![start.id];
    // At most a third of a set by one artist, as long as there are others.
    for strict in [true, false] {
        for (_, p) in &near {
            let count = artists.entry(p.artist.as_str()).or_default();
            if chosen.len() < size && !chosen.contains(&p.id) && (!strict || *count < size.div_ceil(3)) {
                *count += 1;
                chosen.push(p.id);
            }
        }
    }
    chosen.extend(ids.iter().copied().filter(|id| !known.get(id).is_some_and(|p| p.bpm.is_some())).take(size - chosen.len().min(size)).collect::<Vec<_>>().into_iter().filter(|id| *id != start.id));
    chosen
}

/// Orders songs for a DJ mix. With `started` the first one is playing and stays first. Songs that were never measured,
/// and repeats, come at the end.
pub fn mix(ids: &[Uuid], profiles: &[Profile], vibe: Vibe, started: bool) -> Vec<Uuid> {
    if vibe == Vibe::Keep || ids.len() < 3 {
        return ids.to_vec();
    }
    let known: HashMap<Uuid, &Profile> = profiles.iter().map(|p| (p.id, p)).collect();
    let mut seen = HashSet::new();
    let mut left: Vec<&Profile> = ids.iter().filter(|id| seen.insert(**id)).filter_map(|id| known.get(id).copied()).collect();
    let mut lively: Vec<(f64, Uuid)> = left.iter().map(|p| (drive(p).unwrap_or(0.5), p.id)).collect();
    lively.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    let rank: HashMap<Uuid, f64> = lively.iter().enumerate().map(|(i, (_, id))| (*id, i as f64 / (lively.len() - 1).max(1) as f64)).collect();
    let count = left.len();
    let away = |p: &Profile, slot: usize| curve(vibe, slot as f64 / (count - 1).max(1) as f64).map_or(0.0, |wanted| 2.5 * (rank[&p.id] - wanted).abs());
    let mut order: Vec<&Profile> = Vec::with_capacity(count);
    if let Some(at) = started.then(|| left.iter().position(|p| p.id == ids[0])).flatten() {
        order.push(left.remove(at));
    }
    while !left.is_empty() {
        let slot = order.len();
        let cost = |p: &Profile| away(p, slot) + order.last().map_or(0.0, |last| mix_cost(last, p));
        let best = (0..left.len()).map(|i| (i, cost(left[i]))).min_by(|a, b| a.1.total_cmp(&b.1)).map_or(0, |best| best.0);
        order.push(left.remove(best));
    }
    improve(&mut order, usize::from(started), &away);
    let placed: HashSet<Uuid> = order.iter().map(|p| p.id).collect();
    let mut result: Vec<Uuid> = order.iter().map(|p| p.id).collect();
    if started && result.first() != Some(&ids[0]) {
        result.insert(0, ids[0]);
    }
    let mut had = HashSet::new();
    let skip = usize::from(started && !placed.contains(&ids[0]));
    result.extend(ids.iter().enumerate().filter(|(i, id)| *i >= skip && !(had.insert(**id) && placed.contains(id))).map(|(_, id)| *id));
    result
}

/// Picking the best next song each time leaves the odd ones for the end. Moves single songs to where they cost the least.
fn improve<'a>(order: &mut Vec<&'a Profile>, fixed: usize, away: &impl Fn(&Profile, usize) -> f64) {
    // Every move looks at every place, so a long list keeps what it has.
    if order.len() > 200 {
        return;
    }
    let total = |order: &[&Profile]| {
        order.windows(2).map(|w| mix_cost(w[0], w[1])).sum::<f64>() + order.iter().enumerate().map(|(i, p)| away(p, i)).sum::<f64>()
    };
    let pairs: HashMap<(Uuid, Uuid), f64> = order.iter().flat_map(|a| order.iter().map(move |b| ((a.id, b.id), mix_cost(a, b)))).collect();
    let quick = |order: &[&Profile]| {
        order.windows(2).map(|w| pairs[&(w[0].id, w[1].id)]).sum::<f64>() + order.iter().enumerate().map(|(i, p)| away(p, i)).sum::<f64>()
    };
    debug_assert!((total(order) - quick(order)).abs() < 1e-6);
    let started = std::time::Instant::now();
    let mut best = quick(order);
    for _ in 0..4 {
        let before = best;
        for from in fixed..order.len() {
            let song = order.remove(from);
            let mut place = from;
            for to in fixed..=order.len() {
                order.insert(to, song);
                let cost = quick(order);
                if cost < best - 1e-9 {
                    (best, place) = (cost, to);
                }
                order.remove(to);
            }
            order.insert(place, song);
            if started.elapsed().as_millis() > 1500 {
                return;
            }
        }
        if best >= before - 1e-9 {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn profile(n: u128, artist: &str, vector: &[f64], bpm: f64, key: &str) -> Profile {
        Profile::new(
            Uuid::from_u128(n),
            artist.into(),
            Some(&json!({"vector": vector, "confidence": 0.9})),
            None,
            Some(bpm),
            Some(key),
            Some(0.5),
        )
    }

    fn learned(n: u128, artist: &str, values: &[f32]) -> Profile {
        let vector = mint_analysis_lease::v3::encode_f16(values);
        Profile::new(
            Uuid::from_u128(n),
            artist.into(),
            Some(&json!({"vector": [0.0, 0.0], "confidence": 0.9})),
            Some(&json!({"model": "m", "dim": values.len(), "vector": vector})),
            None,
            None,
            None,
        )
    }

    #[test]
    fn learned_embeddings_win_over_dsp_vectors_and_rank_nearest_first() {
        let seed = learned(1, "S", &[1.0, 0.0, 0.0]);
        let near = learned(2, "A", &[0.9, 0.1, 0.0]);
        let far = learned(3, "B", &[0.0, 0.0, 1.0]);
        let picks = rank(&[seed], &[far.clone(), near.clone()], 2, 0.0);
        assert_eq!(picks[0].id, near.id);
        assert!(picks[0].learned);
        assert!(picks[0].distance < 0.02);
        assert!((picks[1].distance - 1.0).abs() < 1e-3);
    }

    #[test]
    fn a_mix_keeps_tempos_together_and_every_song() {
        let songs: Vec<Profile> = [(1, 120.0), (2, 90.0), (3, 122.0), (4, 91.0), (5, 124.0), (6, 60.5)]
            .iter()
            .map(|(n, bpm)| profile(*n, &format!("artist {n}"), &[0.1, 0.2], *bpm, "8A"))
            .collect();
        let mut ids: Vec<Uuid> = songs.iter().map(|song| song.id).collect();
        // One that was never measured, and one that is there twice.
        ids.extend([Uuid::from_u128(99), Uuid::from_u128(2)]);
        let order = mix(&ids, &songs, Vibe::Smooth, true);
        assert_eq!(order[0], ids[0]);
        let (mut a, mut b) = (order.clone(), ids.clone());
        a.sort();
        b.sort();
        assert_eq!(a, b);
        let at = |n: u128| order.iter().position(|id| *id == Uuid::from_u128(n)).unwrap() as i64;
        assert_eq!((at(2) - at(4)).abs(), 1, "{order:?}");
        // 60.5 is half of 121.
        assert!((at(6) - at(2)).abs() > 1 || (at(6) - at(4)).abs() > 1);
        assert_eq!(mix(&ids, &songs, Vibe::Keep, false), ids);
    }

    #[test]
    fn a_set_is_chosen_around_one_song() {
        let songs: Vec<Profile> = (0..30).map(|n| profile(n + 1, &format!("artist {}", n % 5), &[0.1, 0.2], 80.0 + 3.0 * n as f64, "8A")).collect();
        let ids: Vec<Uuid> = songs.iter().map(|song| song.id).collect();
        let set = choose(&ids, &songs, 6, false, 20);
        assert_eq!(set.len(), 6);
        assert_eq!(set[0], ids[20]);
        assert!(set.iter().all(|id| ids.iter().position(|other| other == id).unwrap().abs_diff(20) < 6), "{set:?}");
        assert_eq!(choose(&ids, &songs, 6, true, 20)[0], ids[0]);
        assert_eq!(choose(&ids[..4], &songs, 6, false, 1), ids[..4]);
        // Nothing is known about them: the list as it is.
        assert_eq!(choose(&ids, &[], 6, false, 3), ids[..6]);
    }

    #[test]
    fn a_mix_follows_its_mood() {
        let songs: Vec<Profile> = (0..9)
            .map(|n| {
                let mut song = profile(n + 1, &format!("artist {n}"), &[0.1, 0.2], 120.0, "8A");
                song.energy = Some(n as f64 / 9.0);
                song
            })
            .collect();
        let mixed: Vec<Uuid> = [5, 1, 9, 3, 7, 2, 8, 4, 6].map(Uuid::from_u128).to_vec();
        let up: Vec<Uuid> = (1..=9).map(Uuid::from_u128).collect();
        assert_eq!(mix(&mixed, &songs, Vibe::Build, false), up);
        assert_eq!(mix(&mixed, &songs, Vibe::Wind, false), up.iter().rev().copied().collect::<Vec<_>>());
    }

    #[test]
    fn invalid_or_low_confidence_data_is_not_comparable() {
        let low = Profile::new(
            Uuid::from_u128(1),
            "A".into(),
            Some(&json!({"vector": [1.0], "confidence": 0.01})),
            Some(&json!({"model": "m", "dim": 4, "vector": "AAAA"})),
            Some(f64::NAN),
            Some("13A"),
            None,
        );
        let ok = profile(2, "B", &[1.0], 120.0, "8A");
        assert!(distance(&low, &ok).is_none());
        assert!(low.bpm.is_none() && low.camelot.is_none() && !low.learned());
    }

    #[test]
    fn diversity_caps_artists_and_skips_seeds() {
        let seed = profile(1, "S", &[0.0, 0.0], 120.0, "8A");
        let mut candidates = vec![seed.clone()];
        for n in 0..5 {
            candidates.push(profile(
                10 + n,
                "Same",
                &[0.01 * n as f64, 0.0],
                120.0,
                "8A",
            ));
        }
        candidates.push(profile(20, "Other", &[0.3, 0.3], 120.0, "8A"));
        let picks = rank(std::slice::from_ref(&seed), &candidates, 4, 0.0);
        let same = picks
            .iter()
            .filter(|p| p.id.as_u128() >= 10 && p.id.as_u128() < 20)
            .count();
        assert_eq!(same, MAX_PER_ARTIST);
        assert!(picks.iter().all(|p| p.id != seed.id));
        assert!(picks.iter().any(|p| p.id.as_u128() == 20));
    }

    #[test]
    fn sets_calm_down_or_build_by_measured_energy() {
        let id = Uuid::from_u128;
        let song = |n: u128, energy: Option<f64>, bpm: f64| {
            Profile::new(id(n), "A".into(), None, None, Some(bpm), None, energy)
        };
        let songs = [
            song(1, Some(0.9), 150.0),
            song(2, Some(0.1), 70.0),
            song(3, Some(0.5), 100.0),
            song(4, Some(0.5), 120.0),
            song(5, None, 120.0),
            song(6, Some(0.7), 128.0),
        ];
        let ids: Vec<Uuid> = (1..=6).map(id).collect();
        let order = |flow, size| {
            arrange(&ids, &songs, flow, size).iter().map(Uuid::as_u128).collect::<Vec<_>>()
        };
        assert_eq!(order(Flow::Calm, 3), [4, 3, 2]);
        assert_eq!(order(Flow::Build, 3), [2, 4, 1]);
        assert_eq!(order(Flow::Build, 1), [2]);
        // The unmeasured song only fills up, before the climb starts.
        assert_eq!(order(Flow::Build, 6), [5, 2, 3, 4, 6, 1]);
        let even: Vec<_> = (1..=8).map(|n| song(n, Some(1.0 - n as f64 / 10.0), 120.0)).collect();
        let ids8: Vec<Uuid> = (1..=8).map(id).collect();
        let workout = arrange(&ids8, &even, Flow::Workout, 8);
        assert_eq!(workout[..2], [8, 6].map(id), "warms up");
        assert_eq!(workout[6..], [5, 7].map(id), "cools down");
        assert!(ids8.iter().all(|id| workout.contains(id)));
        assert_eq!(arrange(&ids, &[], Flow::Calm, 2), ids[..2]);
        assert_eq!(arrange(&ids, &[], Flow::Smooth, 6), ids);
    }

    #[test]
    fn smooth_sets_keep_the_opener_and_every_song() {
        let opener = profile(1, "S", &[0.0, 0.0], 120.0, "8A");
        let clash = profile(2, "A", &[0.0, 0.0], 150.0, "2B");
        let close = profile(3, "B", &[0.0, 0.0], 121.0, "9A");
        let ids: Vec<Uuid> = [1, 4, 2, 3].map(Uuid::from_u128).into();
        let order = arrange(&ids, &[opener, clash, close], Flow::Smooth, 4);
        assert_eq!(order, [1, 3, 2, 4].map(Uuid::from_u128));
    }

    #[test]
    fn mixing_a_list_places_what_it_can_and_spreads_artists() {
        let songs = [
            profile(1, "S", &[0.0, 0.0], 120.0, "8A"),
            profile(2, "S", &[0.0, 0.0], 120.0, "8A"),
            profile(3, "B", &[0.1, 0.0], 121.0, "8A"),
        ];
        // 9 was never measured and 3 is in the list twice.
        let order = arrange(&[9, 1, 3, 2, 3].map(Uuid::from_u128), &songs, Flow::Smooth, 5);
        assert_eq!(order, [9, 3, 1, 2, 3].map(Uuid::from_u128));
    }

    #[test]
    fn radio_sequence_prefers_compatible_tempo_and_key() {
        let start = profile(1, "S", &[0.0, 0.0], 120.0, "8A");
        let clash = profile(2, "A", &[0.0, 0.0], 150.0, "2B");
        let smooth = profile(3, "B", &[0.0, 0.0], 121.0, "9A");
        let double = profile(4, "C", &[0.0, 0.0], 60.0, "8A");
        assert!(transition_cost(&start, &double) < transition_cost(&start, &clash));
        let picks = [&clash, &smooth]
            .iter()
            .map(|p| Pick {
                id: p.id,
                distance: 0.0,
                learned: false,
            })
            .collect();
        let ordered = sequence(&start, picks, &[clash.clone(), smooth.clone()]);
        assert_eq!(ordered[0].id, smooth.id);
    }
}
