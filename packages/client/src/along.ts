// "Play here too": this device plays the same songs as another one, at the same moment. Every device measures the
// server's clock, the leading one says when its song began on that clock, and the others steer towards it: a jump
// when they are far off, otherwise a slightly different speed, which can't be heard. Browser and phone both use this.
// Another member who shares what they play can lead too: then their reports are asked for, and are only roughly in step.

/** A device that has not reported for this long is offline. Equal to DEVICE_ONLINE_MS, which lives beside the schemas. */
const GONE_MS = 25_000, GRACE_MS = 15_000;
/** A locked phone hears little of the others, so one that plays along counts for this long. */
const JOINED_MS = 600_000;
/** Seconds apart before anything is done, and before it jumps instead of changing speed. */
const CLOSE = 0.035, JUMP = 0.25, FAR = 1;
/** The most the speed changes. */
const BEND = 0.04;
const SETTLE_MS = 2500, LOAD_MS = 10_000, MEASURE_MS = 60_000, ASK_MS = 3000;

export type AlongReport = {
  id: string; playing: boolean; time: number; duration: number; trackId: string | null; reportedAt: number;
  scrubbing?: boolean; along?: boolean;
  /** When the song began on the server's clock, if its device knows. */
  startedAt?: number | null;
  nextId?: string | null;
};
/** This device's own player; seconds. */
export type AlongPlayer = { trackId: string | null; nextId: string | null; position: number; duration: number; playing: boolean; loading: boolean };
/** What the player must do now. Nothing set: it is in step. */
export type AlongStep = {
  load?: { ids: string[]; position: number; playing: boolean };
  /** The song after this one changed. */
  next?: string | null;
  seek?: number; toggle?: boolean; speed?: number;
  /** Paused on this device, or nothing left to follow. */
  leave?: boolean;
};

/** Milliseconds the server's clock is ahead. The quickest answer is the most exact one. */
export async function measureClock(ask: () => Promise<number>, now: () => number = Date.now, rounds = 6) {
  let best = Infinity, offset: number | undefined;
  for (let i = 0; i < rounds; i++) {
    const sent = now(), server = await ask(), trip = now() - sent;
    if (Number.isFinite(server) && trip < best) { best = trip; offset = server - (sent + trip / 2); }
  }
  return offset;
}

/** When a song began, from positions that arrive a little late at random: the earliest recent one is the truest. */
function steady() {
  let seen: { at: number; began: number }[] = [];
  return (at: number, began: number) => {
    if (seen.length && Math.abs(began - seen[seen.length - 1]!.began) > 300) seen = [];
    seen = [...seen.filter((item) => at - item.at < 1200), { at, began }];
    return Math.min(...seen.map((item) => item.began));
  };
}

