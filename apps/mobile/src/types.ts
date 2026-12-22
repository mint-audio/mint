

import type { Origin } from "@mint/client/plugins";
import type { Also } from "@mint/client/plugin-links";
import type { SingCopy } from "@mint/client/sing";
import type { Device } from "./features/settings/sync";
import type { DownloadLists } from "./features/library/downloads";

export type Track = {
  id: string; title: string; artist: string; album?: string; thumb?: string;
  duration?: number; artistId?: string; /** Of everybody credited, in the same order, if a catalog knows them all. */ artistIds?: string[]; albumId?: string; explicit?: boolean;
  /** Where a downloaded song came from in a catalog album, so that album finds it offline. */
  videoId?: string;
  /** Where it came from and its licence, when the list it is in says so. */
  origin?: Origin | null;
  /** Other sources that have it, when the list it is in says so. */
  also?: Also[];
};

/** A song not in Mint yet: adds it, and waits until it can be liked (`id`) or played (`track`). */
/** Takes a song out of the list it was opened from. */
export type RemoveSong = { label: string; run(): void };

export type AddSong = { id(): Promise<string>; track(): Promise<Track> };

export type Route = {
  kind: "home" | "search" | "library" | "album" | "artist" | /** From links, until their page is found. */ "song" | "sharedPlaylist" |
    "stations" | "station" | "mix" | "playlists" | "playlist" | "blend" | "likes" | "history" | "downloads" |
    "settings" | "sources" | /** A plugin's own page, and the settings of plugins. */ "plugin" | "plugins" | /** With an id, that article. */ "help" | "plan" | "devices" | "imports" | "report" | "player" | "social" | /** Their own page, or with `page` who follows them or whom they follow. */ "member" | /** Everybody here. */ "people" | /** With an id, that artist's whole list. */ "savedAlbums";
  id?: string; title?: string; track?: Track;
  /** Songs on their way to a playlist, which the Playlists page then asks for. */
  adding?: { title: string; /** The artist, or how many songs. */ detail?: string; thumb?: string; ids: string[]; /** The playlist they come from. */ from?: string };
  /** In an album, the song a link points to: its id in Mint or its video. */ song?: string;
  /** Which page of the plugin `id`, and what it shows. */ page?: string; item?: string;
  /** An invite to a Jam or Blend, which `id` tells apart. */ code?: string;
};

/** A spoken line on this phone, until it is thrown away. */
export type Spoken = { uri: string; dispose(): void };

export type Client = {
  server: string;
  user: { id: string; email: string; name: string };
  request<T>(path: string, method?: string, body?: unknown, signal?: AbortSignal): Promise<T>;
  /** Authenticated fetch for shared web modules that take a `fetcher`. */
  fetch: typeof fetch;
  /** Where a song's music video streams from. */
  video(id: string): { uri: string; headers?: Record<string, string> };
  /** A page of the server that shows a plugin's own pages, signed in as this listener. */
  studio(path?: string): { uri: string; headers: Record<string, string> };
  /** A finished mix as one file. */
  /** A file of a plugin, by its own path. */
  pluginFile(feature: string, path: string): { uri: string; headers: Record<string, string> };
  url(path?: string | null): string;
  read<T>(key: string): T | undefined;
  write(key: string, value: unknown): void;
  /** True while Mint can't be reached and only downloads play. */
  offline?(): boolean;
  /** `again` skips a copy that just failed to play. */
  audio(track: Track, again?: boolean): Promise<{ uri: string; headers?: Record<string,string> }>;
  /** Gets `songs` onto the phone, which play after `playing`. The ones that played longest ago make room. */
  /** Copies of songs with the singer apart. Missing where this phone can't play one. */
  sing?: { want(id: string): Promise<SingCopy>; source(id: string): { uri: string; headers: Record<string, string> }; forget(id: string): void };
  prepare?(songs: Track[], playing: Track): void;
  /** True when `prepare` has this song, so it plays without a connection. */
  prepared?(track: Track): boolean;
  /** Pages, and songs that played lately: what this phone kept by itself. Clearing it takes nothing from downloads. */
  saved?: { size(): Promise<number>; clear(): Promise<void> };
  /** A line that a plugin of the server speaks, by its address. */
  speech(path: string): Promise<Spoken>;
  /** Fetches a line before it is said. */
  prepareSpeech(path: string): void;
};

export type Player = {
  current?: Track; playing: boolean; position: number; duration: number;
  queue: Track[]; index: number;
  /** With an index, that song was tapped; without one, the whole list was played. `at` starts it there, in seconds, on this phone.
   * `rest` is the whole list, when only its start had loaded: it joins behind what plays. */
  play(tracks: Track[], index?: number, at?: number, shuffle?: boolean, rest?: Promise<Track[] | undefined>): void;
  toggle(): void; next(): void; previous(): void; seek(seconds: number): void;
  enqueue(track: Track, next?: boolean): void;
  /** Puts the coming songs in an order where each flows into the next, or plays `tracks` that way. Missing in a Jam and for another device. */
  mix?(tracks?: Track[]): Promise<void>;
  /** Keeps Autoplay out while songs that were asked for are still on their way, or while the DJ picks. */
  holdAutoplay?(on: boolean, by?: "imports" | "host" | "rest"): void;
};

export type ScreenProps = {
  /** Every signed-in player, kept current while the app is open. */
  devices?: Device[];
  client: Client; route: Route; go(route: Route): void; back(): void;
  player: Player; notify(message: string, /** Offers Undo beside the message. */ undo?: () => void, /** Or something else. */ label?: string): void; /** Asks first, unless the account itself is gone. */ logout(gone?: boolean): void;
  offline: boolean; downloads: Track[]; /** False when the listener would rather wait for Wi-Fi. */ download(track: Track): Promise<boolean>;
  downloadSize(): Promise<number>; removeDownloads(): Promise<void>;
  /** Albums, playlists and Liked Songs kept on this phone. */
  lists: DownloadLists;
  liked: Set<string>;
  /** Flips the like, or sets it when `on` is given. */
  like(track: Track, on?: boolean): void; actions(track: Track, add?: AddSong, remove?: RemoveSong): void;
};
