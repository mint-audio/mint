import assert from "node:assert/strict";
import test from "node:test";
import { readFileSync, writeFileSync } from "node:fs";
import { analysisSchema } from "../../../packages/core/src/analysis.ts";

function fixture(version) {
  if (version === 3) {
    return {
      ...fixture(2),
      version: 3,
      algorithm: "mint-dsp-v3",
      rhythm: { beats: [0.5, 1], downbeats: [0.5], beatsPerBar: 4, confidence: 0.5 },
      sections: [{ startSec: 0, endSec: 1, label: "A", energy: 0.5, loudnessDb: -20 }],
      hook: { startSec: 0, endSec: 1, confidence: 0.5 },
      timeline: { hopSec: 0.1, loudness: "AAE=", low: "AAE=", mid: "AAE=", high: "AAE=" },
      attributes: { energy: 0, valence: 0, danceability: 0, acousticness: 0, instrumentalness: 0, speechiness: 0, liveness: 0, source: "dsp" },
      chromaprint: { algorithm: 2, durationSec: 1, fingerprint: "AQAAAA==" },
      embedding: { model: "fixture", dim: 8, encoding: "f16le-base64", vector: "AAAAAAAAAAAAAAAAAAAAAA==" },
      tags: [{ name: "rock", kind: "genre", score: 0.5, source: "fixture" }],
      tiers: { dsp: "mint-dsp-v3.0", ml: null },
    };
  }
  const v2 = version === 2;
  return {
    version,
    algorithm: v2 ? "mint-dsp-v2" : "mint-dsp-v1",
    fingerprint: { sha256: "a".repeat(64), bytes: 1, mtimeMs: 0 },
    measuredAt: "2024-02-29T12:34:56.123Z",
    durationSec: 1, integratedLufs: null, truePeakDbtp: null,
    leadingSilenceSec: 0, trailingSilenceSec: 0,
    energy: { rms: 0, peak: 0, dynamicRangeDb: 0 },
    waveform: [0], tempo: { bpm: null, confidence: 0 },
    key: { name: null, confidence: 0 },
    ...(v2 ? {
      structure: { introEndSec: 0, outroStartSec: 0, firstPeakSec: 0, fadeInContourDb: [0], fadeOutContourDb: [0] },
      classification: { genres: [], moods: [], valence: 0, arousal: 0, danceability: 0,
        voiceInstrumental: { label: "instrumental", vocalPresence: 0, confidence: 0 } },
    } : {}),
    similarity: { method: v2 ? "audio-embedding-v2" : "audio-descriptors-v1", vector: Array(v2 ? 64 : 25).fill(0), confidence: 0 },
    provenance: { engine: v2 ? "fixture" : "ffmpeg+mint-dsp", sampleRate: v2 ? 16000 : 8000, notes: [] },
  };
}

for (const version of [1, 2, 3]) {
  test(`v${version} actual Node schema Unicode and canonicalization`, () => {
    const value = fixture(version);
    value.key.name = "🎵".repeat(20);
    assert.equal(value.key.name.length, 40);
    value.unknown = true;
    value.energy.unknown = true;
    const parsed = analysisSchema.parse(value);
    assert.equal(parsed.key.name, value.key.name);
    assert.equal(Object.hasOwn(parsed, "unknown"), false);
    assert.equal(Object.hasOwn(parsed.energy, "unknown"), false);
    if (version >= 2) {
      assert.equal(parsed.lraLu, null);
      assert.equal(parsed.tempo.tempoStability, 0);
      assert.equal(parsed.tempo.firstDownbeatSec, 0);
      assert.equal(parsed.key.camelot, null);
    }

    value.key.name = "🎵".repeat(21);
    assert.equal(analysisSchema.safeParse(value).success, false);
    value.key.name = JSON.parse('"\\ud800"');
    assert.equal(analysisSchema.safeParse(value).success, true);
    value.measuredAt = "2023-02-29T12:34:56Z";
    assert.equal(analysisSchema.safeParse(value).success, false);
  });
}

