import type { PlayerItem } from "./playback";

type RecordingIdentity = {
  id?: string; title: string; artist: string; album: string | null; durationSec: number | null;
  existing?: { id: string; playable: boolean; recordingId?: string | null } | null;
};

export function normalizeSearchText(value: string) {
  return value.normalize("NFKD").replace(/\p{M}/gu, "").toLowerCase().replace(/[^\p{L}\p{N}]+/gu, " ").trim();
}

/** Drops trailing upload-marketing tags such as "(Official Audio)"; version words like Live or Remix are kept. */
const UPLOAD_TAG = /\s*[(\[]\s*(?:official\s+)?(?:(?:music\s+|lyric\s+|lyrics\s+)?video|audio|visuali[sz]er|lyrics?)\s*(?:hd|hq|4k)?\s*[)\]]\s*$/iu;
/** Removes up to two trailing upload tags; English-only (e.g. "Video Oficial" is not recognised). */
export function stripUploadTags(value: string) {
  let title = value;
  for (let i = 0; i < 2; i++) {
    const next = title.replace(UPLOAD_TAG, "");
    if (next === title || !normalizeSearchText(next)) break;
    title = next;
  }
  return title;
}

export function canonicalRecordingTitle(value: string) {
  return normalizeSearchText(stripUploadTags(value));
}

function sameRecording(local: PlayerItem, recording: RecordingIdentity) {
  if (local.type !== "track" || !normalizeSearchText(local.title) || !normalizeSearchText(local.artist ?? "") ||
      canonicalRecordingTitle(local.title) !== canonicalRecordingTitle(recording.title) ||
      normalizeSearchText(local.artist ?? "") !== normalizeSearchText(recording.artist)) return false;
  if (recording.existing?.id === local.id && recording.id && recording.existing.recordingId &&
      recording.id.toLowerCase() !== recording.existing.recordingId.toLowerCase()) return false;
  const duration = local.duration ? local.duration / 1000 : null;
  if (duration && recording.durationSec && Math.abs(duration - recording.durationSec) > 2.5) return false;
  // The same recording can appear on a compilation or have incomplete public metadata.
  if (recording.existing?.id === local.id) return true;
  return Boolean(duration && recording.durationSec &&
    (!local.album || !recording.album || normalizeSearchText(local.album) === normalizeSearchText(recording.album)));
}

/** Different-ID results that only differ by an upload tag, e.g. "Paradise" and "Paradise (Official Audio)". */
function titleVariant(a: RecordingIdentity, b: RecordingIdentity) {
  if (a.title === b.title || canonicalRecordingTitle(a.title) !== canonicalRecordingTitle(b.title) ||
      normalizeSearchText(a.artist) !== normalizeSearchText(b.artist)) return false;
  if (a.durationSec && b.durationSec && Math.abs(a.durationSec - b.durationSec) > 2.5) return false;
  return !a.album || !b.album || normalizeSearchText(a.album) === normalizeSearchText(b.album);
}

export function uniqueRecordingResults<T extends RecordingIdentity>(local: PlayerItem[], recordings: T[]): T[] {
  const byId = new Map<string, T>();
  for (const recording of recordings) {
    if (!recording.id) continue;
    const previous = byId.get(recording.id);
    if (!previous || (!previous.existing?.playable && recording.existing?.playable)) byId.set(recording.id, recording);
  }
  const emitted = new Set<string>();
  const kept: T[] = [];
  for (const recording of recordings) {
    if (recording.id && emitted.has(recording.id)) continue;
    if (recording.id) emitted.add(recording.id);
    const preferred = recording.id ? byId.get(recording.id)! : recording;
    if (local.some((item) => sameRecording(item, preferred))) continue;
    const twin = kept.findIndex((item) => titleVariant(item, preferred));
    if (twin < 0) kept.push(preferred);
    else if (!kept[twin]!.existing?.playable && preferred.existing?.playable) kept[twin] = preferred;
  }
  return kept;
}

/**
 * Whole searches to tap for a few typed letters, from recent searches and names already found: no
 * lookup of its own. A phrase fits when it, or a later word in it, starts with what was typed.
 */
export function searchSuggestions(typed: string, recent: string[], names: string[], limit = 4): string[] {
  const query = normalizeSearchText(typed);
  if (query.length < 2) return [];
  const seen = new Set([query]);
  const starts: string[] = [], contains: string[] = [];
  for (const name of [...recent, ...names]) {
    const phrase = stripUploadTags(name).trim(), text = normalizeSearchText(phrase);
    if (phrase.length > 60 || seen.has(text)) continue;
    if (text.startsWith(query)) starts.push(phrase);
    else if (text.includes(` ${query}`)) contains.push(phrase);
    else continue;
    seen.add(text);
  }
  return [...starts, ...contains].slice(0, limit);
}

/** The first spelling that differs from the search by more than accents, case or punctuation. */
export function betterSpelling(typed: string, ...corrected: (string | null | undefined)[]): string | null {
  const query = normalizeSearchText(typed);
  return corrected.find((text) => text && normalizeSearchText(text) !== query) ?? null;
}
