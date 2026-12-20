// A small creature made of letters that a plugin keeps beside the player.
import React, { useContext, useEffect, useMemo, useRef, useState } from "react";
import { AppState, PanResponder, Pressable, useWindowDimensions, View } from "react-native";
import { creature, type Leash } from "@mint/client/creature";
import { raw, readCompanion, type Companion, type FeatureButton } from "@mint/client/feature-ui";
import { featureCompanionPath, usedFeatures, type Feature } from "@mint/client/features";
import { contrast } from "@mint/client/theme";
import { LiveContext } from "../../navigation/live";
import { useReduceMotion } from "../../hooks/useReduceMotion";
import type { ScreenProps } from "../../types";
import { Letters } from "../../ui/letters";
import { skin } from "../../ui/looks";
import { Text } from "../../ui/text";
import { colors as c } from "../../ui/theme";
import { ButtonView } from "./blocks";
import { useFeatureData, useFeatureLook, useFeatures } from "./load";
import { FeatureSurface, usePress } from "./surface";

const SAYS_MS = 9_000, TAPPED_MS = 2_400, MARGIN = 8;
/** A letter of the small creature, and how many it walks from its place at most. */
const LETTER = 6.6, WALKS = 12;

/** It rests, dances while music plays and now and then does something. It stands still for people who asked for less motion, and while the app is away. */
export function Creature({ companion, playing, happy = false, held = false, large, leash, onMove }: { companion: Companion; playing: boolean; happy?: boolean; held?: boolean; large?: boolean; /** How far it may walk. */ leash?: () => Leash; onMove?(letters: number): void }) {
  const calm = useReduceMotion(), [next] = useState(() => creature()), [moving, setFrame] = useState(companion.frames[0]!), live = useRef({ companion, playing, happy, held, leash, onMove });
  live.current = { companion, playing, happy, held, leash, onMove };
  useEffect(() => {
    if (calm) return;
    let timer: ReturnType<typeof setTimeout>;
    const step = () => {
      const { companion: pet, leash: room, onMove: move, ...mood } = live.current;
      if (AppState.currentState === "background") { timer = setTimeout(step, 2_000); return; }
      const shown = next(pet, mood, room?.());
      setFrame(shown.frame); move?.(shown.at);
      timer = setTimeout(step, shown.ms);
    };
    step();
    return () => clearTimeout(timer);
  // Being touched, or the music, is felt at once.
  }, [next, happy, held, playing, companion, calm]);
  const frame = calm ? (happy && companion.happy || companion.frames)[0]! : moving;
  // Its own colour where that can be seen on this theme.
  const color = companion.color && contrast(companion.color, c.surface) >= 3 ? companion.color : c.text, size = large ? 19 : 11;
  return <Letters size={size} color={color}>{frame}</Letters>;
}

/** `above` is how much of the page the player covers. */
/** `open`: the plugin whose page is open, where its creature is there already, large. */
export function Companions({ screen, above, open }: { screen: ScreenProps; above: number; open?: string }) {
  return <>{usedFeatures(useFeatures()).filter(({ companion }) => companion).slice(0, 1).filter(({ id }) => id !== open).map(feature => <Beside key={feature.id} screen={screen} feature={feature} above={above} />)}</>;
}

function Beside({ screen, feature, above }: { screen: ScreenProps; feature: Feature; above: number }) {
  const [said, setSaid] = useState<string | null>(null);
  const { data, reload } = useFeatureData<{ companion?: Companion }>({ client: screen.client, path: featureCompanionPath(feature.id, useFeatureLook(), screen.player.playing ? screen.player.current?.id : undefined), key: `companion:${feature.id}`, id: feature.id, place: "companion", read: body => ({ companion: readCompanion(raw(body).companion) }) });
  return data?.companion ? <FeatureSurface screen={screen} feature={feature} from={{ place: "companion" }} say={setSaid} reload={reload}>
    <Pet client={screen.client} id={feature.id} companion={data.companion} playing={screen.player.playing} above={above} said={said} heard={() => setSaid(null)} />
  </FeatureSurface> : null;
}

const label = ({ name, about }: Companion) => about ? `${name}. ${about}` : name;

