/** The icons a plugin may name for its pages, buttons and messages. Each app draws them with its own icon set. */
export const FEATURE_ICONS = ["sprout", "flower", "leaf", "tree", "sun", "moon", "cloud", "rain", "snow", "wind", "drop", "flame", "star", "heart", "sparkles",
  "trophy", "medal", "gift", "calendar", "clock", "bell", "music", "disc", "headphones", "mic", "singer", "radio", "list", "play", "shuffle", "people", "person", "home", "map",
  "compass", "camera", "picture", "book", "pencil", "trash", "plus", "check", "settings", "shield", "lock", "eye", "download", "upload", "refresh", "search", "chart",
  "bolt", "game", "puzzle"] as const;
export type FeatureIcon = typeof FEATURE_ICONS[number];

const known: ReadonlySet<unknown> = new Set(FEATURE_ICONS);
/** A name from a newer Mint becomes the puzzle piece; no name stays none. */
export const featureIcon = (name: unknown): FeatureIcon | undefined =>
  typeof name === "string" && name ? known.has(name) ? name as FeatureIcon : "puzzle" : undefined;
