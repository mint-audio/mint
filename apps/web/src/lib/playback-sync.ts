/**
 * Pure rules that keep every device's view of one playback device consistent.
 *
 * The playback device owns the playhead. A scrub is only a preview: while one is live (and until the device confirms
 * the seek) its ordinary heartbeat reports describe the old position, so they must not move the displayed playhead.
 * Positions are extrapolated on the server's clock, because a phone's wall clock can be seconds away from the server's.
 */

/** How long a scrub target outranks the device's own reports; also the longest a lost seek can freeze remote displays. */
export const SEEK_SETTLE_MS = 4500;
/** A device report this close to the scrub target confirms the seek. */
const CONFIRM_TOLERANCE_SECONDS = 2.5;

export interface SyncReportShape {
  id: string;
  trackId: string | null;
  playing: boolean;
  time: number;
  scrubbing: boolean;
  /** Server clock, milliseconds. */
  reportedAt: number;
}

export interface SeekHold {
  trackId: string | null;
  target: number;
  /** Local clock of the latest preview or seek request. */
  at: number;
  until: number;
}

export interface ReportDecision {
  accept: boolean;
  hold: SeekHold | null;
}

/** A local request to move a device's playhead (a preview or a seek command). */
export function seekHold(trackId: string | null, target: number, now: number): SeekHold {
  return { trackId, target, at: now, until: now + SEEK_SETTLE_MS };
}

/** Decide whether a report from `next.id` may replace `existing`, given any live scrub or seek hold for that device. */
export function judgeReport<T extends SyncReportShape>(existing: T | undefined, next: T, hold: SeekHold | null, now: number): ReportDecision {
  if (existing && next.reportedAt < existing.reportedAt) return { accept: false, hold };
  if (next.scrubbing) return { accept: true, hold: seekHold(next.trackId, next.time, now) };
  if (!hold || now >= hold.until || hold.trackId !== next.trackId) return { accept: true, hold: null };
  const elapsed = next.playing ? Math.max(0, now - hold.at) / 1000 : 0;
  const confirmed = next.time >= hold.target - CONFIRM_TOLERANCE_SECONDS && next.time <= hold.target + CONFIRM_TOLERANCE_SECONDS + elapsed;
  return confirmed ? { accept: true, hold: null } : { accept: false, hold };
}

/** Every device's latest accepted report, with the scrub and seek holds that decide which later reports may replace it. */
export function createReportStore<T extends SyncReportShape>() {
  const reports = new Map<string, T>();
  const holds = new Map<string, SeekHold>();
  return {
    reports,
    /** Returns whether `next` replaced the stored report. `serverNow` is only used to tell when a snapshot may fill in. */
    ingest(next: T, snapshot: boolean, now: number, serverNow: number) {
      const existing = reports.get(next.id), hold = holds.get(next.id) ?? null;
      if (snapshot) {
        // Heartbeat snapshots only fill in when the live event stream has gone quiet and no seek is settling.
        if (hold && now < hold.until) return false;
        if (existing && !(next.reportedAt >= existing.reportedAt && serverNow - existing.reportedAt > SNAPSHOT_QUIET_MS)) return false;
      }
      const decision = judgeReport(existing, next, hold, now);
      if (decision.hold) holds.set(next.id, decision.hold); else holds.delete(next.id);
      if (decision.accept) reports.set(next.id, next);
      return decision.accept;
    },
    /** This device asked the playback device to seek; its older in-flight reports must not undo that. */
    expectSeek(id: string, trackId: string | null, target: number, now: number) { holds.set(id, seekHold(trackId, target, now)); },
    cancelSeek(id: string) { holds.delete(id); },
    /** Apply a local optimistic edit that outranks anything reported before `reportedAt`. */
    edit(id: string, patch: Partial<T>, reportedAt: number) {
      const existing = reports.get(id);
      if (existing) reports.set(id, { ...existing, ...patch, scrubbing: false, reportedAt });
    },
  };
}

/** How long a live report stream must be silent before a heartbeat snapshot may stand in for it. */
const SNAPSHOT_QUIET_MS = 5000;
/** Remote scrub previews older than this stop pinning the displayed position. */
export const SCRUB_FRESH_MS = 1500;

/**
 * Estimates the server clock from realtime events. The sample with the smallest delivery delay is the closest to the
 * true offset, so the best recent sample wins; samples expire so slow clock drift is followed.
 */
export function createServerClock(windowMs = 60_000) {
  let samples: { offset: number; at: number }[] = [];
  let best = 0;
  return {
    observe(serverMs: number, localMs: number) {
      if (!Number.isFinite(serverMs)) return;
      samples = samples.filter((sample) => localMs - sample.at < windowMs);
      samples.push({ offset: serverMs - localMs, at: localMs });
      best = Math.max(...samples.map((sample) => sample.offset));
    },
    offset: () => best,
    now: (localMs = Date.now()) => localMs + best,
  };
}

export const serverClock = createServerClock();
