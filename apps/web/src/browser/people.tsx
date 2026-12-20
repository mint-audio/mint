import { memberPath } from "@mint/client/links";
import { pictureUrl } from "@mint/client/picture";
import { SHARE_ARTISTS } from "@mint/client/profiles";
import { useEffect, useId, useRef, useState, useSyncExternalStore, type ReactNode } from "react";
import { Search, UserPlus } from "lucide-react";
import { PEOPLE_EVERY_MS, SHARE_LISTENING, createPeople, inviteText, photoPath, type Listening, type MemberInvite, type Person } from "@mint/client/people";
import { useAccountPlayback } from "@/components/app/account-playback";
import { usePlayer } from "@/components/app/player";
import { Switch } from "@/components/ui/interactive";
import { Button, ExplicitMark } from "@/components/ui/primitives";
import { useToast } from "@/components/ui/toast";
import { jamBridge } from "@/lib/jam-bridge";
import { playAlong, stopListeningWith } from "@/lib/play-along";
import { musicRequest, onlyLike } from "@/lib/music-client";
import { blendJoinPath } from "./blend-state";
import { avatarHue, initialOf, jamPath } from "./jam-state";
import Link from "./link";
import { navigate } from "./navigation";

export async function ask(path: string, method = "GET", data?: unknown): Promise<unknown> {
  const response = await fetch(path, { method, credentials: "same-origin", mode: "cors", cache: "no-store", redirect: "error",
    signal: AbortSignal.timeout(15_000),
    ...(data === undefined ? {} : { headers: { "content-type": "application/json" }, body: JSON.stringify(data) }) });
  if (response.status === 401) window.dispatchEvent(new Event("mint:session-expired"));
  const body = await response.json().catch(() => null) as { error?: unknown } | null;
  if (!response.ok) throw Object.assign(new Error(typeof body?.error === "string" ? body.error : "Couldn’t reach Mint. Try again."), { status: response.status });
  if (method !== "GET" && path.startsWith("/api/music/")) window.dispatchEvent(new Event("mint:music-changed"));
  return body;
}

// Replaced when somebody else signs in, so nothing of the last person stays.
let store = createPeople(ask), owner = "";
const changed = new Set<() => void>();
const subscribe = (listen: () => void) => {
  changed.add(listen);
  return () => { changed.delete(listen); };
};
export const usePeople = () => useSyncExternalStore(subscribe, () => store.get(), () => null);

const invitePage = ({ kind, id, code }: MemberInvite) => kind === "jam" ? jamPath(code!) : kind === "blend" ? blendJoinPath(code!) : `/app/collection/${encodeURIComponent(id)}`;
/** A Jam or Blend shows what it is before anyone joins; a playlist is simply opened. */
async function accept(invite: MemberInvite) {
  if (invite.kind === "playlist") await store.answer(invite, true);
  navigate(invitePage(invite));
}

/** Keeps the other members up to date while Mint is on screen, and says when a new invite comes in. */
export function PeopleHost({ userId }: { userId: string }) {
  const { showToast } = useToast();
  useEffect(() => {
    if (owner !== userId) { store = createPeople(ask); owner = userId; }
    const mine = store, stop = mine.subscribe(() => { for (const listen of changed) listen(); });
    for (const listen of changed) listen();
    let active = true;
    const load = () => {
      if (document.visibilityState === "hidden") return;
      void mine.load().then((fresh) => {
        if (active) for (const invite of fresh) showToast(`${invite.from.name} ${inviteText(invite)}`, "neutral", { label: "Join", onAction: () => accept(invite) });
      });
    };
    load();
    const timer = window.setInterval(load, PEOPLE_EVERY_MS);
    document.addEventListener("visibilitychange", load);
    const reload = (event: Event) => { if (!onlyLike(event)) load(); };
    window.addEventListener("mint:music-changed", reload);
    return () => {
      active = false; stop();
      window.clearInterval(timer);
      document.removeEventListener("visibilitychange", load);
      window.removeEventListener("mint:music-changed", reload);
    };
  }, [userId, showToast]);
  return null;
}

export const avatarSizes = { sm: "size-6 text-[0.65rem]", row: "size-8 text-sm", md: "size-10 text-sm", lg: "size-14 text-lg", face: "size-20 text-2xl", page: "size-40 text-6xl sm:size-48" } as const;
export type AvatarSize = keyof typeof avatarSizes;

