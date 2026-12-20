//! Tier-1 learned models: Essentia Discogs-EffNet backbone plus classifier
//! heads, run on CPU with pure-Rust `tract` (no Python, no native runtime).
//!
//! A pack directory holds the ONNX files and the Essentia JSON metadata next
//! to them. When `mint-model-pack.json` is present (written by the launcher),
//! every listed file's SHA-256 is verified before loading. Model weights carry
//! their own licences (Essentia models: CC BY-NC-SA 4.0); they are distributed
//! separately from Mint's MIT-licensed code.

use super::frontend::{Excerpt, MEL_BANDS, PATCH_FRAMES, PATCH_HOP};
use super::{ModelOutput, ModelTier, Tag};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use tract_onnx::prelude::*;

pub const PACK_ID: &str = "essentia-discogs-effnet-1";
const BACKBONE: &str = "discogs-effnet-bsdynamic-1";
const EMBEDDING_DIM: usize = 1280;
/// Bound inference cost per track regardless of excerpt policy.
const MAX_PATCHES: usize = 48;

type Plan = std::sync::Arc<TypedRunnableModel>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HeadKind {
    /// Softmax pair; value is the probability of the positive class.
    Binary,
    /// Independent sigmoid labels.
    Multi(&'static str),
    Regression,
}

struct Head {
    name: String,
    kind: HeadKind,
    plan: Plan,
    labels: Vec<String>,
    positive: usize,
}

pub struct EffnetPack {
    id: String,
    backbone: Plan,
    genres: Vec<String>,
    heads: Vec<Head>,
}

const HEADS: [(&str, HeadKind); 13] = [
    ("danceability-discogs-effnet-1", HeadKind::Binary),
    ("voice_instrumental-discogs-effnet-1", HeadKind::Binary),
    ("mood_acoustic-discogs-effnet-1", HeadKind::Binary),
    ("mood_happy-discogs-effnet-1", HeadKind::Binary),
    ("mood_sad-discogs-effnet-1", HeadKind::Binary),
    ("mood_aggressive-discogs-effnet-1", HeadKind::Binary),
    ("mood_relaxed-discogs-effnet-1", HeadKind::Binary),
    ("mood_party-discogs-effnet-1", HeadKind::Binary),
    ("mood_electronic-discogs-effnet-1", HeadKind::Binary),
    (
        "mtg_jamendo_moodtheme-discogs-effnet-1",
        HeadKind::Multi("mood"),
    ),
    (
        "mtg_jamendo_instrument-discogs-effnet-1",
        HeadKind::Multi("instrument"),
    ),
    (
        "approachability_regression-discogs-effnet-1",
        HeadKind::Regression,
    ),
    (
        "engagement_regression-discogs-effnet-1",
        HeadKind::Regression,
    ),
];

fn metadata(dir: &Path, name: &str) -> Result<Value, String> {
    let text = fs::read_to_string(dir.join(format!("{name}.json")))
        .map_err(|_| format!("model metadata {name}.json is missing"))?;
    serde_json::from_str(&text).map_err(|_| format!("model metadata {name}.json is invalid"))
}

fn classes(meta: &Value) -> Vec<String> {
    meta["classes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| c.as_str().map(str::to_string))
        .collect()
}

/// Outputs are identified by length at inference time (embedding 1280,
/// predictions = class count), so graph output order does not matter.
fn load_plan(path: &Path) -> Result<Plan, String> {
    let describe = |e: TractError| format!("{}: {e:?}", path.display());
    let model = tract_onnx::onnx()
        .model_for_path(path)
        .and_then(|m| m.into_typed())
        .map_err(describe)?;
    // The batch dimension stays symbolic; plans run with batch 1.
    model
        .into_optimized()
        .and_then(|m| m.into_runnable())
        .map_err(describe)
}

/// Verifies `mint-model-pack.json` hashes when the manifest exists.
fn verify_manifest(dir: &Path) -> Result<(), String> {
    let path = dir.join("mint-model-pack.json");
    let Ok(text) = fs::read_to_string(&path) else {
        return Ok(());
    };
    let manifest: Value =
        serde_json::from_str(&text).map_err(|_| "mint-model-pack.json is invalid".to_string())?;
    for file in manifest["files"].as_array().into_iter().flatten() {
        let (Some(name), Some(expected)) = (file["name"].as_str(), file["sha256"].as_str()) else {
            return Err("mint-model-pack.json has an invalid file entry".into());
        };
        if name.contains('/') || name.starts_with('.') {
            return Err(format!("mint-model-pack.json lists an unsafe path: {name}"));
        }
        let bytes =
            fs::read(dir.join(name)).map_err(|_| format!("model file {name} is missing"))?;
        if format!("{:x}", Sha256::digest(&bytes)) != expected {
            return Err(format!("model file {name} failed its SHA-256 check"));
        }
    }
    Ok(())
}

impl EffnetPack {
    /// Loads the pack from `dir`. Missing optional heads are skipped; the
    /// backbone is required.
    pub fn load(dir: &Path) -> Result<Self, String> {
        verify_manifest(dir)?;
        let backbone_meta = metadata(dir, BACKBONE)?;
        let genres = classes(&backbone_meta);
        let backbone = load_plan(&dir.join(format!("{BACKBONE}.onnx")))?;
        let mut heads = Vec::new();
        for (name, kind) in HEADS {
            let path: PathBuf = dir.join(format!("{name}.onnx"));
            if !path.is_file() {
                continue;
            }
            let meta = metadata(dir, name)?;
            let labels = classes(&meta);
            let plan = load_plan(&path)?;
            let positive = labels
                .iter()
                .position(|l| !l.starts_with("non_") && !l.starts_with("not_"))
                .unwrap_or(0);
            heads.push(Head {
                name: name.split('-').next().unwrap_or(name).to_string(),
                kind,
                plan,
                labels,
                positive,
            });
        }
        Ok(Self {
            id: PACK_ID.to_string(),
            backbone,
            genres,
            heads,
        })
    }

    fn patches(excerpts: &[Excerpt]) -> Vec<Vec<f32>> {
        let mut patches = Vec::new();
        for excerpt in excerpts {
            let mut start = 0;
            while start + PATCH_FRAMES <= excerpt.frames.len() && patches.len() < MAX_PATCHES {
                let mut data = Vec::with_capacity(PATCH_FRAMES * MEL_BANDS);
                for frame in &excerpt.frames[start..start + PATCH_FRAMES] {
                    data.extend_from_slice(frame);
                }
                patches.push(data);
                start += PATCH_HOP;
            }
        }
        patches
    }

    fn run(plan: &Plan, shape: &[usize], data: Vec<f32>) -> Result<Vec<Vec<f32>>, String> {
        let input = Tensor::from_shape(shape, &data).map_err(|e| e.to_string())?;
        let outputs = plan.run(tvec!(input.into())).map_err(|e| e.to_string())?;
        outputs
            .iter()
            .map(|t| {
                t.to_plain_array_view::<f32>()
                    .map(|v| v.iter().copied().collect())
                    .map_err(|e| e.to_string())
            })
            .collect()
    }
}

fn genre_tag(label: &str, score: f32) -> Tag {
    let (parent, style) = label.split_once("---").unwrap_or(("", label));
    Tag {
        name: if parent.is_empty() {
            style.to_string()
        } else {
            format!("{parent} / {style}")
        },
        kind: "genre",
        score: f64::from(score.clamp(0.0, 1.0)),
        source: "discogs-effnet".into(),
    }
}

fn round3(v: f32) -> f64 {
    (f64::from(v.clamp(0.0, 1.0)) * 1000.0).round() / 1000.0
}

impl ModelTier for EffnetPack {
    fn id(&self) -> &str {
        &self.id
    }

    fn infer(&self, excerpts: &[Excerpt], cancel: &AtomicBool) -> Result<ModelOutput, String> {
        let patches = Self::patches(excerpts);
        if patches.is_empty() {
            return Err("audio too short for the learned tier".into());
        }
        let n = patches.len() as f32;
        let mut embedding = vec![0.0_f32; EMBEDDING_DIM];
        let mut genre = vec![0.0_f32; self.genres.len()];
        let mut head_sums: Vec<Vec<f32>> = self
            .heads
            .iter()
            .map(|h| vec![0.0; h.labels.len().max(1)])
            .collect();
        for patch in patches {
            if cancel.load(Ordering::Acquire) {
                return Err("cancelled".into());
            }
            let outputs = Self::run(&self.backbone, &[1, PATCH_FRAMES, MEL_BANDS], patch)?;
            let mut patch_embedding = None;
            for output in outputs {
                if output.len() == EMBEDDING_DIM {
                    patch_embedding = Some(output);
                } else if output.len() == genre.len() {
                    for (g, v) in genre.iter_mut().zip(&output) {
                        *g += v / n;
                    }
                }
            }
            let patch_embedding = patch_embedding.ok_or("backbone produced no embedding")?;
            for (head, sums) in self.heads.iter().zip(head_sums.iter_mut()) {
                let out = Self::run(&head.plan, &[1, EMBEDDING_DIM], patch_embedding.clone())?;
                let want = head.labels.len().max(1);
                let values = out
                    .into_iter()
                    .find(|o| o.len() == want)
                    .ok_or_else(|| format!("{} produced no predictions", head.name))?;
                for (s, v) in sums.iter_mut().zip(&values) {
                    *s += v / n;
                }
            }
            for (e, v) in embedding.iter_mut().zip(&patch_embedding) {
                *e += v / n;
            }
        }
        if embedding.iter().any(|v| !v.is_finite()) {
            return Err("learned embedding is not finite".into());
        }

        let mut output = ModelOutput {
            model: self.id.clone(),
            embedding,
            ..ModelOutput::default()
        };
        let mut ranked: Vec<(usize, f32)> = genre.iter().copied().enumerate().collect();
        ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
        for (i, score) in ranked.into_iter().take(5) {
            if score >= 0.08 {
                let mut tag = genre_tag(&self.genres[i], score);
                tag.score = round3(score);
                output.tags.push(tag);
            }
        }
        for (head, sums) in self.heads.iter().zip(head_sums) {
            match head.kind {
                HeadKind::Binary => {
                    let p = f64::from(
                        sums.get(head.positive)
                            .copied()
                            .unwrap_or(0.0)
                            .clamp(0.0, 1.0),
                    );
                    let label = head.labels.get(head.positive).cloned().unwrap_or_default();
                    match head.name.as_str() {
                        "danceability" => output.danceability = Some(p),
                        "voice_instrumental" => output.instrumental = Some(p),
                        "mood_acoustic" => output.acoustic = Some(p),
                        "mood_happy" => output.happy = Some(p),
                        "mood_sad" => output.sad = Some(p),
                        "mood_aggressive" => output.aggressive = Some(p),
                        "mood_relaxed" => output.relaxed = Some(p),
                        "mood_party" => output.party = Some(p),
                        _ => {}
                    }
                    if head.name.starts_with("mood_") && p >= 0.5 {
                        output.tags.push(Tag {
                            name: label,
                            kind: "mood",
                            score: (p * 1000.0).round() / 1000.0,
                            source: head.name.clone(),
                        });
                    }
                }
                HeadKind::Multi(kind) => {
                    let mut ranked: Vec<(usize, f32)> = sums.iter().copied().enumerate().collect();
                    ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
                    for (i, score) in ranked.into_iter().take(5) {
                        if score >= 0.1 {
                            output.tags.push(Tag {
                                name: head.labels.get(i).cloned().unwrap_or_default(),
                                kind: if kind == "mood" {
                                    "theme"
                                } else {
                                    "instrument"
                                },
                                score: round3(score),
                                source: head.name.clone(),
                            });
                        }
                    }
                }
                HeadKind::Regression => output.tags.push(Tag {
                    name: head.name.trim_end_matches("_regression").to_string(),
                    kind: "attribute",
                    score: round3(sums.first().copied().unwrap_or(0.0)),
                    source: head.name.clone(),
                }),
            }
        }
        output
            .tags
            .retain(|t| !t.name.is_empty() && t.name.chars().count() <= 80);
        output.tags.truncate(super::MAX_TAGS);
        Ok(output)
    }
}
