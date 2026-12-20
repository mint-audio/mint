import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Check, LogOut, MonitorSpeaker, Pencil, Play, Trash2, Volume2, X } from "lucide-react";
import { connectableDeviceSchema, deviceLook, type ConnectableDevice } from "@mint/client";
import { DeviceIcon } from "@/components/app/player-devices";
import * as z from "zod";
import { ConfirmDialog } from "@/components/ui/confirm-dialog";
import { useToast } from "@/components/ui/toast";
import { browserSignOutOthers } from "./auth-api";
import { connectToDevice, getLocalDeviceId } from "@/lib/device-client";
import { saveDeviceName } from "@/lib/device-name";
import { timeAgo } from "@/lib/format";
import { InstallApp } from "@/components/install-app";
import { OtherMusicApps } from "./other-apps";

const REFRESH_MS = 15_000;
const focus = "focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-action";
const pill = `inline-flex min-h-10 items-center gap-2 rounded-full bg-elevated px-4 text-sm font-semibold hover:bg-hover disabled:opacity-40 ${focus}`;

async function request(path: string, value?: unknown, signal?: AbortSignal) {
  const response = await fetch(`/api/devices${path}`, {
    method: value === undefined ? "GET" : "POST", cache: "no-store", credentials: "same-origin", signal,
    ...(value === undefined ? {} : { headers: { "content-type": "application/json" }, body: JSON.stringify(value) }),
  });
  const body: unknown = await response.json().catch(() => ({}));
  if (!response.ok) {
    const error = z.object({ error: z.string() }).safeParse(body);
    throw new Error(error.success ? error.data.error : "Device service is unavailable.");
  }
  return body;
}

const message = (failure: unknown, fallback: string) => failure instanceof Error ? failure.message : fallback;

function Status({ device, here }: { device: ConnectableDevice; here: boolean }) {
  const live = device.online || here;
  const playing = live && device.state.playing;
  const label = playing ? "Playing now" : live ? "Connected" : `Last seen ${timeAgo(device.lastSeenAt)}`;
  return <span className={`inline-flex items-center gap-1.5 text-xs font-medium ${live ? "text-mint" : "text-muted"}`}>
    <span aria-hidden className="relative flex size-2">
      {playing && <span className="absolute inline-flex size-full animate-ping rounded-full bg-mint opacity-60 motion-reduce:animate-none" />}
      <span className={`relative inline-flex size-2 rounded-full ${live ? "bg-mint" : "bg-line"}`} />
    </span>{label}
  </span>;
}

