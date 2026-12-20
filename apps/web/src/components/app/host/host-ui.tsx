"use client";

import { useEffect, useRef, useState, useSyncExternalStore, type ReactNode, type PointerEvent as ReactPointerEvent } from "react";
import { createPortal } from "react-dom";
import { ArrowUp, Check, ChevronDown, ChevronLeft, ChevronRight, Info, Mic, MoreHorizontal, Pause, Play, SkipBack, SkipForward, X } from "lucide-react";
import { PlayerDevices } from "../player-devices";
import { shade, type HostPerson } from "@mint/client/host";
import { useHosting, type HostApi, type HostOrb } from "./host-provider";

/** Mint's sign for whoever hosts the music. */
export function HostLogo({ className = "size-5", ring = "currentColor" }: { className?: string; ring?: string }) {
  return <svg viewBox="0 0 24 24" fill="none" aria-hidden className={className}>
    <path d="M12 3.2c3.2 0 5.1 1.4 6.4 3.3 1.5 2.2 2.6 3.6 1.6 6.3-.9 2.5-2.6 4.8-5.6 5.4-2.4.5-4.1-.2-5.6-1.4-1.8-1.5-3.7-2.8-3.4-5.6.3-3 2.2-5 4-6.4 1-.8 1.8-1.6 2.6-1.6Z" stroke={ring} strokeWidth="2.6" strokeLinejoin="round" />
  </svg>;
}

/** Reactive ring: idle breathes, listening ripples, thinking spins a gap around the ring, speaking pulses. */
export function Orb({ state, className = "" }: { state: HostOrb; className?: string }) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const mode = useRef(state);
  useEffect(() => { mode.current = state; }, [state]);
  useEffect(() => {
    const element = canvas.current;
    const context = element?.getContext("2d");
    if (!element || !context) return;
    const reduce = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    let size = 0, frame = 0, amp = .04, speed = .6, spin = 0, radius = 0;
    const resize = () => {
      const box = element.getBoundingClientRect(), ratio = Math.min(2, window.devicePixelRatio || 1);
      size = Math.max(1, Math.round(box.width)); element.width = size * ratio; element.height = Math.round(box.height) * ratio;
      context.setTransform(ratio, 0, 0, ratio, 0, 0);
    };
    resize();
    const observer = new ResizeObserver(resize);
    observer.observe(element);
    const ring = (cx: number, cy: number, r: number, t: number, phase: number, width: number, color: string, glow: number, gap: number, rot: number) => {
      const points = 160;
      context.beginPath();
      const span = Math.PI * 2 - gap;
      for (let i = 0; i <= points; i++) {
        const a = rot + (i / points) * span;
        const wobble = amp * (Math.sin(a * 3 + t * speed + phase) + .6 * Math.sin(a * 5 - t * speed * 1.3 + phase * 2) + .35 * Math.sin(a * 2 + t * speed * .7));
        const rr = r * (1 + wobble);
        const x = cx + Math.cos(a) * rr, y = cy + Math.sin(a) * rr;
        if (i === 0) context.moveTo(x, y); else context.lineTo(x, y);
      }
      if (!gap) context.closePath();
      context.lineWidth = width; context.lineCap = "round"; context.lineJoin = "round";
      context.strokeStyle = color; context.shadowColor = color; context.shadowBlur = glow;
      context.stroke();
    };
    const draw = (now: number) => {
      const t = now / 1000, h = element.clientHeight, w = element.clientWidth;
      context.clearRect(0, 0, w, h);
      const current = mode.current;
      const target = reduce ? { amp: .02, speed: .2 } : { idle: { amp: .045, speed: .7 }, listening: { amp: .1, speed: 2 }, thinking: { amp: .03, speed: 1.2 }, speaking: { amp: .13, speed: 2.6 } }[current];
      amp += (target.amp - amp) * .06; speed += (target.speed - speed) * .06;
      const pulse = current === "speaking" ? 1 + Math.sin(t * 7) * .02 + Math.sin(t * 3.1) * .015 : current === "listening" ? 1 + Math.sin(t * 4) * .02 : 1;
      radius = Math.min(w, h) * .3 * pulse;
      if (current === "thinking" && !reduce) spin += .06;
      const gap = current === "thinking" ? Math.PI * .5 : 0;
      const cx = w / 2, cy = h / 2, width = Math.min(w, h) * .115;
      context.shadowBlur = 0;
      ring(cx + radius * .1, cy + radius * .08, radius * .98, t, 2.2, width * .95, "rgba(46,166,214,.55)", 12, gap, spin * .8);
      ring(cx, cy, radius, t, 0, width, "#1be58a", 26, gap, spin);
      frame = requestAnimationFrame(draw);
    };
    frame = requestAnimationFrame(draw);
    return () => { cancelAnimationFrame(frame); observer.disconnect(); };
  }, []);
  return <canvas ref={canvas} aria-hidden data-orb={state} className={className} />;
}

