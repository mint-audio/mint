// Versions: each plugin that has a song or an album, what its copies have proven to be, and picking one. As on the web.
import React, { useCallback, useEffect, useRef, useState } from "react";
import { ActivityIndicator, Pressable, View } from "react-native";
import { mySources } from "@mint/client/choosing";
import {
  albumAsked, albumHas, albumNote, albumPace, albumPlays, albumVersions, albumVersionsPath, ALBUM_VERSIONS_LINE, ALBUM_VERSIONS_PATH, ASKING_ALBUM, forAlbum, keepAsking, keepAskingAlbum, levelWord, NOBODY_PICKS, OWN_FILE, OWN_FILE_LINE, lostPick, pickOf,
  refusedLine, SAVING_LINE, songPace, songVersions, songVersionsPath, VERSIONS, VERSIONS_LINE, versionDetail, versionNote, versionRows, watch,
  type AlbumRef, type AlbumVersion, type AlbumVersions, type Level, type SongVersions, type Version,
} from "@mint/client/versions";
import type { Client, ScreenProps } from "../types";
import { usePage } from "../hooks/useRequest";
import { HttpError } from "../services/transport";
import { HardDrive } from "./icons";
import { Sheet } from "./sheets";
import { Text } from "./text";
import { colors, styles as themed, tint } from "./theme";

/** Whether menus offer Versions: only where songs may have another than the one that plays. */
export const useVersionsOffered = (client: Client, offline: boolean) =>
  !!mySources(usePage<unknown>(client, offline ? "" : "/api/sources").data)?.versions && !offline;

const says = (error: unknown) => error instanceof HttpError && /^Mint returned \d+\.$/.test(error.message) ? refusedLine(error.status)
  : error instanceof Error ? error.message : "That didn’t work. Try again.";

/** Says what went wrong and closes the sheet. Always the same function: what is handed in changes with every redraw, which
 * comes twice a second while music plays, and must not begin the asking again. */
function useFail(notify: (text: string) => void, close: () => void) {
  const latest = useRef({ notify, close });
  latest.current = { notify, close };
  return useCallback((error: unknown) => { latest.current.notify(says(error)); latest.current.close(); }, []);
}

function Pill({ level }: { level: Level }) {
  const word = levelWord(level);
  if (!word) return null;
  const strong = level === "studio" || level === "lossless";
  return <Text style={[v.pill, strong ? { backgroundColor: colors.mint, color: colors.ink } : level === "high" ? { backgroundColor: tint(0.16) } : { backgroundColor: tint(0.08), color: colors.muted }]}>
    {word.toUpperCase()}</Text>;
}

const Tile = ({ name }: { name: string }) => <View style={v.tile}><Text style={v.letter}>{([...name.trim()][0] ?? "?").toUpperCase()}</Text></View>;

function Use({ label, spoken, best, busy, onPress }: { label: string; spoken: string; best: boolean; busy: boolean; onPress(): void }) {
  return <Pressable accessibilityRole="button" accessibilityLabel={spoken} accessibilityState={{ disabled: busy }} disabled={busy} onPress={onPress} hitSlop={4}
    style={({ pressed }) => [v.use, best ? { backgroundColor: colors.mint } : v.outlined, pressed && { opacity: 0.65 }, busy && { opacity: 0.45 }]}>
    <Text style={[v.useText, best && { color: colors.ink }]}>{label}</Text>
  </Pressable>;
}

const Note = ({ text, working, quiet }: { text: string | null; working: boolean; quiet: boolean }) =>
  text ? <View style={v.head}>{working && <ActivityIndicator size="small" color={colors.mint} />}
    <Text accessibilityLiveRegion="polite" style={[v.note, quiet && { color: colors.muted, fontWeight: "500" }]}>{text}</Text></View> : null;

function Row({ version, busy, onUse }: { version: Version; busy: boolean; onUse(version: Version): void }) {
  const { name, level, state, canUse, best } = version, note = versionNote(version), detail = versionDetail(version);
  const playing = state === "playing", distrusted = state === "distrusted", working = state === "asking" || state === "getting" || state === "waiting";
  return <View accessible={!(state === "available" && canUse)} style={[v.row, playing && v.playing, distrusted && v.distrusted]}>
    {!distrusted && <Tile name={name} />}
    <View style={{ flex: 1, minWidth: 0, gap: 3 }}>
      <View style={v.head}><Text numberOfLines={1} style={v.name}>{name}</Text>{state !== "asking" && !distrusted && <Pill level={level} />}</View>
      {!!detail && <Text style={v.detail}>{detail}</Text>}
      <Note text={note} working={working} quiet={distrusted || state === "available" && !canUse} />
    </View>
    {playing ? <Text style={v.playingText}>Playing</Text>
      : state === "available" && canUse && <Use label="Use" spoken={`Use ${name}’s version`} best={best} busy={busy} onPress={() => onUse(version)} />}
  </View>;
}

