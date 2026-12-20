// Sound on this phone: what people actually change as one-tap tiles, then the equalizer.
// Everything technical lives under "Advanced". Names and choices come from @mint/client/sound, as on the web.
import React, { memo, useEffect, useRef, useState, type ReactNode } from "react";
import { PanResponder, Pressable, ScrollView, StyleSheet, View } from "react-native";
import { Switch } from "../../ui/switch";
import { Text } from "../../ui/text";
import Slider from "@react-native-community/slider";
import Svg, { Line, Path } from "react-native-svg";
import { isRunningInExpoGo } from "expo";
import { webSound } from "../../desktop/sound";
import { AudioModule } from "expo-audio";
import { AudioLines, ChevronDown, ChevronUp, Gauge, Headphones, Waves, type LucideIcon } from "../../ui/icons";
import { defaults, type NativePlayer, type Settings } from "./engine";
import { eqPresets as presets } from "../../../../../packages/client/src/playback.ts";
import { bandCurve, bandGain, BAND_RANGE, BANDS, bandX, bandY, FADE_MODES, NORMALIZE_MODES, SHUFFLE_MODES, SOUND, SPEEDS, VOLUME_LEVELS } from "@mint/client/sound";
import { useLivePlayer } from "../../navigation/live";
import { useQuiet } from "../../hooks/useQuiet";
import { Sheet } from "../../ui/sheets";
import { colors, styles as themed, tint } from "../../ui/theme";

type Tone = Settings["tone"];
const track = () => ({ trackColor: { true: colors.mint, false: tint(0.2) }, thumbColor: "#fff" });
const WATCHED: (keyof NativePlayer)[] = ["tone", "fadeMode", "crossfade", "albumSafe", "normalize", "normalizeMode", "targetLufs", "speed", "shuffleMode", "history", "output"];

function Tile({ icon: Icon, label, value, on, color, onPress }: {
  icon: LucideIcon; label: string; value: string; on: boolean; color: string; onPress(): void;
}) {
  return <Pressable accessibilityRole="button" accessibilityLabel={`${label}: ${value}`} accessibilityState={{ selected: on }} onPress={onPress}
    style={({ pressed }) => [styles.tile, on && { backgroundColor: color }, pressed && { transform: [{ scale: 0.97 }] }]}>
    <Icon size={22} color={on ? colors.onStrong : colors.strong} />
    <Text style={[styles.tileLabel, on && { color: colors.onStrong }]}>{label}</Text>
    <Text style={[styles.tileValue, on && { color: "rgba(0,0,0,0.7)" }]}>{value}</Text>
  </Pressable>;
}

function Choice<T extends string | number>({ label, value, options, onChange, disabled }: {
  label: string; value: T; options: readonly { id: T; label: string }[]; onChange(value: T): void; disabled?: boolean;
}) {
  return <View style={styles.choice}>
    <Text style={styles.switchLabel}>{label}</Text>
    <View accessibilityRole="radiogroup" accessibilityLabel={label} style={styles.options}>
      {options.map(option => {
        const on = option.id === value;
        return <Pressable key={option.id} accessibilityRole="radio" accessibilityLabel={`${label}: ${option.label}`} accessibilityState={{ checked: on, disabled }} disabled={disabled}
          onPress={() => onChange(option.id)} style={[styles.chip, styles.option, on && styles.chipOn, disabled && { opacity: 0.4 }]}>
          <Text numberOfLines={1} style={[styles.chipText, on && { color: colors.onStrong }]}>{option.label}</Text>
        </Pressable>;
      })}
    </View>
  </View>;
}

/** A slider whose number follows the finger. */
function Level({ label, unit, value, min, max, step, onDone }: {
  label: string; unit: string; value: number; min: number; max: number; step: number; onDone(value: number): void;
}) {
  const [draft, setDraft] = useState<number>();
  return <View>
    <Text style={styles.switchLabel}>{label} · {draft ?? value} {unit}</Text>
    <Slider accessibilityLabel={label} style={{ height: 36 }} minimumValue={min} maximumValue={max} step={step} value={value}
      minimumTrackTintColor={colors.mint} maximumTrackTintColor={tint(0.2)} thumbTintColor={colors.strong}
      onValueChange={setDraft} onSlidingComplete={now => { setDraft(undefined); onDone(now); }} />
  </View>;
}

const GRAPH = 170;

