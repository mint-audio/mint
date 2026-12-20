/** How Mint looks and moves. Each choice stays on the device it was made on. */
export const LOOK = [
  { key: "movingBackground", title: "Moving background", detail: "Colors drift slowly behind every page", on: true },
  { key: "colorfulBackground", title: "Colorful background", detail: "Pages take their color from the cover", on: true },
  { key: "coverBeat", title: "Cover moves to the beat", detail: "The big cover pulses with the song", on: true },
  { key: "coverShrinks", title: "Cover shrinks when paused", detail: "It grows back when you press play", on: true },
  { key: "songParts", title: "Song parts on the player bar", detail: "Verses and choruses in different colors", on: false },
  { key: "chorusButton", title: "Chorus button", detail: "Skip to the chorus or best bit", on: false },
] as const;

export type Look = Record<(typeof LOOK)[number]["key"], boolean>;

export const usualLook = Object.fromEntries(LOOK.map(({ key, on }) => [key, on])) as Look;

/** The saved choices, with the usual look for anything missing or unreadable. */
export function readLook(saved: unknown): Look {
  const given = (saved && typeof saved === "object" ? saved : {}) as Record<string, unknown>;
  return Object.fromEntries(LOOK.map(({ key, on }) => [key, typeof given[key] === "boolean" ? given[key] : on])) as Look;
}