/** A member's face everywhere in Mint. Their name is always beside it, so it stays silent for screen readers. */
export function Avatar({ userId, name, size = "md", ring = "ring-elevated" }: Person & { size?: AvatarSize; ring?: string }) {
  const photo = photoPath(usePeople(), userId);
  return <span aria-hidden title={name} className={`inline-grid shrink-0 place-items-center overflow-hidden rounded-full font-bold text-white ring-2 ${ring} ${avatarSizes[size]}`}
    style={{ background: `hsl(${avatarHue(userId)} 42% 34%)` }}>
    {photo ? <img key={photo} src={pictureUrl(photo)} alt="" className="size-full object-cover" onError={(event) => { event.currentTarget.hidden = true; }} /> : initialOf(name)}
  </span>;
}

export const useMyPhoto = () => photoPath(usePeople(), owner);

/** Invites waiting for an answer, on Home. */
export function Invites() {
  const invites = usePeople()?.invites ?? [];
  const { showToast } = useToast();
  const [busy, setBusy] = useState<string | null>(null);
  if (!invites.length) return null;
  const run = async (invite: MemberInvite, work: Promise<void>) => {
    setBusy(invite.id);
    try { await work; }
    catch (failure) { showToast(failure instanceof Error ? failure.message : "Couldn’t reach Mint. Try again.", "error"); }
    finally { setBusy(null); }
  };
  return <ul aria-label="Invites" className="mb-5 grid gap-2">
    {invites.map((invite) => <li key={invite.id} className="flex flex-wrap items-center gap-3 rounded-2xl bg-mint/10 p-3">
      <Avatar {...invite.from} ring="ring-transparent" />
      <p className="min-w-40 flex-1 text-sm"><strong>{invite.from.name}</strong> {inviteText(invite)}</p>
      <div className="flex gap-2">
        <Button type="button" size="sm" disabled={!!busy} onClick={() => void run(invite, accept(invite))}>Join</Button>
        <Button type="button" size="sm" variant="quiet" disabled={!!busy} onClick={() => void run(invite, store.answer(invite, false))}>Decline</Button>
      </div>
    </li>)}
  </ul>;
}

/** What others on this Mint let you hear along with, on Home. */
export function ListeningNow({ only }: { /** On this member's own page. */ only?: string } = {}) {
  const listening = (usePeople()?.listening ?? []).filter(({ userId }) => !only || userId === only);
  const player = usePlayer(), account = useAccountPlayback();
  const { showToast } = useToast();
  const person = useSyncExternalStore(playAlong.subscribe, () => playAlong.person, () => null);
  if (!listening.length) return null;
  const press = async ({ userId, name, jamCode }: Listening) => {
    if (person === userId) return stopListeningWith();
    if (jamCode) return navigate(jamPath(jamCode));
    if (jamBridge.active()) return showToast("Leave your Jam first.", "error");
    try { if (!await store.stillPlaying(userId)) return showToast(`${name} isn’t playing right now.`); }
    catch { return showToast("Couldn’t reach Mint. Try again.", "error"); }
    // The music moves here from another device of yours.
    if (account && !account.here && account.state.playing) void account.control({ action: "pause" });
    playAlong.join(userId);
  };
  return <section aria-labelledby="listening-now" className="mb-6">
    <h2 id="listening-now" className="mb-3 text-xl font-extrabold">Listening now</h2>
    <ul className="grid gap-x-6 gap-y-3 sm:grid-cols-2">
      {listening.map((item) => <li key={item.userId} className="flex min-w-0 items-center gap-4">
        <span className="relative shrink-0">
          <img src={pictureUrl(item.track.artworkUrl)} alt="" className="size-14 rounded-lg bg-elevated object-cover" />
          <span className="absolute -bottom-1.5 -right-1.5"><Avatar {...item} size="sm" ring="ring-bg" /></span>
        </span>
        <div className="min-w-0 flex-1">
          <p className="truncate text-sm text-muted">{only ? item.name : <Link href={memberPath(item.userId)} className="rounded hover:underline focus-visible:outline-2 focus-visible:outline-mint">{item.name}</Link>}{item.jamCode && " · in a Jam"}</p>
          <p className="truncate font-semibold">{item.track.title}</p>
          <p className="truncate text-sm text-muted">{item.track.explicit && <ExplicitMark />}{item.track.artist}</p>
        </div>
        <Button type="button" size="sm" variant={person === item.userId ? "secondary" : "primary"} disabled={!player?.ready}
          aria-label={person === item.userId ? `Stop listening with ${item.name}` : `Listen with ${item.name}`} onClick={() => void press(item)}>
          {person === item.userId ? "Stop" : "Join"}
        </Button>
      </li>)}
    </ul>
  </section>;
}