/** Ten bands to drag up and down. The sound follows the finger; the choice is saved when it lifts. */
function Equalizer({ bands, on, onChange }: { bands: number[]; on: boolean; onChange(bands: number[]): void }) {
  const [draft, setDraft] = useState<number[]>(), [held, setHeld] = useState<number>();
  const now = useRef({ bands, onChange, width: 1, band: 0, startY: 0, heard: 0, draft });
  now.current.bands = bands;
  now.current.onChange = onChange;
  useEffect(() => { setDraft(undefined); }, [bands]);
  const pan = useRef(PanResponder.create({
    // Only on a point: anywhere else the finger scrolls the sheet.
    onStartShouldSetPanResponder: event => {
      const { locationX, locationY } = event.nativeEvent;
      return Math.abs(bandY(now.current.bands[bandAt(locationX)]) / 100 * GRAPH - locationY) < 30;
    },
    onPanResponderTerminationRequest: () => false,
    onShouldBlockNativeResponder: () => true,
    onPanResponderGrant: event => {
      const at = now.current, { locationX, locationY } = event.nativeEvent;
      at.band = bandAt(locationX);
      at.startY = locationY;
      at.draft = at.bands;
      setHeld(at.band);
      move(locationY);
    },
    onPanResponderMove: (_, gesture) => move(now.current.startY + gesture.dy),
    onPanResponderRelease: done,
    onPanResponderTerminate: done,
  })).current;
  function bandAt(x: number) { return Math.max(0, Math.min(BANDS.length - 1, Math.round((x / now.current.width * 1000 - 50) / 100))); }
  function move(y: number) {
    const at = now.current, gain = bandGain(BAND_RANGE - y / GRAPH * BAND_RANGE * 2);
    if (at.draft?.[at.band] === gain) return;
    at.draft = (at.draft ?? at.bands).map((db, i) => i === at.band ? gain : db);
    setDraft(at.draft);
    if (Date.now() - at.heard > 120) { at.heard = Date.now(); at.onChange(at.draft); }
  }
  function done() {
    setHeld(undefined);
    if (now.current.draft && now.current.draft !== now.current.bands) now.current.onChange(now.current.draft);
  }
  const shown = held === undefined ? bands : draft ?? bands, line = bandCurve(shown);
  const text = (db: number) => `${db > 0 ? "+" : ""}${db} dB`;
  return <View style={[styles.graph, !on && { opacity: 0.55 }]}>
    <Text style={styles.graphValue}>{held === undefined ? "Drag a point up or down" : `${BANDS[held]} Hz · ${text(shown[held])}`}</Text>
    <View {...pan.panHandlers} style={{ height: GRAPH }} onLayout={event => { now.current.width = event.nativeEvent.layout.width; }}>
      <View pointerEvents="none" style={StyleSheet.absoluteFill}>
        <Svg width="100%" height="100%" viewBox="0 0 1000 100" preserveAspectRatio="none">
          {BANDS.map((name, i) => <Line key={name} x1={bandX(i)} x2={bandX(i)} y1={0} y2={100} stroke={colors.strong} strokeOpacity={0.1} strokeWidth={1} vectorEffect="non-scaling-stroke" />)}
          <Line x1={0} x2={1000} y1={50} y2={50} stroke={colors.strong} strokeOpacity={0.3} strokeWidth={1} vectorEffect="non-scaling-stroke" />
          <Path d={`${line} L 1000 100 L 0 100 Z`} fill={colors.mint} fillOpacity={0.18} />
          <Path d={line} fill="none" stroke={colors.mint} strokeWidth={3} vectorEffect="non-scaling-stroke" />
        </Svg>
      </View>
      {BANDS.map((name, i) => <View key={name} accessible accessibilityRole="adjustable" accessibilityLabel={`${name} Hz`} accessibilityValue={{ text: text(shown[i]) }}
        accessibilityActions={[{ name: "increment" }, { name: "decrement" }]}
        onAccessibilityAction={({ nativeEvent }) => onChange(bands.map((db, at) => at === i ? bandGain(db + (nativeEvent.actionName === "increment" ? 1 : -1)) : db))}
        pointerEvents="none" style={[styles.point, held === i && styles.pointHeld, { left: `${bandX(i) / 10}%`, top: `${bandY(shown[i])}%` }]} />)}
    </View>
    <View style={styles.names}>{BANDS.map(name => <Text key={name} numberOfLines={1} style={styles.name}>{name}</Text>)}</View>
  </View>;
}

export function SoundSheet({ close }: { close(): void }) {
  // The player's position changes twice a second; nothing here needs it.
  const p = useQuiet(useLivePlayer() as NativePlayer, WATCHED);
  return <Sheet close={close} title="Sound"><Sound p={p} /></Sheet>;
}

