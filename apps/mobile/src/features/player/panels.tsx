import { HERE } from "../../desktop/bridge";
import React, { useContext, useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { ActivityIndicator, Platform, Pressable, ScrollView, StyleSheet, View } from "react-native";
import { Switch } from "../../ui/switch";
import { Text } from "../../ui/text";
import MaskedView from "@react-native-masked-view/masked-view";
import { LinearGradient } from "expo-linear-gradient";
import { ArrowDown, Languages, Share, Undo2, X } from "../../ui/icons";
import { Art, ArtistLine } from "../../ui/primitives";
import { Button } from "../../ui/primitives";
import { colors, styles as themed, tint } from "../../ui/theme";
import { Transport } from "../../ui/player";
import { creditsPath, songCredits, type SongCredit } from "@mint/client/search";
import { plural } from "@mint/client/library";
import { queueTitle, saveAsPlaylist } from "@mint/client/playlists";
import { useCast } from "../devices/cast";
import { JamContext } from "../social/jam";
import type { Client, Route, ScreenProps, Track } from "../../types";
import { DragHandle, ReorderList } from "../../ui/reorder";
import { Swipe } from "../../ui/swipe";
import { songKeys } from "../../../../../packages/client/src/reorder.ts";
import { isRunningInExpoGo } from "expo";
import { webSound } from "../../desktop/sound";
import { AudioModule } from "expo-audio";
import Slider from "@react-native-community/slider";
import { latin } from "../../../../../packages/client/src/latin.ts";
import { lyricLines, lyricsUnder, sungLine, sungWord, translatedLines, translationPath, underLine, underState, type LyricLine } from "../../../../../packages/client/src/lyrics.ts";
import { useReduceMotion } from "../../hooks/useReduceMotion";
import { SING_VOICE } from "../../../../../packages/client/src/playback.ts";
import { LyricCardSheet } from "./LyricCard";
import { useSheet } from "../../ui/sheets";
import type { NativePlayer } from "./engine";
import { openActions } from "@mint/client/features";
import { useStage } from "../apps/stage";
import { useFeatures } from "../plugins/load";
import { usePlayerSheet } from "../../ui/playerSheet";
import { SingWait } from "./SingWait";
import { useVoice } from "../plugins/load";
import { FEATURE_GLYPHS } from "../plugins/icons";

/** Keeps the whole queue, played songs included, as a new playlist. */
function SaveQueue({ tracks, name, client, notify }: { tracks: Track[]; name?: string; client: Client; notify(message: string): void }) {
  const [state, setState] = useState<"" | "saving" | "saved">("");
  useEffect(() => {
    if (state !== "saved") return;
    const timer = setTimeout(() => setState(""), 4000);
    return () => clearTimeout(timer);
  }, [state]);
  async function save() {
    setState("saving");
    try {
      const { title } = await saveAsPlaylist((path, method, body) => client.request(`/api/music/${path}`, method, body), queueTitle(name), tracks.map(track => track.id));
      setState("saved");
      notify(`Saved as ${title}`);
    } catch (error) {
      setState("");
      notify(error instanceof Error ? error.message : "The queue couldn’t be saved.");
    }
  }
  return <Pressable accessibilityRole="button" accessibilityState={{ busy: state === "saving" }} disabled={!!state} onPress={() => void save()} style={q.clear}>
    <Text style={[q.clearText, state === "saved" && { color: colors.mint }]}>{state === "saving" ? "Saving…" : state === "saved" ? "Saved" : "Save as playlist"}</Text>
  </Pressable>;
}

/** After a stray tap, or a Jam: the queue from before, where it was. A Jam or another device keeps its own queue. */
export function LastQueue({ p, client }: { p: NativePlayer; client: Client }) {
  const jam = useContext(JamContext)?.jam;
  if (!p.earlier || p.device || jam) return null;
  return <Pressable accessibilityRole="button" accessibilityLabel={`Back to your last queue, ${p.earlier.title}`} onPress={p.goBack}
    style={({ pressed }) => [q.row, { minHeight: ROW, marginBottom: 12 }, pressed && { opacity: 0.7 }]}>
    <Art uri={client.url(p.earlier.thumb)} size={40} />
    <View style={s.flex}>
      <Text style={q.title}>Back to your last queue</Text>
      <Text numberOfLines={1} style={q.artist}>{p.earlier.title}</Text>
    </View>
    <Undo2 size={18} color={colors.muted} />
  </Pressable>;
}

const ROW = 56;

/** Upcoming songs: the current one, then "Next in queue" to drag into order or swipe away. */
export function Queue({ p, client, notify, saved }: { p: NativePlayer; client: Client; notify: ScreenProps["notify"]; /** Offline: the only songs that can play. */ saved?: Set<string> }) {
  const stage = useStage(), openings = openActions(useFeatures(), "queue"), sheet = usePlayerSheet();
  const jam = useContext(JamContext)?.jam;
  const track = p.current, first = p.index + 1;
  const upcoming = useMemo(() => p.queue.slice(first), [p.queue, first]);
  const keys = useMemo(() => songKeys(upcoming.map(item => item.id)), [upcoming]);
  const latest = useRef(p);
  latest.current = p;
  function clear() {
    if (!p.clearUpcoming) {
      for (let i = p.queue.length - 1; i > p.index; i--) p.remove(i);
      return;
    }
    p.clearUpcoming();
    if (p.restore) notify("Queue cleared", () => latest.current.restore?.(upcoming));
  }
  const left = p.queueLeft ?? upcoming.length;
  const header = <View>
    {track && <View style={{ marginBottom: 24 }}>
      <View style={[q.row, { justifyContent: "space-between", marginBottom: 4, minHeight: 44 }]}>
        <Text numberOfLines={1} style={[q.label, { marginBottom: 0, flexShrink: 1 }, !!p.device && { color: colors.mint }]}>{p.device ? `${p.playing ? "Playing" : "Paused"} on ${p.device.name}` : "Now playing"}</Text>
        {p.queue.length > 1 && !saved && !p.device && <SaveQueue tracks={p.queue} name={jam?.name || undefined} client={client} notify={notify} />}
      </View>
      <View style={q.row}>
        <Art uri={client.url(track.thumb)} size={48} />
        <View style={s.flex}>
          <Text numberOfLines={1} style={[q.title, { color: colors.mint }]}>{track.title}</Text>
          <ArtistLine explicit={track.explicit} style={q.artist}>{track.artist}</ArtistLine>
        </View>
      </View>
    </View>}
    {/* A Jam or another device keeps its own queue. */}
    {!p.device && !jam && <View style={[q.row, { marginBottom: 12 }]}>
      <View style={s.flex}>
        <Text style={q.title}>Autoplay</Text>
        <Text style={q.artist}>Similar songs keep playing</Text>
      </View>
      <Switch accessibilityLabel="Autoplay" value={p.autoplay} onValueChange={autoplay => p.configure({ autoplay })}
        trackColor={{ true: colors.mint, false: tint(0.2) }} thumbColor={colors.strong} />
    </View>}
    <LastQueue p={p} client={client} />
    <View style={[q.row, { justifyContent: "space-between", marginBottom: 12 }]}>
      <Text style={q.heading}>Next in queue{p.queueStatus ? null : <Text style={q.count}> · {plural(left, "song")}</Text>}</Text>
      <View style={{ flexDirection: "row" }}>
      {upcoming.length > 1 && p.mix && !saved && stage.able && openings.map(({ feature, action }) => <Pressable key={`${feature.id}:${action.id}`} accessibilityRole="button" style={q.clear}
        onPress={() => { sheet.close(); stage.tap(feature.id, { action: action.id, page: action.opens!, about: { kind: "queue", title: "Queue", songs: p.queue.slice(p.index, p.index + 500).map(track => track.id) } }); }}><Text style={q.clearText}>{action.name}</Text></Pressable>)}
      {upcoming.length > 0 && p.clearUpcoming !== null && <Pressable accessibilityRole="button" onPress={clear} style={q.clear}><Text style={q.clearText}>Clear upcoming</Text></Pressable>}
      </View>
    </View>
    {p.queueStatus && <Text style={[q.artist, { paddingVertical: 24, fontSize: 14 }]}>
      {p.queueStatus === "failed" ? `Can’t reach the queue on ${p.device?.name}. Trying again…` : "Loading the queue…"}</Text>}
  </View>;
  return <ReorderList data={upcoming} keys={keys} row={ROW} onMove={(from, to) => p.move(first + from, first + to)} style={s.flex} contentContainerStyle={q.list}
    header={header} empty={p.queueStatus ? null : <Text style={[q.artist, { paddingVertical: 24, fontSize: 14 }]}>
      {track ? "Your queue is empty. Add songs to play next." : "Play a song or album to start your queue."}</Text>}
    render={(item, offset) => {
      const i = first + offset, mine = p.mayEdit?.(i) !== false;
      const row = <View style={q.item}>
        <Pressable accessibilityRole="button" accessibilityLabel={`Play ${item.title}`} onPress={() => p.select(i)} style={[q.row, s.flex, saved && !saved.has(item.id) && { opacity: 0.4 }]}>
          <Art uri={client.url(item.thumb)} size={40} />
          <View style={s.flex}>
            <Text numberOfLines={1} style={q.title}>{item.title}</Text>
            <ArtistLine explicit={item.explicit} style={q.artist}>{item.artist}</ArtistLine>
          </View>
        </Pressable>
        {mine && <>
          <Transport icon={X} label={`Remove ${item.title} from queue`} onPress={() => p.remove(i)} size={16} />
          {upcoming.length > 1 && <DragHandle index={offset} label={`Move ${item.title}`} />}
        </>}
      </View>;
      return mine ? <Swipe left color={colors.danger} icon={<X size={20} color={colors.ink} />} onSwipe={() => latest.current.remove(i)}>{row}</Swipe> : row;
    }} />;
}

export const q = themed(() => ({
  label: { color: colors.muted, fontSize: 14, fontWeight: "600", marginBottom: 12 },
  heading: { color: colors.text, fontSize: 14, fontWeight: "700", flexShrink: 1 },
  count: { color: colors.muted, fontWeight: "400" },
  row: { flexDirection: "row", alignItems: "center", gap: 12 },
  list: { paddingHorizontal: 20, paddingBottom: 16 },
  item: { flexDirection: "row", alignItems: "center", height: ROW },
  title: { color: colors.text, fontSize: 14, fontWeight: "600" },
  artist: { color: colors.muted, fontSize: 12, marginTop: 2 },
  clear: { minHeight: 44, paddingHorizontal: 12, justifyContent: "center", borderRadius: 22 },
  clearText: { color: colors.muted, fontSize: 12 },
}));

export type Lyrics = {
  lyrics: { plainLyrics?: string; syncedLyrics?: string; instrumental?: boolean; source?: string } | null;
  offsetMs: number; source?: string; copyright?: string; warnings?: string[]; translate?: boolean;
};

/** Words light up as they are sung. The player reports its position twice a second, so this counts on between reports. */
function SungWords({ line, end, time, p }: { line: LyricLine; end: number; time: number; p: NativePlayer }) {
  const [now, setNow] = useState(time);
  const running = p.playing && !p.loading;
  useEffect(() => {
    setNow(time);
    if (!running) return;
    const started = Date.now();
    const timer = setInterval(() => setNow(time + Math.min(1000, Date.now() - started) * p.speed), 60);
    return () => clearInterval(timer);
  }, [time, running, p.speed]);
  const { index } = sungWord(line.words!, end, now);
  return <>{line.words!.map((word, i) => <Text key={i} style={i > index && s.unsung}>{word.text}</Text>)}</>;
}

/**
 * The line being sung, and the time as far as it is known. Players report their time only a few times a second,
 * so this moves on to a line that starts before the next report right when it starts.
 */
function useSungLine(lines: LyricLine[], time: number, running: boolean, speed: number) {
  const { index, next } = useMemo(() => sungLine(lines, time), [lines, time]);
  const [early, setEarly] = useState<{ time: number; next: number }>();
  useEffect(() => {
    if (!running || next === undefined || next - time > 600 * speed) return;
    const timer = setTimeout(() => setEarly({ time, next }), (next - time) / speed);
    return () => clearTimeout(timer);
  }, [next, time, running, speed]);
  return early?.time === time && early.next === next ? { index: sungLine(lines, early.next).index, time: early.next } : { index, time };
}

/** Sing: big lyrics with the singer turned down by as much as the slider says. */
function SingBar({ p, canSing, note, children }: { p: NativePlayer; canSing: boolean; note?: React.ReactNode; children?: React.ReactNode }) {
  const offer = useVoice(), on = canSing && p.sing !== undefined;
  const Icon = FEATURE_GLYPHS[offer?.icon ?? "singer"];
  const supported = webSound || !isRunningInExpoGo() && "setMintVoice" in (AudioModule?.AudioPlayer?.prototype ?? {});
  const { screenOn } = p, awake = on && (p.playing || p.singCopy === "waiting");
  useEffect(() => {
    if (!awake) return;
    screenOn(true);
    return () => screenOn(false);
  }, [awake, screenOn]);
  if (!canSing && !children) return null;
  return <View style={s.sing}><View style={s.tools}>
    {canSing && offer && <Pressable accessibilityRole="button" accessibilityLabel={offer.name} accessibilityState={{ selected: on }} onPress={() => p.singAt(on ? undefined : SING_VOICE)}
      style={({ pressed }) => [s.singButton, on && s.singOn, pressed && { transform: [{ scale: 0.96 }] }]}>
      <Icon size={18} color={on ? colors.onStrong : colors.strong} strokeWidth={2.4} />
      <Text style={[s.singText, on && { color: colors.onStrong }]}>{offer.name}</Text>
    </Pressable>}
    <View style={s.flex} />
    {children}
  </View>
    {note}
    {on && (supported ? <View>
      <VoiceSlider p={p} />
      <Text style={s.singNote}>{p.singCopy === "ready" ? "Only the singer gets quieter." : p.singCopy === "waiting" ? "Getting this song ready to sing." : p.singCopy === "working" ? "Separating the singer. It gets clearer in a moment." : "Turns the singer down. Some songs keep a little voice."}</Text>
    </View> : <Text style={s.singNote}>This {HERE} can’t turn the singer down yet.</Text>)}
  </View>;
}

/** Moves the voice live. The thumb keeps its own value while dragged, so redraws never pull it back. */
function VoiceSlider({ p }: { p: NativePlayer }) {
  const [start] = useState(p.sing), [shown, show] = useState(p.sing ?? 100);
  return <>
    <View style={s.row}><Text style={s.voice}>Voice</Text><Text style={s.voice}>{Math.round(shown)}%</Text></View>
    <Slider accessibilityLabel="Voice" style={s.voiceSlider} value={start} maximumValue={100} step={1}
      minimumTrackTintColor={colors.strong} maximumTrackTintColor={tint(0.25)} thumbTintColor={colors.strong} onValueChange={value => { show(value); p.singAt(value); }} />
  </>;
}

/**
 * Lyrics across the whole player, as Spotify and Apple Music: the current line rides a third of the way
 * down, lines fade out into the artwork at the top and bottom edges, and the credit comes after the last line.
 */
function Lines({ data, timed, lines, below, active, time, big, p, hold, children }: { children?: React.ReactNode; data: Lyrics; timed: boolean; lines: LyricLine[]; /** Words under each line. */ below: (string | undefined)[]; active: number; time: number; big: boolean; p: NativePlayer; hold(line: string): void }) {
  const { lyrics } = data;
  const scroll = useRef<ScrollView>(null);
  const positions = useRef<number[]>([]);
  const [follow, setFollow] = useState(true);
  const [height, setHeight] = useState(0);
  const still = useReduceMotion();
  useEffect(() => {
    if (follow && active >= 0 && height) scroll.current?.scrollTo({ y: Math.max(0, (positions.current[active] ?? 0) - height * 0.3), animated: !still });
  }, [active, follow, height]);
  const credit = [data.source ?? lyrics?.source, data.copyright].filter(Boolean).join(" · ");
  const empty = lyrics?.instrumental ? "Instrumental" : data.warnings?.[0] || "No lyrics found.";
  return <View style={s.flex} onLayout={event => setHeight(event.nativeEvent.layout.height)}>
    <FadeEdges>
      <ScrollView ref={scroll} style={s.flex} showsVerticalScrollIndicator={false} onScrollBeginDrag={() => setFollow(false)}
        {...Platform.OS === "web" && { onWheel: () => setFollow(false) } as object}
        contentContainerStyle={{ paddingHorizontal: 24, paddingTop: Math.max(48, height * 0.14), paddingBottom: Math.max(96, height * 0.45) }}>
        {timed ? lines.map((line, i) => <Pressable key={i} accessibilityRole="button" onLongPress={line.text ? () => hold(line.text) : undefined} onPress={() => { p.seek(Math.max(0, line.time + (data.offsetMs || 0)) / 1000); setFollow(true); }}
          onLayout={event => {
            const y = positions.current[i] = event.nativeEvent.layout.y;
            // Switching Sing or the words below resizes every line, so the current one has to be found again.
            if (i === active && follow && height) scroll.current?.scrollTo({ y: Math.max(0, y - height * 0.3), animated: false });
          }}>
          <Text style={[s.lyric, big && s.big, i < active && s.past, active === i && s.active]}>
            {i === active && line.words?.length ? <SungWords line={line} end={lines[i + 1]?.time ?? Infinity} time={time} p={p} /> : line.text || "♪"}</Text>
          {below[i] && <Text style={[s.below, i < active && s.past, active === i && s.active]}>{below[i]}</Text>}
        </Pressable>) : lines.length ? lines.map(({ text }, i) => <Pressable key={i} disabled={!text} onLongPress={() => hold(text)}>
          <Text style={[s.plain, big && s.big]}>{text}</Text>
          {below[i] && <Text style={[s.below, s.belowPlain]}>{below[i]}</Text>}
        </Pressable>) : <Text style={[s.plain, big && s.big]}>{empty}</Text>}
        {!!credit && <Text style={s.credit}>{credit}</Text>}
        {children}
      </ScrollView>
    </FadeEdges>
    {!follow && timed && <Pressable accessibilityRole="button" onPress={() => setFollow(true)}
      style={({ pressed }) => [s.follow, pressed && { opacity: 0.8 }]}>
      <ArrowDown size={16} color={colors.onStrong} strokeWidth={2.4} /><Text style={s.followText}>Back to the song</Text>
    </Pressable>}
  </View>;
}

const edge = ["transparent", "#000", "#000", "transparent"] as const;
const edgeStops = [0, 0.12, 0.84, 1] as const;

/** Content dissolves into whatever is behind it at the top and bottom edges. */
export function FadeEdges({ children }: { children: React.ReactNode }) {
  if (Platform.OS === "web") {
    const mask = `linear-gradient(to bottom, transparent 0%, #000 12%, #000 84%, transparent 100%)`;
    return <View style={[s.flex, { maskImage: mask, WebkitMaskImage: mask } as object]}>{children}</View>;
  }
  return <MaskedView style={s.flex} maskElement={<LinearGradient colors={edge} locations={edgeStops} style={s.flex} />}>
    {children}
  </MaskedView>;
}

/** Translation or Latin letters below the lines, and whether this song can have them. */
function useUnder(client: Client, id: string, canTranslate: boolean, lines: LyricLine[]) {
  const wanted = useSyncExternalStore(lyricsUnder.subscribe, lyricsUnder.get);
  const canLatin = useMemo(() => lines.some(line => latin(line.text)), [lines]);
  const [loaded, setLoaded] = useState<{ id?: string; words?: Map<string, string> }>({});
  const [attempt, setAttempt] = useState(0);
  const done = loaded.id === id, words = done ? loaded.words : undefined;
  const { choice, failed, note } = underState(wanted, canTranslate, canLatin, done, words);
  const translating = choice === "translation";
  useEffect(() => {
    if (!translating) return;
    let live = true;
    void client.request(translationPath(id, Intl.DateTimeFormat().resolvedOptions().locale)).then(translatedLines)
      .then(words => { if (live) setLoaded({ id, words }); }, () => { if (live) setLoaded({ id }); });
    return () => { live = false; setLoaded({}); };
  }, [client, id, translating, attempt]);
  return { canLatin, choice, note,
    below: useMemo(() => lines.map(({ text }) => underLine(choice, text, words)), [lines, choice, words]),
    retry: failed ? () => { setLoaded({}); setAttempt(attempt + 1); } : undefined };
}

/** Who made the song, below its lyrics; nothing when nobody is known. A name searches for more from them. */
function SongCredits({ client, id, go }: { client: Client; id: string; go(route: Route): void }) {
  const [credits, setCredits] = useState<SongCredit[]>([]);
  useEffect(() => {
    let live = true;
    void client.request(creditsPath(id)).then(body => { if (live) setCredits(songCredits(body)); }, () => {});
    return () => { live = false; };
  }, [client, id]);
  if (!credits.length) return null;
  return <View accessibilityLabel="Credits" style={{ marginTop: 32, gap: 12 }}>
    <Text accessibilityRole="header" style={q.heading}>Credits</Text>
    {credits.map(({ role, names }) => <View key={role}>
      <Text style={s.role}>{role}</Text>
      <View style={s.names}>{names.map((name, i) => <Pressable key={name} accessibilityRole="button" accessibilityHint="Searches for this name" hitSlop={6} onPress={() => go({ kind: "search", id: name, title: "Search" })}>
        <Text style={s.name}>{name}{i < names.length - 1 ? "," : ""}</Text></Pressable>)}</View>
    </View>)}
  </View>;
}

const noLines: LyricLine[] = [];

/** Lyrics for the song that is on, with Sing and the line's own actions below. */
export function LyricsView({ client, p, go }: { client: Client; p: NativePlayer; go(route: Route): void }) {
  const track = p.current!, { id } = track;
  const [loaded, setLoaded] = useState<{ id: string; data?: Lyrics }>();
  const [attempt, retry] = useState(0);
  const sheet = useSheet();
  useEffect(() => {
    let live = true;
    void client.request<Lyrics>(`/api/player/lyrics/${encodeURIComponent(id)}`)
      .then(data => { if (live) setLoaded({ id, data }); }, () => { if (live) setLoaded({ id }); });
    return () => { live = false; };
  }, [id, client, attempt]);
  const now = loaded?.id === id ? loaded : undefined, data = now?.data;
  const { timed, lines } = useMemo(() => lyricLines(data?.lyrics), [data]);
  const { index: active, time } = useSungLine(timed ? lines : noLines, Math.round(p.position * 1000) - (data?.offsetMs || 0), p.playing && !p.loading, p.speed);
  // A song playing on another device or a speaker has no voice to lower here.
  const speaker = useCast().speaker, canSing = useVoice() !== null && !p.device && !speaker;
  const canTranslate = data?.translate === true;
  const { canLatin, choice, note, below, retry: translateAgain } = useUnder(client, id, canTranslate, lines);
  const share = (line: string) => sheet(close => <LyricCardSheet client={client} track={track} line={line} close={close} />);
  // The line being sung, or the first one when there is no time to go by.
  const line = lines.slice(0, active + 1).findLast(line => line.text)?.text ?? lines.find(line => line.text)?.text;
  return <View style={s.flex}>
    {canSing && p.singCopy === "waiting" ? <SingWait go={p.toggle} /> : data ? <Lines key={id} data={data} timed={timed} lines={lines} below={below} active={active} time={time} big={canSing && p.sing !== undefined} p={p} hold={share}><SongCredits client={client} id={id} go={go} /></Lines>
      : <View style={s.empty}>{now ? <><Text style={s.muted}>The lyrics couldn’t load.</Text><Button label="Try again" onPress={() => { setLoaded(undefined); retry(attempt + 1); }} /></> : <ActivityIndicator color={colors.mint} />}</View>}
    <SingBar p={p} canSing={canSing} note={note && <View style={s.note}><Text accessibilityLiveRegion="polite" style={s.singNote}>{note}</Text>
      {translateAgain && <Pressable accessibilityRole="button" hitSlop={14} onPress={translateAgain}><Text style={s.again}>Try again</Text></Pressable>}</View>}>
      {canLatin && <Pressable accessibilityRole="button" accessibilityLabel="Latin letters" accessibilityState={{ selected: choice === "latin" }} onPress={() => lyricsUnder.toggle("latin")}
        style={({ pressed }) => [s.tool, choice === "latin" && s.toolOn, pressed && { transform: [{ scale: 0.94 }] }]}><Text style={[s.abc, choice === "latin" && { color: colors.onStrong }]}>Abc</Text></Pressable>}
      {canTranslate && <Pressable accessibilityRole="button" accessibilityLabel="Translate" accessibilityState={{ selected: choice === "translation" }} onPress={() => lyricsUnder.toggle("translation")}
        style={({ pressed }) => [s.tool, choice === "translation" && s.toolOn, pressed && { transform: [{ scale: 0.94 }] }]}><Languages size={18} color={choice === "translation" ? colors.onStrong : colors.strong} strokeWidth={2.2} /></Pressable>}
      {line && <Pressable accessibilityRole="button" accessibilityLabel="Share this lyric" onPress={() => share(line)}
      style={({ pressed }) => [s.tool, pressed && { transform: [{ scale: 0.94 }] }]}><Share size={18} color={colors.strong} strokeWidth={2.2} /></Pressable>}</SingBar>
  </View>;
}

export type PlayerSection = "queue" | "host" | "lyrics" | "feature";

export const s = themed(() => ({
  flex: { flex: 1, minWidth: 0 },
  empty: { flex: 1, alignItems: "center", justifyContent: "center", padding: 24, gap: 12 },
  row: { flexDirection: "row", alignItems: "center", justifyContent: "space-between" },
  muted: { color: colors.muted, fontSize: 13 },
  active: { color: colors.strong },
  lyric: { color: tint(0.5), fontSize: 28, lineHeight: 35, fontWeight: "800", letterSpacing: -0.4, paddingVertical: 8 },
  big: { fontSize: 38, lineHeight: 45, letterSpacing: -0.8, paddingVertical: 12 },
  unsung: { color: tint(0.45) },
  sing: { gap: 8, paddingHorizontal: 20, paddingTop: 8, minHeight: 56 },
  tools: { flexDirection: "row", alignItems: "center", gap: 8 },
  tool: { width: 44, height: 44, borderRadius: 22, alignItems: "center", justifyContent: "center", backgroundColor: tint(0.15) },
  toolOn: { backgroundColor: colors.strong },
  abc: { color: colors.strong, fontSize: 14, fontWeight: "800" },
  note: { flexDirection: "row", justifyContent: "flex-end", gap: 6 },
  again: { color: colors.strong, fontSize: 12, fontWeight: "700" },
  below: { color: tint(0.5), fontSize: 18, lineHeight: 24, fontWeight: "600", marginTop: -4, paddingBottom: 8 },
  belowPlain: { color: tint(0.65), marginTop: 0 },
  singButton: { flexDirection: "row", alignItems: "center", gap: 8, height: 44, paddingHorizontal: 18, borderRadius: 22, backgroundColor: tint(0.15) },
  singOn: { backgroundColor: colors.mint },
  singText: { color: colors.strong, fontSize: 15, fontWeight: "800" },
  singNote: { color: tint(0.65), fontSize: 12 },
  voice: { color: colors.strong, fontSize: 13, fontWeight: "700", fontVariant: ["tabular-nums"] },
  voiceSlider: { height: 32, marginHorizontal: -6 },
  past: { color: tint(0.32) },
  plain: { color: colors.strong, fontSize: 22, lineHeight: 32, fontWeight: "700" },
  credit: { color: tint(0.55), fontSize: 13, marginTop: 40 },
  role: { color: tint(0.65), fontSize: 14 },
  names: { flexDirection: "row", flexWrap: "wrap", columnGap: 6 },
  name: { color: colors.strong, fontSize: 16, lineHeight: 26, fontWeight: "600" },
  follow: { position: "absolute", alignSelf: "center", bottom: 16, flexDirection: "row", alignItems: "center", gap: 6,
    height: 36, paddingHorizontal: 16, borderRadius: 18, backgroundColor: colors.strong,
    shadowColor: "#000", shadowOpacity: 0.3, shadowRadius: 12, shadowOffset: { width: 0, height: 4 }, elevation: 6 },
  followText: { color: colors.onStrong, fontSize: 14, fontWeight: "700" },
}));
