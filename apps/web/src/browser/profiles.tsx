// A member's own page as on Spotify: their photo and name, who they follow, the playlists they show and what they listen to most.
import { coverUrls, plural } from "@mint/client/library";
import { memberPath } from "@mint/client/links";
import { artistPlayerId } from "@mint/client/playback";
import {
  aroundApi, aroundEmpty, aroundTitle, canShow, emptyProfile, findPeopleApi, followApi, followersText, followingText, playlistsText, profileApi, readPeople, readProfile,
  SHOW_PLAYLISTS, type Around, type Member, type Profile, type ShownPlaylist,
} from "@mint/client/profiles";
import { Check, Link2, ListPlus, UserRound } from "lucide-react";
import { useEffect, useRef, useState, type ReactNode } from "react";
import { usePlayer } from "@/components/app/player";
import { ArtistCard, Card } from "@/components/app/shelf";
import { artistPath } from "@mint/client/links";
import { Dialog, Switch } from "@/components/ui/interactive";
import { Button, Skeleton } from "@/components/ui/primitives";
import { useToast } from "@/components/ui/toast";
import { musicRequest, type CollectionList } from "@/lib/music-client";
import { albumGrid, BackButton, LoadError, Section } from "./catalog-pages";
import Link from "./link";
import { ask, Avatar, ListeningNow } from "./people";
import { errorMessage, playlistHref } from "./playlist-actions";
import { useCopy } from "./use-copy";

const changed = "mint:people-changed";
const link = "rounded font-semibold hover:underline focus-visible:outline-2 focus-visible:outline-mint";

/** What a path answers, again after someone is followed or a playlist changes. What it showed stays meanwhile. */
function useAsked<T>(path: string, read: (body: unknown) => T | null) {
  const [state, setState] = useState<{ path: string; value?: T; error?: string }>(), [attempt, setAttempt] = useState(0), reader = useRef(read);
  useEffect(() => {
    if (!path) return;
    let active = true, turn = 0;
    const load = () => {
      const mine = ++turn;
      void ask(path).then((body) => reader.current(body) ?? Promise.reject(new Error("Update Mint to see this page.")))
        .then((value) => { if (active && mine === turn) setState({ path, value }); })
        .catch((failure: unknown) => { if (active && mine === turn) setState((old) => old?.path === path && old.value ? old : { path, error: errorMessage(failure) }); });
    };
    load();
    for (const event of [changed, "mint:music-changed"]) window.addEventListener(event, load);
    return () => { active = false; for (const event of [changed, "mint:music-changed"]) window.removeEventListener(event, load); };
  }, [path, attempt]);
  const mine = state?.path === path ? state : undefined;
  return { value: mine?.value, error: mine?.error, retry: () => { setState(undefined); setAttempt((value) => value + 1); } };
}

export function FollowPerson({ person, size = "md" }: { person: Pick<Member, "userId" | "name" | "following">; size?: "sm" | "md" }) {
  const { showToast } = useToast();
  const [wanted, setWanted] = useState<boolean | null>(null), [busy, setBusy] = useState(false);
  const on = wanted ?? person.following;
  const press = async () => {
    setBusy(true); setWanted(!on);
    try { await ask(followApi(person.userId), on ? "DELETE" : "PUT"); window.dispatchEvent(new Event(changed)); }
    catch (failure) { setWanted(on); showToast(errorMessage(failure), "error"); }
    finally { setBusy(false); }
  };
  return <Button type="button" size={size} variant={on ? "secondary" : "primary"} aria-pressed={on} disabled={busy} aria-label={`${on ? "Unfollow" : "Follow"} ${person.name}`} onClick={() => void press()}>
    {on && <Check className="size-4" aria-hidden />}{on ? "Following" : "Follow"}
  </Button>;
}

function PersonRow({ person }: { person: Member }) {
  return <li className="relative flex min-h-16 items-center gap-4 rounded-xl px-2 hover:bg-hover">
    <Avatar {...person} ring="ring-transparent" />
    <span className="min-w-0 flex-1">
      <Link href={memberPath(person.userId)} className="block truncate font-semibold focus-visible:outline-2 focus-visible:outline-mint"><span className="absolute inset-0" aria-hidden />{person.name}</Link>
      <span className="block truncate text-sm text-muted">{person.me ? "You" : followersText(person.followers)}</span>
    </span>
    {!person.me && <span className="relative"><FollowPerson person={person} size="sm" /></span>}
  </li>;
}

