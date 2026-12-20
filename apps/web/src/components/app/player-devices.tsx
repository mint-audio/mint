"use client";

import { useEffect, useState } from "react";
import { CircleCheck, CirclePlus, Laptop, Loader2, MonitorSpeaker, Settings2, Smartphone, Speaker, Volume2 } from "lucide-react";
import { connectableDeviceSchema, deviceLook, type ConnectableDevice } from "@mint/client";
import * as z from "zod";
import Link from "@/browser/link";
import { Dialog } from "../ui/interactive";
import { useToast } from "../ui/toast";
import { chooseSpeaker, prepareCast, stopCasting, useCast } from "@/lib/cast";
import { connectToDevice, controlDevice, getLocalDeviceId, listConnectableDevices } from "@/lib/device-client";
import { useAccountPlayback } from "./account-playback";
import { usePlayer } from "./player";

const looks = { phone: Smartphone, computer: Laptop, speaker: Speaker };
export function DeviceIcon({ name, className }: { name: string; className?: string }) {
  const Icon = looks[deviceLook(name)];
  return <Icon className={className} aria-hidden />;
}

/** The phone's "Connect to a device" sheet: where the music plays, its volume, and one tap to move it. */
export function PlayerDevices({ className, available = true }: { className?: string; available?: boolean }) {
  const [open, setOpen] = useState(false), { speaker } = useCast();
  return <>
    <button type="button" aria-label="Devices" aria-haspopup="dialog" aria-expanded={open} title="Devices" className={`${className ?? ""}${speaker ? " text-mint" : ""}`}
      onClick={() => { setOpen(true); prepareCast(); }}><MonitorSpeaker className="size-5" aria-hidden /></button>
    <Dialog open={open} onOpenChange={setOpen} title="Connect to a device">
      {!available ? <p role="status" className="text-sm text-muted">This browser can’t control other devices.</p>
        : open && <DeviceList close={() => setOpen(false)} />}
    </Dialog>
  </>;
}

