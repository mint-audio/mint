/** Mint Wrapped and "Your listening": the numbers the server sends and the slides web and phone make of them. */
import * as z from "zod";

const uuid = z.string().regex(/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i);
const count = z.number().int().nonnegative();
const label = z.string().max(500);

const song = z.object({ trackId: uuid, title: label, artist: label, album: label.nullable(), plays: count, minutes: count });
const artist = z.object({ /** The artist in the library. */ id: z.string().optional(), name: label, plays: count, minutes: count, trackId: uuid });
const album = z.object({ title: label, artist: label, plays: count, trackId: uuid });
const isoDate = z.string().regex(/^\d{4}-\d{2}-\d{2}$/);

export const wrappedReport = z.object({
  year: z.number().int(),
  window: z.object({ from: isoDate, through: isoDate }),
  minutes: count, plays: count, tracks: count, artists: count,
  topSongs: z.array(song).max(5),
  topArtists: z.array(artist).max(5),
  topAlbums: z.array(album).max(5),
  hours: z.array(count).length(24),
  busiestDay: z.object({ date: isoDate, minutes: count }).nullable(),
  topMonth: z.object({ month: z.number().int().min(1).max(12), minutes: count }).nullable(),
  activeDays: count, streak: count, newArtists: count, hadHistoryBefore: z.boolean(),
  firstPlay: z.object({ trackId: uuid, title: label, artist: label, at: z.string() }).nullable(),
  listenerRank: z.object({ rank: z.number().int().positive(), listeners: z.number().int().positive() }).nullable(),
});

export const wrappedDelivery = z.object({
  wrapped: z.object({
    year: z.number().int(), deliveredAt: z.string(), playlistId: uuid.nullable(), data: wrappedReport,
  }).nullable(),
});

export type WrappedReport = z.infer<typeof wrappedReport>;
export type WrappedDelivery = NonNullable<z.infer<typeof wrappedDelivery>["wrapped"]>;

export type SlideTheme = { from: string; to: string; accent: string; ink: string };
export type SlideRow = { rank: number; title: string; subtitle?: string; art?: string };
export type Slide = {
  id: string; theme: SlideTheme; /** At the top of a shared picture, instead of Mint Wrapped. */ brand?: string; kicker?: string; headline?: string; big?: string; bigLabel?: string;
  body?: string; art?: string; rows?: SlideRow[];
  /** Track whose audio plays under this slide. */
  audio?: string;
};

const themes: SlideTheme[] = [
  { from: "#0b3d2e", to: "#1db98a", accent: "#c8ffe9", ink: "#ffffff" },
  { from: "#3b0f6b", to: "#b14cff", accent: "#ffd6fb", ink: "#ffffff" },
  { from: "#7a1d00", to: "#ff7a1a", accent: "#fff0c2", ink: "#ffffff" },
  { from: "#0a2a6b", to: "#2ec4ff", accent: "#d9f4ff", ink: "#ffffff" },
  { from: "#6b0a3a", to: "#ff4f8b", accent: "#ffe0ec", ink: "#ffffff" },
  { from: "#1f2a00", to: "#8fa80f", accent: "#fbffd1", ink: "#ffffff" },
];
const theme = (index: number) => themes[index % themes.length]!;

export const artworkUrl = (trackId: string) => `/api/artwork/${trackId}`;
const compact = (value: number) => value.toLocaleString("en-US");
const monthNames = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

/** `2026-11-15` as a calendar date, without a timezone shifting it a day. */
export function calendarDate(value: string, options: Intl.DateTimeFormatOptions) {
  const [year, month, day] = value.split("-").map(Number) as [number, number, number];
  return new Date(Date.UTC(year, month - 1, day)).toLocaleDateString("en-US", { timeZone: "UTC", ...options });
}

const dayparts = [
  { name: "Early Bird", phrase: "in the morning", hours: [5, 6, 7, 8, 9, 10, 11] },
  { name: "Midday Maestro", phrase: "in the afternoon", hours: [12, 13, 14, 15, 16] },
  { name: "Golden Hour Listener", phrase: "in the evening", hours: [17, 18, 19, 20, 21] },
  { name: "Night Owl", phrase: "late at night", hours: [22, 23, 0, 1, 2, 3, 4] },
] satisfies { name: string; phrase: string; hours: number[] }[];

