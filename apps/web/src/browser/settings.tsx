import { useFeatures } from "./features/api";
import { FeatureSettings } from "./features/settings";
import { useActionState, useEffect, useRef, useState, type ReactNode } from "react";
import { ArrowLeft, ChevronRight, CreditCard, Download, Flag, History, Info, LifeBuoy, KeyRound, Link2, Blocks, LogOut, MonitorSpeaker, Palette, ShieldCheck, SlidersHorizontal, Trash2, User, Waypoints, Puzzle, type LucideIcon } from "lucide-react";
import * as z from "zod";
import { importServiceSchema } from "@mint/client";
import { hasChoice } from "@mint/client/choosing";
import { LOOK } from "@mint/client/look";
import { Field, SubmitButton } from "@/components/form";
import { Switch } from "@/components/ui/interactive";
import { MintMark } from "@/components/logo";
import { openReportIssue } from "@/components/app/report-issue";
import { usePlayer } from "@/components/app/player";
import { PlaybackSettingsPanel } from "@/components/app/playback-settings";
import { SpotifyImportPanel, type ImportChoices } from "@/components/app/spotify-import-panel";
import { browserSettingsSections, type BrowserSettingsSectionId } from "@/lib/app-routes";
import { changeLook, useLook } from "@/lib/look";
import { shortcuts } from "@/lib/shortcuts";
import { saveFile } from "@/lib/save-file";
import { useSources } from "./sources";
import { MySourcesSettings, useMySources } from "./song-sources";
import { importReturnState } from "@/lib/spotify-import-model";
import { changePassword, deleteAccount, type FormState } from "./auth-actions";
import { browserExport, type BrowserUser } from "./auth-api";
import { StemRow, confirmHref, useStem } from "./stem";
import { ConnectedApps, OwnApps } from "./connected-apps";
import { AgentAccessSettings } from "./agent-access";
import { BrowserDeviceSettings } from "./devices";
import { Profile } from "./people";
import { Themes } from "./themes";
import { membershipLine } from "@mint/client/billing";
import { useBilling } from "./billing";
import { BrowserListeningHistory } from "./history";
import Link from "./link";
import { useSearchParams } from "./navigation";
import { browserSettingsSection } from "./routes";

const sectionInfo: Record<BrowserSettingsSectionId, { label: string; description: string; icon: LucideIcon }> = {
  account: { label: "Account", description: "Your profile and sign-in", icon: User },
  playback: { label: "Playback & sound", description: "Equalizer, transitions and loudness. Sound settings stay on this device.", icon: SlidersHorizontal },
  sources: { label: "Where songs come from", description: "When several sources have a song, this decides which one Mint takes.", icon: Waypoints },
  look: { label: "Look", description: "Themes, colors and movement. What you pick stays on this device.", icon: Palette },
  history: { label: "Listening history", description: "What you played. Only you can see it.", icon: History },
  devices: { label: "Devices", description: "Where Mint is open now. Disconnecting a device signs it out.", icon: MonitorSpeaker },
  plugins: { label: "Plugins", description: "Features that plugins add to Mint. You choose which ones you use.", icon: Puzzle },
  agents: { label: "Apps & API", description: "Apps that sign in with Mint, AI agents and your own code.", icon: Blocks },
  about: { label: "About", description: "Mint and keyboard shortcuts", icon: Info },
};
const servicesInfo = { label: "Music imports", description: "Bring your playlists and songs to Mint", icon: Link2 };

/** Imports have their own address, but sit with the rest; About stays last. */
const sectionOrder = [...browserSettingsSections.filter((id) => id !== "about"), "services", "about"] as const;

const focusRing = "focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-action";
const card = "rounded-xl border border-line/50 bg-bg/50";
const insetFocusRing = "focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-action";
const row = `flex min-h-14 w-full items-center gap-3 px-4 py-3 text-left text-sm font-semibold hover:bg-elevated/60 sm:px-5 ${insetFocusRing}`;

