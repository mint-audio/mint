// The blocks of a feature's pages, panels and sheets, drawn with this app's own parts.
import React, { Fragment, useContext, useEffect, useRef, useState, useSyncExternalStore, type ReactNode } from "react";
import { ActivityIndicator, Pressable, ScrollView, View, type LayoutChangeEvent } from "react-native";
import { Switch } from "../../ui/switch";
import { liveValue, type Act, type Block, type FeatureButton, type FeatureCardInfo, type FeatureRowInfo, type Tap, type Tone } from "@mint/client/feature-ui";
import { over, useColumns, useRoom, useWide } from "../../hooks/useRoom";
import { LiveContext } from "../../navigation/live";
import { CoverCard, FeatureCard, FeatureRow, Shelf } from "../../ui/cards";
import { ActionIcon, headerStyles, MoreGlyph } from "../../ui/headers";
import { ChevronRight } from "../../ui/icons";
import { skin, Sleeve } from "../../ui/looks";
import { usePageTitle } from "../../ui/pageHeader";
import { Art, buttonStyles, Chip } from "../../ui/primitives";
import { RichText } from "../../ui/richText";
import { Sheet, SheetRow, useSheet } from "../../ui/sheets";
import { Text } from "../../ui/text";
import { colors as c, tint } from "../../ui/theme";
import { CompanionBlock } from "./companion";
import { FeatureForm } from "./form";
import { FeatureGlyph } from "./icons";
import { FeaturePicture, FeatureSleeve, onColors } from "./picture";
import { FeatureSongs } from "./songs";
import { f } from "./styles";
import { usePress, useSurface } from "./surface";

type At = { /** Which block this is, so that each button knows itself. */ at: string };
const toned = (tone: Tone, usual = c.text) => tone === "danger" ? c.danger : tone === "warn" ? c.warn : tone === "plain" ? usual : c.mint;

/** The start of a long list at once, the rest in the next moments, so that a page opens without a stutter. */
export function useGrowing<T>(list: T[], step: number): T[] {
  const [count, setCount] = useState(step);
  useEffect(() => {
    if (count >= list.length) return;
    const timer = setTimeout(() => setCount(value => value + step), 60);
    return () => clearTimeout(timer);
  }, [count, list.length, step]);
  return count >= list.length ? list : list.slice(0, count);
}

export function ButtonView({ button: { label, icon, tone, tap }, at, quiet }: { button: FeatureButton; quiet?: boolean } & At) {
  const { busy, away, press } = usePress(at, tap), look = skin(), main = tone === "main";
  // Red can't be read on the dark face that some themes give their buttons.
  const face = (look?.faceText.color as string | undefined) ?? c.text, ink = quiet ? c.muted : main ? c.ink : tone === "danger" && face === c.text ? c.danger : face;
  return <Pressable accessibilityRole="button" accessibilityLabel={label} accessibilityState={{ disabled: busy, busy }} disabled={busy} onPress={press}
    style={({ pressed }) => [quiet ? f.quietButton : [buttonStyles.button, f.button, !main && look?.face, main && { backgroundColor: c.mint }], pressed && buttonStyles.pressed, (away || busy) && { opacity: 0.45 }]}>
    {busy && !quiet ? <ActivityIndicator size="small" color={ink} /> : icon && !quiet && <FeatureGlyph icon={icon} size={18} color={ink} />}
    <Text style={[quiet ? f.quiet : f.buttonText, !quiet && !main && look?.faceText, { color: ink }]}>{label}</Text>
  </Pressable>;
}
const Buttons = ({ buttons, at, children }: { buttons: FeatureButton[]; children?: ReactNode } & At) => <View style={f.buttons}>{buttons.map((button, index) => <ButtonView key={index} button={button} at={`${at}:b${index}`} />)}{children}</View>;

