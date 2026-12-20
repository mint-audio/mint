// The Windows app around this page (apps/desktop/src/preload.cjs). Missing on phones and in the browser preview.
import { Platform } from "react-native";

export type FileInfo = { exists: boolean; uri: string; isDirectory: boolean; size?: number; modificationTime?: number };
export type DesktopSettings = { /** Closing the window leaves Mint running beside the clock. */ tray: boolean; /** Starts with Windows. */ startup: boolean; discord: boolean };
export type Bridge = {
  records: [scope: string, name: string, value: string][]; settings: DesktopSettings;
  /** This computer’s name. */ name: string; build?: number; release?: string; version: string; /** What every kept file's address starts with. */ files: string; free: number; link: string | null;
  saveRecords(changes: [scope: string, name?: string | null, value?: string | null][]): void;
  secret(name: string, value?: string | null): Promise<string | null>;
  fileNow(name: "exists" | "size" | "make" | "write" | "read" | "remove", uri: string, bytes?: Uint8Array): unknown;
  file(name: "info" | "make" | "move" | "remove" | "download" | "cancel" | "free", ...args: unknown[]): Promise<unknown>;
  saveAs(uri: string, name: string): Promise<boolean>;
  player(now: NowPlaying | null): void;
  change(settings: Partial<DesktopSettings>): void;
  window(what: { colors?: { bg: string; text: string; light: boolean }; small?: boolean }): void;
  update(server: string): Promise<void>;
  onCommand(listen: (command: "toggle" | "next" | "previous") => void): () => void;
  onLink(listen: (url: string) => void): () => void;
  onSmall(listen: (small: boolean) => void): () => void;
};
export type NowPlaying = { title: string; artist: string; album?: string; /** Only a picture anybody can open. */ cover?: string; playing: boolean; position: number; duration: number; /** The Discord application to show it as. */ discord?: string };

export const desktop = Platform.OS === "web" ? (globalThis as { mintDesktop?: Bridge }).mintDesktop : undefined;
/** What to call the thing the listener is holding. */
export const HERE = desktop ? "computer" : "phone";
