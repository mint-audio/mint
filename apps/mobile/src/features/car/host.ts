// Mint on the car screen (Android Auto). plugins/car starts the "MintCar" task when a car first asks for
// something, even with the app closed, and it runs until the car disconnects. The car and the open app
// share one sign-in and one player, so both always show the same song.
import { AppRegistry, Platform } from "react-native";
import { requireOptionalNativeModule, type EventSubscription } from "expo-modules-core";
import { restore, share } from "../../services/client";
import { HttpError } from "../../services/transport";
import { shuffleSongs } from "@mint/client/queue";
import { alongFor, leaveAlong } from "../devices/along";
import type { Client } from "../../types";
import type { NativePlayer, State } from "../player/engine";
import { remote } from "../player/remote";
import { holdPlayer } from "../player/usePlayer";
import { carChoice, carMoved, carPlace, carRows, carSearch, carSongs, carState } from "./library";

type Request = { op: string; arg: string; id: number };
type Native = {
  addListener(name: "mintCar", listener: (event: Request) => void): EventSubscription;
  mintCarReady(): void;
  mintCarAnswer(id: number, rows: string | null, error: string | null, signedOut: boolean): void;
  mintCarState(state: string): void;
  mintCarNotice(text: string): void;
  mintCarChanged(): void;
  /** Missing in an app built before these existed. */
  mintCarSave?(list: string, rows: string): void;
  mintCarBrowsed?(): boolean;
};
const native = Platform.OS === "android" ? requireOptionalNativeModule<Native>("ExpoAudio") : null;

const SIGN_IN = "Open Mint on your phone to sign in.";
class SignedOut extends Error {}

let connected = false;
let held: Awaited<ReturnType<typeof hold>> | undefined;
let opening: ReturnType<typeof open> | undefined;
/** Counts choices, so a slow list can't replace a newer one or undo a pause. */
let choice = 0;

async function hold() {
  const saved = await restore();
  if (!saved?.token) throw new SignedOut();
  const account = share({ ...saved, token: saved.token }), { client } = account;
  const { engine, release } = holdPlayer(client, (text, quiet) => { if (!quiet) native?.mintCarNotice(text); });
  let last: { state: State; at: number } | undefined;
  function show() {
    const state = engine.snapshot(), at = Date.now();
    if (!carMoved(last, state, at)) return;
    last = { state, at };
    native?.mintCarState(JSON.stringify(carState(state, client.url)));
  }
  const unsubscribe = engine.subscribe(show);
  show();
  return { account, client, engine, close() { unsubscribe(); release(); } };
}

async function open() {
  if (held && !held.account.closed()) return held;
  close();
  const next = await hold();
  // The car may have left while the sign-in was being read.
  if (!connected) { next.close(); throw new Error("The car disconnected."); }
  return held = next;
}

const ready = () => opening ??= open().finally(() => { opening = undefined; });

function close() {
  choice++;
  held?.close();
  held = undefined;
}

async function respond({ op: asked, arg, id }: Request) {
  // "Play Mint" with no name carries on with the last queue.
  const op = asked === "search" && !arg.trim() ? "resume" : asked;
  try {
    const { client, engine } = await ready();
    const { controls } = engine, state = engine.snapshot();
    // Playing along with someone would put their song right back.
    const ownMusic = () => { if (alongFor(client).on) leaveAlong(client, { ...engine.snapshot(), ...controls } as NativePlayer); };
    if (op === "children") native?.mintCarAnswer(id, JSON.stringify(await carRows(client, arg)), null, false);
    // A Jam open on the phone would put its own song right back.
    else if (remote.inJam && (["open", "search", "seek", "skip"].includes(op) || op === "resume" && !state.queue.length))
      throw new Error("Leave the Jam to play on your own.");
    else if (op === "open" || op === "search" || op === "resume" && !state.queue.length) {
      const turn = ++choice;
      const { tracks, index, shuffle } = op === "open" ? await carChoice(client, arg)
        : { tracks: await (op === "search" ? carSearch(client, arg) : carSongs(client, "liked")), index: 0, shuffle: false };
      if (turn !== choice) return;
      if (!tracks.length) throw new Error(op === "search" ? `Couldn’t find “${arg}” in your library.` : "Nothing here is ready to play yet.");
      ownMusic();
      controls.play(shuffle ? shuffleSongs(tracks) : tracks, index);
    }
    else if (op === "resume") { if (!state.playing) controls.toggle(); }
    else if (op === "pause") { choice++; if (state.playing) controls.toggle(); }
    else if (op === "next") { if (!remote.press(op)) controls.next(); }
    else if (op === "previous") { if (!remote.press(op)) controls.previous(); }
    else if (op === "seek") controls.seek(Number(arg));
    else if (op === "skip") { const place = carPlace(state, arg); if (place >= 0) { ownMusic(); controls.select(place); } }
  } catch (error) {
    const signedOut = error instanceof SignedOut || error instanceof HttpError && error.status === 401;
    const text = signedOut ? SIGN_IN : error instanceof Error && error.message ? error.message : "Couldn’t load this.";
    if (op === "children") native?.mintCarAnswer(id, null, text, signedOut);
    else native?.mintCarNotice(text);
  }
}

if (native) AppRegistry.registerHeadlessTask("MintCar", () => () => new Promise<void>(done => {
  connected = true;
  const listener = native.addListener("mintCar", event => {
    if (event.op !== "end") return void respond(event);
    connected = false;
    listener.remove();
    close();
    done();
  });
  native.mintCarReady();
  // Shows the last song, paused.
  void ready().catch(() => {});
}));

const KEEP_MS = 60 * 60_000;
let kept: { client: Client; at: number } | undefined;

/** Keeps the lists on the phone for a car on plain Bluetooth, which waits only three seconds for one (MintCarLists.kt). */
export async function keepCarLists(client: Client) {
  if (!native?.mintCarSave || client.offline?.()) return;
  if (kept && kept.client === client && Date.now() - kept.at < KEEP_MS) return;
  const mine = kept = { client, at: Date.now() };
  const lists = ["liked", "playlists", "stations", "downloads"];
  for (let i = 0; i < lists.length && kept === mine; i++) {
    try {
      const rows = await carRows(client, lists[i]);
      if (kept !== mine) return;
      native.mintCarSave(lists[i], JSON.stringify(rows));
      if (lists[i] === "playlists" && native.mintCarBrowsed?.()) lists.push(...rows.slice(0, 20).map(row => row.id));
    } catch { /* The car asks for it itself. */ }
  }
}

/** Someone signed out: what is still being fetched is no longer kept. */
export const dropCarLists = () => { kept = undefined; };

/** After signing in or out on the phone: the car's lists and player follow. */
export async function refreshCar() {
  if (!connected) return;
  try { await ready(); }
  catch { native?.mintCarState(JSON.stringify({ index: 0, playing: false, loading: false, position: 0, speed: 1, queue: [] })); }
  native?.mintCarChanged();
}