function DeviceCard({ device, here, canMove, busy, onRename, onDisconnect, onMove }: {
  device: ConnectableDevice; here: boolean; canMove: boolean; busy: boolean;
  onRename: (name: string) => Promise<boolean>; onDisconnect: () => void; onMove: () => void;
}) {
  const [editing, setEditing] = useState(false);
  const [name, setName] = useState(device.name);
  const input = useRef<HTMLInputElement>(null);
  const live = device.online || here;
  useEffect(() => { if (editing) input.current?.select(); }, [editing]);
  const save = async () => {
    const next = name.trim();
    if (!next || next === device.name) { setEditing(false); setName(device.name); return; }
    if (await onRename(next)) setEditing(false);
  };
  return <li className={`rounded-2xl border p-4 transition-colors sm:p-5 ${here ? "border-mint/40 bg-mint/[0.06]" : "border-line/50 bg-bg/50"} ${live ? "" : "opacity-80"}`}>
    <div className="flex items-start gap-4">
      <span className={`grid size-12 shrink-0 place-items-center rounded-2xl ${live ? "bg-mint/15 text-mint" : "bg-elevated text-muted"}`}>
        <DeviceIcon name={device.name} className="size-6" />
      </span>
      <div className="min-w-0 flex-1">
        {editing ? <form onSubmit={(event) => { event.preventDefault(); void save(); }} className="flex items-center gap-2">
          <input ref={input} value={name} maxLength={80} aria-label={`Name for ${device.name}`} onChange={(event) => setName(event.target.value)}
            onKeyDown={(event) => { if (event.key === "Escape") { setEditing(false); setName(device.name); } }}
            className={`min-h-10 min-w-0 flex-1 rounded-lg border border-line/60 bg-surface px-3 text-base font-semibold ${focus}`} />
          <button type="submit" aria-label="Save name" disabled={busy || !name.trim()} className={`grid size-10 place-items-center rounded-full bg-mint text-mint-ink disabled:opacity-40 ${focus}`}><Check className="size-4" aria-hidden /></button>
          <button type="button" aria-label="Cancel renaming" onClick={() => { setEditing(false); setName(device.name); }} className={`grid size-10 place-items-center rounded-full bg-elevated hover:bg-hover ${focus}`}><X className="size-4" aria-hidden /></button>
        </form> : <div className="flex flex-wrap items-center gap-x-2 gap-y-1">
          <h3 className="truncate text-base font-semibold">{device.name}</h3>
          {here && <span className="rounded-full bg-mint px-2 py-0.5 text-[11px] font-bold uppercase tracking-wide text-mint-ink">This device</span>}
          <button type="button" aria-label={`Rename ${device.name}`} onClick={() => setEditing(true)}
            className={`grid size-8 place-items-center rounded-full text-muted hover:bg-elevated hover:text-fg ${focus}`}><Pencil className="size-3.5" aria-hidden /></button>
        </div>}
        <div className="mt-1 flex flex-wrap items-center gap-x-3 gap-y-1">
          <Status device={device} here={here} />
          <span className="text-xs text-muted">{({ phone: "Phone", computer: "Computer", speaker: "Player" })[deviceLook(device.name)]}</span>
        </div>
        {live && <div className="mt-3 flex flex-wrap items-center gap-x-5 gap-y-2 text-xs text-muted">
          <span className="inline-flex items-center gap-2" title={`Volume ${device.state.volume}%`}>
            <Volume2 className="size-3.5" aria-hidden />
            <span aria-hidden className="h-1 w-20 overflow-hidden rounded-full bg-elevated"><span className="block h-full rounded-full bg-mint" style={{ width: `${device.state.volume}%` }} /></span>
            <span className="tabular-nums">{device.state.volume}%</span>
          </span>
          <span className="tabular-nums">{device.state.queueLength} {device.state.queueLength === 1 ? "song" : "songs"} queued</span>
        </div>}
        <div className="mt-4 flex flex-wrap gap-2">
          {canMove && !here && live && <button type="button" disabled={busy} onClick={onMove} className={`${pill} max-w-full bg-mint text-mint-ink hover:bg-mint-strong`}>
            <Play className="size-4 shrink-0" fill="currentColor" aria-hidden /><span className="truncate">Play on {device.name}</span></button>}
          {!here && <button type="button" disabled={busy} onClick={onDisconnect} className={`${pill} text-danger`}><Trash2 className="size-4" aria-hidden />Disconnect</button>}
        </div>
      </div>
    </div>
  </li>;
}

function DevicesSkeleton() {
  return <div aria-busy="true" className="space-y-3">
    <span className="sr-only" role="status">Loading devices…</span>
    {[0, 1, 2].map((index) => <div key={index} aria-hidden className="flex gap-4 rounded-2xl border border-line/50 bg-bg/50 p-5">
      <div className="size-12 animate-pulse rounded-2xl bg-elevated" />
      <div className="flex-1 space-y-3"><div className="h-4 w-40 animate-pulse rounded bg-elevated" /><div className="h-3 w-28 animate-pulse rounded bg-elevated" /><div className="h-9 w-32 animate-pulse rounded-full bg-elevated" /></div>
    </div>)}
  </div>;
}

type Confirm = ConnectableDevice | "others";

