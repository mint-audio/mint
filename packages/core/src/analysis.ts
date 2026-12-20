import * as z from "zod";

export const ANALYSIS_V1_VERSION = 1;
export const ANALYSIS_V1_ALGORITHM = "mint-dsp-v1";
export const ANALYSIS_VERSION = 2;
export const ANALYSIS_ALGORITHM = "mint-dsp-v2";

const finite = z.number().finite();
const confidence = finite.min(0).max(1);

export const CANONICAL_GENRES = [
  "Electronic",
  "Rock",
  "Pop",
  "Hip-Hop",
  "R&B",
  "Jazz",
  "Classical",
  "Folk & Country",
  "Metal",
  "Ambient",
  "Latin",
  "Reggae & Dub",
  "Blues",
  "Experimental",
] as const;

export const ANALYSIS_MOODS = [
  "energetic",
  "chill",
  "dark",
  "uplifting",
  "melancholic",
  "aggressive",
  "acoustic",
  "party",
  "focus",
] as const;

export const analysisMoodSchema = z.enum(ANALYSIS_MOODS);
export type AnalysisMood = z.infer<typeof analysisMoodSchema>;

export const analysisVocalTypeSchema = z.enum(["vocal", "instrumental", "spoken-word"]);
export type AnalysisVocalType = z.infer<typeof analysisVocalTypeSchema>;

export const analysisExecutionModeSchema = z.enum(["remote-only", "prefer-remote", "hybrid"]);
export type AnalysisExecutionMode = z.infer<typeof analysisExecutionModeSchema>;

const fingerprintSchema = z.object({
  sha256: z.string().regex(/^[a-f0-9]{64}$/),
  bytes: finite.int().positive(),
  mtimeMs: finite.nonnegative(),
});

export const analysisV1Schema = z.object({
  version: z.literal(ANALYSIS_V1_VERSION),
  algorithm: z.literal(ANALYSIS_V1_ALGORITHM),
  fingerprint: fingerprintSchema,
  measuredAt: z.string().datetime(),
  durationSec: finite.positive(),
  integratedLufs: finite.min(-120).max(20).nullable(),
  truePeakDbtp: finite.min(-150).max(30).nullable(),
  leadingSilenceSec: finite.nonnegative(),
  trailingSilenceSec: finite.nonnegative(),
  energy: z.object({
    rms: finite.nonnegative(),
    peak: finite.nonnegative(),
    dynamicRangeDb: finite.nonnegative(),
  }),
  waveform: z.array(finite.min(0).max(1)).min(1).max(256),
  tempo: z.object({
    bpm: finite.min(40).max(220).nullable(),
    confidence,
  }),
  key: z.object({
    name: z.string().max(20).nullable(),
    confidence,
  }),
  similarity: z.object({
    method: z.literal("audio-descriptors-v1"),
    vector: z.array(finite).length(25),
    confidence,
  }),
  provenance: z.object({
    engine: z.literal("ffmpeg+mint-dsp"),
    sampleRate: z.literal(8000),
    notes: z.array(z.string().max(300)).max(12),
  }),
});
export type TrackAnalysisV1 = z.infer<typeof analysisV1Schema>;

export const analysisV2Schema = z.object({
  version: z.literal(ANALYSIS_VERSION),
  algorithm: z.literal(ANALYSIS_ALGORITHM),
  fingerprint: fingerprintSchema,
  measuredAt: z.string().datetime(),
  durationSec: finite.positive(),
  integratedLufs: finite.min(-120).max(20).nullable(),
  truePeakDbtp: finite.min(-150).max(30).nullable(),
  lraLu: finite.min(0).max(100).nullable().default(null),
  shortTermMaxLufs: finite.min(-120).max(20).nullable().default(null),
  crestFactorDb: finite.min(0).max(100).nullable().default(null),
  leadingSilenceSec: finite.nonnegative(),
  trailingSilenceSec: finite.nonnegative(),
  energy: z.object({
    rms: finite.nonnegative(),
    peak: finite.nonnegative(),
    dynamicRangeDb: finite.nonnegative(),
    spectralCentroidHz: finite.nonnegative().optional(),
    spectralRolloffHz: finite.nonnegative().optional(),
    spectralFlux: finite.nonnegative().optional(),
    spectralFlatness: finite.min(0).max(1).optional(),
    zeroCrossingRate: finite.min(0).max(1).optional(),
  }),
  waveform: z.array(finite.min(0).max(1)).min(1).max(256),
  tempo: z.object({
    bpm: finite.min(40).max(220).nullable(),
    confidence,
    tempoStability: confidence.default(0),
    firstDownbeatSec: finite.nonnegative().nullable().default(0),
    beatIntervalSec: finite.nonnegative().nullable().default(null),
    timeSignature: z.enum(["4/4", "3/4", "6/8"]).default("4/4"),
  }),
  key: z.object({
    name: z.string().max(20).nullable(),
    camelot: z.string().regex(/^(?:[1-9]|1[0-2])[AB]$/).nullable().default(null),
    openKey: z.string().regex(/^(?:[1-9]|1[0-2])[dm]$/).nullable().default(null),
    scale: z.enum(["major", "minor"]).nullable().default(null),
    confidence,
  }),
  structure: z.object({
    introEndSec: finite.nonnegative(),
    outroStartSec: finite.nonnegative(),
    firstPeakSec: finite.nonnegative(),
    fadeInContourDb: z.array(finite.min(-96).max(6)).min(1).max(60),
    fadeOutContourDb: z.array(finite.min(-96).max(6)).min(1).max(60),
  }),
  classification: z.object({
    genres: z.array(z.object({
      name: z.string().min(1).max(60),
      subgenre: z.string().min(1).max(60).optional(),
      confidence,
    })).max(4),
    moods: z.array(z.object({
      name: analysisMoodSchema,
      confidence,
    })).max(4),
    valence: confidence,
    arousal: confidence,
    danceability: confidence,
    voiceInstrumental: z.object({
      label: analysisVocalTypeSchema,
      vocalPresence: confidence,
      confidence,
    }),
  }),
  similarity: z.object({
    method: z.literal("audio-embedding-v2"),
    vector: z.array(finite).length(64),
    confidence,
  }),
  provenance: z.object({
    engine: z.string().min(1).max(120),
    sampleRate: z.union([z.literal(16000), z.literal(22050)]),
    notes: z.array(z.string().max(300)).max(16),
  }),
});
export type TrackAnalysisV2 = z.infer<typeof analysisV2Schema>;