function DeviceList({ close }: { close: () => void }) {
  const player = usePlayer()!, account = useAccountPlayback(), { showToast } = useToast();
  const remote = account && !account.here ? account : null;
  const state = remote?.state ?? player.state, command = remote?.control ?? player.command;
  const [devices, setDevices] = useState<ConnectableDevice[] | null>(null);
  const { kind, speaker } = useCast();
  // The list is a moment behind what was just tapped here.
  const [tapped, setTapped] = useState<{ id: string; on: boolean; at: number } | null>(null);
  const isAlong = (device: ConnectableDevice) => tapped?.id === device.id && Date.now() - tapped.at < 12_000 ? tapped.on : !!device.state.along;
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null), [offline, setOffline] = useState(false);
  useEffect(() => {
    let stopped = false, timer: ReturnType<typeof setTimeout>;
    async function load() {
      try {
        const rows = z.array(connectableDeviceSchema).max(30).parse(await listConnectableDevices());
        if (!stopped) { setDevices(rows); setOffline(false); }
      } catch { if (!stopped) setOffline(true); }
      finally { if (!stopped) timer = setTimeout(load, 2000); }
    }
    void load();
    return () => { stopped = true; clearTimeout(timer); };
  }, []);
  const here = getLocalDeviceId();
  async function move(id: string, name: string) {
    setBusy(id); setError(null);
    try { await connectToDevice(id); close(); showToast(state.playing ? `Playing on ${name}` : `Moved to ${name}`, "success"); }
    catch (failure) { setError(failure instanceof Error ? failure.message : "That device didn’t respond."); }
    finally { setBusy(null); }
  }
  async function cast() {
    setError(null);
    // The music may be on another device; a speaker plays what this browser has.
    const away = !!remote && state.playing;
    try { if (await chooseSpeaker() && away && here) await connectToDevice(here); }
    catch (failure) { setError(failure instanceof Error ? failure.message : "That speaker didn’t answer."); }
  }
  async function together(device: ConnectableDevice) {
    const on = !isAlong(device);
    setBusy(device.id); setError(null);
    try { await controlDevice(device.id, "along", on ? 1 : 0); setTapped({ id: device.id, on, at: Date.now() }); }
    catch (failure) { setError(failure instanceof Error ? failure.message : "That device didn’t respond."); }
    finally { setBusy(null); }
  }
  const mine = devices?.find((device) => device.id === here);
  const others = (devices ?? []).filter((device) => device.online && device.id !== here && device.id !== remote?.deviceId);
  const row = "flex min-h-14 w-full items-center gap-4 rounded-control px-3 py-2 text-left hover:bg-hover focus-visible:outline-2 focus-visible:outline-mint disabled:opacity-60 disabled:hover:bg-transparent";
  const choice = (id: string, name: string, detail: string, icon: React.ReactNode, device?: ConnectableDevice) => <li key={id} className="flex items-center">
    <button type="button" disabled={!!busy || !here || !state.track} onClick={() => void move(id, name)} className={`${row} min-w-0 flex-1`}>
      {icon}<span className="min-w-0 flex-1"><span className="block truncate font-semibold">{name}</span><span className="block text-sm text-muted">{detail}</span></span>
      {busy === id && <Loader2 role="status" aria-label={`Waiting for ${name}`} className="size-5 shrink-0 animate-spin text-mint motion-reduce:animate-none" />}
    </button>
    {device && state.track && <button type="button" disabled={!!busy} aria-pressed={isAlong(device)} onClick={() => void together(device)}
      aria-label={isAlong(device) ? `Stop playing on ${name}` : `Play on ${name} too`} title={isAlong(device) ? "Stop playing there" : "Play there too"}
      className={`grid size-12 shrink-0 place-items-center rounded-control hover:bg-hover focus-visible:outline-2 focus-visible:outline-mint disabled:opacity-60 ${isAlong(device) ? "text-mint" : "text-muted"}`}>
      {isAlong(device) ? <CircleCheck className="size-6" aria-hidden /> : <CirclePlus className="size-6" aria-hidden />}</button>}
  </li>;
  return <div onKeyDown={(event) => event.stopPropagation()}>
    <div className="mt-2 flex items-center gap-4 rounded-2xl bg-mint/15 p-4">
      <span className="grid size-12 shrink-0 place-items-center rounded-xl bg-mint text-mint-ink">{remote ? <DeviceIcon name={remote.deviceName} className="size-6" /> : speaker ? <Speaker className="size-6" aria-hidden /> : <Laptop className="size-6" aria-hidden />}</span>
      <div className="min-w-0">
        <p className="text-xs font-bold uppercase tracking-wide text-mint">{state.playing ? "Playing on" : "Current device"}</p>
        <p className="truncate text-lg font-bold">{remote?.deviceName ?? speaker ?? "This browser"}</p>
        {state.track && <p className="truncate text-sm text-muted">{[state.track.title, state.track.artist].filter(Boolean).join(" · ")}</p>}
      </div>
    </div>
    <label className="flex items-center gap-3 px-3 pt-3">
      <Volume2 className="size-5 shrink-0 text-muted" aria-hidden /><span className="sr-only">{remote ? `${remote.deviceName} volume` : "Volume"}</span>
      <input type="range" min="0" max="100" value={Math.round(state.volume)} disabled={!remote && !player.ready}
        onChange={(event) => void command({ action: "volume", value: Number(event.target.value) })} className="h-9 min-w-0 flex-1 accent-mint" />
    </label>
    <h3 className="px-3 pb-1 pt-4 font-bold">Select a device</h3>
    {error && <p role="alert" className="px-3 py-2 text-sm text-danger">{error}</p>}
    {offline ? <p role="status" className="px-3 py-2 text-sm text-muted">Can’t reach Mint right now. Trying again…</p>
      : !devices && <p role="status" className="flex items-center gap-3 px-3 py-3 text-sm text-muted"><Loader2 className="size-5 animate-spin text-mint motion-reduce:animate-none" aria-hidden />Looking for devices…</p>}
    <ul>
      {remote && here && choice(here, "This browser", mine && isAlong(mine) ? "Playing together" : "Ready", <Laptop className="size-6 shrink-0" aria-hidden />, mine)}
      {others.map((device) => choice(device.id, device.name, isAlong(device) ? "Playing together" : device.state.playing ? "Also playing" : "Ready", <DeviceIcon name={device.name} className="size-6 shrink-0" />, device))}
      {speaker ? <li><button type="button" onClick={() => { stopCasting(); close(); }} className={row}>
        <Laptop className="size-6 shrink-0" aria-hidden /><span className="min-w-0 flex-1"><span className="block font-semibold">This browser</span><span className="block text-sm text-muted">Stop playing on {speaker}</span></span></button></li>
        : (kind === "cast" || kind === "airplay" && !remote) && <li><button type="button" disabled={!!busy || !state.track} onClick={() => void cast()} className={row}>
          <Speaker className="size-6 shrink-0" aria-hidden /><span className="min-w-0 flex-1"><span className="block font-semibold">{kind === "airplay" ? "AirPlay" : "Speakers and TVs"}</span><span className="block text-sm text-muted">Play on one near you</span></span></button></li>}
    </ul>
    {devices && !others.length && !remote && <p className="px-3 py-2 text-sm leading-relaxed text-muted">No other players are open. Open Mint on your phone or another computer and it shows up here.</p>}
    {!state.track && others.length > 0 && <p className="px-3 py-2 text-sm text-muted">Play a song first, then pick a device.</p>}
    <Link href="/app/settings?section=devices" onClick={close} className={`${row} mt-1 text-muted`}><Settings2 className="size-5 shrink-0" aria-hidden />Manage devices</Link>
  </div>;
}