/** People whose name starts with what was typed. With `only` it is all that is shown, so it also says when nobody has that name. */
export function PeopleMatches({ typed, only }: { typed: string; only: boolean }) {
  const [settled, setSettled] = useState("");
  useEffect(() => { const timer = window.setTimeout(() => setSettled(typed), 300); return () => window.clearTimeout(timer); }, [typed]);
  const path = findPeopleApi(settled), { value, error, retry } = useAsked(path, readPeople);
  // Beside music it is an extra: without it, or on an older server, the rest still shows.
  if (!value?.people.length && !only) return null;
  return <section aria-label="People" className="mt-8">
    {!only && <h2 className="mb-2 text-xl font-bold">People</h2>}
    {error ? <LoadError message={error} onRetry={retry} /> : !value || settled !== typed ? only && <p role="status" className="text-sm text-muted">Searching…</p>
      : !value.people.length && <p className="text-sm text-muted">No one here has that name.</p>}
    {!!value?.people.length && <ul className="grid max-w-2xl gap-1">{value.people.slice(0, only ? undefined : 4).map((person) => <PersonRow key={person.userId} person={person} />)}</ul>}
  </section>;
}

function ShownCard({ playlist }: { playlist: ShownPlaylist }) {
  const player = usePlayer(), covers = coverUrls(playlist);
  return <Card href={playlistHref(playlist.id)} title={playlist.title} subtitle={playlist.description || plural(playlist.songs, "song")} imageUrl={covers[0] ?? null} artworkUrls={covers}
    disabled={!player?.ready || !playlist.songs} onPlay={() => void player?.command({ action: "collection", collection: { kind: "playlist", id: playlist.id }, shuffle: false })} />;
}

function Head({ profile, children }: { profile: Profile; children: ReactNode }) {
  const { userId, name, playlists, followers, follows } = profile;
  return <header className="mb-8 flex flex-col items-center gap-5 text-center sm:flex-row sm:items-end sm:gap-7 sm:text-left">
    <Avatar userId={userId} name={name} size="page" ring="ring-transparent shadow-floating" />
    <div className="min-w-0 max-w-full">
      <p className="text-sm font-semibold text-muted">Profile</p>
      <h1 className="break-words text-4xl font-extrabold tracking-tight sm:text-6xl">{name}</h1>
      <p className="mt-3 flex flex-wrap justify-center gap-x-2 text-sm text-muted sm:justify-start">
        {!!playlists.length && <><span>{playlistsText(playlists.length)}</span><span aria-hidden>·</span></>}
        <Link href={memberPath(userId, "followers")} className={link}>{followersText(followers)}</Link><span aria-hidden>·</span>
        <Link href={memberPath(userId, "following")} className={link}>{followingText(follows)}</Link>
      </p>
      <div className="mt-5 flex flex-wrap justify-center gap-2 sm:justify-start">{children}</div>
    </div>
  </header>;
}