function corpus() {
  const cases = [];
  for (const version of [1, 2, 3]) {
    const add = (name, mutate) => {
      const input = fixture(version);
      mutate(input);
      const result = analysisSchema.safeParse(input);
      cases.push({ name: `v${version} ${name}`, input, expected: result.success ? result.data : null });
    };
    add("baseline", () => {});
    add("unknown fields", v => { v.extra = 1; v.energy.extra = 1; v.fingerprint.extra = 1; v.tempo.extra = 1; });
    for (const date of ["0000-02-29T23:59:59Z", "1900-02-29T12:00:00Z", "2000-02-29T00:00:00.123456789Z", "2024-01-01T12:00Z", "2024-01-01T12:00:60Z", "2024-01-01T12:00:00+00:00", "2024-01-01T12:00:00.Z"])
      add(`datetime ${date}`, v => { v.measuredAt = date; });
    for (const n of [0, -1, 1.5, 1, 9007199254740991, 9007199254740992])
      add(`bytes ${n}`, v => { v.fingerprint.bytes = n; });
    for (const n of [-120, 20, -120.01, 20.01, null])
      add(`lufs ${n}`, v => { v.integratedLufs = n; });
    for (const n of [-150, 30, -150.01, 30.01, null])
      add(`peak ${n}`, v => { v.truePeakDbtp = n; });
    for (const n of [0, -0.01, 1e100])
      add(`duration ${n}`, v => { v.durationSec = n; });
    for (const n of [0, 1, -0.01, 1.01])
      add(`confidence ${n}`, v => { v.tempo.confidence = n; });
    for (const n of [40, 220, 39.9, 220.1, null])
      add(`bpm ${n}`, v => { v.tempo.bpm = n; });
    for (const n of [0, 1, 256, 257])
      add(`waveform ${n}`, v => { v.waveform = Array(n).fill(1); });
    for (const n of [24, 25, 63, 64, 65])
      add(`vector ${n}`, v => { v.similarity.vector = Array(n).fill(0); });
    for (const n of [20, 21])
      add(`unicode name ${n}`, v => { v.key.name = "🎵".repeat(n); });
    add("missing required", v => { delete v.energy.rms; });
    add("wrong nested type", v => { v.energy = []; });
    add("wrong algorithm", v => { v.algorithm = version === 3 ? "mint-dsp-v2" : "mint-dsp-v3"; });
    add("hash uppercase", v => { v.fingerprint.sha256 = "A".repeat(64); });
    add("negative mtime", v => { v.fingerprint.mtimeMs = -1; });
    add("notes overflow", v => { v.provenance.notes = Array(version === 1 ? 13 : 17).fill(""); });
    if (version === 3) {
      for (const key of ["rhythm", "sections", "hook", "timeline", "attributes", "chromaprint", "embedding", "tags", "tiers"])
        add(`v3 missing ${key}`, v => { delete v[key]; });
      for (const key of ["hook", "timeline", "chromaprint", "embedding"])
        add(`v3 null ${key}`, v => { v[key] = null; });
      add("v3 null rhythm", v => { v.rhythm = null; });
      add("v3 unknown nested", v => { v.rhythm.extra = 1; v.attributes.extra = 1; v.tags[0].extra = 1; v.tiers.extra = 1; });
      for (const n of [3, 4, 2, 5])
        add(`v3 beatsPerBar ${n}`, v => { v.rhythm.beatsPerBar = n; });
      for (const n of [0, 86400, -0.001, 86400.1])
        add(`v3 beat ${n}`, v => { v.rhythm.beats = [n]; });
      for (const s of ["A", "L", "M", "a", "AA", ""])
        add(`v3 label ${s}`, v => { v.sections[0].label = s; });
      for (const n of [0, 64, 65])
        add(`v3 sections ${n}`, v => { v.sections = Array.from({ length: n }, () => ({ startSec: 0, endSec: 1, label: "B", energy: 0, loudnessDb: -96 })); });
      for (const n of [-96, 6, -96.1, 6.1])
        add(`v3 section db ${n}`, v => { v.sections[0].loudnessDb = n; });
      for (const n of [0.02, 2, 0.019, 2.01])
        add(`v3 hop ${n}`, v => { v.timeline.hopSec = n; });
      for (const s of ["", "AA==", "AAA=", "A===", "A-_B", "QUJD"])
        add(`v3 base64 ${s}`, v => { v.timeline.low = s; v.chromaprint.fingerprint = s; });
      for (const s of ["dsp", "model", "other"])
        add(`v3 attribute source ${s}`, v => { v.attributes.source = s; });
      for (const n of [1.01, -0.01])
        add(`v3 attribute ${n}`, v => { v.attributes.liveness = n; });
      for (const n of [1, 2, 3])
        add(`v3 chromaprint algorithm ${n}`, v => { v.chromaprint.algorithm = n; });
      for (const n of [0, 1, 86400, 86400.5])
        add(`v3 chromaprint duration ${n}`, v => { v.chromaprint.durationSec = n; });
      for (const n of [7, 8, 8.5, 2048, 2049])
        add(`v3 embedding dim ${n}`, v => { v.embedding.dim = n; });
      for (const s of ["f16le-base64", "f32"])
        add(`v3 embedding encoding ${s}`, v => { v.embedding.encoding = s; });
      add("v3 embedding empty model", v => { v.embedding.model = ""; });
      for (const s of ["genre", "mood", "theme", "instrument", "attribute", "era"])
        add(`v3 tag kind ${s}`, v => { v.tags[0].kind = s; });
      for (const n of [0, 64, 65])
        add(`v3 tags ${n}`, v => { v.tags = Array.from({ length: n }, () => ({ name: "x", kind: "mood", score: 1, source: "s" })); });
      add("v3 tag long name", v => { v.tags[0].name = "x".repeat(81); });
      add("v3 tiers ml string", v => { v.tiers.ml = "effnet"; });
      add("v3 tiers empty dsp", v => { v.tiers.dsp = ""; });
      add("v3 tiers long dsp", v => { v.tiers.dsp = "x".repeat(61); });
    }
    add("long note", v => { v.provenance.notes = ["x".repeat(301)]; });
    if (version >= 2) {
      add("nullable defaults", v => { v.lraLu = null; v.tempo.firstDownbeatSec = null; v.key.camelot = null; });
      add("invalid null default", v => { v.tempo.tempoStability = null; });
      for (const n of [0, 100, -1, 101])
        add(`lra ${n}`, v => { v.lraLu = n; });
      for (const n of [0, 1, -0.01, 1.01, null])
        add(`flatness ${n}`, v => { v.energy.spectralFlatness = n; });
      for (const s of ["1A", "12B", "0A", "13A", "01A", "1a"])
        add(`camelot ${s}`, v => { v.key.camelot = s; });
      for (const s of ["1d", "12m", "0d", "13m", "1D"])
        add(`openKey ${s}`, v => { v.key.openKey = s; });
      for (const s of ["major", "minor", "dorian", null])
        add(`scale ${s}`, v => { v.key.scale = s; });
      for (const s of ["4/4", "3/4", "6/8", "2/4"])
        add(`timeSignature ${s}`, v => { v.tempo.timeSignature = s; });
      for (const n of [0, 1, 60, 61])
        add(`contour ${n}`, v => { v.structure.fadeInContourDb = Array(n).fill(-96); });
      for (const n of [-96, 6, -96.1, 6.1])
        add(`contour bound ${n}`, v => { v.structure.fadeOutContourDb = [n]; });
      for (const n of [0, 1, 4, 5])
        add(`genres ${n}`, v => { v.classification.genres = Array.from({length:n}, () => ({name:"Rock",confidence:1,extra:true})); });
      add("genre empty", v => { v.classification.genres = [{name:"",confidence:0}]; });
      add("genre optional null", v => { v.classification.genres = [{name:"Rock",subgenre:null,confidence:0}]; });
      for (const s of ["energetic", "focus", "invalid"])
        add(`mood ${s}`, v => { v.classification.moods = [{name:s,confidence:0,extra:true}]; });
      for (const s of ["vocal", "instrumental", "spoken-word", "other"])
        add(`vocal ${s}`, v => { v.classification.voiceInstrumental.label = s; });
      for (const n of [8000,16000,22050,44100])
        add(`sample rate ${n}`, v => { v.provenance.sampleRate = n; });
      add("empty engine", v => { v.provenance.engine = ""; });
    }
  }
  return cases;
}