export function BrowserSettings({ user, onSignOut }: { user: BrowserUser; onSignOut: () => Promise<void> }) {
  const params = useSearchParams();
  const requested = browserSettingsSection(params);
  const active = requested ?? "account";
  const heading = useRef<HTMLHeadingElement>(null);
  const previous = useRef(requested);
  useEffect(() => {
    if (previous.current === requested) return;
    previous.current = requested;
    if (requested) heading.current?.focus({ preventScroll: true });
  }, [requested]);
  const { label, description } = active === "services" ? servicesInfo : sectionInfo[active];
  const importReturn = importReturnState(params);
  const { imports } = useSources();
  const my = useMySources(), features = useFeatures();
  const sections = sectionOrder.filter((id) => id === active || (id === "services" ? imports : id === "plugins" ? features.length > 0 : id !== "sources" || hasChoice(my.data)));

  return <div className="mx-auto max-w-5xl pb-10">
    <header className={requested ? "sr-only md:not-sr-only" : undefined}>
      <h1 className="text-3xl font-extrabold tracking-tight sm:text-5xl">Settings</h1>
    </header>
    <div className="mt-2 grid gap-8 md:mt-8 md:grid-cols-[14rem_minmax(0,1fr)] lg:grid-cols-[16rem_minmax(0,1fr)]">
      <nav aria-label="Settings sections" className={requested ? "hidden md:block" : "mt-4 md:mt-0"}>
        <ul className={`max-md:overflow-hidden max-md:divide-y max-md:divide-line/50 max-md:rounded-xl max-md:border max-md:border-line/50 max-md:bg-bg/50 md:space-y-1`}>
          {sections.map((id) => {
            const { label: itemLabel, description: itemDescription, icon: Icon } = id === "services" ? servicesInfo : sectionInfo[id];
            const current = id === active;
            return <li key={id}>
              <Link href={`/app/settings?section=${id}`} aria-current={current ? "page" : undefined}
                className={`group flex min-h-14 items-center gap-3 px-4 py-3 text-sm md:min-h-11 md:rounded-lg md:px-3 md:py-2 ${insetFocusRing} ${
                  current ? "md:bg-elevated md:text-fg" : "text-fg md:text-muted md:hover:bg-elevated/60 md:hover:text-fg"} max-md:hover:bg-elevated/60`}>
                <span className={`grid size-9 shrink-0 place-items-center rounded-full bg-elevated md:size-auto md:bg-transparent ${current ? "md:text-mint" : ""}`}>
                  <Icon className="size-5" aria-hidden />
                </span>
                <span className="min-w-0 flex-1">
                  <span className="block font-semibold">{itemLabel}</span>
                  <span className="block text-xs text-muted md:hidden">{itemDescription}</span>
                </span>
                <ChevronRight className="size-5 shrink-0 text-muted md:hidden" aria-hidden />
              </Link>
            </li>;
          })}
        </ul>
      </nav>
      <div className={`min-w-0 ${requested ? "" : "hidden md:block"}`}>
        <Link href="/app/settings" className={`-ml-2 mb-3 inline-flex min-h-11 items-center gap-1 rounded-full px-2 text-sm font-semibold text-muted hover:text-fg md:hidden ${focusRing}`}>
          <ArrowLeft className="size-5" aria-hidden />Settings
        </Link>
        <section aria-labelledby="settings-section-heading">
          <div className="flex items-center justify-between gap-3">
            <h2 id="settings-section-heading" ref={heading} tabIndex={-1} className="text-2xl font-bold tracking-tight outline-none">{label}</h2>
            <div id="settings-heading-action" className="shrink-0" />
          </div>
          <p className="mt-1 text-sm text-muted">{description}</p>
          <div className="mt-6">
            {active === "account" ? <AccountSettings user={user} onSignOut={onSignOut} />
              : active === "playback" ? <PlaybackSettings />
              : active === "sources" ? hasChoice(my.data) ? <MySourcesSettings mine={my.data} onChange={(change, shown) => void my.change(change, shown)} />
                : <p role="status" className="max-w-prose text-sm text-muted">{my.data ? "This server gets songs from one place, so there is nothing to choose." : my.error || "Loading…"}</p>
              : active === "look" ? <LookSettings admin={user.role === "admin"} />
              : active === "history" ? <BrowserListeningHistory />
              : active === "devices" ? <BrowserDeviceSettings />
              : active === "plugins" ? features.length ? <FeatureSettings /> : <p role="status" className="max-w-prose text-sm text-muted">This server has no plugins that add something of their own.</p>
              : active === "agents" ? <div className="space-y-10"><ConnectedApps /><OwnApps /><section aria-labelledby="agent-access"><h3 id="agent-access" className="mb-3 text-lg font-bold">Access tokens for AI agents and scripts</h3><AgentAccessSettings /></section></div>
              : active === "services" ? !imports ? <p className="max-w-prose text-sm text-muted">This server can’t look songs up anywhere, so there is nothing to import from yet. Its administrator can add a plugin that can.</p> : <BrowserImports key={`${importReturn.importId}:${importReturn.error}`} {...importReturn} />
              : <AboutSettings />}
          </div>
        </section>
      </div>
    </div>
  </div>;
}

