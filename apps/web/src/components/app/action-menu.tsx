"use client";

import clsx from "clsx";
import { MoreHorizontal } from "lucide-react";
import React, { useCallback, useEffect, useLayoutEffect, useRef, useState, type KeyboardEvent, type MouseEvent, type ReactNode } from "react";
import { createPortal } from "react-dom";

export type ActionMenuItem = { label: string; onSelect: () => void; danger?: boolean; disabled?: boolean };
type Point = { x: number; y: number };

const itemClass = "flex min-h-11 w-full items-center rounded px-3 text-left text-sm hover:bg-hover focus:bg-hover focus-visible:outline-none disabled:opacity-40";

/** True for the keys that open a context menu from the keyboard (ContextMenu, Shift+F10). */
export function isContextMenuKey(event: { key: string; shiftKey: boolean }) {
  return event.key === "ContextMenu" || (event.shiftKey && event.key === "F10");
}

/**
 * A menu anchored at a point (the cursor for right-click, the trigger for "⋯"). Closes on Escape, Tab,
 * outside clicks, scrolling and resizing; arrow keys, Home and End move between items.
 */
export function ActionMenu({ label, items, point, onClose, returnTo }: {
  label: string; items: ActionMenuItem[]; point: Point; onClose: () => void; returnTo?: HTMLElement | null;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const [position, setPosition] = useState({ left: point.x, top: point.y });
  const close = useCallback((restore = true) => {
    onClose();
    if (restore && returnTo?.isConnected) returnTo.focus({ preventScroll: true });
  }, [onClose, returnTo]);
  useLayoutEffect(() => {
    const menu = ref.current;
    if (!menu) return;
    setPosition({
      left: Math.max(8, Math.min(point.x, window.innerWidth - menu.offsetWidth - 8)),
      top: Math.max(8, Math.min(point.y, window.innerHeight - menu.offsetHeight - 8)),
    });
    menu.querySelector<HTMLButtonElement>('[role="menuitem"]:not(:disabled)')?.focus({ preventScroll: true });
  }, [point]);
  useEffect(() => {
    const menu = ref.current;
    if (!menu) return;
    const outside = (event: Event) => { if (!menu.contains(event.target as Node)) close(false); };
    const scroll = (event: Event) => { if (!menu.contains(event.target as Node)) close(false); };
    const resize = () => close(false);
    document.addEventListener("pointerdown", outside, true);
    document.addEventListener("contextmenu", outside, true);
    window.addEventListener("scroll", scroll, true);
    window.addEventListener("resize", resize);
    return () => {
      document.removeEventListener("pointerdown", outside, true);
      document.removeEventListener("contextmenu", outside, true);
      window.removeEventListener("scroll", scroll, true);
      window.removeEventListener("resize", resize);
    };
  }, [close]);
  const keyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (event.key === "Escape") { event.preventDefault(); event.stopPropagation(); close(); return; }
    if (event.key === "Tab") { event.preventDefault(); close(); return; }
    const buttons = Array.from(event.currentTarget.querySelectorAll<HTMLButtonElement>('[role="menuitem"]:not(:disabled)'));
    if (!buttons.length || !["ArrowDown", "ArrowUp", "Home", "End"].includes(event.key)) return;
    event.preventDefault();
    const index = buttons.indexOf(document.activeElement as HTMLButtonElement);
    const next = event.key === "Home" ? 0 : event.key === "End" ? buttons.length - 1
      : (index + (event.key === "ArrowDown" ? 1 : -1) + buttons.length) % buttons.length;
    buttons[next]?.focus();
  };
  return createPortal(<div ref={ref} role="menu" aria-label={label} style={position} onKeyDown={keyDown}
    onContextMenu={(event) => event.preventDefault()}
    className="fixed z-[110] max-h-[calc(100dvh-16px)] w-60 overflow-y-auto rounded-lg bg-elevated p-1.5 text-fg shadow-[0_14px_40px_-8px_#000] ring-1 ring-line">
    {items.map((item, index) => <button key={`${item.label}:${index}`} type="button" role="menuitem" disabled={item.disabled}
      className={clsx(itemClass, item.danger ? "text-danger" : "text-fg")}
      onClick={() => { close(); item.onSelect(); }}>{item.label}</button>)}
  </div>, document.body);
}

/**
 * Right-click, Shift+F10/ContextMenu key and "⋯" support for one target. Spread `targetProps` on the row or
 * tile, render `trigger` where the "⋯" button belongs and `menu` anywhere.
 */
export function useActionMenu(label: string, items: ActionMenuItem[] | (() => ActionMenuItem[])) {
  const [open, setOpen] = useState<{ point: Point; returnTo: HTMLElement | null; items: ActionMenuItem[] } | null>(null);
  const show = useCallback((point: Point, returnTo: HTMLElement | null) => {
    const list = typeof items === "function" ? items() : items;
    if (list.length) setOpen({ point, returnTo, items: list });
  }, [items]);
  const onClose = useCallback(() => setOpen(null), []);
  const targetProps = {
    onContextMenu: (event: MouseEvent<HTMLElement>) => {
      if ((event.target as HTMLElement).closest("input,textarea,select,[contenteditable=true],[role=menu]")) return;
      event.preventDefault(); event.stopPropagation();
      const focusable = event.currentTarget.querySelector<HTMLElement>("a,button") ?? event.currentTarget;
      show({ x: event.clientX, y: event.clientY }, focusable);
    },
    onKeyDown: (event: KeyboardEvent<HTMLElement>) => {
      if (!isContextMenuKey(event) || (event.target as HTMLElement).closest("input,textarea,select,[contenteditable=true],[role=menu]")) return;
      event.preventDefault(); event.stopPropagation();
      const rect = (event.target as HTMLElement).getBoundingClientRect();
      show({ x: rect.left + 16, y: rect.bottom }, event.target as HTMLElement);
    },
  };
  const trigger = (props: { className?: string; title?: string } = {}) => <MoreButton label={`More options for ${label}`} expanded={!!open}
    className={props.className} onOpen={(button) => { const rect = button.getBoundingClientRect(); show({ x: rect.left, y: rect.bottom + 4 }, button); }} />;
  const menu: ReactNode = open && <ActionMenu label={`Actions for ${label}`} items={open.items} point={open.point} returnTo={open.returnTo} onClose={onClose} />;
  return { targetProps, trigger, menu, open: show };
}

/** The "⋯" button: always visible on touch screens and narrow layouts, revealed on hover/focus on desktop. */
export function MoreButton({ label, onOpen, expanded, className }: {
  label: string; onOpen: (button: HTMLButtonElement) => void; expanded?: boolean; className?: string;
}) {
  return <button type="button" aria-label={label} title="More options" aria-haspopup="menu" aria-expanded={expanded}
    onClick={(event) => { event.preventDefault(); event.stopPropagation(); onOpen(event.currentTarget); }}
    className={clsx("grid size-11 shrink-0 place-items-center rounded-full text-muted transition-opacity hover:bg-hover hover:text-fg",
      "focus-visible:opacity-100 focus-visible:outline-2 focus-visible:outline-mint",
      "sm:opacity-0 sm:group-hover:opacity-100 sm:group-focus-within:opacity-100 [@media(hover:none)]:opacity-100",
      expanded && "sm:opacity-100", className)}>
    <MoreHorizontal className="size-5" aria-hidden />
  </button>;
}