export const ANALYSIS_V3_VERSION = 3;
export const ANALYSIS_V3_ALGORITHM = "mint-dsp-v3";
/** Newest result version any Mint engine produces. The Node worker still produces v2 (`ANALYSIS_VERSION`). */
export const LATEST_ANALYSIS_VERSION = ANALYSIS_V3_VERSION;

export const ANALYSIS_TAG_KINDS = ["genre", "mood", "theme", "instrument", "attribute"] as const;
export const analysisTagKindSchema = z.enum(ANALYSIS_TAG_KINDS);
export type AnalysisTagKind = z.infer<typeof analysisTagKindSchema>;

const seconds = finite.min(0).max(86_400);
const base64 = (max: number) => z.string().max(max).regex(/^[A-Za-z0-9+/]*={0,2}$/);

export const analysisSectionSchema = z.object({
  startSec: seconds,
  endSec: seconds,
  label: z.string().regex(/^[A-L]$/),
  energy: confidence,
  loudnessDb: finite.min(-96).max(6),
});
export type AnalysisSection = z.infer<typeof analysisSectionSchema>;

export const analysisAttributesSchema = z.object({
  energy: confidence,
  valence: confidence,
  danceability: confidence,
  acousticness: confidence,
  instrumentalness: confidence,
  speechiness: confidence,
  liveness: confidence,
  source: z.enum(["dsp", "model"]),
});
export type AnalysisAttributes = z.infer<typeof analysisAttributesSchema>;

/**
 * mint-dsp-v3 is a superset of v2: every v2 field keeps its meaning so Smart
 * Fades, normalization and smart rules work unchanged. Large per-track series
 * are compact base64 (u8 curves, f16 embeddings) to stay far below the 1 MiB
 * result cap. Learned fields are null/empty when the model tier is not installed.
 */
export const analysisV3Schema = analysisV2Schema.extend({
  version: z.literal(ANALYSIS_V3_VERSION),
  algorithm: z.literal(ANALYSIS_V3_ALGORITHM),
  rhythm: z.object({
    beats: z.array(seconds).max(16_384),
    downbeats: z.array(seconds).max(4_096),
    beatsPerBar: z.union([z.literal(3), z.literal(4)]),
    confidence,
  }),
  sections: z.array(analysisSectionSchema).max(64),
  hook: z.object({ startSec: seconds, endSec: seconds, confidence }).nullable(),
  timeline: z.object({
    hopSec: finite.min(0.02).max(2),
    loudness: base64(131_072),
    low: base64(131_072),
    mid: base64(131_072),
    high: base64(131_072),
  }).nullable(),
  attributes: analysisAttributesSchema,
  chromaprint: z.object({
    algorithm: z.literal(2),
    durationSec: finite.positive().max(86_400),
    fingerprint: base64(65_536),
  }).nullable(),
  embedding: z.object({
    model: z.string().min(1).max(120),
    dim: finite.int().min(8).max(2048),
    encoding: z.literal("f16le-base64"),
    vector: base64(16_384),
  }).nullable(),
  tags: z.array(z.object({
    name: z.string().min(1).max(80),
    kind: analysisTagKindSchema,
    score: confidence,
    source: z.string().min(1).max(80),
  })).max(64),
  tiers: z.object({
    dsp: z.string().min(1).max(60),
    ml: z.string().min(1).max(120).nullable(),
  }),
});
export type TrackAnalysisV3 = z.infer<typeof analysisV3Schema>;

export const analysisSchema = z.discriminatedUnion("version", [analysisV1Schema, analysisV2Schema, analysisV3Schema]);
export type TrackAnalysis = z.infer<typeof analysisSchema>;

export const analysisStatusSchema = z.enum(["pending", "running", "complete", "failed", "cancelled"]);
export type AnalysisStatus = z.infer<typeof analysisStatusSchema>;

export const analysisControlsSchema = z.object({
  enabled: z.boolean(),
  paused: z.boolean(),
  executionMode: analysisExecutionModeSchema.default("hybrid"),
  concurrency: z.number().int().min(1).max(4),
  maxDurationSec: z.number().int().min(10).max(7200),
  timeoutSec: z.number().int().min(10).max(900),
  intervalSec: z.number().int().min(5).max(3600),
  startHourUtc: z.number().int().min(0).max(23),
  endHourUtc: z.number().int().min(0).max(24),
});
export type AnalysisControls = z.infer<typeof analysisControlsSchema>;
