import clsx from "clsx";
import { useEffect, useRef, useState, type KeyboardEvent, type PointerEvent } from "react";
import { X } from "lucide-react";
import { creature, type Leash } from "@mint/client/creature";
import { readCompanion, raw, type Companion, type FeatureButton } from "@mint/client/feature-ui";
import { featureCompanionPath, usedFeatures, type Feature } from "@mint/client/features";
import { usePlayer } from "@/components/app/player";
import { usePathname } from "../navigation";
import { useFeatureLook, useFeatures } from "./api";
import { ButtonView } from "./blocks";
import { useFeatureData } from "./load";
import { FeatureSurface, usePress } from "./surface";

const SAYS_MS = 9_000, TAPPED_MS = 2_400, STEP = 16;
/** A letter of the small creature in pixels, and how many it walks from its place at most. */
const LETTER = 6.6, WALKS = 16;
const kept = (key: string) => { try { return localStorage.getItem(key); } catch { return null; } };
const keep = (key: string, value: string) => { try { localStorage.setItem(key, value); } catch { /* It only forgets. */ } };
const still = () => !!window.matchMedia?.("(prefers-reduced-motion: reduce)").matches;

/** It rests, dances while music plays and now and then does something. It stands still for people who asked for less motion, and while nobody looks. */
export function Creature({ companion, happy = false, held = false, large, leash, onMove }: { companion: Companion; happy?: boolean; held?: boolean; large?: boolean; /** How far it may walk. */ leash?: () => Leash; onMove?: (letters: number) => void }) {
  const playing = !!usePlayer()?.state.playing, [next] = useState(() => creature()), [frame, setFrame] = useState(companion.frames[0]!);
  const live = useRef({ companion, playing, happy, held, leash, onMove });
  useEffect(() => { live.current = { companion, playing, happy, held, leash, onMove }; });
  useEffect(() => {
    if (still()) { setFrame((happy && companion.happy || companion.frames)[0]!); return; }
    let timer = 0;
    const step = () => {
      const { companion: pet, leash: room, onMove: move, ...mood } = live.current;
      if (document.visibilityState === "hidden") { timer = window.setTimeout(step, 1_000); return; }
      const shown = next(pet, mood, room?.());
      setFrame(shown.frame); move?.(shown.at);
      timer = window.setTimeout(step, shown.ms);
    };
    step();
    return () => window.clearTimeout(timer);
  // Being touched, or the music, is felt at once.
  }, [next, happy, held, playing, companion]);
  return <pre aria-hidden="true" className={clsx("m-0 select-none whitespace-pre font-mono font-bold leading-[1.15]", large ? "text-lg sm:text-xl" : "text-[11px]")}
    style={companion.color ? { color: `color-mix(in oklab, ${companion.color} 72%, var(--color-fg))` } : undefined}>{frame}</pre>;
}

/** The creatures that plugins keep beside the player. On the plugin's own pages it is there already, large. */
export function Companions() {
  const path = usePathname() ?? "";
  return <>{usedFeatures(useFeatures()).filter(({ companion }) => companion).slice(0, 1).filter(({ id }) => !path.startsWith(`/app/plugin/${id}/`)).map((feature) => <Beside key={feature.id} feature={feature} />)}</>;
}

function Beside({ feature }: { feature: Feature }) {
  const state = usePlayer()?.state, song = state?.playing ? state.track?.id : undefined;
  const [said, setSaid] = useState<string | null>(null);
  const { data, reload } = useFeatureData<{ companion?: Companion }>({ path: featureCompanionPath(feature.id, useFeatureLook(), song), key: `companion:${feature.id}`, id: feature.id, place: "companion", read: (body) => ({ companion: readCompanion(raw(body).companion) }) });
  return data?.companion ? <FeatureSurface feature={feature} from={{ place: "companion" }} say={setSaid} reload={reload}>
    <Pet id={feature.id} companion={data.companion} said={said} heard={() => setSaid(null)} />
  </FeatureSurface> : null;
}

