// What the app and Mint's page with a plugin's own pages tell each other (apps/web/src/browser/features/in-app.tsx is the
// other side), and the silent player that gives their sound the lock screen. The page makes the sound. But Android keeps
// an app going, and shows its buttons, for a player of the app's own, so one plays the same file at no volume.
import type { AudioPlayer } from "expo-audio";
import type { AppOpen, AppPlace, AppPlay, AppSong, AppTap } from "@mint/client/app-page";
import type { Client, Track } from "../../types";

export type Ask = { go?: { feature: string } & AppPlace; tap?: { feature: string; tap: AppTap }; /** A set for the DJ; the answer has the same number. */ dj?: number; /** Plays this mix. */ hear?: string;
  do?: "play" | "pause" | "next" | "previous" | "close" | "back"; seek?: number; shown?: boolean };
/** What plays in a plugin's page. `file` is the same sound as a file of the plugin. */
export type Sound = { feature: string; id: string; page: string; item?: string; title: string; length: number; playing: boolean; file?: string; song: { title: string; artist: string; art: string } | null };
export type Told = { ready?: true; leave?: true; signedOut?: true; song?: Track; play?: AppPlay; open?: AppOpen; menu?: AppSong; playlist?: { id: string; title: string }; file?: { address: string; name: string }; sound?: Sound | null; at?: number; dj?: number; set?: object | null };

export function readMessage(text: string): Told {
  try { const value: unknown = JSON.parse(text); return value && typeof value === "object" ? value as Told : {}; } catch { return {}; }
}
export const askScript = (ask: Ask) => `window.mintMix&&window.mintMix(${JSON.stringify(ask).replace(/[\u2028\u2029<]/g, sign => `\\u${sign.charCodeAt(0).toString(16).padStart(4, "0")}`)});true;`;

const PART = "[A-Za-z0-9_~-][A-Za-z0-9._~-]*";
/** Pages of plugins, and the files of their frames. */
const INSIDE = new RegExp(`^(?:/api/app-auth/studio|/app/mix(?:/.+)?|/app/plugin/${PART}/${PART}(?:/${PART})?|/api/features/${PART}/app/.+)$`);
/** Only pages of plugins open in the app's page: any other address would be a browser without an address bar. */
export function staysInside(server: string, address: string) {
  try {
    const url = new URL(address);
    return url.origin === server && INSIDE.test(url.pathname);
  } catch { return false; }
}

type Create = (source: { uri: string; headers?: Record<string, string> }) => AudioPlayer;
type Status = { playing: boolean; currentTime: number; isBuffering?: boolean; didJustFinish?: boolean };
/** How far the two may be apart, in seconds. Only the progress on the lock screen shows it. */
const APART = 1.5;

export function createShadow(client: Pick<Client, "pluginFile" | "url">, create: Create, ask: (ask: Ask) => void, clock: () => number = () => Date.now() / 1000) {
  let player: AudioPlayer | undefined, file = "", shown = "";
  let wanted = false, started = 0;
  /** The last place heard from the player, and when, to notice somebody moving it on the lock screen. */
  let last: { at: number; time: number } | undefined;
  function release() {
    if (!player) return;
    try { player.clearLockScreenControls(); } catch { /* it had none */ }
    player.remove();
    player = undefined; file = shown = ""; last = undefined; wanted = false;
  }
  function follow(status: Status) {
    const time = clock(), before = last;
    last = { at: status.currentTime, time };
    if (status.didJustFinish) return;
    // Paused or played with the phone's own buttons, by a call, or by another app. A start takes a moment to show.
    if (status.playing !== wanted && time - started > 1.2 && !status.isBuffering) {
      wanted = status.playing;
      ask({ do: status.playing ? "play" : "pause" });
      return;
    }
    if (!before || time - started < 1.2) return;
    const moved = status.currentTime - before.at;
    if (moved < -1 || moved > time - before.time + 3) ask({ seek: status.currentTime });
  }
  return {
    release,
    tell(sound: Sound | null, at: number) {
      // Without a file there is nothing to play along, so the phone treats it like any other page.
      if (!sound?.file) return release();
      const next = `${sound.feature}/${sound.file}`;
      if (next !== file) {
        release();
        file = next;
        player = create(client.pluginFile(sound.feature, sound.file));
        player.volume = 0;
        player.addListener("playbackStatusUpdate", follow);
        (player as unknown as { addListener(name: string, told: (event: { command?: string }) => void): void }).addListener("mintRemote", ({ command }) => {
          if (command === "next" || command === "previous" || command === "pause") ask({ do: command });
          else if (command === "toggle") ask({ do: wanted ? "pause" : "play" });
        });
      }
      const own = player!, label = JSON.stringify([sound.title, sound.song]);
      if (label !== shown) {
        shown = label;
        try {
          own.setActiveForLockScreen(true, { title: sound.song?.title ?? sound.title, artist: sound.song?.artist, albumTitle: sound.title, artworkUrl: sound.song?.art ? client.url(sound.song.art) : undefined },
            { showSeekBackward: true, showSeekForward: true });
        } catch { /* it plays without */ }
      }
      if (sound.playing !== wanted) { wanted = sound.playing; started = clock(); if (wanted) own.play(); else own.pause(); }
      if (Math.abs(own.currentTime - at) > APART) { started = clock(); last = undefined; void Promise.resolve(own.seekTo(at)).catch(() => {}); }
    },
  };
}
