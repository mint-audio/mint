export const STAGES = [
  "queued",
  "matching",
  "searching",
  "downloading",
  "importing",
  "tagging",
  "scanning",
  "analyzing",
  "ready",
  "failed",
] as const;

export type Stage = (typeof STAGES)[number];

export const SOURCES = ["lidarr", "cobalt", "upload"] as const;
export type Source = (typeof SOURCES)[number];