/** The song's sheet, as drawn. */
export function SongVersionsView({ versions, busy, onUse, onAlbum }: {
  versions: SongVersions | null; busy: boolean; onUse(version: Version): void; /** Given on an album's song. */ onAlbum?(version: Version): void;
}) {
  if (versions?.own) return <View style={v.body}>
    <Text style={v.lead}>{OWN_FILE_LINE}</Text>
    <View style={[v.row, v.playing]}><View style={v.tile}><HardDrive size={20} color={colors.strong} /></View>
      <Text style={[v.name, { flex: 1 }]}>{OWN_FILE}</Text><Text style={v.playingText}>Playing</Text></View>
  </View>;
  if (versions?.saving) return <View style={[v.body, v.saving]}>
    <ActivityIndicator color={colors.mint} /><Text accessibilityLiveRegion="polite" style={v.lead}>{SAVING_LINE}</Text>
  </View>;
  const rows = versions ? versionRows(versions) : [], line = versions && lostPick(versions), whole = onAlbum && forAlbum(rows, versions?.pick);
  return <View style={v.body}>
    <Text style={v.lead}>{VERSIONS_LINE}</Text>
    {!!line && <Text accessibilityLiveRegion="polite" style={v.status}>{line}</Text>}
    {!versions ? <ActivityIndicator accessibilityLabel="Loading" color={colors.mint} style={{ paddingVertical: 32 }} />
      : rows.map(version => <Row key={version.source} version={version} busy={busy} onUse={onUse} />)}
    {!!versions?.askingDone && !rows.length && <Text style={v.lead}>No plugin has this song.</Text>}
    <View style={v.rule} />
    {!!whole && <Use label={`Use ${whole.name} for the whole album`} spoken={`Use ${whole.name} for the whole album`} best={false} busy={busy} onPress={() => onAlbum(whole)} />}
    <Text style={v.foot}>{NOBODY_PICKS}</Text>
  </View>;
}

/** The album's sheet, as drawn. */
export function AlbumVersionsView({ versions, busy, onUse }: { versions: AlbumVersions | null; busy: boolean; onUse(version: AlbumVersion): void }) {
  return <View style={v.body}>
    <Text style={v.lead}>{ALBUM_VERSIONS_LINE}</Text>
    {!versions ? <ActivityIndicator accessibilityLabel="Loading" color={colors.mint} style={{ paddingVertical: 32 }} />
      : !versions.versions.length ? versions.askingDone && <Text style={v.lead}>{versions.songs ? "No plugin has these songs." : "None of these songs are in Mint yet."}</Text>
      : versions.versions.map(version => <View key={version.source} style={[v.row, albumPlays(version) && v.playing, version.distrusted && v.distrusted]}>
        {!version.distrusted && <Tile name={version.name} />}
        <View style={{ flex: 1, minWidth: 0, gap: 3 }}>
          <View style={v.head}><Text numberOfLines={1} style={v.name}>{version.name}</Text><Pill level={version.level} /></View>
          {!version.distrusted && <Text style={v.detail}>{albumHas(version)}</Text>}
          <Note text={albumNote(version)} working={version.getting > 0} quiet={version.distrusted} />
        </View>
        {albumPlays(version) ? <Text style={v.playingText}>Playing</Text> : version.canUse && <Use label="Use" spoken={`Use ${version.name} for the whole album`} best={version.best} busy={busy} onPress={() => onUse(version)} />}
      </View>)}
    {!!versions && !versions.askingDone && <View style={v.head}><ActivityIndicator size="small" color={colors.mint} /><Text style={v.note}>{ASKING_ALBUM}</Text></View>}
    <View style={v.rule} />
    <Text style={v.foot}>{NOBODY_PICKS}</Text>
  </View>;
}