type ImportAvailability = { status: "loading" } | { status: "error"; message: string } | { status: "ready"; choices: ImportChoices };

export async function loadImportAvailability(signal?: AbortSignal, fetcher: typeof fetch = fetch): Promise<ImportChoices> {
  let response: Response;
  try {
    response = await fetcher("/api/spotify-import", {
      credentials: "same-origin", mode: "same-origin", cache: "no-store", redirect: "error", signal,
    });
  } catch (reason) {
    if (signal?.aborted) throw reason;
    throw new Error("Couldn't reach Mint. Check your connection and try again.");
  }
  const body: unknown = response.headers.get("content-type")?.toLowerCase().includes("application/json")
    ? await response.json().catch(() => null) : null;
  if (!response.ok) {
    const error = z.object({ error: z.string().min(1).max(500) }).safeParse(body);
    throw new Error(error.success ? error.data.error : "Import availability could not be checked. Try again.");
  }
  const result = z.object({ services: z.array(importServiceSchema), lists: z.boolean().default(false) }).safeParse(body);
  if (!result.success) throw new Error("Import availability could not be verified. Try again.");
  return result.data;
}

export function ImportAvailabilityView({ availability, importId, error }: {
  availability: ImportAvailability; importId: string | null; error: string | null;
}) {
  if (availability.status === "loading") return <p role="status" className="text-sm text-muted">Checking import availability…</p>;
  if (availability.status === "error") return <p role="alert" className="text-sm text-danger">{availability.message}</p>;
  return <SpotifyImportPanel choices={availability.choices} initialImportId={importId} initialError={error} />;
}

function BrowserImports({ importId, error }: { importId: string | null; error: string | null }) {
  const [attempt, setAttempt] = useState(0);
  const [availability, setAvailability] = useState<ImportAvailability>({ status: "loading" });
  useEffect(() => {
    const controller = new AbortController();
    void loadImportAvailability(controller.signal).then(
      (choices) => { if (!controller.signal.aborted) setAvailability({ status: "ready", choices }); },
      (reason: unknown) => { if (!controller.signal.aborted) setAvailability({
        status: "error", message: reason instanceof Error ? reason.message : "Import availability could not be checked. Try again.",
      }); },
    );
    return () => controller.abort();
  }, [attempt]);
  return <div className="space-y-3">
    <ImportAvailabilityView availability={availability} importId={importId} error={error} />
    {availability.status === "error" && <button type="button" className={`min-h-11 rounded-full bg-elevated px-5 text-sm font-semibold hover:bg-hover ${focusRing}`}
      onClick={() => { setAvailability({ status: "loading" }); setAttempt((value) => value + 1); }}>Try again</button>}
  </div>;
}

