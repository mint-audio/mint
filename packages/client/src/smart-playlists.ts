/** Playlists Mint fills by itself: ready-made starts and the choices behind them, for both apps. */
export type SmartRules = Record<string, string | number | boolean>;
export type SmartPreset = { id: string; title: string; rules: SmartRules };

export const smartPresets: SmartPreset[] = [
  { id: "forgotten", title: "Liked, not played lately", rules: { liked: true, notPlayedWithinDays: 30, order: "least-played", limit: 100 } },
  { id: "unheard", title: "Never played", rules: { neverPlayed: true, order: "newest", limit: 100 } },
  { id: "new", title: "New in Mint", rules: { addedWithinDays: 30, order: "newest", limit: 100 } },
  { id: "energetic", title: "Energetic", rules: { mood: "energetic", order: "least-played", limit: 100 } },
  { id: "chill", title: "Chill", rules: { mood: "chill", order: "least-played", limit: 100 } },
];

/** A missing value in `set` means the rule goes away. */
type Choice = { label: string; set: Record<string, string | number | boolean | undefined> };
const moods = ["energetic", "chill", "dark", "uplifting", "melancholic", "aggressive", "acoustic", "party", "focus"];
const capital = (text: string) => text[0]!.toUpperCase() + text.slice(1);

export const smartChoices: { label: string; options: Choice[] }[] = [
  { label: "Likes", options: [
    { label: "Any song", set: { liked: undefined } }, { label: "Liked", set: { liked: true } }, { label: "Not liked", set: { liked: false } },
  ] },
  { label: "Played", options: [
    { label: "Any time", set: { neverPlayed: undefined, notPlayedWithinDays: undefined } },
    { label: "Not lately", set: { neverPlayed: undefined, notPlayedWithinDays: 30 } },
    { label: "Never", set: { neverPlayed: true, notPlayedWithinDays: undefined } },
  ] },
  { label: "Added", options: [
    { label: "Any time", set: { addedWithinDays: undefined } }, { label: "Last week", set: { addedWithinDays: 7 } },
    { label: "Last month", set: { addedWithinDays: 30 } }, { label: "Last year", set: { addedWithinDays: 365 } },
  ] },
  { label: "Mood", options: [{ label: "Any", set: { mood: undefined } }, ...moods.map((mood) => ({ label: capital(mood), set: { mood } }))] },
  { label: "Vocals", options: [
    { label: "Any", set: { vocalType: undefined } }, { label: "With vocals", set: { vocalType: "vocal" } }, { label: "Instrumental", set: { vocalType: "instrumental" } },
  ] },
  { label: "Order", options: [
    { label: "Artist", set: { order: "artist" } }, { label: "Newest first", set: { order: "newest" } }, { label: "Least played first", set: { order: "least-played" } },
  ] },
];

/** `rare` ones only show while a playlist already uses them. */
type SmartField = { key: string; label: string; max: number; numeric?: [low: number, high: number]; rare?: boolean };
export const smartFields: SmartField[] = [
  { key: "artist", label: "Artist", max: 200 },
  { key: "album", label: "Album", max: 200 },
  { key: "genre", label: "Genre", max: 100 },
  { key: "minYear", label: "From year", max: 4, numeric: [1000, 3000] },
  { key: "maxYear", label: "To year", max: 4, numeric: [1000, 3000] },
  { key: "title", label: "Song title", max: 200, rare: true },
  { key: "minBpm", label: "Lowest BPM", max: 8, numeric: [40, 220] },
  { key: "maxBpm", label: "Highest BPM", max: 8, numeric: [40, 220] },
  { key: "limit", label: "Most songs", max: 4, numeric: [1, 1000] },
  { key: "camelotKey", label: "Key", max: 20, rare: true },
  { key: "codec", label: "File type", max: 100, rare: true },
];
export const fieldsFor = (saved: SmartRules) => smartFields.filter((field) => !field.rare || saved[field.key] !== undefined);

export const isChosen = (rules: SmartRules, { set }: Choice) =>
  Object.entries(set).every(([key, value]) => (key === "neverPlayed" ? rules[key] || undefined : rules[key]) === value);

export function choose(rules: SmartRules, { set }: Choice): SmartRules {
  const next: Record<string, string | number | boolean | undefined> = { ...rules, ...set };
  return Object.fromEntries(Object.entries(next).filter((entry): entry is [string, string | number | boolean] => entry[1] !== undefined));
}

/** What the server accepts: trimmed text, real numbers and nothing empty. Throws what to fix. */
export function smartRules(values: SmartRules): SmartRules {
  const rules: SmartRules = {};
  for (const [key, value] of Object.entries(values)) {
    if (typeof value !== "string") rules[key] = value;
    else if (value.trim()) rules[key] = value.trim();
  }
  for (const { key, label, numeric } of smartFields) {
    if (!numeric || (key !== "limit" && rules[key] === undefined)) continue;
    const n = Number(rules[key]), [low, high] = numeric;
    if (!(n >= low && n <= high) || (!key.endsWith("Bpm") && !Number.isInteger(n))) throw new Error(`${label}: use a number from ${low} to ${high}.`);
    rules[key] = n;
  }
  if (Number(rules.minYear) > Number(rules.maxYear)) throw new Error("From year must be before To year.");
  if (Number(rules.minBpm) > Number(rules.maxBpm)) throw new Error("Lowest BPM must be below Highest BPM.");
  return rules;
}
