const day = (at: Date) => Date.UTC(at.getFullYear(), at.getMonth(), at.getDate()) / 86_400_000;

/** "Today", "Yesterday", or the date in the listener's own words, with the year once that is another one. */
export function dayLabel(at: Date, now = new Date()) {
  const ago = day(now) - day(at);
  if (ago === 0 || ago === 1) return ago ? "Yesterday" : "Today";
  return at.toLocaleDateString(undefined, { weekday: "long", month: "long", day: "numeric",
    ...(at.getFullYear() !== now.getFullYear() && { year: "numeric" }) });
}

/** "3:40 PM", and how often when the song was repeated. */
export const playTime = (at: Date, times = 1) =>
  `${at.toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" })}${times > 1 ? ` · ${times} times` : ""}`;

export const removePlaysLabel = (times: number) => times > 1 ? `Remove ${times} plays from history` : "Remove from history";

/** Listening history by day. Back-to-back plays of one song become a single row, which keeps the `ids` of them all. */
export function playDays<T>(plays: readonly T[], read: (play: T) => { id: string; trackId: string; createdAt: string }, now = new Date()) {
  const days: { label: string; rows: { play: T; at: Date; ids: string[] }[] }[] = [];
  let last = "";
  for (const play of plays) {
    const { id, trackId, createdAt } = read(play), at = new Date(createdAt), label = dayLabel(at, now);
    if (days.at(-1)?.label !== label) { days.push({ label, rows: [] }); last = ""; }
    const { rows } = days.at(-1)!;
    if (last === trackId) rows.at(-1)!.ids.push(id);
    else rows.push({ play, at, ids: [id] });
    last = trackId;
  }
  return days;
}