function Sheet({ label, onClose, color, children }: { label: string; onClose: () => void; /** Dark without one. */ color?: string; children: ReactNode }) {
  const [shown, setShown] = useState(false);
  const ref = useRef<HTMLDivElement>(null);
  const drag = useRef<{ y: number; dy: number } | null>(null);
  useEffect(() => {
    const frame = requestAnimationFrame(() => setShown(true));
    const key = (event: KeyboardEvent) => { if (event.key === "Escape") { event.stopPropagation(); onClose(); } };
    document.addEventListener("keydown", key, true);
    return () => { cancelAnimationFrame(frame); document.removeEventListener("keydown", key, true); };
  }, [onClose]);
  const down = (event: ReactPointerEvent<HTMLDivElement>) => { drag.current = { y: event.clientY, dy: 0 }; event.currentTarget.setPointerCapture(event.pointerId); };
  const move = (event: ReactPointerEvent<HTMLDivElement>) => {
    if (!drag.current || !ref.current) return;
    drag.current.dy = Math.max(0, event.clientY - drag.current.y);
    ref.current.style.transition = "none"; ref.current.style.transform = `translateY(${drag.current.dy}px)`;
  };
  const up = () => {
    const state = drag.current; drag.current = null;
    if (!ref.current) return;
    ref.current.style.transition = ""; ref.current.style.transform = "";
    if (state && state.dy > 90) onClose();
  };
  return createPortal(
    <div className="fixed inset-0 z-[105]" role="presentation">
      <button aria-label="Close" tabIndex={-1} onClick={onClose} className={`absolute inset-0 bg-[#050d22]/80 transition-opacity duration-300 ${shown ? "opacity-100" : "opacity-0"}`} />
      <div ref={ref} role="dialog" aria-modal="true" aria-label={label}
        style={{ background: color }}
        className={`absolute inset-x-0 bottom-0 mx-auto flex max-h-[92dvh] w-full max-w-xl flex-col rounded-t-[1.75rem] text-white shadow-[0_-20px_60px_-10px_#000] transition-transform duration-300 ease-out-expo ${!color ? "bg-[#242424]/95 backdrop-blur-2xl" : ""} ${shown ? "translate-y-0" : "translate-y-full"}`}>
        <div onPointerDown={down} onPointerMove={move} onPointerUp={up} onPointerCancel={up} className="flex shrink-0 touch-none justify-center pt-2.5 pb-3">
          <span className="h-1 w-10 rounded-full bg-white/35" />
        </div>
        {children}
      </div>
    </div>,
    document.body,
  );
}

const chipClass = "flex shrink-0 items-center gap-2 rounded-full px-4 py-2.5 text-sm font-semibold whitespace-nowrap active:scale-95";

