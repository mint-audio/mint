// Versions: each plugin that has a song or an album, what its copies have proven to be, and picking one. Opened from any song or album menu.
import { useCallback, useEffect, useState } from "react";
import { HardDrive, Loader2 } from "lucide-react";
import { mySources, type MySources } from "@mint/client/choosing";
import {
  albumAsked, albumHas, albumNote, albumPace, albumPlays, albumVersions, albumVersionsPath, ALBUM_VERSIONS_LINE, ALBUM_VERSIONS_PATH, ASKING_ALBUM, forAlbum, keepAsking, keepAskingAlbum, levelWord, NOBODY_PICKS, OWN_FILE, OWN_FILE_LINE, lostPick, pickOf, SAVING_LINE,
  songPace, songVersions, songVersionsPath, VERSIONS, VERSIONS_LINE, versionDetail, versionNote, versionRows, watch, type AlbumRef, type AlbumVersions, type Level, type SongVersions, type Version,
} from "@mint/client/versions";
import { Dialog } from "@/components/ui/interactive";
import { useToast } from "@/components/ui/toast";
import { mintRequest } from "./assistant";
import { says } from "./song-sources";
import { focus, primary } from "./stations-admin/shared";

/** A song by its id, or one that is saved to Mint first; an album for a whole album. */
export type VersionsTarget = { title: string; song: string | (() => Promise<string>); /** The album it is on, for "Use … for the whole album". */ album?: AlbumRef | null }
  | { title: string; album: AlbumRef; song?: undefined };
const event = "mint:versions";
export const openVersions = (target: VersionsTarget) => window.dispatchEvent(new CustomEvent<VersionsTarget>(event, { detail: target }));

let sources: { at: number; mine: Promise<MySources | null> } | null = null;
/** The member's sources, asked at most once a minute: every song menu wants them. */
const mineNow = () => {
  if (!sources || Date.now() - sources.at > 60_000) sources = { at: Date.now(), mine: mintRequest("/api/sources").then(mySources, () => null) };
  return sources.mine;
};
/** Whether menus offer Versions: only where songs may have another than the one that plays. */
export function useVersionsOffered(wanted = true) {
  const [able, setAble] = useState(false);
  useEffect(() => {
    let active = true;
    if (wanted) void mineNow().then((mine) => { if (active) setAble(!!mine?.versions); });
    return () => { active = false; };
  }, [wanted]);
  return wanted && able;
}

const pillTone: Record<Level, string> = {
  studio: "bg-action text-action-ink", lossless: "bg-action text-action-ink", high: "bg-fg/10 text-fg", standard: "bg-hover text-muted", unknown: "",
};
export const LevelPill = ({ level }: { level: Level }) => {
  const word = levelWord(level);
  return word && <span className={`inline-flex shrink-0 items-center rounded-full px-2 py-0.5 text-[10px] font-extrabold uppercase tracking-wider ${pillTone[level]}`}>{word}</span>;
};
const Tile = ({ name }: { name: string }) =>
  <span aria-hidden className="grid size-11 shrink-0 place-items-center rounded-xl bg-hover text-base font-extrabold uppercase text-fg">{[...name.trim()][0] ?? "?"}</span>;
const outlined = `inline-flex min-h-11 items-center justify-center rounded-full px-5 text-sm font-bold text-fg ring-1 ring-line hover:bg-hover disabled:opacity-50 ${focus}`;
const useButton = (best: boolean) => best ? primary : outlined;

const rowLook = (playing: boolean, distrusted: boolean) =>
  `flex items-center gap-3 rounded-2xl p-3 ${playing ? "bg-surface ring-2 ring-action" : distrusted ? "border border-dashed border-line opacity-75" : "bg-surface"}`;
const Playing = () => <span className="shrink-0 text-sm font-bold text-action">Playing</span>;
const Note = ({ text, working, quiet }: { text: string | null; working: boolean; quiet: boolean }) =>
  text && <p className={`mt-0.5 flex items-center gap-1.5 text-xs ${quiet ? "text-muted" : "font-semibold text-fg"}`}>
    {working && <Loader2 className="size-3.5 shrink-0 animate-spin" aria-hidden />}{text}</p>;