/** Devices signed in to the account: live status, quick playback hand-off, inline rename and disconnect. */
export function BrowserDeviceSettings() {
  const { showToast } = useToast();
  const [devices, setDevices] = useState<ConnectableDevice[] | null>(null);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [confirm, setConfirm] = useState<Confirm | null>(null);
  const localId = getLocalDeviceId();

  const load = useCallback(async (signal?: AbortSignal) => {
    const rows = z.array(connectableDeviceSchema).max(30).parse(await request("", undefined, signal));
    signal?.throwIfAborted();
    setDevices(rows);
    setError("");
  }, []);

  useEffect(() => {
    const controller = new AbortController();
    const run = () => {
      if (document.visibilityState === "hidden") return;
      void load(controller.signal).catch((failure) => { if (!controller.signal.aborted) setError(message(failure, "Devices could not load.")); });
    };
    queueMicrotask(run);
    const timer = setInterval(run, REFRESH_MS);
    return () => { controller.abort(); clearInterval(timer); };
  }, [load]);

  const refresh = async () => {
    try { await load(); } catch (failure) { setError(message(failure, "Devices could not load.")); }
  };
  const act = async (work: () => Promise<void>, success: string) => {
    setBusy(true);
    try { await work(); await load(); showToast(success, "success"); return true; }
    catch (failure) { showToast(message(failure, "That didn’t work."), "error"); return false; }
    finally { setBusy(false); }
  };

  const { here, others, offline } = useMemo(() => {
    const list = devices ?? [];
    const mine = list.find((device) => device.id === localId) ?? null;
    const rest = list.filter((device) => device.id !== localId);
    return { here: mine, others: rest.filter((device) => device.online), offline: rest.filter((device) => !device.online) };
  }, [devices, localId]);

  const disconnect = async (target: Confirm) => {
    const ok = target === "others" ? await act(browserSignOutOthers, "Signed out everywhere else")
      : await act(async () => { await request(`/${target.id}/revoke`, {}); }, `Disconnected ${target.name}`);
    if (ok) setConfirm(null);
  };

  const renderCard = (device: ConnectableDevice, isHere = false) => <DeviceCard key={device.id} device={device} here={isHere} busy={busy}
    canMove={localId !== null}
    onRename={(name) => act(() => request(`/${device.id}/rename`, { name }).then(() => { if (isHere) saveDeviceName(name); }), "Device renamed")}
    onDisconnect={() => setConfirm(device)}
    onMove={() => void act(() => connectToDevice(device.id), `Playing on ${device.name}`)} />;

  const section = (title: string, hint: string | null, children: React.ReactNode) => <section className="space-y-3">
    <div><h3 className="text-sm font-bold">{title}</h3>{hint && <p className="mt-0.5 text-xs text-muted">{hint}</p>}</div>
    <ul className="space-y-3">{children}</ul>
  </section>;

  return <div className="space-y-8">
    {error && <div role="alert" className="rounded-xl border border-warn/40 bg-warn/10 p-4 text-sm text-warn">
      {error}{!devices && <button type="button" onClick={() => void refresh()} className="ml-2 font-semibold underline">Try again</button>}</div>}
    {!devices && !error && <DevicesSkeleton />}
    {devices && !devices.length && <div className="rounded-2xl border border-dashed border-line/60 p-10 text-center">
      <MonitorSpeaker className="mx-auto size-10 text-muted" aria-hidden />
      <h3 className="mt-4 text-base font-semibold">No devices yet</h3>
      <p className="mx-auto mt-1 max-w-xs text-sm text-muted">Open Mint on your phone or another browser and it will show up here.</p>
    </div>}
    {here && section("This device", null, renderCard(here, true))}
    {others.length > 0 && section("Available devices", "Online now and ready to play.", others.map((device) => renderCard(device)))}
    {offline.length > 0 && section("Offline", "Not seen recently. They reconnect on their own when opened.", offline.map((device) => renderCard(device)))}
    {devices && <section className="flex flex-wrap items-center justify-between gap-3 border-t border-line/50 pt-5">
      <p className="max-w-prose text-sm text-muted">Lost a device, or don’t see it here? Sign out everywhere except this browser.</p>
      <button type="button" disabled={busy} onClick={() => setConfirm("others")} className={`${pill} text-danger`}>
        <LogOut className="size-4" aria-hidden />Sign out everywhere else</button>
    </section>}
    <section className="space-y-3 border-t border-line/50 pt-5">
      <h3 className="text-sm font-bold">Get the Mint app</h3>
      <InstallApp />
    </section>
    <OtherMusicApps />
    <ConfirmDialog open={confirm !== null} onClose={() => setConfirm(null)} busy={busy}
      title={confirm === "others" ? "Sign out everywhere else?" : `Disconnect ${confirm?.name ?? "device"}?`}
      description={confirm === "others" ? "Every other phone, browser and app will need to sign in again." : "It will be signed out of Mint. Signing back in brings it back."}
      confirmLabel={confirm === "others" ? "Sign out" : "Disconnect"} onConfirm={() => confirm ? disconnect(confirm) : undefined} />
  </div>;
}