function Pet({ client, id, companion, playing, above, said, heard }: { client: ScreenProps["client"]; id: string; companion: Companion; playing: boolean; above: number; said: string | null; heard(): void }) {
  const { press } = usePress("companion", companion.tap), [tapped, setTapped] = useState(false), [open, setOpen] = useState(false), [line, setLine] = useState<{ text: string; button?: FeatureButton } | null>(null), [held, setHeld] = useState(false), [strayed, setStrayed] = useState(0);
  const window = useWindowDimensions(), size = useRef({ width: 90, height: 80 }), [place, setPlace] = useState(() => client.read<{ right: number; up: number }>(`companion:at:${id}`) ?? { right: 12, up: MARGIN });
  // Where somebody put it, also after the phone was turned.
  const within = (next: typeof place) => ({ right: Math.max(4, Math.min(window.width - size.current.width - 4, next.right)), up: Math.max(4, Math.min(window.height - above - size.current.height - 60, next.up)) });
  const at = within(place), live = useRef({ at, within }), start = useRef(at);
  live.current = { at, within };
  const hands = useMemo(() => PanResponder.create({
    // A tap stays a tap until the finger really moves.
    onMoveShouldSetPanResponder: (_event, { dx, dy }) => Math.hypot(dx, dy) > 8,
    onPanResponderGrant: () => { setHeld(true); start.current = live.current.at; },
    onPanResponderMove: (_event, { dx, dy }) => setPlace(live.current.within({ right: start.current.right - dx, up: start.current.up - dy })),
    onPanResponderTerminationRequest: () => false,
    onPanResponderTerminate: () => setHeld(false),
    onPanResponderRelease: () => { setHeld(false); client.write(`companion:at:${id}`, live.current.at); },
  }), [client, id]);
  const { say } = companion;
  // Each thing is said once.
  useEffect(() => {
    if (!say || client.read(`companion:said:${id}`) === say.id) return;
    client.write(`companion:said:${id}`, say.id);
    setLine(say);
  }, [id, say?.id]);
  useEffect(() => { if (said) { setLine({ text: said }); heard(); } }, [said]);
  useEffect(() => { if (!line && !open) return; const timer = setTimeout(() => { setLine(null); setOpen(false); }, SAYS_MS); return () => clearTimeout(timer); }, [line, open]);
  useEffect(() => { if (!tapped) return; const timer = setTimeout(() => setTapped(false), TAPPED_MS); return () => clearTimeout(timer); }, [tapped]);
  // Never over the edge, nor while somebody reads what it says.
  const leash = (): Leash => line || open ? [0, 0] : [-Math.min(WALKS, Math.max(0, Math.floor((window.width - at.right - size.current.width - 4) / LETTER))), Math.max(0, Math.min(WALKS, Math.floor((at.right - 4) / LETTER)))];
  const shown = line?.text ?? (open ? companion.about : undefined), left = window.width - at.right - size.current.width < 150, face = skin()?.face;
  return <>
    {!!shown && <View accessibilityLiveRegion="polite" style={[{ position: "absolute", zIndex: 5, bottom: above + at.up + size.current.height + 6, width: 240, padding: 12, gap: 2, borderRadius: 16, borderWidth: 1, borderColor: c.line, backgroundColor: c.elevated }, left ? { left: 12 } : { right: Math.min(at.right, window.width - 252) }, face]}>
      <Pressable accessibilityRole="button" accessibilityLabel={`${companion.name}: ${shown}. Close`} onPress={() => { setLine(null); setOpen(false); }}><Text style={{ color: c.text, fontSize: 14, lineHeight: 20 }}>{shown}</Text></Pressable>
      {line?.button && <View style={{ flexDirection: "row", marginTop: 6 }}><ButtonView button={line.button} at="companion:say" /></View>}
      {open && companion.buttons.length > 0 && <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 8, marginTop: 6 }}>{companion.buttons.map((button, index) => <ButtonView key={index} button={button} at={`companion:b${index}`} />)}</View>}
    </View>}
    <View {...hands.panHandlers} onLayout={event => { size.current = event.nativeEvent.layout; }} style={{ position: "absolute", zIndex: 4, right: at.right, bottom: above + at.up, transform: [{ translateX: strayed * LETTER }] }}>
      <Pressable accessibilityRole="button" accessibilityLabel={label(companion)} onPress={() => { setTapped(true); setOpen(true); press(); }}
        style={({ pressed }) => [{ minWidth: 44, minHeight: 44, paddingHorizontal: 8, paddingVertical: 6, borderRadius: 12, backgroundColor: c.surface, opacity: pressed ? 0.75 : 0.94 }]}><Creature companion={companion} playing={playing} happy={tapped} held={held} leash={leash} onMove={setStrayed} /></Pressable>
    </View>
  </>;
}

/** The same creature on a page of its plugin. */
export function CompanionBlock({ companion, at }: { companion: Companion; at: string }) {
  const { press } = usePress(at, companion.tap), [tapped, setTapped] = useState(false);
  useEffect(() => { if (!tapped) return; const timer = setTimeout(() => setTapped(false), TAPPED_MS); return () => clearTimeout(timer); }, [tapped]);
  return <View style={{ alignItems: "center", gap: 12, paddingVertical: 16 }}>
    {companion.say && <View style={[{ maxWidth: 340, borderRadius: 16, paddingHorizontal: 16, paddingVertical: 10, backgroundColor: c.elevated }, skin()?.face]}><Text style={{ color: c.text, fontSize: 15, lineHeight: 21, textAlign: "center" }}>{companion.say.text}</Text></View>}
    {companion.say?.button && <ButtonView button={companion.say.button} at={`${at}:say`} />}
    <Pressable accessibilityRole={companion.tap ? "button" : "image"} accessibilityLabel={label(companion)} disabled={!companion.tap} onPress={() => { setTapped(true); press(); }} style={{ padding: 16 }}><Creature companion={companion} playing={!!useContext(LiveContext)?.player.playing} happy={tapped} large /></Pressable>
    {companion.buttons.length > 0 && <View style={{ flexDirection: "row", flexWrap: "wrap", justifyContent: "center", gap: 10 }}>{companion.buttons.map((button, index) => <ButtonView key={index} button={button} at={`${at}:b${index}`} />)}</View>}
  </View>;
}