function PromptSheet({ dj }: { dj: HostApi }) {
  const { person, host: { name, colors: [color] } } = dj;
  const [text, setText] = useState("");
  const [info, setInfo] = useState(false);
  const input = useRef<HTMLInputElement>(null);
  const listening = dj.orb === "listening";
  const shown = listening ? dj.transcript : text;
  const send = () => { const value = text.trim(); if (value) dj.ask(value); };
  return <Sheet label={`Ask the ${name}`} color={color} onClose={() => { dj.endListen(); dj.setSheet(null); }}>
    <div className="flex items-center gap-3 border-b border-white/15 px-5 pb-3">
      <span className="grid size-11 shrink-0 place-items-center rounded-lg bg-black/25"><HostLogo className="size-7 text-[#1be58a]" ring="#1be58a" /></span>
      <div className="min-w-0 flex-1 leading-tight">
        <p className="text-xs text-white/70">Up next</p>
        <p className="truncate text-base font-bold">{person?.title ?? name}</p>
      </div>
      <PlayerDevices className="grid size-10 place-items-center rounded-full text-white/85 hover:bg-white/10" />
      <button aria-label={dj.state.playing ? "Pause" : "Play"} onClick={() => void dj.command({ action: "toggle" })} className="grid size-10 place-items-center rounded-full text-white/90 hover:bg-white/10">
        {dj.state.playing ? <Pause className="size-5 fill-current" /> : <Play className="size-5 fill-current" />}
      </button>
    </div>
    <div className="min-h-0 flex-1 overflow-y-auto px-5 pt-5 pb-6">
      <div className="flex items-start gap-3">
        <h2 className="flex-1 text-[1.9rem] leading-[1.1] font-extrabold tracking-tight">{person?.asks || "What can I play for you?"}</h2>
        <button aria-label={`About the AI ${name}`} aria-expanded={info} onClick={() => setInfo(!info)} className="grid size-9 shrink-0 place-items-center rounded-full text-white/80 hover:bg-white/10"><Info className="size-5" /></button>
      </div>
      {info && <p className="mt-3 rounded-xl bg-black/25 p-3 text-sm text-white/85">Requests are matched against your own library and history on this server, which also remembers how its sets went down. Your {name} settings stay on this device. If you use the microphone, your browser&apos;s speech service may process what you say. Don&apos;t include sensitive data.</p>}
      <div className="no-scrollbar -mx-5 mt-5 flex gap-2.5 overflow-x-auto px-5 pb-1">
        <button onClick={() => dj.ask()} className={`${chipClass} bg-white`} style={{ color }}><HostLogo className="size-4" ring={color} />Let {name} pick</button>
        {dj.chips.map(({ id, label }) => <button key={id} onClick={() => dj.ask({ chip: id })} className={`${chipClass} bg-white/15 hover:bg-white/25`}>{label}</button>)}
      </div>
      <form onSubmit={(event) => { event.preventDefault(); send(); }} className="mt-5 flex items-center gap-3 rounded-full bg-black/30 py-2 pr-2 pl-5 ring-1 ring-white/20 focus-within:ring-white/60">
        <input ref={input} value={shown} onChange={(event) => setText(event.target.value)} readOnly={listening} enterKeyHint="send" autoCapitalize="sentences" maxLength={200}
          aria-label={`Request for the ${name}`} placeholder={listening ? "Listening…" : person?.hint || "Type a request"}
          className="min-w-0 flex-1 bg-transparent py-2 text-base text-white caret-[#1be58a] outline-none placeholder:text-white/60" />
        {text.trim() && !listening
          ? <button type="submit" aria-label="Send request" className="grid size-11 shrink-0 place-items-center rounded-full bg-[#1be58a] text-black active:scale-95"><ArrowUp className="size-5" /></button>
          : <button type="button" aria-label={listening ? "Stop listening" : "Speak a request"} aria-pressed={listening}
            onClick={() => listening ? dj.endListen() : dj.beginListen()}
            className={`grid size-11 shrink-0 place-items-center rounded-full bg-white active:scale-95 ${listening ? "animate-pulse ring-4 ring-[#1be58a]" : ""}`} style={{ color }}><Mic className="size-5" /></button>}
      </form>
      {dj.message && <p role="status" className="mt-3 text-sm text-white/85">{dj.message}</p>}
    </div>
  </Sheet>;
}