/** The heading of a part of a page, as on Home. */
function PartHeading({ title, text, button, at, small }: { title?: string; text?: string; button?: FeatureButton; small?: boolean } & At) {
  if (!title) return null;
  return <View style={f.part}><View style={f.grow}>{!!text && <Text style={f.over}>{text}</Text>}<Text accessibilityRole="header" style={[f.heading, small && f.small, skin()?.section]}>{title}</Text></View>
    {button && <ButtonView button={button} at={`${at}:more`} quiet />}</View>;
}

/** Opens the entries behind three dots. */
export function MoreButton({ title, buttons, run }: { title: string; buttons: FeatureButton[]; run(index: number): void }) {
  const open = useSheet();
  const show = () => open(close => <Sheet close={close} title={title}>{buttons.map(({ label, icon, tone }, index) =>
    <SheetRow key={index} label={label} icon={icon ? <FeatureGlyph icon={icon} size={23} color={tone === "danger" ? c.danger : c.strong} /> : null} onPress={() => { close(); run(index); }} />)}</Sheet>);
  return <ActionIcon label={`More options for ${title}`} onPress={show}><MoreGlyph /></ActionIcon>;
}

const playOf = (card: FeatureCardInfo): Tap | undefined => card.play && { do: "play", songs: card.play, at: 0 };
/** A card like those of albums; what has no picture shows its icon. */
function Cover({ card, at, width }: { card: FeatureCardInfo; width?: number } & At) {
  const { feature, screen } = useSurface(), open = usePress(at, card.tap), play = usePress(`${at}:play`, playOf(card));
  return <CoverCard title={card.title} subtitle={card.text ?? " "} uri={card.picture && screen.client.url(card.picture)} round={card.round} width={width} badge={card.badge} faded={open.away}
    art={card.picture ? undefined : size => <FeatureSleeve icon={card.icon ?? feature.icon} colors={card.colors ?? feature.colors} size={size} round={card.round} radius={12} />}
    onPress={card.tap ? open.press : undefined} onPlay={card.play ? play.press : undefined} pending={play.busy} />;
}
/** One of the large cards that lead Home. */
export function LeadCard({ card, at, alone }: { card: FeatureCardInfo; alone?: boolean } & At) {
  const { feature, screen } = useSurface(), open = usePress(at, card.tap), play = usePress(`${at}:play`, playOf(card));
  return <FeatureCard alone={alone} kicker={card.kicker ?? feature.name} title={card.title} text={card.text} colors={card.colors ?? feature.colors} onPress={open.press} onPlay={card.play ? play.press : undefined} pending={play.busy}
    art={card.picture ? <Art uri={screen.client.url(card.picture)} size={136} round={card.round} radius={12} /> : <FeatureGlyph icon={card.icon ?? feature.icon} size={140} color={skin() ? c.mint : onColors()} />} />;
}
function Grid({ cards, at }: { cards: FeatureCardInfo[] } & At) {
  const { inSheet } = useSurface(), { size } = useColumns(170, 24, 0), shown = useGrowing(cards, 18);
  return <View style={f.grid}>{shown.map((card, index) => <Cover key={index} card={card} at={`${at}:c${index}`} width={inSheet ? undefined : size} />)}</View>;
}

function useRowSwitch({ row, at }: { row: FeatureRowInfo } & At) {
  const { run, screen } = useSurface(), { on, ...act } = row.switch! as { on: boolean } & Act, key = `${at}:switch`;
  const [moved, setMoved] = useState<{ from: boolean; to: boolean } | null>(null), [error, setError] = useState(""), busy = useSyncExternalStore(run.subscribe, () => run.busy(key), () => false);
  // It moves at once; the plugin's next answer says where it really is.
  const shown = moved && moved.from === on ? moved.to : on;
  const flip = async (to: boolean) => {
    setMoved({ from: on, to }); setError("");
    const sent = await run.send(key, act, { on: to });
    if (sent && !sent.ok) { setMoved(null); setError(sent.error); }
  };
  return { control: <Switch accessibilityLabel={row.title} trackColor={{ true: c.mint }} value={shown} disabled={busy || screen.offline} onValueChange={to => void flip(to)} />, error };
}
const SwitchRow = (props: { row: FeatureRowInfo; first: boolean } & At) => { const { control, error } = useRowSwitch(props); return <RowLine {...props} trailing={control} error={error} />; };

