import * as z from "zod";
import { analysisV1Schema, analysisV2Schema, analysisV3Schema } from "@mint/core/analysis";

const common = {
  version: true,
  algorithm: true,
  measuredAt: true,
  durationSec: true,
  integratedLufs: true,
  truePeakDbtp: true,
  leadingSilenceSec: true,
  trailingSilenceSec: true,
  waveform: true,
  tempo: true,
  key: true,
} as const;

const v1 = analysisV1Schema.pick(common);
const v2Fields = { ...common, lraLu: true, crestFactorDb: true, structure: true, classification: true } as const;
const v2 = analysisV2Schema.pick(v2Fields);
// v3 adds playback structure and visualizer curves; embedding/fingerprint stay server-side.
const v3 = analysisV3Schema.pick({ ...v2Fields, rhythm: true, sections: true, hook: true, attributes: true, timeline: true });

export const playerAnalysisSchema = z.discriminatedUnion("version", [v1, v2, v3]);
export type PlayerAnalysis = z.infer<typeof playerAnalysisSchema>;