function MenuRow({ children, onClick, highlight, trailing }: { children: ReactNode; onClick: () => void; highlight?: boolean; trailing?: ReactNode }) {
  return <button onClick={onClick} className={`flex w-full items-center gap-4 rounded-xl px-4 py-3.5 text-left text-base font-semibold hover:bg-white/10 ${highlight ? "bg-white/10" : ""}`}>
    <span className="flex-1">{children}</span>{trailing ?? <ChevronRight className="size-5 text-white/60" />}
  </button>;
}

function MenuSheet({ dj }: { dj: HostApi }) {
  const { name } = dj.host;
  return <Sheet label={`${name} options`} onClose={() => dj.setSheet(null)}>
    <div className="px-3 pb-6">
      <MenuRow highlight onClick={() => dj.setSheet("persona")} trailing={<><span className="mr-1 text-sm font-normal text-white/60">{dj.person?.name}</span><ChevronRight className="size-5 text-white/60" /></>}>
        <span className="flex items-center gap-3"><HostLogo className="size-6 text-[#1be58a]" ring="#1be58a" />Pick your {name}</span>
      </MenuRow>
      <MenuRow onClick={() => dj.setSheet("commentary")}>{name} commentary</MenuRow>
      <MenuRow onClick={() => dj.endSession()} trailing={<X className="size-5 text-white/60" />}>End {name} session</MenuRow>
    </div>
  </Sheet>;
}

function Back({ title, onBack }: { title: string; onBack: () => void }) {
  return <div className="flex items-center px-3 pb-3">
    <button aria-label="Back" onClick={onBack} className="grid size-10 place-items-center rounded-full hover:bg-white/10"><ChevronLeft className="size-6" /></button>
    <h2 className="flex-1 pr-10 text-center text-base font-bold">{title}</h2>
  </div>;
}

function CommentarySheet({ dj }: { dj: HostApi }) {
  const { name } = dj.host, title = `${name} commentary`;
  const options = [
    { mode: "intro" as const, title: "Introduce each set", body: `${name} introduces songs, shares context, and tees up music when the vibe shifts.` },
    { mode: "quiet" as const, title: "Don't break the flow", body: `${name} only talks when you tap the ${name} button to change the vibe.` },
  ];
  return <Sheet label={title} onClose={() => dj.setSheet(null)}>
    <Back title={title} onBack={() => dj.setSheet("menu")} />
    <div role="radiogroup" aria-label={title} className="px-3 pb-8">
      {options.map((option) => {
        const selected = dj.commentary === option.mode;
        return <button key={option.mode} role="radio" aria-checked={selected} onClick={() => dj.setCommentary(option.mode)} className="flex w-full items-start gap-4 rounded-xl px-4 py-3.5 text-left hover:bg-white/10">
          <span className="min-w-0 flex-1"><span className="block text-base font-bold">{option.title}</span><span className="mt-1 block text-sm text-white/65">{option.body}</span></span>
          {selected && <Check className="mt-1 size-5 shrink-0 text-[#1be58a]" />}
        </button>;
      })}
    </div>
  </Sheet>;
}

