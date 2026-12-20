import { useId, useState } from "react";
import { ArrowDown, ArrowUp, Check, Copy, Crown, Lock, RefreshCw, Share2, X } from "lucide-react";
import { Artwork } from "@/components/artwork";
import { ConfirmDialog } from "@/components/ui/confirm-dialog";
import { Dialog, Switch } from "@/components/ui/interactive";
import { Button, ExplicitMark } from "@/components/ui/primitives";
import { useJam, type JamApi } from "./jam-context";
import { JamQr } from "./jam-qr";
import { useCopy } from "./use-copy";
import { navigate } from "./navigation";
import { SaveQueueButton } from "@/components/app/save-queue";
import { Avatar, InviteByName } from "./people";
import { canEdit, displayCode, inviteLink, jamPath, nextHost, normalizeCode, playingIndex, type JamEntry, type JamMember, type JamView } from "./jam-state";

export function JamAvatar({ host = false, ...person }: { name: string; userId: string; size?: "sm" | "md"; host?: boolean }) {
  return <span className="relative inline-grid shrink-0">
    <Avatar {...person} />
    {host && <Crown aria-hidden className="absolute -left-1 -top-1.5 z-10 size-4 -rotate-12 fill-mint text-mint drop-shadow" />}
  </span>;
}

const hostFirst = (members: JamMember[]) => [...members].sort((a, b) => Number(b.role === "host") - Number(a.role === "host"));

function Setting({ label, hint, checked, disabled, onChange }: { label: string; hint: string; checked: boolean; disabled?: boolean; onChange: (value: boolean) => void }) {
  return <div className="flex items-center justify-between gap-4 py-3">
    <div className="min-w-0"><p className="font-semibold">{label}</p><p className="text-sm text-muted">{hint}</p></div>
    <Switch label={label} checked={checked} disabled={disabled} onCheckedChange={onChange} />
  </div>;
}

function StartJam({ jam }: { jam: JamApi }) {
  const [name, setName] = useState(""), [typed, setTyped] = useState("");
  // A pasted invite link works too.
  const code = normalizeCode(/\/jam\/([a-z0-9-]+)/i.exec(typed)?.[1] ?? typed);
  const nameId = useId(), codeId = useId();
  return <div className="space-y-6">
    <section aria-labelledby={`${nameId}-h`}>
      <h3 id={`${nameId}-h`} className="font-semibold">Start a Jam</h3>
      <p className="mt-1 text-sm text-muted">Listen to the same queue, in sync, with anyone who joins. Everyone can hear it on their own device.</p>
      <form className="mt-4 flex flex-wrap gap-3" onSubmit={(event) => { event.preventDefault(); void jam.create(name); }}>
        <label htmlFor={nameId} className="sr-only">Jam name (optional)</label>
        <input id={nameId} value={name} maxLength={60} onChange={(event) => setName(event.target.value)} placeholder="Name your Jam (optional)"
          className="min-h-11 min-w-0 flex-1 rounded-control bg-surface px-4 outline-offset-2 placeholder:text-faint" />
        <Button type="submit" loading={jam.busy}>Start Jam</Button>
      </form>
    </section>
    <section aria-labelledby={`${codeId}-h`} className="border-t border-line pt-6">
      <h3 id={`${codeId}-h`} className="font-semibold">Join with a code</h3>
      <form className="mt-4 flex flex-wrap gap-3" onSubmit={(event) => { event.preventDefault(); if (code.length < 4) return; jam.closePanel(); navigate(jamPath(code)); }}>
        <label htmlFor={codeId} className="sr-only">Jam code</label>
        <input id={codeId} value={typed} autoCapitalize="characters" autoComplete="off" spellCheck={false} onChange={(event) => setTyped(event.target.value)}
          placeholder="Enter code" className="min-h-11 min-w-0 flex-1 rounded-control bg-surface px-4 font-mono uppercase tracking-[0.2em] outline-offset-2 placeholder:font-sans placeholder:normal-case placeholder:tracking-normal placeholder:text-faint" />
        <Button type="submit" variant="secondary" loading={jam.busy} disabled={code.length < 4}>Join</Button>
      </form>
    </section>
  </div>;
}