async function savePhoto(file: File) {
  const response = await fetch("/api/profile/photo", { method: "PUT", body: file, credentials: "same-origin", signal: AbortSignal.timeout(60_000) })
    .catch(() => { throw new Error("Couldn’t reach Mint. Try again."); });
  if (!response.ok) throw new Error((await response.json().catch(() => null) as { error?: string } | null)?.error ?? "Couldn’t save the photo. Try again.");
  await store.load();
}

/** Your photo and name, and whether others may see what you play. */
export function Profile({ id, name, email, badge }: { id: string; name: string; email: string; badge: ReactNode }) {
  const people = usePeople(), me = people?.me;
  const [draft, setDraft] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const picker = useRef<HTMLInputElement>(null);
  const run = async (work: () => Promise<unknown>) => {
    setBusy(true); setError("");
    try { await work(); }
    catch (failure) { setError(failure instanceof Error ? failure.message : "Couldn’t reach Mint. Try again."); }
    finally { setBusy(false); }
  };
  const rename = () => run(async () => {
    await store.saveProfile({ name: draft!.trim() });
    setDraft(null);
    // The session carries the name shown around the app.
    window.dispatchEvent(new Event("mint:session-expired"));
  });
  return <>
    <div className="flex flex-wrap items-center gap-4 p-4 sm:p-5">
      <Avatar userId={id} name={name.trim() || email} size="lg" ring="ring-transparent" />
      <div className="min-w-0 flex-1">
        <p className="truncate text-lg font-bold">{me?.name ?? name}</p>
        <p className="truncate text-sm text-muted">{email}</p>
      </div>
      {badge}
      {/* A server from before profiles has no `me`. */}
      {me && <div className="flex w-full flex-wrap gap-2">
        {draft === null ? <>
          {me.shareArtists !== undefined && <Link href={memberPath(id)} className="inline-flex min-h-9 items-center rounded-full bg-mint px-4 text-sm font-bold text-mint-ink hover:bg-mint-strong focus-visible:outline-2 focus-visible:outline-mint">View profile</Link>}
          <input ref={picker} type="file" hidden accept="image/jpeg,image/png,image/webp" aria-label="Photo" onChange={(event) => {
            const file = event.target.files?.[0];
            event.target.value = "";
            if (file) void run(() => savePhoto(file));
          }} />
          <Button type="button" size="sm" variant="secondary" disabled={busy} onClick={() => picker.current?.click()}>Change photo</Button>
          {photoPath(people, id) && <Button type="button" size="sm" variant="quiet" disabled={busy} onClick={() => void run(store.removePhoto)}>Remove photo</Button>}
          <Button type="button" size="sm" variant="secondary" disabled={busy} onClick={() => setDraft(me.name)}>Edit name</Button>
        </> : <form className="flex w-full max-w-md flex-wrap gap-2" onSubmit={(event) => { event.preventDefault(); if (draft.trim()) void rename(); }}>
          <input autoFocus aria-label="Your name" autoComplete="name" value={draft} maxLength={80} onChange={(event) => setDraft(event.target.value)}
            className="ui-field min-h-11 min-w-40 flex-1 rounded-control bg-elevated px-4" />
          <Button type="submit" size="sm" disabled={busy || !draft.trim()}>Save</Button>
          <Button type="button" size="sm" variant="quiet" disabled={busy} onClick={() => setDraft(null)}>Cancel</Button>
        </form>}
      </div>}
      {error && <p role="alert" className="w-full text-sm text-danger">{error}</p>}
    </div>
    {me && <div className="flex items-center gap-4 border-t border-line/50 px-4 py-3 sm:px-5">
      <p className="flex-1 text-sm font-semibold">{SHARE_LISTENING.title}
        <span className="block text-xs font-normal text-muted">{SHARE_LISTENING.detail}</span></p>
      <Switch label={SHARE_LISTENING.title} checked={me.shareListening} disabled={busy} onCheckedChange={(shareListening) => void run(() => store.saveProfile({ shareListening }))} />
    </div>}
    {me?.shareArtists !== undefined && <div className="flex items-center gap-4 border-t border-line/50 px-4 py-3 sm:px-5">
      <p className="flex-1 text-sm font-semibold">{SHARE_ARTISTS.title}
        <span className="block text-xs font-normal text-muted">{SHARE_ARTISTS.detail}</span></p>
      <Switch label={SHARE_ARTISTS.title} checked={me.shareArtists} disabled={busy} onCheckedChange={(shareArtists) => void run(() => store.saveProfile({ shareArtists }))} />
    </div>}
  </>;
}