function PersonRow({ dj, person }: { dj: HostApi; person: HostPerson }) {
  const selected = dj.person?.id === person.id, previewing = dj.previewing === person.id;
  return <div className="flex items-center gap-3 rounded-xl px-4 py-3 hover:bg-white/5">
    <button onClick={() => dj.setPerson(person.id)} aria-pressed={selected} className="flex min-w-0 flex-1 items-center gap-3 text-left">
      <span className="grid size-5 shrink-0 place-items-center">{selected && <Check className="size-5 text-[#1be58a]" />}</span>
      <span className="min-w-0"><span className={`block truncate text-base font-bold ${selected ? "text-[#1be58a]" : ""}`}>{person.label}</span>
        <span className="block text-sm text-white/65">{person.about}</span></span>
    </button>
    <button aria-label={`${previewing ? "Stop" : "Preview"} ${person.name}`} onClick={() => dj.previewPerson(person.id)} className="grid size-11 shrink-0 place-items-center rounded-full bg-white text-black active:scale-95">
      {previewing ? <Pause className="size-5 fill-current" /> : <Play className="size-5 translate-x-px fill-current" />}
    </button>
  </div>;
}

/** In the order in which they came. */
const groups = (people: readonly HostPerson[]) => [...new Set(people.map(({ group }) => group))].map((group) => ({ group, people: people.filter((person) => person.group === group) }));

function PersonSheet({ dj }: { dj: HostApi }) {
  const { name } = dj.host, title = `Pick your ${name}`;
  return <Sheet label={title} onClose={() => { if (dj.previewing) dj.previewPerson(dj.previewing); dj.setSheet(null); }}>
    <Back title={title} onBack={() => dj.setSheet("menu")} />
    <div className="min-h-0 flex-1 overflow-y-auto px-3 pb-8">
      {groups(dj.people).map(({ group, people }) => <section key={group} aria-label={group || title}>
        {group && <h3 className="px-4 pt-4 pb-1 text-sm font-bold text-white/60">{group}</h3>}
        {people.map((person) => <PersonRow key={person.id} dj={dj} person={person} />)}
      </section>)}
      {!dj.canSpeak && <p className="px-4 pt-4 text-sm text-white/60">This browser can&apos;t speak, so the {name} will show what it says instead.</p>}
    </div>
  </Sheet>;
}