function People({ jam, view }: { jam: JamApi; view: JamView }) {
  const invite = useCopy(), code = useCopy("Code copied");
  const link = inviteLink(window.location.origin, view.code);
  const canShare = typeof navigator.share === "function";
  const [draft, setDraft] = useState<string | null>(null);
  const name = draft ?? view.name;
  const saveName = () => {
    setDraft(null);
    const next = name.trim();
    if (view.isHost && next !== view.name) void jam.settings({ name: next });
  };
  return <div className="space-y-6">
    {view.isHost && <div>
      <label htmlFor="jam-name" className="text-xs font-semibold uppercase tracking-wide text-muted">Jam name</label>
      <input id="jam-name" value={name} maxLength={60} onChange={(event) => setDraft(event.target.value)} onBlur={saveName}
        onKeyDown={(event) => { if (event.key === "Enter") event.currentTarget.blur(); }}
        className="mt-1 min-h-11 w-full rounded-control bg-surface px-4 outline-offset-2" />
    </div>}
    <section aria-label="Invite">
      <div className="flex flex-col items-center gap-5 rounded-surface bg-surface p-5 sm:flex-row sm:items-center">
        <JamQr text={link} label={`QR code that opens the invite for ${view.name || "this Jam"}`} className="size-36 shrink-0 rounded-lg" />
        <div className="w-full min-w-0 text-center sm:text-left">
          <p className="text-xs font-semibold uppercase tracking-wide text-muted">Join code</p>
          <p className="mt-1 select-all font-mono text-3xl font-bold tracking-[0.18em] text-mint" aria-label={`Join code ${displayCode(view.code).split("").join(" ")}`}>{displayCode(view.code)}</p>
          <div className="mt-4 flex flex-wrap justify-center gap-2 sm:justify-start">
            <Button type="button" variant="secondary" size="sm" onClick={() => void invite.copy(link)}>
              {invite.copied ? <Check className="size-4" aria-hidden /> : <Copy className="size-4" aria-hidden />}Copy link
            </Button>
            <Button type="button" variant="quiet" size="sm" onClick={() => void code.copy(normalizeCode(view.code))}>
              {code.copied ? <Check className="size-4" aria-hidden /> : <Copy className="size-4" aria-hidden />}Copy code
            </Button>
            {canShare && <Button type="button" variant="quiet" size="sm" onClick={() => void navigator.share({ title: view.name || "Join my Mint Jam", text: "Listen together on Mint", url: link }).catch(() => undefined)}>
              <Share2 className="size-4" aria-hidden />Share
            </Button>}
          </div>
          {view.isHost && <button type="button" disabled={jam.busy} onClick={() => void jam.rotateCode()}
            className="mt-3 inline-flex min-h-11 items-center gap-2 rounded-control text-sm text-muted hover:text-fg disabled:opacity-55">
            <RefreshCw className="size-4" aria-hidden />New code <span className="text-faint">· the old one stops working</span>
          </button>}
        </div>
      </div>
      <InviteByName kind="jam" id={view.id} inside={view.members} />
    </section>
    <section aria-label="Settings" className="divide-y divide-line/60">
      <Setting label="Play on this device" hint={jam.listening ? "Turn it off to just add songs." : jam.audioDevice ? `Playing on ${jam.audioDevice.name || "another device"}. Only one of your devices plays.` : "Off. You can still add songs."}
        checked={jam.listening} disabled={jam.busy} onChange={jam.setListening} />
      {view.isHost ? <>
        <Setting label="Guests can add songs" hint="Anyone in the Jam can queue music." checked={view.settings.guestsCanAdd} disabled={jam.busy} onChange={(value) => void jam.settings({ guestsCanAdd: value })} />
        {view.settings.guestsCanAdd && view.settings.visitorsCanAdd !== undefined && <Setting label="Friends without Mint can add songs" hint="They scan the code and type a name. They can’t listen." checked={view.settings.visitorsCanAdd} disabled={jam.busy} onChange={(value) => void jam.settings({ visitorsCanAdd: value })} />}
        <Setting label="Guests can control playback" hint="Play, pause, skip and seek for everyone." checked={view.settings.guestsCanControl} disabled={jam.busy} onChange={(value) => void jam.settings({ guestsCanControl: value })} />
      </> : <>
      <ul className="space-y-2 py-3 text-sm text-muted">
        <li className="flex items-center gap-2">{view.settings.guestsCanAdd ? <Check className="size-4 text-mint" aria-hidden /> : <Lock className="size-4" aria-hidden />}{view.settings.guestsCanAdd ? "You can add songs" : "Only the host can add songs"}</li>
        <li className="flex items-center gap-2">{view.settings.guestsCanControl ? <Check className="size-4 text-mint" aria-hidden /> : <Lock className="size-4" aria-hidden />}{view.settings.guestsCanControl ? "You can control playback" : "Only the host can control playback"}</li>
      </ul></>}
    </section>
    <section aria-labelledby="jam-people-h">
      <h3 id="jam-people-h" className="mb-2 font-semibold">In this Jam · {view.members.length}</h3>
      <ul className="space-y-1">
        {hostFirst(view.members).map((member: JamMember) => <li key={member.userId} className="flex min-h-12 items-center gap-3 rounded-control px-2">
          <JamAvatar name={member.name} userId={member.userId} host={member.role === "host"} />
          <span className="min-w-0 flex-1">
            <span className="block truncate">{member.name}{member.userId === jam.selfId && <span className="text-muted"> (you)</span>}</span>
            <span className="block text-xs text-muted">{member.role === "host" ? "Host" : "Guest"}</span>
          </span>
          {view.isHost && member.role === "host" && <span className="size-11 shrink-0" aria-hidden />}
          {view.isHost && member.role !== "host" && <button type="button" aria-label={`Remove ${member.name} from the Jam`} disabled={jam.busy} onClick={() => void jam.removeMember(member.userId)}
            className="grid size-11 place-items-center rounded-full text-muted hover:bg-hover hover:text-danger disabled:opacity-55"><X className="size-4" aria-hidden /></button>}
        </li>)}
      </ul>
    </section>
  </div>;
}

