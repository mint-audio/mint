// Android's lock screen while another device plays: its song, buttons and the volume keys (plugins/car/MintDevice.kt).
// It starts while the app is open and stays until the music ends or has been paused for ten minutes. iOS only gives
// the lock screen to an app that makes sound itself.
import { useEffect, useRef, useState } from "react";
import { AppRegistry, AppState, Platform } from "react-native";
import { requireOptionalNativeModule, type EventSubscription } from "expo-modules-core";
import type { Client } from "../../types";
import { carMoved, carPlace, carState } from "../car/library";
import { alongFor } from "./along";
import type { NativePlayer, State } from "../player/engine";

type Native = {
  addListener(name: "mintDevice", listener: (event: { op: string; arg: string }) => void): EventSubscription;
  /** Missing in an app built before this existed. */
  mintDevice?(state: string | null): void;
};
const native = Platform.OS === "android" ? requireOptionalNativeModule<Native>("ExpoAudio") : null;

const PAUSED_MS = 10 * 60_000;

/** While this shows, the app goes on running in the background and must keep hearing from the other device. */
export const lockScreen = { shown: false, onHide: undefined as (() => void) | undefined };

let done: (() => void) | undefined;
// Runs no code of its own: while it lasts, Android keeps timers going.
if (native?.mintDevice) AppRegistry.registerHeadlessTask("MintDevice", () => () => new Promise<void>(resolve => { done = resolve; }));

export function useDeviceLockScreen(client: Client, player: NativePlayer) {
  const latest = useRef(player);
  latest.current = player;
  const last = useRef<{ state: State; at: number }>(undefined);
  const { device, playing, current } = player;
  // A phone playing along makes its own sound, so it keeps its own lock screen and volume keys.
  const id = alongFor(client).device ? undefined : device?.id;

  const [ended, setEnded] = useState(false);
  useEffect(() => {
    setEnded(false);
    if (!id || playing) return;
    const timer = setTimeout(() => setEnded(true), PAUSED_MS);
    return () => clearTimeout(timer);
  }, [id, playing]);

  const hide = useRef(() => {
    last.current = undefined;
    if (!lockScreen.shown) return;
    lockScreen.shown = false;
    latest.current.lendLockScreen?.(false);
    lockScreen.onHide?.();
  }).current;

  useEffect(() => {
    if (!native?.mintDevice) return;
    const listener = native.addListener("mintDevice", ({ op, arg }) => {
      if (op === "end") {
        done?.();
        done = undefined;
        return hide();
      }
      const p = latest.current;
      if (!p.device) return;
      if (op === "pause" ? p.playing : op === "resume" && !p.playing) p.toggle();
      else if (op === "next") p.next();
      else if (op === "previous") p.previous();
      else if (op === "seek") p.seek(Number(arg));
      else if (op === "volume") p.configure({ volume: Number(arg) });
      else if (op === "skip") { const place = carPlace(p, arg); if (place >= 0) p.select(place); }
    });
    return () => { listener.remove(); hide(); done?.(); done = undefined; native.mintDevice?.(null); };
  }, [hide]);

  useEffect(() => {
    if (!native?.mintDevice) return;
    if (!id || ended) {
      if (!lockScreen.shown) return;
      hide();
      // Android answers with a value, which React would take for this effect's clean-up.
      native.mintDevice(null);
      return;
    }
    // Looking up a song this phone doesn't know yet.
    if (!current) return;
    // The speed setting is this phone's own.
    const state = { ...player, speed: 1 }, at = Date.now();
    if (last.current?.state.volume === state.volume && !carMoved(last.current, state, at)) return;
    // Android starts nothing from the background.
    if (!lockScreen.shown && AppState.currentState !== "active") return;
    last.current = { state, at };
    if (!lockScreen.shown) {
      lockScreen.shown = true;
      player.lendLockScreen?.(true);
    }
    native.mintDevice(JSON.stringify({ ...carState(state, client.url), volume: state.volume }));
  });
}