/** Opened from a song's menu. A song not in Mint yet is saved first. */
export function SongVersionsSheet({ screen: { client, notify }, song, album, close }: {
  screen: ScreenProps; song: string | (() => Promise<string>); /** The album it is on. */ album?: AlbumRef | null; close(): void;
}) {
  // Saved once, also when the menu draws the sheet again.
  const [given] = useState(() => song), [id, setId] = useState(typeof song === "string" ? song : "");
  const [versions, setVersions] = useState<SongVersions | null>(null), [busy, setBusy] = useState(false), [round, setRound] = useState(0);
  const fail = useFail(notify, close);
  useEffect(() => { if (typeof given !== "string") given().then(setId, fail); }, [given, fail]);
  useEffect(() => id ? watch({ load: () => client.request(songVersionsPath(id)), read: songVersions, again: keepAsking, every: songPace, show: setVersions, failed: fail }) : undefined, [client, id, round, fail]);
  const use = async (version: Version) => {
    setBusy(true);
    try {
      const pick = pickOf(await client.request(songVersionsPath(id), "POST", { source: version.source }));
      if (pick) setVersions(shown => shown && { ...shown, pick });
      setRound(next => next + 1);
    } catch (error) { notify(says(error)); } finally { setBusy(false); }
  };
  const whole = album ? async ({ source, name }: Version) => {
    setBusy(true);
    try { notify(albumAsked(await client.request(ALBUM_VERSIONS_PATH, "POST", { ...album, source }), name)); close(); }
    catch (error) { notify(says(error)); setBusy(false); }
  } : undefined;
  return <Sheet close={close} title={VERSIONS}>
    <SongVersionsView versions={versions} busy={busy} onUse={version => void use(version)} onAlbum={whole && (version => void whole(version))} />
  </Sheet>;
}

/** Opened from an album's menu. */
export function AlbumVersionsSheet({ screen: { client, notify }, album, close }: { screen: ScreenProps; album: AlbumRef; close(): void }) {
  const [versions, setVersions] = useState<AlbumVersions | null>(null), [busy, setBusy] = useState(false);
  const fail = useFail(notify, close);
  const path = albumVersionsPath(album);
  useEffect(() => watch({ load: () => client.request(path), read: albumVersions, again: keepAskingAlbum, every: albumPace, show: setVersions, failed: fail }), [client, path, fail]);
  const use = async ({ source, name }: AlbumVersion) => {
    setBusy(true);
    try { notify(albumAsked(await client.request(ALBUM_VERSIONS_PATH, "POST", { ...album, source }), name)); close(); }
    catch (error) { notify(says(error)); setBusy(false); }
  };
  return <Sheet close={close} title={VERSIONS}>
    <AlbumVersionsView versions={versions} busy={busy} onUse={version => void use(version)} />
  </Sheet>;
}

const v = themed(() => ({
  body: { paddingHorizontal: 16, gap: 10, paddingBottom: 8 },
  saving: { paddingVertical: 24 },
  lead: { color: colors.muted, fontSize: 14, lineHeight: 20, textAlign: "center", paddingHorizontal: 8, marginBottom: 4 },
  status: { color: colors.strong, fontSize: 14, fontWeight: "700", lineHeight: 20, backgroundColor: tint(0.08), borderRadius: 12, overflow: "hidden", paddingHorizontal: 12, paddingVertical: 8 },
  row: { flexDirection: "row", alignItems: "center", gap: 12, padding: 12, borderRadius: 18, backgroundColor: colors.raised, borderWidth: 2, borderColor: "transparent" },
  playing: { borderColor: colors.mint },
  distrusted: { opacity: 0.75, borderStyle: "dashed", borderWidth: 1.5, borderColor: tint(0.4), backgroundColor: "transparent" },
  tile: { width: 44, height: 44, borderRadius: 12, alignItems: "center", justifyContent: "center", backgroundColor: tint(0.1) },
  letter: { color: colors.strong, fontSize: 18, fontWeight: "800" },
  head: { flexDirection: "row", alignItems: "center", flexWrap: "wrap", gap: 8 },
  name: { color: colors.strong, fontSize: 16, fontWeight: "700", flexShrink: 1 },
  pill: { color: colors.strong, fontSize: 10, fontWeight: "800", letterSpacing: 0.6, borderRadius: 10, overflow: "hidden", paddingHorizontal: 7, paddingVertical: 2 },
  detail: { color: colors.muted, fontSize: 13, lineHeight: 18, fontVariant: ["tabular-nums"] },
  note: { color: colors.strong, fontSize: 13, fontWeight: "600", lineHeight: 18, flexShrink: 1 },
  playingText: { color: colors.mint, fontSize: 14, fontWeight: "800" },
  use: { minHeight: 44, minWidth: 64, borderRadius: 22, paddingHorizontal: 18, alignItems: "center", justifyContent: "center" },
  outlined: { borderWidth: 1.5, borderColor: tint(0.35) },
  useText: { color: colors.strong, fontSize: 15, fontWeight: "800", textAlign: "center" },
  rule: { height: 1, backgroundColor: tint(0.12), marginTop: 4 },
  foot: { color: colors.muted, fontSize: 13, lineHeight: 18, textAlign: "center", marginTop: 4 },
}));