const Sound = memo(function Sound({ p }: { p: NativePlayer }) {
  const [advanced, setAdvanced] = useState(false);
  const dsp = webSound || !isRunningInExpoGo() && "setMintDsp" in (AudioModule?.AudioPlayer?.prototype ?? {});
  const { tone } = p;
  const change = (fields: Partial<Tone>) => p.configure({ tone: { ...p.tone, ...fields } });
  const preset = tone.enabled ? Object.entries(presets).find(([, bands]) => bands.every((db, i) => db === tone.bands[i]))?.[0] ?? "Custom" : "Off";
  const toggle = (key: "normalize" | "albumSafe" | "history" | "compressor" | "loudnessContour" | "limiter", value: boolean, set: (on: boolean) => void, disabled = false) =>
    <View style={styles.switchRow}>
      <Text style={styles.switchLabel}>{SOUND[key].title}</Text>
      <Switch accessibilityLabel={SOUND[key].title} disabled={disabled} value={value} onValueChange={set} {...track()} />
    </View>;
  const toneToggle = (key: "compressor" | "loudnessContour" | "limiter") => toggle(key, dsp && tone[key], on => change({ [key]: on }), !dsp);
  const fading = p.fadeMode !== "off";
  const group = (title: string, children: ReactNode) => <><Text style={styles.group}>{title}</Text>{children}</>;

  return <>
    <View style={styles.grid}>
      <Tile icon={Waves} label={SOUND.fadeMode.title} color="#38bdf8" on={fading}
        value={p.fadeMode === "fixed" ? `Crossfade ${p.crossfade} s` : FADE_MODES.find(mode => mode.id === p.fadeMode)!.label}
        onPress={() => p.configure({ fadeMode: p.fadeMode === "off" ? "smart" : p.fadeMode === "smart" ? "fixed" : "off" })} />
      <Tile icon={AudioLines} label={SOUND.normalize.title} color="#fbbf24" on={p.normalize} value={p.normalize ? "On" : "Off"}
        onPress={() => p.configure({ normalize: !p.normalize })} />
      {dsp && <Tile icon={Headphones} label={SOUND.mono.title} color="#a78bfa" on={tone.mono} value={tone.mono ? "On" : "Off"} onPress={() => change({ mono: !tone.mono })} />}
      <Tile icon={Gauge} label={SOUND.speed.title} color="#fb7185" on={p.speed !== 1} value={`${p.speed}×`}
        onPress={() => p.configure({ speed: SPEEDS[(SPEEDS.findIndex(speed => speed === p.speed) + 1) % SPEEDS.length] })} />
    </View>

    <View style={styles.headRow}>
      <Text style={styles.section}>{SOUND.bands.title}</Text>
      <Text style={styles.sectionValue}>{dsp ? preset : "Needs the Mint app build"}</Text>
    </View>
    {dsp && p.output && <Text numberOfLines={2} style={styles.remembered}>Mint remembers this sound for {p.output.name}.</Text>}
    <ScrollView horizontal showsHorizontalScrollIndicator={false} contentContainerStyle={styles.chips}>
      {[["Off", null] as const, ...Object.entries(presets)].map(([name, bands]) => {
        const active = preset === name;
        return <Pressable key={name} accessibilityRole="button" accessibilityState={{ selected: active }} disabled={!dsp}
          onPress={() => change(bands ? { bands, enabled: true } : { enabled: false })}
          style={[styles.chip, active && styles.chipOn, !dsp && { opacity: 0.4 }]}>
          <Text style={[styles.chipText, active && { color: colors.onStrong }]}>{name}</Text>
        </Pressable>;
      })}
    </ScrollView>
    {dsp && <Equalizer bands={tone.bands} on={tone.enabled} onChange={bands => change({ bands, enabled: true })} />}

    <Pressable accessibilityRole="button" accessibilityState={{ expanded: advanced }} onPress={() => setAdvanced(v => !v)} style={styles.headRow}>
      <Text style={styles.section}>Advanced</Text>
      {advanced ? <ChevronUp size={20} color={colors.strong} /> : <ChevronDown size={20} color={colors.strong} />}
    </Pressable>
    {advanced && <View style={styles.advanced}>
      {group("Shuffle and mixing", <>
        <Choice label={SOUND.shuffleMode.title} value={p.shuffleMode} options={SHUFFLE_MODES} onChange={shuffleMode => p.configure({ shuffleMode })} />
        {fading && <>
          <Level label={SOUND.crossfade.title} unit="s" min={1} max={12} step={1} value={p.crossfade} onDone={crossfade => p.configure({ crossfade })} />
          {toggle("albumSafe", p.albumSafe, albumSafe => p.configure({ albumSafe }))}
        </>}
      </>)}
      {group("Loudness", <>
        <Choice label={SOUND.targetLufs.title} value={p.targetLufs} disabled={!p.normalize} options={VOLUME_LEVELS.map(({ lufs, label }) => ({ id: lufs as number, label }))}
          onChange={targetLufs => p.configure({ targetLufs })} />
        <Choice label={SOUND.normalizeMode.title} value={p.normalizeMode} disabled={!p.normalize} options={NORMALIZE_MODES} onChange={normalizeMode => p.configure({ normalizeMode })} />
        {toneToggle("loudnessContour")}
        {toneToggle("compressor")}
        {toneToggle("limiter")}
        {dsp && tone.enabled && <Level label={SOUND.preamp.title} unit="dB" min={-18} max={0} step={0.5} value={tone.preamp} onDone={preamp => change({ preamp })} />}
      </>)}
      {group("Listening", toggle("history", p.history, history => p.configure({ history })))}
      <Pressable accessibilityRole="button" onPress={() => p.configure(usualSound())} style={({ pressed }) => [styles.reset, pressed && { opacity: 0.6 }]}>
        <Text style={styles.resetText}>Reset sound</Text>
      </Pressable>
    </View>}
  </>;
});

