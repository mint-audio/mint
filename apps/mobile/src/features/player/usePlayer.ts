import { remote } from "./remote";
import { useEffect, useMemo, useRef, useSyncExternalStore } from "react";
import { AppState } from "react-native";
import { createAudioPlayer, setAudioModeAsync } from "expo-audio";
import { isRunningInExpoGo } from "expo";
import * as Speech from "expo-speech";
import { randomUUID } from "expo-crypto";
import type { Client, Player } from "../../types";
import { cast, castLinks } from "../devices/cast";
import { createTransport, type NativePlayer } from "./engine";
import { useVoice } from "../plugins/load";

type Notify = (message: string, quiet?: boolean) => void;
const players = new WeakMap<Client, ReturnType<typeof create>>();

function create(client: Client) {
  // The foreground playback service is installed by our config plugin, not by Expo Go.
  const background = !isRunningInExpoGo();
  const holders = new Set<Notify>();
  const notify: Notify = (text, quiet) => holders.forEach(holder => holder(text, quiet));
  const link = castLinks(client);
  const engine = createTransport(client, notify,
    // Giving up the sound between two songs would let an iPhone put Mint to sleep behind the lock screen.
    source => createAudioPlayer(source, { updateInterval: 500, keepAudioSessionActive: true }),
    randomUUID, Speech, background, command => remote.press(command),
    () => cast.state.speaker ? async track => cast.create(await link(track)) : undefined, remote.output);
  let detach = () => {};
  function press(command: string) {
    if (remote.press(command)) return;
    if (command === "toggle") engine.controls.toggle();
    else if (command === "next") engine.controls.next();
    else if (command === "previous") engine.controls.previous();
  }
  return { engine, holders, end() {
    detach();
    if (cast.state.speaker) engine.controls.moveOutput(undefined, false);
    cast.disconnect();
    engine.dispose();
  }, prepare() {
    detach = cast.attach({ moved: engine.controls.moveOutput, press, trouble: notify, volume: volume => {
      if (volume !== engine.snapshot().volume) engine.controls.configure({ volume });
    } });
    void setAudioModeAsync({
      playsInSilentMode: true, shouldPlayInBackground: background, interruptionMode: "doNotMix",
    }).catch(() => notify("Background playback isn’t available.", true));
  } };
}

function playerFor(client: Client) {
  let player = players.get(client);
  if (!player) players.set(client, player = create(client));
  return player;
}

/** Keeps the one player of a sign-in going. The app and a connected car each hold it; music stops when both let go. */
export function holdPlayer(client: Client, notify: Notify) {
  const { engine, holders, prepare, end } = playerFor(client);
  if (!holders.size) prepare();
  holders.add(notify);
  return { engine, release() { if (holders.delete(notify) && !holders.size) end(); } };
}

export function usePlayer(client: Client, notify: Notify): Player {
  const message = useRef(notify);
  message.current = notify;
  const { engine } = useMemo(() => playerFor(client), [client]);
  const state = useSyncExternalStore(engine.subscribe, engine.snapshot);
  useEffect(() => {
    const { release } = holdPlayer(client, (text, quiet) => message.current(text, quiet));
    const resume = () => { if (remote.takeResume() && !engine.snapshot().playing) engine.controls.toggle(); };
    resume();
    const subscription = AppState.addEventListener("change", status => {
      if (status !== "active") engine.persist();
      else { engine.checkOutput(); resume(); }
    });
    return () => { subscription.remove(); release(); };
  }, [client, engine]);
  // The plugin for singing went away, and with it the button that turns it off.
  const sings = useVoice() !== null || state.sing === undefined;
  useEffect(() => { if (!sings) engine.controls.singAt(undefined); }, [sings, engine]);
  const player: NativePlayer = { ...state, ...engine.controls, current: state.queue[state.index] };
  return player;
}