const corpusPath = new URL("./node-schema-corpus.json", import.meta.url);
if (process.argv.includes("--generate")) {
  writeFileSync(corpusPath, `${JSON.stringify(corpus())}\n`);
}
test("stored synthetic corpus matches the current Node schema", () => {
  assert.deepEqual(JSON.parse(readFileSync(corpusPath, "utf8")), corpus());
});

test("JSON overflow in unknown fields is stripped, but rejected in measured fields", () => {
  const raw = JSON.stringify(fixture(1));
  const unknown = JSON.parse(raw.replace(/^\{/, '{"unknown":1e400,'));
  assert.equal(analysisSchema.safeParse(unknown).success, true);
  const measured = JSON.parse(raw.replace('"durationSec":1', '"durationSec":1e400'));
  assert.equal(analysisSchema.safeParse(measured).success, false);
});

test("deep unknown JSON is stripped without a schema depth limit", () => {
  const raw = JSON.stringify(fixture(1));
  const nested = "[".repeat(500) + "0" + "]".repeat(500);
  const parsed = JSON.parse(raw.replace(/^\{/, `{"unknown":${nested},`));
  assert.equal(analysisSchema.safeParse(parsed).success, true);
});

test("objects with serde reserved keys are never numbers", () => {
  const raw = JSON.stringify(fixture(1));
  const invalid = JSON.parse(raw.replace('"durationSec":1', '"durationSec":{"$serde_json::private::Number":"1"}'));
  assert.equal(analysisSchema.safeParse(invalid).success, false);
  const valid = JSON.parse(raw.replace('"energy":{', '"energy":{"$serde_json::private::Number":"1",'));
  assert.equal(analysisSchema.safeParse(valid).success, true);
});