function RowLine({ row, at, first, trailing, error }: { row: FeatureRowInfo; first: boolean; trailing?: ReactNode; error?: string } & At) {
  const { run, screen } = useSurface(), { busy, away, press } = usePress(at, row.tap), color = toned(row.tone);
  const inner = <>
    {row.picture ? <Art uri={screen.client.url(row.picture)} size={44} radius={6} /> : row.icon && <FeatureGlyph icon={row.icon} size={22} color={toned(row.tone, c.mint)} />}
    <View style={[f.grow, { gap: 2 }]}><Text style={[f.name, { color }]}>{row.title}</Text>{!!row.text && <Text style={f.note}>{row.text}</Text>}</View>
    {!!row.badge && <Text style={f.badge}>{row.badge}</Text>}{!!row.value && <Text style={[f.note, f.number]}>{row.value}</Text>}
    {busy ? <ActivityIndicator size="small" color={c.mint} /> : row.tap && !trailing && <ChevronRight size={20} color={c.muted} />}
  </>;
  return <View style={[!first && f.line, away && { opacity: 0.45 }]}><View style={f.inline}>
    {row.tap ? <Pressable accessibilityRole="button" accessibilityLabel={[row.title, row.text, row.badge, row.value].filter(Boolean).join(", ")} accessibilityState={{ busy }} disabled={busy} onPress={press} style={state => [f.row, f.grow, (state.pressed || over(state)) && { backgroundColor: tint(0.06) }]}>{inner}</Pressable>
      : <View style={[f.row, f.grow]}>{inner}</View>}
    {trailing && <View style={{ paddingRight: 14 }}>{trailing}</View>}
    {row.menu && <MoreButton title={row.title} buttons={row.menu} run={index => void run.press(`${at}:m${index}`, row.menu![index]!.tap)} />}
  </View>{!!error && <Text accessibilityRole="alert" style={[f.error, { paddingHorizontal: 16, paddingBottom: 12 }]}>{error}</Text>}</View>;
}
function Rows({ rows, at }: { rows: FeatureRowInfo[] } & At) {
  return <View style={f.card}>{useGrowing(rows, 20).map((row, index) => row.switch ? <SwitchRow key={index} row={row} first={!index} at={`${at}:r${index}`} /> : <RowLine key={index} row={row} first={!index} at={`${at}:r${index}`} />)}</View>;
}

type ProgressBlock = Extract<Block, { kind: "progress" }>;
/** A `live` bar moves with the playing song and asks nobody for it. */
function LiveBar({ block }: { block: ProgressBlock }) {
  const player = useContext(LiveContext)?.player;
  return <Bar block={block} value={liveValue(block, player?.position, player?.duration)} />;
}
function Bar({ block: { label, text, tone }, value }: { block: ProgressBlock; value: number }) {
  const percent = Math.round(value * 100);
  return <View accessible accessibilityRole="progressbar" accessibilityLabel={label} accessibilityValue={{ min: 0, max: 100, now: percent }}>
    <View style={[f.ends, { flexWrap: "wrap" }]}><Text style={[f.name, { flexShrink: 1 }]}>{label}</Text><Text style={[f.note, f.number, { flexShrink: 1 }]}>{text ?? `${percent}%`}</Text></View>
    <View style={f.track}><View style={[f.fill, { width: `${value * 100}%`, backgroundColor: toned(tone, c.mint) }]} /></View></View>;
}