function AccountSettings({ user, onSignOut }: { user: BrowserUser; onSignOut: () => Promise<void> }) {
  const { billing } = useBilling();
  const { stem, load } = useStem(), me = stem?.me, bare = me?.password === false;
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [saving, setSaving] = useState(false);
  const signOut = async () => {
    setBusy(true); setError("");
    try { await onSignOut(); }
    catch (failure) { setError(failure instanceof Error ? failure.message : "Sign-out failed. Try again."); setBusy(false); }
  };
  const saveData = async () => {
    setSaving(true); setError("");
    try { saveFile(await browserExport(), "mint-music.csv"); }
    catch (failure) { setError(failure instanceof Error && failure.name === "Error" ? failure.message : "Couldn't reach Mint. Check your connection and try again."); }
    finally { setSaving(false); }
  };
  // The account is gone whatever happens here; signing out also clears this browser.
  const onDeleted = () => void onSignOut().catch(() => window.dispatchEvent(new Event("mint:session-expired")));
  return <div className="space-y-4">
    <div className={card}>
      <Profile id={user.id} name={user.name} email={user.email} badge={<span className={`shrink-0 rounded-full px-2.5 py-1 text-xs font-semibold ${user.role === "admin" ? "bg-mint/15 text-mint" : "bg-elevated text-muted"}`}>
        {user.role === "admin" ? "Admin" : "Member"}
      </span>} />
    </div>
    <ul className={`${card} divide-y divide-line/50 overflow-hidden`}>
      {user.role === "admin" && <li>
        <Link href="/app/manage" className={row}>
          <ShieldCheck className="size-5 text-muted" aria-hidden /><span className="flex-1">Admin portal</span>
          <ChevronRight className="size-5 text-muted" aria-hidden />
        </Link>
      </li>}
      {billing?.available && (billing.selling || billing.paying) && <li>
        <Link href="/app/plan" className={row}>
          <CreditCard className="size-5 text-muted" aria-hidden /><span className="flex-1">Your plan<span className="block text-xs font-normal text-muted">{membershipLine(billing)}</span></span>
          <ChevronRight className="size-5 text-muted" aria-hidden />
        </Link>
      </li>}
      {me && <li><StemRow me={me} row={row} onChanged={load} /></li>}
      <li>
        <AccountForm email={user.email} icon={KeyRound} label={bare ? "Choose a password" : "Change password"} pending={bare ? "Saving password" : "Changing password"} done={bare ? "Password saved" : "Password changed"}
          bare={bare} change={changePassword} onDone={() => void load()} note={bare ? "Then you can also sign in with your email, and in apps that need a password." : "This signs you out on your other devices."}>
          {(errors) => <>
            <Field label="New password" name="password" type="password" autoComplete="new-password" required minLength={10} hint="At least 10 characters." error={errors.password} />
            <Field label="Confirm new password" name="confirm" type="password" autoComplete="new-password" required error={errors.confirm} />
          </>}
        </AccountForm>
      </li>
      <li>
        <button type="button" onClick={() => void saveData()} disabled={saving} className={`${row} disabled:opacity-40`}>
          <Download className="size-5 text-muted" aria-hidden />
          <span className="flex-1">{saving ? "Saving your data…" : "Save my data"}
            <span className="block text-xs font-normal text-muted">Your likes, playlists and history in one file.</span></span>
        </button>
      </li>
      <li>
        <button type="button" onClick={() => void signOut()} disabled={busy} className={`${row} disabled:opacity-40`}>
          <LogOut className="size-5 text-muted" aria-hidden /><span className="flex-1">{busy ? "Signing out…" : "Sign out"}
            {me?.linked && <span className="block text-xs font-normal text-muted">Of Mint. You stay signed in at Stem.</span>}</span>
        </button>
      </li>
      <li>
        <AccountForm email={user.email} icon={Trash2} label="Delete account" pending="Deleting account" danger bare={bare} change={deleteAccount} onDone={onDeleted}
          note="Your likes, playlists and listening history are deleted for good. Playlists you share stay with the people in them." />
      </li>
    </ul>
    {error && <p role="alert" className="text-sm text-danger">{error}</p>}
  </div>;
}