/** Listening hours arrive in UTC; shift them into the viewer's own day. */
export function localHours(hours: readonly number[], offsetMinutes: number) {
  const shift = Math.round(-offsetMinutes / 60);
  return hours.map((_, hour) => hours[(((hour - shift) % 24) + 24) % 24] ?? 0);
}

export function personality(hours: readonly number[], offsetMinutes: number) {
  const local = localHours(hours, offsetMinutes);
  const scored = dayparts.map((part) => ({ part, minutes: part.hours.reduce((sum, hour) => sum + (local[hour] ?? 0), 0) }));
  const best = scored.reduce((winner, next) => (next.minutes > winner.minutes ? next : winner));
  const peak = local.reduce((winner, minutes, hour) => (minutes > (local[winner] ?? 0) ? hour : winner), 0);
  const clock = new Date(2000, 0, 1, peak).toLocaleTimeString("en-US", { hour: "numeric" });
  return { name: best.part.name, phrase: best.part.phrase, peak: clock, total: local.reduce((sum, minutes) => sum + minutes, 0), share: best.minutes };
}

export function buildSlides(report: WrappedReport, offsetMinutes = new Date().getTimezoneOffset()): Slide[] {
  const slides: Slide[] = [];
  const add = (slide: Omit<Slide, "theme">) => slides.push({ ...slide, theme: theme(slides.length) });
  const range = `${calendarDate(report.window.from, { month: "short", day: "numeric" })} – ${calendarDate(report.window.through, { month: "short", day: "numeric" })}`;

  add({ id: "intro", kicker: "Mint Wrapped", headline: `Your ${report.year} Wrapped`, body: `${range}. Here’s how you listened.` });
  const days = report.minutes / 1440;
  add({
    id: "minutes", kicker: "You listened for", big: compact(report.minutes), bigLabel: report.minutes === 1 ? "minute" : "minutes",
    body: `${compact(report.plays)} plays across ${compact(report.tracks)} songs and ${compact(report.artists)} artists${days >= 1 ? ` — about ${days.toFixed(1)} days of non-stop music` : ""}.`,
  });
  const [lead, ...others] = report.topArtists;
  if (lead) {
    add({ id: "top-artist", kicker: "Your top artist", headline: lead.name, art: artworkUrl(lead.trackId), body: `${compact(lead.plays)} plays · ${compact(lead.minutes)} minutes` });
    if (others.length) {
      add({
        id: "top-artists", kicker: "Your top artists", headline: `${lead.name} led the way`,
        rows: report.topArtists.map((item, index) => ({ rank: index + 1, title: item.name, subtitle: `${compact(item.minutes)} min`, art: artworkUrl(item.trackId) })),
      });
    }
  }
  const [anthem] = report.topSongs;
  if (anthem) {
    add({ id: "top-song", kicker: "Your #1 song", headline: anthem.title, art: artworkUrl(anthem.trackId), body: anthem.artist, big: compact(anthem.plays), bigLabel: anthem.plays === 1 ? "play" : "plays" });
    if (report.topSongs.length > 1) {
      add({
        id: "top-songs", kicker: "Your top songs", headline: "On repeat",
        rows: report.topSongs.map((item, index) => ({ rank: index + 1, title: item.title, subtitle: item.artist, art: artworkUrl(item.trackId) })),
      });
    }
  }
  if (report.topAlbums.length) {
    add({
      id: "top-albums", kicker: "Your top albums", headline: "Front to back",
      rows: report.topAlbums.map((item, index) => ({ rank: index + 1, title: item.title, subtitle: item.artist, art: artworkUrl(item.trackId) })),
    });
  }
  const mood = personality(report.hours, offsetMinutes);
  if (mood.total > 0) {
    add({ id: "personality", kicker: "Your listening personality", headline: mood.name, body: `You played the most music ${mood.phrase}, peaking around ${mood.peak}.` });
  }
  if (report.busiestDay) {
    const parts = [`Your biggest day was ${calendarDate(report.busiestDay.date, { weekday: "long", month: "long", day: "numeric" })}.`];
    if (report.streak > 1) parts.push(`You once listened ${report.streak} days in a row.`);
    if (report.topMonth) parts.push(`${monthNames[report.topMonth.month - 1]} was your biggest month.`);
    add({ id: "busiest-day", kicker: "Your biggest day", big: compact(report.busiestDay.minutes), bigLabel: "minutes in one day", body: parts.join(" ") });
  }
  if (report.hadHistoryBefore && report.newArtists > 0) {
    add({ id: "discovery", kicker: "Discovery", big: compact(report.newArtists), bigLabel: report.newArtists === 1 ? "new artist" : "new artists", body: "Artists you played for the first time this year." });
  }
  if (report.listenerRank && report.listenerRank.listeners >= 5) {
    const percent = Math.max(1, Math.ceil((report.listenerRank.rank / report.listenerRank.listeners) * 100));
    add({ id: "rank", kicker: "Among Mint listeners", big: `Top ${percent}%`, body: `You ranked #${report.listenerRank.rank} of ${report.listenerRank.listeners} listeners by time spent.` });
  }
  add({
    id: "summary", kicker: `My ${report.year} on Mint`, headline: lead ? `Top artist: ${lead.name}` : undefined,
    body: `${compact(report.minutes)} minutes listened`,
    rows: report.topSongs.map((item, index) => ({ rank: index + 1, title: item.title, subtitle: item.artist })),
  });
  const songs = report.topSongs.map((item) => item.trackId);
  const picks: Record<string, string | undefined> = {
    intro: songs[0], minutes: songs[1] ?? songs[0], "top-artist": report.topArtists[0]?.trackId, "top-artists": report.topArtists[0]?.trackId,
    "top-song": songs[0], "top-songs": songs[0], "top-albums": report.topAlbums[0]?.trackId ?? songs[1],
    personality: songs[2] ?? songs[0], "busiest-day": songs[3] ?? songs[0], discovery: report.topArtists[1]?.trackId ?? songs[1],
    rank: songs[1] ?? songs[0], summary: songs[0],
  };
  return slides.map((slide) => ({ ...slide, audio: picks[slide.id] ?? songs[0] }));
}