function Pet({ id, companion, said, heard }: { id: string; companion: Companion; said: string | null; heard: () => void }) {
  const { press } = usePress("companion", companion.tap), [tapped, setTapped] = useState(false), [open, setOpen] = useState(false), [line, setLine] = useState<{ text: string; button?: FeatureButton } | null>(null), [held, setHeld] = useState(false), [strayed, setStrayed] = useState(0);
  const box = useRef<HTMLDivElement>(null), drag = useRef<{ x: number; y: number; right: number; bottom: number; moved: boolean } | null>(null);
  // Where somebody put it, from the corner of the page.
  const [place, setPlace] = useState(() => { const [right, bottom] = (kept(`companion:at:${id}`) ?? "").split(",").map(Number); return { right: right || 16, bottom: bottom || 12 }; });
  const within = (next: { right: number; bottom: number }) => {
    const room = box.current?.offsetParent, wide = (room?.clientWidth ?? 400) - (box.current?.offsetWidth ?? 90), high = (room?.clientHeight ?? 400) - (box.current?.offsetHeight ?? 80);
    return { right: Math.round(Math.max(4, Math.min(wide - 4, next.right))), bottom: Math.round(Math.max(4, Math.min(high - 4, next.bottom))) };
  };
  const put = (next: typeof place) => { const at = within(next); setPlace(at); keep(`companion:at:${id}`, `${at.right},${at.bottom}`); };
  const { say } = companion;
  // Each thing is said once, whichever page is open.
  useEffect(() => { if (say && kept(`companion:said:${id}`) !== say.id) { keep(`companion:said:${id}`, say.id); setLine(say); } }, [id, say]);
  useEffect(() => { if (said) { setLine({ text: said }); heard(); } }, [said, heard]);
  useEffect(() => { if (!line && !open) return; const timer = window.setTimeout(() => { setLine(null); setOpen(false); }, SAYS_MS); return () => window.clearTimeout(timer); }, [line, open]);
  useEffect(() => { if (!tapped) return; const timer = window.setTimeout(() => setTapped(false), TAPPED_MS); return () => window.clearTimeout(timer); }, [tapped]);
  // A smaller window must not leave it outside.
  useEffect(() => { const fit = () => setPlace((at) => within(at)); fit(); window.addEventListener("resize", fit); return () => window.removeEventListener("resize", fit); }, []);

  const tap = () => { setTapped(true); setOpen(true); press(); };
  const down = (event: PointerEvent) => { if (event.button) return; event.currentTarget.setPointerCapture(event.pointerId); drag.current = { x: event.clientX, y: event.clientY, ...place, moved: false }; };
  const move = (event: PointerEvent) => {
    const from = drag.current, x = event.clientX - (from?.x ?? 0), y = event.clientY - (from?.y ?? 0);
    if (!from || !from.moved && Math.hypot(x, y) < 6) return;
    from.moved = true; setHeld(true);
    setPlace(within({ right: from.right - x, bottom: from.bottom - y }));
  };
  const up = () => { setHeld(false); if (drag.current?.moved) put(place); };
  const keys = (event: KeyboardEvent) => {
    const [x, y] = ({ ArrowLeft: [1, 0], ArrowRight: [-1, 0], ArrowUp: [0, 1], ArrowDown: [0, -1] } as Record<string, [number, number]>)[event.key] ?? [0, 0];
    if (!x && !y) return;
    event.preventDefault(); event.stopPropagation();
    put({ right: place.right + x * STEP, bottom: place.bottom + y * STEP });
  };
  // Never over the edge, nor while somebody reads what it says.
  const leash = (): Leash => line || open ? [0, 0] : [-Math.min(WALKS, Math.floor(((box.current?.offsetParent?.clientWidth ?? 0) - place.right - (box.current?.offsetWidth ?? 90)) / LETTER)), Math.max(0, Math.min(WALKS, Math.floor((place.right - 4) / LETTER)))];
  const shown = line?.text ?? (open ? companion.about : undefined), low = (box.current?.offsetParent?.clientHeight ?? 999) - place.bottom < 260, far = (box.current?.offsetParent?.clientWidth ?? 999) - place.right < 260;
  return <div ref={box} className="companion absolute z-20" style={{ right: place.right, bottom: place.bottom, transform: strayed ? `translateX(${strayed * LETTER}px)` : undefined, transition: "transform .25s linear" }}>
    {shown && <div role="status" className={clsx("ui-card absolute w-60 max-w-[70vw] rounded-2xl border border-line/60 bg-elevated p-3 text-sm shadow-floating", low ? "top-full mt-2" : "bottom-full mb-2", far ? "left-0" : "right-0")}>
      <div className="flex items-start gap-2"><p className="min-w-0 flex-1 break-words leading-snug"><span className="sr-only">{companion.name}: </span>{shown}</p>
        <button type="button" aria-label="Close" onClick={() => { setLine(null); setOpen(false); }} className="-m-2 grid size-9 shrink-0 place-items-center rounded-full text-muted hover:text-fg focus-visible:outline-2 focus-visible:outline-mint"><X className="size-4" aria-hidden /></button></div>
      {line?.button && <div className="mt-1"><ButtonView button={line.button} at="companion:say" quiet /></div>}
      {open && companion.buttons.length > 0 && <div className="mt-1 flex flex-wrap gap-x-3">{companion.buttons.map((button, index) => <ButtonView key={index} button={button} at={`companion:b${index}`} quiet />)}</div>}
    </div>}
    <button type="button" aria-label={companion.about ? `${companion.name}. ${companion.about}` : companion.name} title={companion.name} onPointerDown={down} onPointerMove={move} onPointerUp={up} onPointerCancel={up} onKeyDown={keys}
      onClick={() => { const moved = drag.current?.moved; drag.current = null; if (!moved) tap(); }}
      className="block min-h-11 min-w-11 cursor-pointer touch-none rounded-xl bg-bg/70 px-2 py-1.5 backdrop-blur-sm transition-colors hover:bg-hover focus-visible:outline-2 focus-visible:outline-mint motion-reduce:transition-none"><Creature companion={companion} happy={tapped} held={held} leash={leash} onMove={setStrayed} /></button>
  </div>;
}