/** A row that opens a short form asking for the current password. `bare`: there is none yet. */
function AccountForm({ email, icon: Icon, label, pending, done, danger, bare, note, change, onDone, children }: {
  email: string; icon: LucideIcon; label: string; pending: string; done?: string; danger?: boolean; bare?: boolean; note: string;
  change: typeof changePassword; onDone?: () => void; children?: (errors: Record<string, string>) => ReactNode;
}) {
  const [open, setOpen] = useState(false);
  const [state, action] = useActionState<FormState, FormData>(async (previous, form) => {
    const result = await change(previous, form);
    if (result.ok) { setOpen(false); onDone?.(); }
    return result;
  }, {});
  const errors = state.fieldErrors ?? {};
  return <>
    <button type="button" aria-expanded={open} onClick={() => setOpen(!open)} className={`${row} ${danger ? "text-danger" : ""}`}>
      <Icon className={`size-5 ${danger ? "" : "text-muted"}`} aria-hidden />
      <span className="flex-1">{label}
        {done && state.ok && !open && <span role="status" className="block text-xs font-normal text-mint">{done}</span>}</span>
      <ChevronRight className={`size-5 text-muted transition-transform ${open ? "rotate-90" : ""}`} aria-hidden />
    </button>
    {open && <form action={action} noValidate className="flex max-w-md flex-col gap-4 px-4 pb-5 pt-1 sm:px-5">
      {/* Lets password managers update the right saved sign-in. */}
      <input type="email" name="username" autoComplete="username" defaultValue={email} readOnly hidden />
      {danger && <p className="text-sm text-muted">{note}</p>}
      {!bare && <Field label="Current password" name="current" type="password" autoComplete="current-password" required error={errors.current} />}
      {children?.(errors)}
      {state.confirm ? <p className="rounded-lg bg-elevated px-4 py-3 text-sm" role="alert">First confirm with Stem that it’s you. Then you have ten minutes. <a href={confirmHref} className="inline-flex min-h-11 items-center font-semibold text-mint underline-offset-4 hover:underline">Confirm with Stem</a></p>
        : state.error && <p className="rounded-lg bg-danger/10 px-4 py-3 text-sm text-danger" role="alert">{state.error}</p>}
      {!danger && <p className="text-xs text-muted">{note}</p>}
      <SubmitButton pendingLabel={pending} className="self-start" variant={danger ? "danger" : "primary"}>{label}</SubmitButton>
    </form>}
  </>;
}

function PlaybackSettings() {
  const player = usePlayer();
  return <>
    {player ? <PlaybackSettingsPanel state={player.state} command={player.command} />
      : <p role="status" className="text-sm text-muted">Player is loading…</p>}
  </>;
}

function LookSettings({ admin }: { admin: boolean }) {
  const look = useLook();
  return <div className="space-y-8"><Themes admin={admin} />
  <div className={`${card} divide-y divide-line/50`}>
    {LOOK.map(({ key, title, detail }) => <div key={key} className="flex items-center justify-between gap-4 px-4 py-3 sm:px-5">
      <div className="min-w-0"><p className="text-sm font-semibold">{title}</p><p className="text-xs text-muted">{detail}</p></div>
      <Switch label={title} checked={look[key]} onCheckedChange={(on) => changeLook({ [key]: on })} />
    </div>)}
  </div></div>;
}

function AboutSettings() {
  return <div className="space-y-4">
    <div className={`${card} flex items-center gap-4 p-4 sm:p-5`}>
      <MintMark className="size-12 shrink-0" />
      <div className="min-w-0">
        <p className="text-lg font-bold">Mint</p>
        <p className="text-sm text-muted">Your self-hosted music library, streamed to this browser.</p>
      </div>
    </div>
    <Link href="/support" className={`${card} ${row} rounded-xl`}>
      <LifeBuoy className="size-5 text-muted" aria-hidden />
      <span className="flex-1">Help<span className="block text-xs font-normal text-muted">How everything works, and what to do when it doesn’t.</span></span>
      <ChevronRight className="size-5 text-muted" aria-hidden />
    </Link>
    <button type="button" onClick={() => openReportIssue()} className={`${card} ${row} rounded-xl`}>
      <Flag className="size-5 text-muted" aria-hidden />
      <span className="flex-1">Report a problem<span className="block text-xs font-normal text-muted">Tell the people who run this server what went wrong.</span></span>
      <ChevronRight className="size-5 text-muted" aria-hidden />
    </button>
    <div className={`${card} p-4 sm:p-5`}>
      <h3 className="font-semibold">Keyboard shortcuts</h3>
      <dl className="mt-3 divide-y divide-line/50">
        {shortcuts.map((shortcut) => <div key={shortcut.action} className="flex min-h-11 items-center justify-between gap-4 py-2 text-sm">
          <dt className="text-muted">{shortcut.action}</dt>
          <dd className="flex shrink-0 items-center gap-1.5">
            <Keys keys={shortcut.keys} />
            {shortcut.alternate && <><span className="text-xs text-muted">or</span><Keys keys={shortcut.alternate} /></>}
          </dd>
        </div>)}
      </dl>
    </div>
  </div>;
}

function Keys({ keys }: { keys: readonly string[] }) {
  return <span className="flex items-center gap-1">{keys.map((key) =>
    <kbd key={key} className="min-w-7 rounded-md border border-line/70 bg-elevated px-1.5 py-0.5 text-center font-mono text-xs">{key}</kbd>)}</span>;
}
