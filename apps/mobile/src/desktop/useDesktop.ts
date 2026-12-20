// What the computer's own buttons do: media keys, Windows' player, the taskbar, Discord and the keyboard.
import { useEffect, useRef, useState } from "react";
import { Linking, Platform } from "react-native";
import { linkTarget } from "@mint/client/links";
import type { NativePlayer } from "../features/player/engine";
import { usePage } from "../hooks/useRequest";
import type { Client, Route } from "../types";
import { desktop, type DesktopSettings } from "./bridge";

/** The server's answer also says which Discord application this Mint shows songs as. */
export const useDiscord = (client: Client) => usePage<{ discord?: string | null }>(client, desktop ? "/api/app" : "").data?.discord ?? undefined;
let settings = desktop?.settings;
export const desktopSettings = () => settings!;
export function changeDesktop(next: Partial<DesktopSettings>) { settings = { ...settings!, ...next }; desktop?.change(next); }

if (desktop) {
  const open = (url: string) => { (Linking as unknown as { _dispatchEvent(name: string, event: { url: string }): void })._dispatchEvent("url", { url }); };
  desktop.onLink(open);
  if (desktop.link && linkTarget(desktop.link)) setTimeout(open, 0, desktop.link);
}

export function useDesktop({ client, player, go, back }: { client: Client; player: NativePlayer; go(route: Route): void; back(): void }) {
  const now = useRef({ player, go, back });
  now.current = { player, go, back };
  const discord = useDiscord(client), { current: track, playing, duration, device } = player;
  const art = track?.thumb ? client.url(track.thumb) : undefined;
  // Windows can't look into Mint's own files, so a kept cover is handed over as it is.
  const [picture, setPicture] = useState<string>();
  useEffect(() => {
    if (!desktop || !art?.startsWith(desktop.files)) return setPicture(art);
    let made = "", gone = false;
    fetch(art).then(answer => answer.blob()).then(blob => { if (!gone) setPicture(made = URL.createObjectURL(blob)); }, () => {});
    return () => { gone = true; if (made) URL.revokeObjectURL(made); };
  }, [art]);
  useEffect(() => desktop?.onCommand(command => now.current.player[command]()), []);
  // A seek, a new song or a pause; in between everybody counts along by themselves.
  const began = useRef(0), jumps = useRef(0);
  const start = Date.now() - player.position * 1000;
  if (Math.abs(start - began.current) > 2500) { began.current = start; jumps.current++; }
  useEffect(() => {
    if (Platform.OS !== "web") return;
    const session = navigator.mediaSession, { position } = now.current.player;
    if (!track) { desktop?.player(null); if (session) session.metadata = null; return; }
    // Only a catalog's own cover is open to everybody; the server's need a sign-in.
    const cover = art && !art.startsWith(client.server) ? art : undefined;
    desktop?.player({ title: track.title, artist: track.artist, album: track.album, cover, playing: playing && !device, position, duration, discord });
    if (!session || device) return;
    session.metadata = new MediaMetadata({ title: track.title, artist: track.artist, album: track.album ?? "", artwork: picture ? [{ src: picture }] : [] });
    session.playbackState = playing ? "playing" : "paused";
    const press = { play: () => { if (!now.current.player.playing) now.current.player.toggle(); }, pause: () => { if (now.current.player.playing) now.current.player.toggle(); },
      nexttrack: () => now.current.player.next(), previoustrack: () => now.current.player.previous() };
    for (const [name, run] of Object.entries(press)) session.setActionHandler(name as MediaSessionAction, run);
    session.setActionHandler("seekto", ({ seekTime }) => { if (seekTime !== undefined) now.current.player.seek(seekTime); });
    if (duration > 0) try { session.setPositionState({ duration, position: Math.min(position, duration), playbackRate: 1 }); } catch { /* A song that is just changing. */ }
  }, [track, playing, duration, device, discord, art, picture, client, jumps.current]);
  useEffect(() => {
    if (Platform.OS !== "web") return;
    const listen = (event: KeyboardEvent) => {
      const { player: p, go, back } = now.current, target = event.target as HTMLElement | null;
      const typing = !!target?.closest("input,textarea,[contenteditable]"), ctrl = event.ctrlKey || event.metaKey;
      const run = ctrl && /^[kf]$/i.test(event.key) ? () => {
          go({ kind: "search" });
          setTimeout(() => [...document.querySelectorAll<HTMLInputElement>("input[enterkeyhint=search]")].find(field => field.offsetParent && field.getBoundingClientRect().width)?.focus(), 250);
        } : event.altKey && event.key === "ArrowLeft" ? back
        : typing ? undefined
        : event.key === " " && !target?.closest("button,[role=button],[role=tab],[role=checkbox]") ? p.toggle
        : ctrl && event.key === "ArrowRight" ? p.next : ctrl && event.key === "ArrowLeft" ? p.previous
        : ctrl && event.key === "ArrowUp" ? () => p.configure({ volume: Math.min(100, p.volume + 5) }) : ctrl && event.key === "ArrowDown" ? () => p.configure({ volume: Math.max(0, p.volume - 5) })
        : undefined;
      if (!run) return;
      event.preventDefault();
      run();
    };
    document.addEventListener("keydown", listen);
    return () => document.removeEventListener("keydown", listen);
  }, []);
}