export function createAlong(options: {
  /** The server's clock now, in milliseconds. Fails on a server without one; playing together is then only roughly in step. */
  ask: () => Promise<number>;
  /** A rough server clock, from live events. */
  rough: () => number;
  /** What another member plays, or null when they stopped sharing it. */
  member?: (id: string) => Promise<Omit<AlongReport, "id"> | null>;
  now?: () => number;
}) {
  const now = options.now ?? Date.now;
  const reports = new Map<string, AlongReport>();
  let on = false, offset: number | undefined, measuredAt = -Infinity, measuring = false;
  let leader: string | undefined, lostAt: number | undefined, settled = 0, speed = 1, lead = 0, jumps = 0;
  let wanted: { trackId: string; until: number } | undefined, wasPlaying = false, song: string | null = null;
  let coming: { id: string | null; until: number } | undefined;
  let mine = steady(), own = steady();
  let person: string | null = null, theirs: AlongReport | null = null, askedAt = -Infinity, asking = 0;
  const listeners = new Set<() => void>();
  const changed = () => { for (const listen of listeners) listen(); };
  const serverNow = () => offset === undefined ? options.rough() : now() + offset;
  const online = (report: AlongReport) => serverNow() - report.reportedAt <= GONE_MS;
  const joined = (here: string | null) => [...reports.values()].some((report) => report.along && report.id !== here && serverNow() - report.reportedAt <= JOINED_MS);
  const reset = () => { settled = 0; speed = 1; lead = 0; jumps = 0; wanted = undefined; wasPlaying = false; leader = undefined; lostAt = undefined; mine = steady(); };

  function measure() {
    if (measuring || now() - measuredAt < MEASURE_MS) return;
    measuring = true;
    void measureClock(options.ask, now).then((value) => { if (value !== undefined) offset = value; }, () => {})
      .finally(() => { measuring = false; measuredAt = now(); });
  }

  function askMember() {
    const id = person;
    // A question that was never answered doesn't end it.
    if (!id || !options.member || now() - askedAt < (asking ? LOAD_MS : ASK_MS)) return;
    const turn = ++asking;
    askedAt = now();
    void options.member(id).then((report) => { if (person === id && turn === asking) theirs = report && { ...report, id }; }, () => {})
      .finally(() => { if (turn === asking) asking = 0; });
  }

  function follow() {
    if (person) return theirs?.trackId && online(theirs) ? theirs : undefined;
    const found = [...reports.values()].filter((report) => !report.along && report.trackId && online(report));
    const playing = found.filter((report) => report.playing).sort((a, b) => b.reportedAt - a.reportedAt);
    return playing.find((report) => report.id === leader) ?? playing[0] ?? found.find((report) => report.id === leader)
      ?? found.sort((a, b) => b.reportedAt - a.reportedAt)[0];
  }

  return {
    /** This device plays along. */
    get on() { return on; },
    /** It does so with another device of this account, which then has the controls and keeps the history. */
    get device() { return on && !person; },
    /** The member it plays along with instead. */
    get person() { return person; },
    subscribe(listen: () => void) { listeners.add(listen); return () => { listeners.delete(listen); }; },
    join(member: string | null = null) {
      if (!on || person !== member) { on = true; person = member; theirs = null; askedAt = -Infinity; asking = 0; reset(); changed(); }
      measure();
    },
    leave() { if (!on) return; on = false; person = null; theirs = null; changed(); },
    /** Reports of every device on the account, this one included. */
    hear(report: AlongReport) {
      const last = reports.get(report.id);
      if (report.scrubbing || last && last.reportedAt > report.reportedAt) return;
      reports.set(report.id, report);
      if (report.along && report.playing) measure();
    },
    /** Whether another device plays along with this one. */
    joined: (here: string | null) => !on && joined(here),
    /** Nothing heard from a playing device for a while: ask for the list of devices. */
    get quiet() { return on && !person && ![...reports.values()].some((report) => !report.along && serverNow() - report.reportedAt < 12_000); },
    /** Whether there is a device to follow, and whether it is playing. */
    get found() { return !!follow(); },
    get leading() { return !!follow()?.playing; },
    /** For this device's own reports while another one plays along. `here` is this device. */
    startedAt(here: string | null, position: number, playing: boolean) {
      if (on || !playing || !joined(here)) { own = steady(); return null; }
      measure();
      return offset === undefined ? null : own(now(), now() - position * 1000) + offset;
    },
    step(here: string | null, player: AlongPlayer): AlongStep {
      if (!on) return {};
      measure();
      askMember();
      if (here) reports.delete(here);
      const at = now(), from = follow();
      if (!from) {
        lostAt ??= at;
        return at - lostAt > GRACE_MS ? { leave: true } : {};
      }
      lostAt = undefined; leader = from.id;
      const server = serverNow(), exact = offset !== undefined && typeof from.startedAt === "number" && from.playing;
      const target = !from.playing ? from.time : exact ? (server - from.startedAt!) / 1000 : from.time + Math.max(0, server - from.reportedAt) / 1000;
      const stopped = wasPlaying && !player.playing && !player.loading;
      wasPlaying = player.playing;
      if (player.trackId !== from.trackId) {
        // It went on to the next song by itself, a moment before the other device said so.
        if (player.trackId && player.trackId === from.nextId && from.playing && from.duration > 0 && target > from.duration - 2) return {};
        if (wanted?.trackId === from.trackId && at < wanted.until) return {};
        wanted = { trackId: from.trackId!, until: at + LOAD_MS }; settled = at + SETTLE_MS; jumps = 0; speed = 1; mine = steady();
        return { load: { ids: [from.trackId!, ...from.nextId ? [from.nextId] : []], position: Math.max(0, target + (from.playing ? lead : 0)), playing: from.playing } };
      }
      wanted = undefined;
      // Every song starts at its own speed again.
      if (song !== player.trackId) { song = player.trackId; coming = undefined; speed = 1; mine = steady(); }
      const step: AlongStep = {}, after = from.nextId ?? null;
      // Asked once, with time to look the song up.
      if (player.nextId !== after && (coming?.id !== after || at >= coming.until)) { coming = { id: after, until: at + LOAD_MS }; step.next = after; }
      const over = from.duration > 0 && target >= from.duration - 0.5;
      if (!from.playing) {
        if (player.playing) { wasPlaying = false; step.toggle = true; }
        else if (!player.loading && at >= settled && Math.abs(player.position - target) > FAR) { step.seek = target; settled = at + SETTLE_MS; }
        return step;
      }
      if (over || player.loading) return step;
      if (!player.playing) {
        if (stopped && !(player.duration > 0 && player.position > player.duration - 1.5)) return { leave: true };
        if (at >= settled) { step.toggle = true; step.seek = target + lead; settled = at + SETTLE_MS; }
        return step;
      }
      const began = mine(at, at - player.position * 1000);
      const apart = target - (at - began) / 1000;
      if (at < settled) return step;
      const jump = exact ? jumps < 3 ? JUMP : FAR : FAR * 1.5;
      if (Math.abs(apart) > jump) {
        // A jump lands late by as long as it takes to load, so the next one aims ahead by that much.
        lead = jumps ? Math.max(0, Math.min(2, lead + apart)) : lead;
        jumps++; settled = at + SETTLE_MS; mine = steady();
        step.seek = Math.max(0, target + lead);
        if (speed !== 1) step.speed = speed = 1;
        return step;
      }
      if (Math.abs(apart) < CLOSE) jumps = 0;
      const enough = speed === 1 ? CLOSE : CLOSE / 3;
      const bend = !exact || Math.abs(apart) < enough ? 0 : Math.sign(apart) * Math.max(0.01, Math.min(BEND, Math.round(Math.abs(apart) * 25) / 100));
      if (1 + bend !== speed) step.speed = speed = 1 + bend;
      return step;
    },
  };
}