/** One series in the accent colour; a bar says its number when touched, and each of them to a screen reader. */
function Bars({ block: { title, text, bars } }: { block: Extract<Block, { kind: "bars" }> }) {
  const [shown, setShown] = useState<number | null>(null), most = Math.max(...bars.map(({ value }) => value), 0) || 1, one = shown === null ? undefined : bars[shown], every = Math.ceil(bars.length / 10);
  return <View style={[f.card, { padding: 16 }]}>
    <View style={f.ends}><View style={f.grow}>{!!title && <Text style={[f.heading, f.small]}>{title}</Text>}{!!text && <Text style={f.note}>{text}</Text>}</View>{one && <Text style={[f.strong, f.number]}>{`${one.label}: ${one.text}`}</Text>}</View>
    <View style={f.bars}>{bars.map((bar, index) => <Pressable key={index} accessibilityRole="button" accessibilityLabel={`${bar.label}: ${bar.text}`} onPress={() => setShown(old => old === index ? null : index)} onHoverIn={() => setShown(index)} style={f.column}>
      <View style={[f.bar, { height: `${Math.max(bar.value / most * 100, bar.value ? 3 : 0)}%` }, one && shown !== index && { opacity: 0.45 }]} /></Pressable>)}</View>
    <View style={f.inline}>{bars.map((bar, index) => <Text key={index} aria-hidden numberOfLines={1} style={f.mark}>{index % every ? " " : bar.label}</Text>)}</View></View>;
}

/** Places of a feature, side by side as everywhere in Mint. They change the page that is open instead of adding one. */
function PageTabs({ tabs }: { tabs: Extract<Block, { kind: "tabs" }>["tabs"] }) {
  const { current, turn } = useSurface(), rail = useRef<ScrollView>(null), places = useRef<number[]>([]);
  const open = tabs.findIndex(({ page, item }) => current?.page === page && (item === undefined || current.item === item));
  // More than fit are scrolled, so a page opened from elsewhere brings its tab into view.
  const show = () => { const x = places.current[open]; if (x !== undefined) rail.current?.scrollTo?.({ x: Math.max(0, x - 72), animated: false }); };
  useEffect(show, [open]);
  return <ScrollView ref={rail} horizontal showsHorizontalScrollIndicator={false} keyboardShouldPersistTaps="handled" style={f.bleed} contentContainerStyle={f.tabs}>{tabs.map(({ name, page, item }, index) =>
    <View key={`${page}/${item}`} onLayout={({ nativeEvent }) => { places.current[index] = nativeEvent.layout.x; if (index === open) show(); }}><Chip label={name} active={index === open} onPress={() => turn?.(page, item)} /></View>)}</ScrollView>;
}

function Spot({ spot, at }: { spot: Extract<Block, { kind: "scene" }>["spots"][number] } & At) {
  const { busy, press } = usePress(at, spot.tap);
  return <Pressable accessibilityRole="button" accessibilityLabel={spot.label} accessibilityState={{ busy }} disabled={busy} onPress={press}
    style={state => [f.spot, { left: `${spot.x * 100}%`, top: `${spot.y * 100}%`, width: `${spot.w * 100}%`, height: `${spot.h * 100}%` }, (state.pressed || over(state)) && { borderColor: c.strong }]}>
    {state => over(state) ? <Text numberOfLines={2} style={f.tip}>{spot.label}</Text> : null}</Pressable>;
}
function Scene({ block: { picture, ratio, alt, spots }, at }: { block: Extract<Block, { kind: "scene" }> } & At) {
  const { screen } = useSurface();
  return <View style={{ width: "100%", maxWidth: ratio * 540, alignSelf: "center" }}><FeaturePicture uri={screen.client.url(picture)} alt={alt} ratio={ratio} />{spots.map((spot, index) => <Spot key={index} spot={spot} at={`${at}:s${index}`} />)}</View>;
}