function QueueRow({ jam, view, entry, index, playing }: { jam: JamApi; view: JamView; entry: JamEntry; index: number; playing: boolean }) {
  const current = playingIndex(view) === index;
  const mayEdit = canEdit(view, entry, jam.selfId);
  const icon = "grid size-11 place-items-center rounded-full text-muted hover:bg-hover hover:text-fg disabled:opacity-30";
  return <li className={`flex items-center gap-1 rounded-control pr-1 ${current ? "bg-mint/10" : ""}`} aria-current={current ? "true" : undefined}>
    <button type="button" disabled={!jam.controls || current} onClick={() => void jam.jump(entry.entryId)} aria-label={current ? `${entry.title}, now playing` : `Play ${entry.title} now`}
      className="flex min-h-14 min-w-0 flex-1 items-center gap-3 rounded-control p-2 text-left enabled:hover:bg-hover disabled:cursor-default">
      <Artwork track={{ artworkUrl: entry.artworkUrl ?? "" }} className="size-10 shrink-0 rounded" />
      <span className="min-w-0 flex-1">
        <span className={`block truncate text-sm font-semibold ${current ? "text-mint" : ""}`}>{entry.title}</span>
        <span className="block truncate text-xs text-muted">{entry.explicit && <ExplicitMark />}{entry.artist}</span>
      </span>
      {current && <span className="jam-eq" aria-hidden data-paused={playing ? undefined : ""}><i /><i /><i /></span>}
      <span className="hidden shrink-0 items-center gap-1.5 rounded-full bg-surface py-0.5 pl-0.5 pr-2 text-xs text-muted sm:inline-flex">
        <JamAvatar name={entry.addedBy.name} userId={entry.addedBy.userId} size="sm" />Added by {entry.addedBy.userId === jam.selfId ? "you" : entry.addedBy.name}
      </span>
    </button>
    {mayEdit && <>
      <button type="button" className={icon} disabled={jam.busy || index === 0} aria-label={`Move ${entry.title} up`} onClick={() => void jam.move(entry.entryId, index - 1)}><ArrowUp className="size-4" aria-hidden /></button>
      <button type="button" className={icon} disabled={jam.busy || index === view.queue.length - 1} aria-label={`Move ${entry.title} down`} onClick={() => void jam.move(entry.entryId, index + 1)}><ArrowDown className="size-4" aria-hidden /></button>
      <button type="button" className={`${icon} hover:text-danger`} disabled={jam.busy} aria-label={`Remove ${entry.title} from the Jam`} onClick={() => void jam.remove(entry.entryId)}><X className="size-4" aria-hidden /></button>
    </>}
  </li>;
}

function Queue({ jam, view }: { jam: JamApi; view: JamView }) {
  if (!view.queue.length) return <div className="rounded-surface bg-surface p-8 text-center">
    <p className="font-semibold">The queue is empty</p>
    <p className="mt-1 text-sm text-muted">{jam.canAddSongs ? "Play a song or use Add to queue from any menu." : "The host hasn’t allowed guests to add songs."}</p>
  </div>;
  return <>
    {!jam.controls && <p className="mb-3 flex items-center gap-2 rounded-control bg-surface px-3 py-2 text-sm text-muted"><Lock className="size-4 shrink-0" aria-hidden />The host controls playback in this Jam.</p>}
    <div className="mb-1 flex justify-end"><SaveQueueButton name={view.name || undefined} source={() => ({ trackIds: view.queue.map((entry) => entry.trackId) })} /></div>
    <ol aria-label="Jam queue" className="space-y-1">
      {view.queue.map((entry, index) => <QueueRow key={entry.entryId} jam={jam} view={view} entry={entry} index={index} playing={view.playback.playing} />)}
    </ol>
  </>;
}