/** The same creature on a page of its plugin. */
export function CompanionBlock({ companion, at }: { companion: Companion; at: string }) {
  const { press } = usePress(at, companion.tap), [tapped, setTapped] = useState(false);
  useEffect(() => { if (!tapped) return; const timer = window.setTimeout(() => setTapped(false), TAPPED_MS); return () => window.clearTimeout(timer); }, [tapped]);
  const drawn = <Creature companion={companion} happy={tapped} large />;
  return <div className="flex flex-col items-center gap-3 py-4">
    {companion.say && <p className="ui-card max-w-sm rounded-2xl border border-line/60 bg-elevated px-4 py-2.5 text-center text-sm">{companion.say.text}</p>}
    {companion.say?.button && <ButtonView button={companion.say.button} at={`${at}:say`} />}
    {companion.tap ? <button type="button" aria-label={companion.about ? `${companion.name}. ${companion.about}` : companion.name} onClick={() => { setTapped(true); press(); }} className="cursor-pointer rounded-2xl p-4 hover:bg-hover focus-visible:outline-2 focus-visible:outline-mint">{drawn}</button> : <div role="img" aria-label={companion.about ?? companion.name} className="p-4">{drawn}</div>}
    {companion.buttons.length > 0 && <div className="flex flex-wrap justify-center gap-2">{companion.buttons.map((button, index) => <ButtonView key={index} button={button} at={`${at}:b${index}`} />)}</div>}
  </div>;
}