function HostScreen({ dj }: { dj: HostApi }) {
  const { name, colors: [color] } = dj.host;
  const hold = useRef<ReturnType<typeof setTimeout> | null>(null);
  const holding = useRef(false);
  const { state, orb } = dj;
  useEffect(() => {
    const key = (event: KeyboardEvent) => { if (event.key === "Escape" && !dj.sheet) dj.closeHost(); };
    document.addEventListener("keydown", key);
    const html = document.documentElement, previous = html.style.overflow;
    html.style.overflow = "hidden";
    return () => { document.removeEventListener("keydown", key); html.style.overflow = previous; };
  }, [dj]);
  const down = () => {
    holding.current = false;
    hold.current = setTimeout(() => { holding.current = true; dj.beginListen(); }, 420);
  };
  const up = () => {
    if (hold.current) clearTimeout(hold.current);
    if (holding.current) { holding.current = false; dj.endListen(); } else dj.setSheet("prompt");
  };
  const cancel = () => { if (hold.current) clearTimeout(hold.current); if (holding.current) { holding.current = false; dj.endListen(); } };
  const status = orb === "listening" ? (dj.transcript || "Listening…") : orb === "thinking" ? "Picking something for you…" : dj.caption || dj.message || dj.set;
  return <div role="dialog" aria-modal="true" aria-label={name} data-host-screen
    style={{ background: `radial-gradient(120% 80% at 50% 38%, ${shade(color, 1.13)} 0%, ${color} 55%, ${shade(color, .75)} 100%)` }}
    className="fixed inset-0 z-[95] flex flex-col text-white">
    <header className="flex items-center px-4 pt-[max(1rem,env(safe-area-inset-top))]">
      <button aria-label={`Minimize ${name}`} onClick={dj.closeHost} className="grid size-11 place-items-center rounded-full hover:bg-white/10"><ChevronDown className="size-7" /></button>
      <h1 className="flex-1 text-center text-base font-bold">{name}</h1>
      <button aria-label={`${name} options`} onClick={() => dj.setSheet("menu")} className="grid size-11 place-items-center rounded-full hover:bg-white/10"><MoreHorizontal className="size-6" /></button>
    </header>
    <div className="relative flex min-h-0 flex-1 flex-col items-center justify-center">
      <Orb state={orb} className="h-full max-h-[34rem] w-full max-w-[34rem]" />
      <p aria-live="polite" className={`absolute inset-x-8 bottom-2 mx-auto max-w-md text-center font-semibold text-balance ${orb === "listening" ? "text-xl" : "text-sm text-white/85"}`}>{status}</p>
    </div>
    <p className="mx-auto max-w-xs px-6 text-center text-xs leading-relaxed text-white/80">
      You&apos;re talking with an AI {name}. <button onClick={() => dj.setSheet("prompt")} className="underline underline-offset-2">Learn</button> how your data is managed and shared. Do not include sensitive data.
    </p>
    <div className="mt-5 flex items-center justify-center gap-7">
      <button aria-label="Previous" onClick={() => void dj.command({ action: "previous" })} className="grid size-12 place-items-center rounded-full text-white/55 hover:text-white active:scale-90"><SkipBack className="size-8 fill-current" /></button>
      <button aria-label={state.playing ? "Pause" : "Play"} onClick={() => void dj.command({ action: "toggle" })} className="grid size-[4.5rem] place-items-center rounded-full bg-white text-black shadow-lg active:scale-95">
        {state.playing ? <Pause className="size-8 fill-current" /> : <Play className="size-8 translate-x-0.5 fill-current" />}
      </button>
      <button aria-label="Next" onClick={() => void dj.command({ action: "next" })} className="grid size-12 place-items-center rounded-full text-white active:scale-90"><SkipForward className="size-8 fill-current" /></button>
    </div>
    <div className="flex items-center justify-between px-6 pt-4 pb-[max(1.5rem,env(safe-area-inset-bottom))]">
      <PlayerDevices className="grid size-12 place-items-center rounded-full text-white/85 hover:bg-white/10" />
      <button aria-label={`Talk to the ${name}. Tap to type, hold to speak.`} onPointerDown={down} onPointerUp={up} onPointerLeave={cancel} onPointerCancel={cancel}
        onContextMenu={(event) => event.preventDefault()} onKeyDown={(event) => { if (event.key === "Enter" || event.key === " ") { event.preventDefault(); dj.setSheet("prompt"); } }}
        className={`grid size-14 touch-none place-items-center rounded-full bg-[#0a3d52]/80 text-[#1be58a] select-none active:scale-95 ${orb === "listening" ? "ring-4 ring-[#1be58a]" : ""}`}>
        <HostLogo className="size-8" ring="#1be58a" />
      </button>
    </div>
  </div>;
}

/** The screen and sheets of whoever hosts the music. */
export function HostSheets() {
  const dj = useHosting();
  const mounted = useSyncExternalStore(() => () => undefined, () => true, () => false);
  if (!dj || !mounted) return null;
  return <>
    {dj.open && createPortal(<HostScreen dj={dj} />, document.body)}
    {dj.sheet === "prompt" && <PromptSheet dj={dj} />}
    {dj.sheet === "menu" && <MenuSheet dj={dj} />}
    {dj.sheet === "commentary" && <CommentarySheet dj={dj} />}
    {dj.sheet === "persona" && <PersonSheet dj={dj} />}
  </>;
}

export function HostButton({ className = "" }: { className?: string }) {
  const dj = useHosting();
  if (!dj) return null;
  return <button aria-label={`${dj.active ? "Open" : "Start"} ${dj.host.name}`} title={dj.host.name} onClick={dj.openHost}
    className={`grid size-11 shrink-0 place-items-center rounded-full hover:bg-hover ${dj.active ? "text-mint" : "text-muted hover:text-fg"} ${className}`}>
    <HostLogo className="size-6" />
  </button>;
}