function Row({ version, busy, onUse }: { version: Version; busy: boolean; onUse: (version: Version) => void }) {
  const { name, level, state, canUse, best } = version, note = versionNote(version), detail = versionDetail(version);
  const playing = state === "playing", distrusted = state === "distrusted", working = state === "asking" || state === "getting" || state === "waiting";
  return <li className={rowLook(playing, distrusted)}>
    {!distrusted && <Tile name={name} />}
    <div className="min-w-0 flex-1">
      <p className="flex flex-wrap items-center gap-x-2 gap-y-1"><span className="truncate font-semibold">{name}</span>{state !== "asking" && !distrusted && <LevelPill level={level} />}</p>
      {detail && <p className="mt-0.5 text-xs tabular-nums text-muted">{detail}</p>}
      <Note text={note} working={working} quiet={distrusted || state === "available" && !canUse} />
    </div>
    {playing ? <Playing />
      : state === "available" && canUse && <button type="button" className={useButton(best)} disabled={busy} aria-label={`Use ${name}’s version`} onClick={() => onUse(version)}>Use</button>}
  </li>;
}

/** The song's sheet, as drawn. */
export function SongVersionsView({ versions, busy, onUse, onAlbum }: {
  versions: SongVersions | null; busy: boolean; onUse: (version: Version) => void; /** Given on an album's song. */ onAlbum?: (version: Version) => void;
}) {
  if (versions?.own) return <div className="space-y-3"><p className="text-sm text-muted">{OWN_FILE_LINE}</p>
    <div className="flex items-center gap-3 rounded-2xl bg-surface p-3 ring-2 ring-action"><span aria-hidden className="grid size-11 place-items-center rounded-xl bg-hover"><HardDrive className="size-5" /></span>
      <p className="flex-1 font-semibold">{OWN_FILE}</p><span className="text-sm font-bold text-action">Playing</span></div></div>;
  if (versions?.saving) return <p role="status" className="flex items-center gap-2 text-sm text-muted"><Loader2 className="size-4 shrink-0 animate-spin" aria-hidden />{SAVING_LINE}</p>;
  const rows = versions ? versionRows(versions) : [], line = versions && lostPick(versions), whole = onAlbum && forAlbum(rows, versions?.pick);
  return <div className="space-y-3">
    <p className="text-sm text-muted">{VERSIONS_LINE}</p>
    {line && <p role="status" className="rounded-xl bg-hover/60 px-3 py-2 text-sm font-semibold">{line}</p>}
    {!versions ? <div aria-label="Loading" className="h-40 animate-pulse rounded-2xl bg-surface" />
      : <ul aria-label={VERSIONS} aria-busy={!versions.askingDone} aria-live="polite" className="space-y-2">{rows.map((version) => <Row key={version.source} version={version} busy={busy} onUse={onUse} />)}</ul>}
    {versions?.askingDone && !rows.length && <p className="text-sm text-muted">No plugin has this song.</p>}
    <div className="space-y-3 border-t border-line/60 pt-3">
      {whole && <button type="button" className={`${outlined} w-full`} disabled={busy} onClick={() => onAlbum(whole)}>Use {whole.name} for the whole album</button>}
      <p className="text-center text-xs text-muted">{NOBODY_PICKS}</p></div>
  </div>;
}

/** The album's sheet, as drawn. */
export function AlbumVersionsView({ versions, busy, onUse }: { versions: AlbumVersions | null; busy: boolean; onUse: (version: AlbumVersions["versions"][number]) => void }) {
  return <div className="space-y-3">
    <p className="text-sm text-muted">{ALBUM_VERSIONS_LINE}</p>
    {!versions ? <div aria-label="Loading" className="h-40 animate-pulse rounded-2xl bg-surface" />
      : !versions.versions.length ? versions.askingDone && <p className="text-sm text-muted">{versions.songs ? "No plugin has these songs." : "None of these songs are in Mint yet."}</p>
      : <ul aria-label={VERSIONS} className="space-y-2">{versions.versions.map((version) => <li key={version.source} className={rowLook(albumPlays(version), version.distrusted)}>
        {!version.distrusted && <Tile name={version.name} />}
        <div className="min-w-0 flex-1"><p className="flex flex-wrap items-center gap-x-2 gap-y-1"><span className="truncate font-semibold">{version.name}</span><LevelPill level={version.level} /></p>
          {!version.distrusted && <p className="mt-0.5 text-xs tabular-nums text-muted">{albumHas(version)}</p>}<Note text={albumNote(version)} working={version.getting > 0} quiet={version.distrusted} /></div>
        {albumPlays(version) ? <Playing /> : version.canUse && <button type="button" className={useButton(version.best)} disabled={busy} aria-label={`Use ${version.name} for the whole album`} onClick={() => onUse(version)}>Use</button>}
      </li>)}</ul>}
    {versions && !versions.askingDone && <p role="status" className="flex items-center gap-1.5 text-xs font-semibold"><Loader2 className="size-3.5 animate-spin" aria-hidden />{ASKING_ALBUM}</p>}
    <p className="border-t border-line/60 pt-3 text-center text-xs text-muted">{NOBODY_PICKS}</p>
  </div>;
}