/** The top of a page, like that of an album: one below the other on a phone, side by side in a wide window. */
function Hero({ block, at, small, menu, lead, top }: { block: Extract<Block, { kind: "hero" }>; small?: boolean; menu?: ReactNode; /** Its title belongs in the bar at the top. */ lead?: boolean; top: number } & At) {
  const { feature, screen } = useSurface(), { width } = useRoom(), wide = useWide();
  const art = (size: number, radius = 8) => block.picture ? <Art uri={screen.client.url(block.picture)} size={size} round={block.round} radius={radius} /> : <FeatureSleeve icon={feature.icon} colors={feature.colors} size={size} round={block.round} radius={radius} />;
  const actions = (block.buttons.length > 0 || menu) && <Buttons buttons={block.buttons} at={at}>{menu}</Buttons>;
  if (small) return <View style={{ gap: 14 }}><View style={[f.inline, { gap: 16 }]}>{art(84)}<View style={f.grow}>{!!block.kicker && <Text style={f.kicker}>{block.kicker}</Text>}<Text accessibilityRole="header" style={f.heading}>{block.title}</Text>{!!block.text && <Text style={[f.note, { marginTop: 4 }]}>{block.text}</Text>}</View></View>{actions}</View>;
  const size = wide ? 232 : Math.min(width - 176, 220), beside = wide;
  const title = <Text accessibilityRole="header" numberOfLines={3} style={[headerStyles.title, wide && headerStyles.large]}>{block.title}</Text>;
  const picture = <View style={[headerStyles.art, block.round && { borderRadius: size / 2 }, beside && { alignSelf: "auto", marginBottom: 0 }]}>{block.round || skin()?.face ? art(size) : <Sleeve size={size}>{inner => art(inner)}</Sleeve>}</View>;
  const words = <View style={beside ? f.grow : undefined}>{!!block.kicker && <Text style={f.kicker}>{block.kicker}</Text>}{title}{!!block.text && <Text style={[headerStyles.meta, { color: c.muted, lineHeight: 20 }]}>{block.text}</Text>}</View>;
  return <View><Titled text={block.title} on={lead} top={top} style={beside ? headerStyles.beside : undefined}>{picture}{words}</Titled>{actions && <View style={{ marginTop: 20 }}>{actions}</View>}</View>;
}
/** Tells the bar at the top where the big title ends. */
export function Titled({ text, on = true, top, style, children }: { text: string; on?: boolean; top: number; style?: object; children: ReactNode }) {
  return on ? <TitledView text={text} top={top} style={style}>{children}</TitledView> : <View style={style}>{children}</View>;
}
function TitledView({ text, top, style, children }: { text: string; top: number; style?: object; children: ReactNode }) {
  const titled = usePageTitle(text);
  return <View style={style} onLayout={({ nativeEvent: { layout } }) => titled({ nativeEvent: { layout: { ...layout, y: layout.y + top } } } as LayoutChangeEvent)}>{children}</View>;
}

