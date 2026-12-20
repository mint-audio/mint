/** Sleep timer: a player stops at a moment in time, or when its current song is over. */
export const END_OF_SONG = -1;
/** The music fades out over the last moments before the timer ends. A song that plays to its end has its own ending. */
export const SLEEP_FADE_MS = 10_000;

/** Minutes, `END_OF_SONG`, or 0 for off. */
export const sleepChoices = [
  { value: 15, label: "15 minutes" }, { value: 30, label: "30 minutes" }, { value: 45, label: "45 minutes" },
  { value: 60, label: "1 hour" }, { value: END_OF_SONG, label: "End of this song" },
] as const;

/** What a choice means now: a time in UTC milliseconds, `END_OF_SONG`, or null for no timer. */
export const sleepTime = (choice: number, now = Date.now()) => choice > 0 ? now + choice * 60_000 : choice === END_OF_SONG ? END_OF_SONG : null;

/** Milliseconds until the music stops; Infinity without a timer or while waiting for the song to end. */
export const sleepLeft = (at: number | null | undefined, now = Date.now()) => at && at > 0 ? at - now : Infinity;

/** Share of the listener's volume to play at, 1 to 0. */
export const sleepVolume = (at: number | null | undefined, now = Date.now()) => Math.max(0, Math.min(1, sleepLeft(at, now) / SLEEP_FADE_MS));

export function sleepLabel(at: number | null | undefined, now = Date.now()) {
  if (!at) return "Off";
  return at === END_OF_SONG ? "End of this song" : `${Math.max(1, Math.ceil((at - now) / 60_000))} min left`;
}