/** Finds members by name (or exact email). `done` says what stands in place of the button for someone already asked. */
export function PersonSearch({ busy, done, pick }: { busy: string | null; done: (person: Person) => string | null; pick: (person: Person) => void }) {
  const [query, setQuery] = useState("");
  const [results, setResults] = useState<{ query: string; people?: Person[]; error?: string } | null>(null);
  const listId = useId();
  const trimmed = query.trim();
  useEffect(() => {
    if (trimmed.length < 2) return;
    let active = true;
    const timer = window.setTimeout(() => {
      void musicRequest<{ users: { id: string; name: string }[] }>(`users/search?${new URLSearchParams({ q: trimmed })}`)
        .then(({ users }) => { if (active) setResults({ query: trimmed, people: users.map(({ id, name }) => ({ userId: id, name })) }); })
        .catch((failure: unknown) => { if (active) setResults({ query: trimmed, error: failure instanceof Error ? failure.message : "Couldn’t search. Try again." }); });
    }, 250);
    return () => { active = false; window.clearTimeout(timer); };
  }, [trimmed]);
  const shown = results?.query === trimmed ? results : null;
  return <div className="grid gap-3">
    <label className="relative block">
      <span className="sr-only">Search people by name or email</span>
      <Search className="pointer-events-none absolute left-3 top-1/2 size-4 -translate-y-1/2 text-muted" aria-hidden />
      <input type="search" value={query} onChange={(event) => setQuery(event.target.value)} maxLength={100}
        placeholder="Search by name or email" aria-controls={listId} autoComplete="off"
        className="ui-field min-h-11 w-full rounded-control bg-elevated pl-9 pr-4" />
    </label>
    <div id={listId} aria-live="polite" className="empty:hidden">
      {trimmed.length === 1 && <p className="text-sm text-muted">Keep typing to search.</p>}
      {trimmed.length >= 2 && !shown && <p role="status" className="text-sm text-muted">Searching…</p>}
      {trimmed.length >= 2 && shown?.error && <p role="alert" className="text-sm text-warn">{shown.error}</p>}
      {trimmed.length >= 2 && shown?.people && !shown.people.length && <p className="text-sm text-muted">No Mint members match “{trimmed}”.</p>}
      {trimmed.length >= 2 && !!shown?.people?.length && <ul aria-label="Search results" className="grid gap-1">
        {shown.people.map((person) => {
          const already = done(person);
          return <li key={person.userId} className="flex min-h-11 items-center gap-3 rounded-md px-2 hover:bg-hover">
            <Avatar {...person} size="row" />
            <span className="min-w-0 flex-1 truncate font-semibold">{person.name}</span>
            <Button type="button" variant="secondary" size="sm" disabled={!!already || !!busy} aria-label={already ? `${person.name}: ${already}` : `Invite ${person.name}`}
              onClick={() => pick(person)}>
              {already ?? (busy === person.userId ? "Inviting…" : <><UserPlus className="size-4" aria-hidden />Invite</>)}
            </Button>
          </li>;
        })}
      </ul>}
    </div>
  </div>;
}

/** Asks members into a Jam or Blend; they see it on Home. */
export function InviteByName({ kind, id, inside }: { kind: "jam" | "blend"; id: string; inside: readonly Person[] }) {
  const { showToast } = useToast();
  const [busy, setBusy] = useState<string | null>(null);
  const [asked, setAsked] = useState<readonly string[]>([]);
  const pick = async ({ userId, name }: Person) => {
    setBusy(userId);
    try { await store.invite(kind, id, userId); setAsked((now) => [...now, userId]); showToast(`Invited ${name}`, "success"); }
    catch (failure) { showToast(failure instanceof Error ? failure.message : "Couldn’t send the invite. Try again.", "error"); }
    finally { setBusy(null); }
  };
  return <section aria-label="Invite by name" className="mt-5">
    <h3 className="mb-2 font-semibold">Invite someone on this Mint</h3>
    <PersonSearch busy={busy} pick={(person) => void pick(person)}
      done={({ userId }) => inside.some((person) => person.userId === userId) ? "Already in" : asked.includes(userId) ? "Invited" : null} />
  </section>;
}