function ActiveJam({ jam, view }: { jam: JamApi; view: JamView }) {
  // Alone in a Jam, the next thing to do is invite someone.
  const [tab, setTab] = useState<"queue" | "people">(view.members.length > 1 ? "queue" : "people");
  const [confirm, setConfirm] = useState(false);
  const next = nextHost(view), end = next ? "End for everyone" : "End Jam";
  const tabs = ["queue", "people"] as const;
  const queueId = useId(), peopleId = useId();
  const ids = { queue: queueId, people: peopleId };
  return <div>
    <div className="mb-5 flex items-center gap-3">
      <div className="flex -space-x-2" aria-hidden>
        {hostFirst(view.members).slice(0, 5).map((member) => <JamAvatar key={member.userId} name={member.name} userId={member.userId} host={member.role === "host"} />)}
        {view.members.length > 5 && <span className="grid size-10 place-items-center rounded-full bg-hover text-xs font-semibold ring-2 ring-elevated">+{view.members.length - 5}</span>}
      </div>
      <p className="min-w-0 text-sm text-muted" role="status"><span className="font-semibold text-fg">{view.members.length} listening</span> · hosted by {view.members.find((member) => member.role === "host")?.name ?? "the host"}</p>
    </div>
    <div role="tablist" aria-label="Jam sections" className="mb-5 grid grid-cols-2 gap-1 rounded-full bg-surface p-1"
      onKeyDown={(event) => {
        if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
        event.preventDefault();
        const next = tabs[(tabs.indexOf(tab) + 1) % tabs.length]!;
        setTab(next);
        document.getElementById(`${ids[next]}-tab`)?.focus();
      }}>
      {tabs.map((key) => <button key={key} type="button" role="tab" id={`${ids[key]}-tab`} aria-selected={tab === key} aria-controls={ids[key]} tabIndex={tab === key ? 0 : -1} onClick={() => setTab(key)}
        className={`min-h-11 rounded-full text-sm font-semibold transition-colors motion-reduce:transition-none ${tab === key ? "bg-mint text-mint-ink" : "text-muted hover:text-fg"}`}>
        {key === "queue" ? `Queue · ${view.queue.length}` : "People & invite"}
      </button>)}
    </div>
    <div role="tabpanel" id={ids[tab]} aria-labelledby={`${ids[tab]}-tab`}>
      {tab === "queue" ? <Queue jam={jam} view={view} /> : <People jam={jam} view={view} />}
    </div>
    <div className="mt-8 flex flex-wrap items-center justify-end gap-3 border-t border-line pt-5">
      {next && <p className="mr-auto text-sm text-muted">If you leave, {next.name} becomes the host.</p>}
      {view.isHost && <Button type="button" variant="danger" onClick={() => setConfirm(true)}>{end}</Button>}
      {(!view.isHost || next) && <Button type="button" variant="secondary" loading={jam.busy} onClick={() => void jam.leave()}>Leave Jam</Button>}
    </div>
    <ConfirmDialog open={confirm} onOpenChange={setConfirm} title="End this Jam?" confirmLabel={end} busy={jam.busy}
      description="Everyone’s listening stops and the invite code stops working. Their own libraries and queues aren’t affected."
      onConfirm={async () => { await jam.end(); setConfirm(false); }} />
  </div>;
}

/** The Jam sheet: start/join when idle; queue, people, invite and settings when in a Jam. */
export function JamPanel() {
  const jam = useJam();
  if (!jam) return null;
  return <Dialog open={jam.panelOpen} onOpenChange={(open) => { if (!open) jam.closePanel(); }} variant="sheet" title={jam.jam ? jam.jam.name || "Jam" : "Jam"}
    className="max-h-[min(92dvh,52rem)] w-[min(calc(100%-1.5rem),40rem)]">
    {jam.jam ? <ActiveJam jam={jam} view={jam.jam} /> : jam.checking ? <p role="status" className="text-sm text-muted">Checking for your Jam…</p> : <StartJam jam={jam} />}
  </Dialog>;
}
