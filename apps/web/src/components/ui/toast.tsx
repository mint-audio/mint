"use client";

import clsx from "clsx";
import * as React from "react";
import { createContext, useCallback, useContext, useEffect, useRef, useState, type ReactNode } from "react";

type ToastTone = "neutral" | "success" | "error";
type ToastAction = { label: string; onAction: () => void | Promise<void> };
type ToastRecord = { id: number; message: string; tone: ToastTone; action?: ToastAction; count: number };
const DURATION = { neutral: 5000, success: 4000, error: 9000 } as const;
type ToastContextValue = { showToast: (message: string, tone?: ToastTone, action?: ToastAction) => void };

const ToastContext = createContext<ToastContextValue | null>(null);

export function ToastProvider({ children }: { children: ReactNode }) {
  const [toasts, setToasts] = useState<ToastRecord[]>([]);
  const nextId = useRef(0);
  const toastsRef = useRef<ToastRecord[]>([]);
  const timers = useRef(new Map<number, ReturnType<typeof setTimeout>>());

  const dismiss = useCallback((id: number) => {
    const timer = timers.current.get(id);
    if (timer) clearTimeout(timer);
    timers.current.delete(id);
    toastsRef.current = toastsRef.current.filter((toast) => toast.id !== id);
    setToasts(toastsRef.current);
  }, []);

  const arm = useCallback((id: number, tone: ToastTone) => {
    const timer = timers.current.get(id);
    if (timer) clearTimeout(timer);
    timers.current.set(id, setTimeout(() => dismiss(id), DURATION[tone]));
  }, [dismiss]);

  const pause = (id: number) => {
    const timer = timers.current.get(id);
    if (timer) clearTimeout(timer);
    timers.current.delete(id);
  };

  // Repeats of a visible message fold into one toast with a count instead of stacking.
  const showToast = useCallback((message: string, tone: ToastTone = "neutral", action?: ToastAction) => {
    const existing = toastsRef.current.find((toast) => toast.message === message && toast.tone === tone && !action && !toast.action);
    if (existing) {
      toastsRef.current = toastsRef.current.map((toast) => toast.id === existing.id ? { ...toast, count: toast.count + 1 } : toast);
      setToasts(toastsRef.current);
      arm(existing.id, tone);
      return;
    }
    const id = ++nextId.current;
    const next = [...toastsRef.current, { id, message, tone, action, count: 1 }];
    for (const dropped of next.slice(0, -4)) { const timer = timers.current.get(dropped.id); if (timer) clearTimeout(timer); timers.current.delete(dropped.id); }
    toastsRef.current = next.slice(-4);
    setToasts(toastsRef.current);
    arm(id, tone);
  }, [arm]);

  const runAction = async (toast: ToastRecord) => {
    if (!toast.action) return;
    try {
      await toast.action.onAction();
      dismiss(toast.id);
    } catch (error) {
      console.error("Notification action failed", error);
      showToast(error instanceof Error ? error.message : "That action could not be completed. Try again.", "error");
    }
  };

  useEffect(() => () => {
    for (const timer of timers.current.values()) clearTimeout(timer);
    timers.current.clear();
  }, []);

  return (
    <ToastContext.Provider value={{ showToast }}>
      {children}
      <div aria-label="Notifications" className="pointer-events-none fixed bottom-28 right-4 z-[var(--z-toast)] flex w-[min(calc(100vw-2rem),24rem)] flex-col-reverse gap-2 sm:bottom-24 sm:right-6">
        {toasts.map((toast) => (
          <div
            key={toast.id}
            onMouseEnter={() => pause(toast.id)}
            onMouseLeave={() => arm(toast.id, toast.tone)}
            onFocus={() => pause(toast.id)}
            onBlur={() => arm(toast.id, toast.tone)}
            role={toast.tone === "error" ? "alert" : "status"}
            className={clsx(
              "pointer-events-auto flex min-h-12 items-center justify-between gap-3 rounded-surface bg-elevated px-4 py-3 text-sm text-fg shadow-raised",
              toast.tone === "success" && "ring-1 ring-success/50",
              toast.tone === "error" && "ring-1 ring-danger/60",
            )}
          >
            <span className="min-w-0 break-words">{toast.message}{toast.count > 1 && <span className="ml-2 rounded-full bg-hover px-2 py-0.5 text-xs font-semibold tabular-nums">×{toast.count}</span>}</span>
            <div className="flex shrink-0 items-center gap-1">
              {toast.action && <button type="button" onClick={() => void runAction(toast)} className="min-h-11 rounded-control px-3 font-semibold text-action hover:bg-hover">{toast.action.label}</button>}
              <button type="button" aria-label="Dismiss notification" onClick={() => dismiss(toast.id)} className="grid size-11 place-items-center rounded-control text-muted hover:bg-hover hover:text-fg">×</button>
            </div>
          </div>
        ))}
        {toasts.length > 1 && <button type="button" onClick={() => toasts.forEach((toast) => dismiss(toast.id))}
          className="pointer-events-auto min-h-11 self-end rounded-full bg-elevated px-4 text-xs font-semibold text-muted shadow-raised hover:text-fg">Clear all</button>}
      </div>
    </ToastContext.Provider>
  );
}

export function useToast() {
  const context = useContext(ToastContext);
  if (!context) throw new Error("useToast must be used within ToastProvider");
  return context;
}