export function shareText(report: WrappedReport, name = `${report.year}`) {
  const [artist] = report.topArtists;
  const [song] = report.topSongs;
  return `My ${name} on Mint: ${compact(report.minutes)} minutes listened${artist ? `, top artist ${artist.name}` : ""}${song ? `, top song ${song.title}` : ""}.`;
}

/** Home mentions a Wrapped for two months; "Your listening" keeps it after that. */
export const freshWrapped = ({ deliveredAt }: Pick<WrappedDelivery, "deliveredAt">, now = Date.now()) => now - Date.parse(deliveredAt) < 60 * 86_400_000;

/** What "Your listening" can show. */
export const RECAP_PERIODS = [{ id: "month", label: "This month" }, { id: "last", label: "Last month" }, { id: "year", label: "This year" }] as const;
export type RecapPeriod = typeof RECAP_PERIODS[number]["id"];
/** `report` is null when nothing was played; a server without recaps sends neither. */
export type Recap = { period?: RecapPeriod; report?: WrappedReport | null };

/** How often the listener played an artist. The server sends the count and their top songs by them. */
export const artistPlaysPath = (name: string) => `/api/music/recap/artist?name=${encodeURIComponent(name)}`;
/** Null below a handful of plays, or when none of the songs can play. */
export const artistPlaysText = (data?: { plays: number; items: readonly unknown[] } | null) =>
  data && data.plays >= 10 && data.items.length ? `You’ve played them ${compact(data.plays)} times` : null;

/** `December`, or the year. */
export const recapName = (report: WrappedReport, period?: RecapPeriod) =>
  period === "year" ? `${report.year}` : monthNames[Number(report.window.from.slice(5, 7)) - 1]!;

export const recapStats = (report: WrappedReport) => [
  { value: compact(report.minutes), label: report.minutes === 1 ? "minute" : "minutes" },
  { value: compact(report.tracks), label: report.tracks === 1 ? "song" : "songs" },
  { value: compact(report.artists), label: report.artists === 1 ? "artist" : "artists" },
];

/** The picture "Your listening" shares. */
export function recapSlide(report: WrappedReport, period?: RecapPeriod): Slide {
  const summary = buildSlides(report, 0).at(-1)!;
  return { ...summary, theme: theme(1), brand: "MINT", kicker: `My ${recapName(report, period)} on Mint`, art: report.topSongs[0] && artworkUrl(report.topSongs[0].trackId) };
}