function SongVersions({ target, close }: { target: Extract<VersionsTarget, { song: string | (() => Promise<string>) }>; close: () => void }) {
  const { showToast } = useToast();
  // Saved once, also when the host draws the sheet again.
  const [given] = useState(() => target.song), [id, setId] = useState(typeof given === "string" ? given : "");
  const [versions, setVersions] = useState<SongVersions | null>(null), [busy, setBusy] = useState(false), [round, setRound] = useState(0);
  const fail = useCallback((failure: unknown) => { showToast(says(failure), "error"); close(); }, [showToast, close]);
  useEffect(() => { if (typeof given !== "string") void given().then(setId, fail); }, [given, fail]);
  useEffect(() => id ? watch({ load: () => mintRequest(songVersionsPath(id)), read: songVersions, again: keepAsking, every: songPace, show: setVersions, failed: fail }) : undefined, [id, round, fail]);
  const use = async (version: Version) => {
    setBusy(true);
    try {
      const pick = pickOf(await mintRequest(songVersionsPath(id), "POST", { source: version.source }));
      if (pick) setVersions((shown) => shown && { ...shown, pick });
      setRound((next) => next + 1);
    } catch (failure) { showToast(says(failure), "error"); } finally { setBusy(false); }
  };
  const album = target.album;
  const whole = album ? async ({ source, name }: Version) => {
    setBusy(true);
    try { showToast(albumAsked(await mintRequest(ALBUM_VERSIONS_PATH, "POST", { ...album, source }), name), "success"); close(); }
    catch (failure) { showToast(says(failure), "error"); } finally { setBusy(false); }
  } : undefined;
  return <SongVersionsView versions={versions} busy={busy} onUse={(version) => void use(version)} onAlbum={whole && ((version) => void whole(version))} />;
}

function AlbumVersionsSheet({ album, close }: { album: AlbumRef; close: () => void }) {
  const { showToast } = useToast();
  const [versions, setVersions] = useState<AlbumVersions | null>(null), [busy, setBusy] = useState(false);
  useEffect(() => watch({ load: () => mintRequest(albumVersionsPath(album)), read: albumVersions, again: keepAskingAlbum, every: albumPace, show: setVersions,
    failed: (failure) => { showToast(says(failure), "error"); close(); } }), [album, showToast, close]);
  const use = async ({ source, name }: AlbumVersions["versions"][number]) => {
    setBusy(true);
    try { showToast(albumAsked(await mintRequest(ALBUM_VERSIONS_PATH, "POST", { ...album, source }), name), "success"); close(); }
    catch (failure) { showToast(says(failure), "error"); } finally { setBusy(false); }
  };
  return <AlbumVersionsView versions={versions} busy={busy} onUse={(version) => void use(version)} />;
}

/** Mounted once, beside the player. */
export function VersionsHost() {
  const [target, setTarget] = useState<VersionsTarget | null>(null), [open, setOpen] = useState(false);
  useEffect(() => {
    const opened = (shown: Event) => { setTarget((shown as CustomEvent<VersionsTarget>).detail); setOpen(true); };
    window.addEventListener(event, opened);
    return () => window.removeEventListener(event, opened);
  }, []);
  const close = useCallback(() => setOpen(false), []);
  if (!target) return null;
  return <Dialog open={open} onOpenChange={setOpen} title={VERSIONS} className="w-[min(calc(100%-2rem),32rem)]">
    <p className="-mt-1 mb-3 truncate text-sm font-semibold">{target.title}</p>
    {open && (target.song !== undefined ? <SongVersions key={typeof target.song === "string" ? target.song : target.title} target={target} close={close} />
      : <AlbumVersionsSheet key={target.album.id} album={target.album} close={close} />)}
  </Dialog>;
}