export function ProfilePage({ id }: { id: string }) {
  const { value: profile, error, retry } = useAsked(profileApi(id), readProfile);
  const { copy } = useCopy(), [choosing, setChoosing] = useState(false);
  if (!profile) return error ? <><BackButton /><LoadError message={error} onRetry={retry} /></> : <div role="status" aria-label="Loading the profile" className="flex flex-col items-center gap-6 sm:flex-row">
    <Skeleton className="size-40 rounded-full" /><div className="grid gap-3"><Skeleton className="h-10 w-56 rounded" /><Skeleton className="h-4 w-40 rounded" /></div></div>;
  const { me, name, playlists, artists } = profile;
  const choose = <Button type="button" variant={playlists.length ? "secondary" : "primary"} onClick={() => setChoosing(true)}><ListPlus className="size-4" aria-hidden />Choose playlists</Button>;
  return <section className="mx-auto max-w-6xl" aria-label={`${name}’s profile`}>
    <Head profile={profile}>
      {me ? <>{!!playlists.length && choose}<Link href="/app/settings" className="inline-flex min-h-11 items-center gap-2 rounded-full bg-elevated px-5 text-sm font-semibold hover:bg-hover focus-visible:outline-2 focus-visible:outline-mint"><UserRound className="size-4" aria-hidden />Edit profile</Link></>
        : <FollowPerson key={String(profile.following)} person={profile} />}
      <Button type="button" variant="quiet" onClick={() => void copy(`${window.location.origin}${memberPath(id)}`)}><Link2 className="size-4" aria-hidden />Copy link</Button>
    </Head>
    {!me && <ListeningNow only={profile.userId} />}
    {playlists.length ? <Section title="Playlists"><ul className={albumGrid}>{playlists.map((playlist) => <ShownCard key={playlist.id} playlist={playlist} />)}</ul></Section>
      : <div className="rounded-2xl bg-elevated/60 p-6"><p className="text-muted">{emptyProfile(me, name)}</p>{me && <div className="mt-4">{choose}</div>}</div>}
    {!!artists.length && <Section title="Top artists this month"><ul className={albumGrid}>
      {artists.map((artist) => <ArtistCard key={artist.name} href={artistPath(artistPlayerId(artist.name))} title={artist.name} imageUrl={artist.artworkUrl} />)}</ul></Section>}
    {choosing && <ChoosePlaylists onClose={() => setChoosing(false)} />}
  </section>;
}

/** Your playlists, each with a switch. */
function ChoosePlaylists({ onClose }: { onClose: () => void }) {
  const [list, setList] = useState<CollectionList["collections"] | null>(null), [error, setError] = useState(""), [busy, setBusy] = useState("");
  useEffect(() => {
    let active = true;
    void musicRequest<CollectionList>("collections").then(({ collections }) => { if (active) setList(collections.filter(canShow)); })
      .catch((failure: unknown) => { if (active) setError(errorMessage(failure)); });
    return () => { active = false; };
  }, []);
  const set = async (id: string, shown: boolean) => {
    const mark = (onProfile: boolean) => setList((old) => old && old.map((one) => one.id === id ? { ...one, onProfile } : one));
    setBusy(id); setError(""); mark(shown);
    try { await musicRequest(`collections/${encodeURIComponent(id)}`, "PATCH", { action: "profile", shown }); }
    catch (failure) { mark(!shown); setError(errorMessage(failure)); }
    finally { setBusy(""); }
  };
  return <Dialog open onOpenChange={(open) => { if (!open) onClose(); }} title={SHOW_PLAYLISTS.title}>
    <p className="mb-4 text-sm text-muted">{SHOW_PLAYLISTS.detail}</p>
    {error && <p role="alert" className="mb-3 text-sm text-warn">{error}</p>}
    {!list ? !error && <p role="status" className="text-sm text-muted">Loading…</p> : !list.length ? <p className="text-sm text-muted">{SHOW_PLAYLISTS.none}</p>
      : <ul className="grid max-h-[55dvh] gap-1 overflow-y-auto">{list.map(({ id, title, onProfile }) => <li key={id} className="flex min-h-12 items-center gap-4 rounded-md px-2">
        <span className="min-w-0 flex-1 truncate font-semibold">{title}</span>
        <Switch label={`Show ${title} on your profile`} checked={!!onProfile} disabled={busy === id} onCheckedChange={(on) => void set(id, on)} />
      </li>)}</ul>}
  </Dialog>;
}

/** Who follows someone, or whom they follow. */
export function AroundPage({ id, around }: { id: string; around: Around }) {
  const { value, error, retry } = useAsked(aroundApi(id, around), readPeople), me = value?.name === undefined;
  return <section className="mx-auto max-w-3xl">
    <BackButton />
    <h1 className="mb-5 text-3xl font-extrabold tracking-tight">{aroundTitle(around, value?.name)}</h1>
    {error ? <LoadError message={error} onRetry={retry} /> : !value ? <p role="status" className="text-muted">Loading…</p>
      : value.people.length ? <ul className="grid gap-1">{value.people.map((person) => <PersonRow key={person.userId} person={person} />)}</ul>
      : <p className="text-muted">{aroundEmpty(around, me)}</p>}
  </section>;
}