/** What the reset brings back: everything about the sound, but not the queue, the volume or the history choice. */
function usualSound(): Partial<Settings> {
  const { tone, speed, normalize, normalizeMode, targetLufs, crossfade, fadeMode, albumSafe } = defaults;
  return { tone, speed, normalize, normalizeMode, targetLufs, crossfade, fadeMode, albumSafe };
}

const styles = themed(() => ({
  grid: { flexDirection: "row", flexWrap: "wrap", gap: 10, paddingHorizontal: 16 },
  tile: { width: "48%", flexGrow: 1, borderRadius: 18, padding: 14, gap: 4, backgroundColor: tint(0.08) },
  tileLabel: { color: colors.strong, fontSize: 15, fontWeight: "800", marginTop: 6 },
  tileValue: { color: tint(0.6), fontSize: 13, fontWeight: "600" },
  headRow: { flexDirection: "row", alignItems: "center", justifyContent: "space-between", paddingHorizontal: 20, paddingTop: 20, paddingBottom: 10 },
  section: { color: colors.strong, fontSize: 17, fontWeight: "800" },
  sectionValue: { color: tint(0.6), fontSize: 13, fontWeight: "600" },
  remembered: { color: tint(0.6), fontSize: 13, paddingHorizontal: 20, marginTop: -4, paddingBottom: 12 },
  chips: { gap: 8, paddingHorizontal: 16 },
  chip: { height: 36, paddingHorizontal: 16, borderRadius: 18, justifyContent: "center", backgroundColor: tint(0.1) },
  chipOn: { backgroundColor: colors.strong },
  chipText: { color: colors.strong, fontSize: 14, fontWeight: "700" },
  graph: { marginTop: 14, marginHorizontal: 16, padding: 12, borderRadius: 18, backgroundColor: tint(0.06), gap: 10 },
  graphValue: { color: tint(0.7), fontSize: 13, fontWeight: "600", textAlign: "center", fontVariant: ["tabular-nums"] },
  point: { position: "absolute", width: 18, height: 18, marginLeft: -9, marginTop: -9, borderRadius: 9, backgroundColor: colors.strong, borderWidth: 3, borderColor: colors.mint },
  pointHeld: { transform: [{ scale: 1.5 }] },
  names: { flexDirection: "row" },
  name: { flex: 1, textAlign: "center", color: tint(0.6), fontSize: 11, fontWeight: "600" },
  advanced: { paddingHorizontal: 20, gap: 6 },
  group: { color: tint(0.6), fontSize: 13, fontWeight: "700", marginTop: 10 },
  choice: { gap: 8, paddingVertical: 8 },
  options: { flexDirection: "row", gap: 8 },
  option: { flex: 1, alignItems: "center", paddingHorizontal: 8 },
  switchRow: { flexDirection: "row", alignItems: "center", justifyContent: "space-between", minHeight: 48 },
  switchLabel: { color: colors.strong, fontSize: 15, fontWeight: "600", flexShrink: 1 },
  reset: { minHeight: 48, alignItems: "center", justifyContent: "center", marginTop: 6 },
  resetText: { color: colors.mint, fontSize: 15, fontWeight: "700" },
}));