function BlockView({ block, at, small, menu, lead, top }: { block: Block; small?: boolean; menu?: ReactNode; lead?: boolean; top: number } & At) {
  const { run } = useSurface(), wide = useWide(), heading = "title" in block && <PartHeading title={block.title} at={at} small={small} />;
  switch (block.kind) {
    case "hero": return <Hero block={block} at={at} small={small} menu={menu} lead={lead} top={top} />;
    case "heading": return <PartHeading title={block.title} text={block.text} button={block.button} at={at} small={small} />;
    case "companion": return <CompanionBlock companion={block.companion} at={at} />;
    case "text": return <RichText text={block.text} open={href => { if (/^https:\/\//.test(href)) void run.press(`${at}:link`, { do: "web", url: href }); }} />;
    case "notice": return <View accessibilityRole={block.tone === "danger" || block.tone === "warn" ? "alert" : undefined} style={[f.card, f.notice]}>
      <FeatureGlyph icon={block.icon ?? (block.tone === "good" ? "check" : block.tone === "plain" ? "bell" : block.tone === "accent" ? "sparkles" : "shield")} size={22} color={toned(block.tone, c.muted)} />
      <View style={[f.grow, { gap: 4 }]}>{!!block.title && <Text style={[f.name, { fontWeight: "800" }]}>{block.title}</Text>}<Text style={[f.note, !block.title && { color: c.text }]}>{block.text}</Text>{block.button && <View style={[f.buttons, { marginTop: 10 }]}><ButtonView button={block.button} at={`${at}:b`} /></View>}</View></View>;
    case "scene": return <Scene block={block} at={at} />;
    case "cards": {
      const { title, text, cards } = block;
      if (block.as === "shelf" && (title || !wide && !text)) return <View style={f.flat}><Shelf title={title} subtitle={text}>{cards.map((card, index) => <Cover key={index} card={card} at={`${at}:c${index}`} />)}</Shelf></View>;
      return <View><PartHeading title={title} text={text} at={at} small={small} />{block.as === "feature" ? cards.length === 1 ? <LeadCard card={cards[0]!} at={`${at}:c0`} alone /> : <FeatureRow>{cards.map((card, index) => <Fragment key={index}><LeadCard card={card} at={`${at}:c${index}`} /></Fragment>)}</FeatureRow> : <Grid cards={cards} at={at} />}</View>;
    }
    case "rows": return <View>{heading}<Rows rows={block.rows} at={at} /></View>;
    case "songs": return <View>{heading}<FeatureSongs songs={block.songs} numbered={block.numbered} at={at} /></View>;
    case "stats": return <View style={f.stats}>{block.stats.map(({ value, label, icon, tone }, index) => <View key={index} accessible style={[f.card, f.stat, block.stats.length % 3 ? f.half : undefined]}>
      <View style={[f.inline, { gap: 8 }]}><Text numberOfLines={1} adjustsFontSizeToFit minimumFontScale={0.7} style={[f.value, f.grow, { color: toned(tone) }]}>{value}</Text>{icon && <FeatureGlyph icon={icon} size={18} color={toned(tone, c.muted)} />}</View><Text numberOfLines={2} style={[f.note, { marginTop: 2 }]}>{label}</Text></View>)}</View>;
    case "progress": return block.live ? <LiveBar block={block} /> : <Bar block={block} value={block.value} />;
    case "bars": return <Bars block={block} />;
    case "tabs": return <PageTabs tabs={block.tabs} />;
    case "buttons": return <Buttons buttons={block.buttons} at={at} />;
    case "form": { const { kind: _kind, ...form } = block; return <FeatureForm {...form} at={at} />; }
    case "empty": return <View style={f.center}><FeatureGlyph icon={block.icon} size={44} color={c.muted} /><Text accessibilityRole="header" style={[f.heading, f.middle]}>{block.title}</Text>{!!block.text && <Text style={[f.note, f.middle]}>{block.text}</Text>}{block.button && <View style={{ marginTop: 10 }}><ButtonView button={block.button} at={`${at}:b`} /></View>}</View>;
  }
}

/** The blocks of a page, a panel or a sheet, one below the other in the same order everywhere. */
export function Blocks({ blocks, small = false, name = "", menu, lead, top = 0 }: {
  blocks: Block[]; /** Beside the player and in a sheet. */ small?: boolean; name?: string; /** Stands with the buttons of the first hero. */ menu?: ReactNode; /** A page, whose first hero names it. */ lead?: boolean; /** Where the blocks start. */ top?: number;
}) {
  const { inSheet } = useSurface(), tight = small || inSheet, hero = blocks.findIndex(({ kind }) => kind === "hero");
  return <View>{useGrowing(blocks, 10).map((block, index) => {
    const before = blocks[index - 1]?.kind, gap = !index ? 0 : before === "heading" ? 10 : before === "progress" && block.kind === "progress" || tight ? 20 : 30;
    return <View key={`${block.kind}:${index}`} style={{ marginTop: gap }}><BlockView block={block} at={`${inSheet ? "sheet:" : ""}${name}${index}`} small={tight} menu={index === hero ? menu : undefined} lead={lead && index === hero} top={top} /></View>;
  })}</View>;
}
