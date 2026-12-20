import type { Cover } from "./stations";
import { RECAP_PERIODS } from "./wrapped";

/** What both Home pages lead with, so web and mobile pick the same things. */

/** The greeting and the colours of Home's wash, which follow the day. */
export function homeMood(hour: number): { greeting: string; wash: readonly [string, string, string] } {
  if (hour >= 5 && hour < 12) return { greeting: "Good morning", wash: ["#ff8a3d", "#ff5d8f", "#8b3df0"] };
  if (hour >= 12 && hour < 18) return { greeting: "Good afternoon", wash: ["#12b886", "#1f8fff", "#5b5bf0"] };
  return { greeting: "Good evening", wash: ["#8b3df0", "#e0408f", "#2f5df4"] };
}

export const LIKED_COLORS = ["#8b3df0", "#e0408f"] as const;

/** Liked Songs and the latest listen get a large card; the rest stay quick picks. */
export function homeLead<T extends { kind: string; imageUrl?: string | null }>(picks: readonly T[]) {
  const liked = picks.find((tile) => tile.kind === "liked");
  const recent = picks.find((tile) => tile.kind !== "liked" && tile.imageUrl);
  return { liked, recent, picks: picks.filter((tile) => tile !== liked && tile !== recent).slice(0, 6) };
}

/** The artists a new listener can pick, and where the picks are saved. Not follows: those bring in whole catalogs. */
export const STARTERS_PATH = "/api/music/starters";
/** As many as the server keeps. */
export const STARTER_LIMIT = 12;
export const STARTER_TEXT = {
  title: "Pick artists you love", text: "Choose a few and Mint builds your Home around them.",
  saved: "Your artists are saved", savedText: "Music by them will show up here in a moment.",
} as const;
/** What an empty Home says, by whether this server can find music anywhere else. */
export const emptyHome = (beyond: boolean) => beyond
  ? { title: "Start by searching for an artist you love", text: "Play a song and Mint adds it to your library. Your favourites, recent plays and new music will show up here." }
  : { title: "No music here yet", text: "Once this server has songs, your favourites and recent plays show up here." };
/** Picks an artist, or takes the pick back. */
export const toggleStarter = (picked: readonly string[], id: string): string[] =>
  picked.includes(id) ? picked.filter((other) => other !== id) : picked.length < STARTER_LIMIT ? [...picked, id] : [...picked];
/** What to send to `STARTERS_PATH`. */
export const starterPicks = (artists: readonly { id: string; title: string }[], picked: readonly string[]) =>
  ({ artists: picked.flatMap((id) => artists.filter((artist) => artist.id === id).map(({ title }) => ({ id, name: title }))) });

export type Mix = { id: "daily" | "rediscover" | "last-year" | "recap" | "weekly" | "pace"; title: string; text: string; /** Shown while there is nothing to play. */ empty: string; colors: readonly [string, string]; cover: Cover;
  /** Kinds to pick from on its page. Without a pick the server chooses, and says which. */ choices?: readonly { id: string; label: string }[] };
/** The playlists Mint makes for each listener. */
export const MIXES: readonly Mix[] = [
  { id: "daily", title: "Daily mix", text: "Songs you love and a few new to you", empty: "Like songs and keep listening, and your mix will show up here.", colors: ["#f0562e", "#d9307f"],
    cover: { title: "Daily\nmix", caption: "New today", paper: "#d9307f", ink: "#fff1df", accent: "#ff9d4d", pattern: "sunburst" } },
  { id: "weekly", title: "New for you", text: "Songs you’ve never played, new every Monday", empty: "Keep listening, and new songs will show up here on Monday.", colors: ["#0f9f6e", "#0b6fb8"],
    cover: { title: "New\nfor you", caption: "Every Monday", paper: "#0b6fb8", ink: "#eafff6", accent: "#2fe0a0", pattern: "ripples" } },
  { id: "rediscover", title: "Play it again", text: "Songs you haven’t played in a while", empty: "Songs you haven’t played in a while will show up here.", colors: ["#5b3df0", "#0f86c9"],
    cover: { title: "Play it\nagain", caption: "From a while ago", paper: "#4a30d0", ink: "#f2efff", accent: "#35b6f2", pattern: "spiral" } },
  { id: "last-year", title: "This week last year", text: "What you played this week a year ago", empty: "Songs from this week last year will show up here.", colors: ["#d63a5e", "#e08a1e"],
    cover: { title: "This week\nlast year", caption: "A year ago", paper: "#b02a4c", ink: "#fff3e0", accent: "#ffb347", pattern: "rings" } },
  { id: "pace", title: "On the move", text: "Walk, jog or run to the beat", empty: "No songs at this pace yet. Try another one.", colors: ["#d97706", "#4d7c0f"],
    cover: { title: "On the\nmove", caption: "In step", paper: "#4d7c0f", ink: "#fffbe6", accent: "#f5b82e", pattern: "zigzag" },
    choices: [{ id: "walk", label: "Walk" }, { id: "jog", label: "Jog" }, { id: "run", label: "Run" }] },
  { id: "recap", choices: RECAP_PERIODS, title: "Your listening", text: "Your top songs and artists, month by month", empty: "Play some music and your top songs show up here.", colors: ["#c2257a", "#6a2bd9"],
    cover: { title: "Your\nlistening", caption: "Top songs", paper: "#6a2bd9", ink: "#fff0fa", accent: "#ff5fa8", pattern: "bars" } },
];
/** The mix a link asks for; old links to other kinds of mixes get the daily one. */
export const mixFor = (id: string | null | undefined) => MIXES.find((mix) => mix.id === id) ?? MIXES[0]!;
export const mixPath = (id: Mix["id"], choice?: string) => id === "daily" || id === "rediscover" || id === "last-year" ? `/api/music/discover?mode=${id}` : `/api/music/${id}${choice ? `?period=${choice}` : ""}`;
/** A card plays its mix at once, unless the listener has to say how fast they are going first. */
export const playsAtOnce = (mix: Mix) => mix.id !== "pace";

export type WashColors = readonly [string, string, string];
/** Colours behind a page until there is artwork to take them from: something playing, or a listening history. */
export function pageWash(page: string): WashColors {
  if (page === "search" || page === "browse") return ["#1f8fff", "#8b3df0", "#e0408f"];
  if (page === "stations" || page === "station") return ["#ff5d8f", "#ff8a3d", "#8b3df0"];
  if (page === "library" || page === "playlists" || page === "savedAlbums") return ["#12b886", "#1f8fff", "#8b3df0"];
  if (page === "likes" || page === "liked") return ["#8b3df0", "#e0408f", "#8b3df0"];
  return homeMood(new Date().getHours()).wash;
}
