import type { Source, Stage } from "./stages";

export interface WorkerView {
  id: string;
  name: string;
  status: "pending" | "active" | "disabled";
  online: boolean;
  lastSeenAt: string | null;
  version: string | null;
  activeJobs: number;
  completed: number;
  failed: number;
  bytes: number;
}

export interface Stats {
  tracks: number;
  artists: number;
  albums: number;
  members: number;
  durationSec: number;
  bytes: number;
  bySource: Record<Source, number>;
  existingTracks?: number;
  byStage: Partial<Record<Stage, number>>;
  readyToday: number;
  failed: number;
  workersOnline: number;
  updatedAt: string;
}

/** Public-safe projection of a track. Never includes user identity or file paths. */
export interface TrackView {
  id: string;
  title: string;
  artist: string;
  album: string | null;
  explicit?: boolean;
  year: number | null;
  durationSec: number | null;
  stage: Stage;
  progress: number;
  detail: string | null;
  source: Source | null;
  /** Remote cover art URL; never served from the home server. */
  artworkUrl: string;
  youtubeVideoId: string | null;
  updatedAt: string;
}

/** Live position of one signed-in device. Time is seconds. */
export interface PlaybackView {
  deviceId: string;
  deviceName: string;
  playing: boolean;
  time: number;
  duration: number;
  volume: number;
  shuffle: boolean;
  repeat: 0 | 1 | 2;
  trackId: string | null;
  scrubbing: boolean;
  /** UTC milliseconds when uninterrupted playback ends, when the device is steadily playing. */
  endsAt?: number | null;
  /** Sleep timer: UTC milliseconds, -1 for the end of the song, null for none. Missing from a device that has no timer. */
  sleepAt?: number | null;
  /** It plays the same as another device. */
  along?: boolean;
  /** UTC milliseconds when the song began, known only while another device plays along. */
  startedAt?: number | null;
  nextId?: string | null;
  reportedAt: string;
}

export interface SyncState {
  status: "idle" | "syncing" | "error";
  message: string | null;
  found?: number;
  added?: number;
  lastSyncedAt?: string | null;
}

export type RealtimeEvent =
  | { type: "hello"; data: { user: { id: string; name: string; role: "user" | "admin" } | null } }
  | { type: "stats"; data: Stats }
  | { type: "track"; data: TrackView }
  | { type: "sync"; data: SyncState }
  | { type: "library"; data: { trackIds: string[] } }
  | { type: "access-request"; data: { pending: number; /** Someone just asked, rather than an admin answering. */ requested?: boolean } }
  | { type: "worker"; data: WorkerView }
  | { type: "playback"; data: PlaybackView }
  /** Something of a plugin's changed, a message came, or the list of features is another one. Read with `readFeatureNews`. */
  | { type: "feature"; data: unknown };
