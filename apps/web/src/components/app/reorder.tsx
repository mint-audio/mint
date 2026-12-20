"use client";

import { GripVertical } from "lucide-react";
import { useEffect, useRef, useState, type KeyboardEvent, type PointerEvent } from "react";
import { flushSync } from "react-dom";
import { heldOrder, landing, moved, type Landing } from "@mint/client/reorder";

const EDGE = 64;
const handleClass = "grid size-11 shrink-0 cursor-grab touch-none place-items-center rounded-full text-muted hover:bg-elevated hover:text-fg focus-visible:outline-2 focus-visible:outline-mint active:cursor-grabbing";

const scrollerOf = (node: HTMLElement | null): HTMLElement => {
  for (let parent = node?.parentElement; parent; parent = parent.parentElement) {
    if (/auto|scroll/.test(getComputedStyle(parent).overflowY) && parent.scrollHeight > parent.clientHeight) return parent;
  }
  return document.scrollingElement as HTMLElement;
};

/**
 * Drag handles for the rows of one `<ol>`: every `<li>` in it is a row, in the order of `keys`. Draw the rows in the
 * returned `order`, which shows a drop at once, and put `handle(key, title)` in each. Arrow keys on a handle move too.
 * `onMove` may resolve to false, or throw, to put the song back.
 */
export function useReorder(keys: readonly string[], onMove: (key: string, landing: Landing) => unknown) {
  const [held, setHeld] = useState<{ id: number; order: readonly string[]; base: string; saving: number } | null>(null);
  const drops = useRef(0);
  const base = keys.join("\n");
  const order = held && (held.saving > 0 || held.base === base) ? heldOrder(keys, held.order) : keys;
  const live = useRef({ order, base, onMove });
  useEffect(() => { live.current = { order, base, onMove }; });
  const stop = useRef<(() => void) | null>(null);
  useEffect(() => () => stop.current?.(), []);
  // More songs at the end are fine mid-drag; any other change makes the measured places wrong.
  const before = useRef(base);
  useEffect(() => { if (!base.startsWith(before.current)) stop.current?.(); before.current = base; }, [base]);

  const drop = (from: number, to: number) => {
    const { order, onMove } = live.current, key = order[from], place = landing(order, from, to);
    if (!key || !place) return;
    const id = ++drops.current;
    flushSync(() => setHeld((old) => ({ id, order: moved(order, from, to), base: live.current.base, saving: (old?.saving ?? 0) + 1 })));
    void Promise.resolve().then(() => onMove(key, place)).catch(() => false).then((result) => {
      if (result === false) return setHeld(null);
      setHeld((old) => old && { ...old, base: live.current.base, saving: Math.max(0, old.saving - 1) });
      // The list normally catches up at once; if it never does, show it as it is.
      window.setTimeout(() => setHeld((old) => old?.id === id ? null : old), 4000);
    });
  };

  const start = (event: PointerEvent<HTMLButtonElement>) => {
    const row = event.currentTarget.closest("li"), list = row?.parentElement;
    if (!row || !list || event.button !== 0 || stop.current) return;
    event.preventDefault();
    event.stopPropagation();
    const rows = [...list.children] as HTMLElement[], from = rows.indexOf(row), boxes = rows.map((item) => item.getBoundingClientRect());
    const scroller = scrollerOf(list), page = scroller === document.scrollingElement;
    const origin = event.clientY, scrolled = scroller.scrollTop, size = boxes[from]!.height, target = event.currentTarget;
    let y = origin, to = from, frame = 0;
    const draw = () => {
      const view = page ? { top: 0, bottom: innerHeight } : scroller.getBoundingClientRect();
      const pull = y < view.top + EDGE ? y - view.top - EDGE : y > view.bottom - EDGE ? y - view.bottom + EDGE : 0;
      if (pull) scroller.scrollTop += Math.max(-18, Math.min(18, pull / 4));
      const shift = y - origin + scroller.scrollTop - scrolled, box = boxes[from]!;
      const middle = box.top + shift + box.height / 2;
      to = from;
      while (to < rows.length - 1 && middle > boxes[to + 1]!.top + boxes[to + 1]!.height / 2) to++;
      while (to > 0 && middle < boxes[to - 1]!.top + boxes[to - 1]!.height / 2) to--;
      rows.forEach((item, index) => {
        const by = index === from ? shift : index > from && index <= to ? -size : index < from && index >= to ? size : 0;
        item.style.transform = by ? `translateY(${by}px)` : "";
      });
      frame = requestAnimationFrame(draw);
    };
    const move = (next: globalThis.PointerEvent) => { if (next.pointerId === event.pointerId) y = next.clientY; };
    const finish = (save: boolean) => {
      cancelAnimationFrame(frame);
      stop.current = null;
      window.removeEventListener("pointermove", move); window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", cancel); window.removeEventListener("keydown", escape, true);
      for (const item of rows) { item.style.transform = ""; item.style.transition = ""; }
      row.classList.remove("reorder-lifted");
      if (save) drop(from, to);
    };
    const up = (next: globalThis.PointerEvent) => { if (next.pointerId === event.pointerId) finish(true); };
    const cancel = () => finish(false);
    const escape = (next: globalThis.KeyboardEvent) => { if (next.key === "Escape") { next.preventDefault(); next.stopPropagation(); finish(false); } };
    stop.current = cancel;
    target.focus({ preventScroll: true });
    for (const item of rows) if (item !== row) item.style.transition = matchMedia("(prefers-reduced-motion: reduce)").matches ? "" : "transform 160ms ease-out";
    row.style.transition = "none";
    row.classList.add("reorder-lifted");
    window.addEventListener("pointermove", move); window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", cancel); window.addEventListener("keydown", escape, true);
    frame = requestAnimationFrame(draw);
  };
  const step = (event: KeyboardEvent<HTMLButtonElement>, key: string) => {
    const by = event.key === "ArrowUp" ? -1 : event.key === "ArrowDown" ? 1 : 0;
    if (!by || stop.current) return;
    event.preventDefault();
    event.stopPropagation();
    const from = live.current.order.indexOf(key), button = event.currentTarget;
    drop(from, from + by);
    button.focus({ preventScroll: false });
  };
  const handle = (key: string, title: string) => <button type="button" aria-label={`Move ${title}`} title="Drag to move, or press the up and down arrows"
    className={handleClass} onPointerDown={start} onKeyDown={(event) => step(event, key)} onContextMenu={(event) => { event.preventDefault(); event.stopPropagation(); }}>
    <GripVertical className="size-4" aria-hidden />
  </button>;
  return { order, handle };
}
