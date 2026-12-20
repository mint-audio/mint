import type { ComponentType, ReactNode } from "react";
import type { Cover, StationKind } from "@mint/client/stations";
import { ArrowLeft } from "lucide-react";
import { adminPlaceOf } from "@/lib/app-routes";
import Link from "../link";
import { useSearchParams } from "../navigation";

export type AdminStation = {
  /** Mint chooses and refreshes the songs. */ automatic: boolean;
  id: string; kind: StationKind; title: string; subtitle: string; description: string; category: string; cover: Cover;
  total: number | null; published: boolean; updatedAt: string; saves: number; matched: number; missing: number; waiting: number;
};
export type DraftTrack = { title: string; artist: string; state?: "pending" | "matched" | "missing"; artworkUrl?: string | null };
export type Draft = Pick<AdminStation, "id" | "kind" | "title" | "subtitle" | "description" | "category" | "cover" | "published"> & { automatic?: boolean; tracks: DraftTrack[] };
export type Problem = { path: string; message: string };

/** A refusal that says exactly what to fix. */
export class StationError extends Error {
  constructor(message: string, readonly problems: Problem[] = []) { super(message); }
}

type Method = "GET" | "POST" | "PUT" | "DELETE";
export const call = <T,>(path = "", method: Method = "GET", data?: object) => ask<T>(`/api/admin/stations${path}`, method, data);

/** Asks Mint something it may refuse with a list of problems. */
export async function ask<T>(url: string, method: Method = "GET", data?: object): Promise<T> {
  const response = await fetch(url, { method, credentials: "same-origin", mode: "cors", cache: "no-store",
    ...(data ? { headers: { "content-type": "application/json" }, body: JSON.stringify(data) } : {}) });
  if (response.status === 401) window.dispatchEvent(new Event("mint:session-expired"));
  const body = await response.json().catch(() => null) as (T & { error?: string; problems?: Problem[] }) | null;
  if (!response.ok || !body) throw new StationError(body?.error ?? `Request failed (${response.status})`, body?.problems);
  return body;
}

export const focus = "focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-action";
const button = `inline-flex min-h-11 items-center justify-center gap-2 rounded-full text-sm transition active:scale-[.98] disabled:cursor-not-allowed disabled:opacity-50 ${focus}`;
export const primary = `${button} bg-action px-5 font-bold text-action-ink hover:bg-action-strong`;
export const secondary = `${button} bg-elevated px-4 font-semibold text-fg ring-1 ring-line/60 hover:bg-hover`;
export const ghost = `${button} px-4 font-semibold text-muted hover:bg-elevated hover:text-fg`;
export const iconButton = `grid size-11 shrink-0 place-items-center rounded-full text-muted transition hover:bg-elevated hover:text-fg disabled:opacity-30 ${focus}`;
export const field = `block w-full rounded-xl bg-bg/60 px-4 py-3 text-[15px] text-fg placeholder:text-faint/70 ring-1 ring-line/60 transition hover:ring-faint/60 ${focus}`;
export const panel = "rounded-2xl border border-line/50 bg-surface/60 p-5 sm:p-6";

export const danger = `${button} px-4 font-semibold text-danger ring-1 ring-danger/40 hover:bg-danger/10`;
/** A filled button for the one step that can't be undone. */
export const dangerFill = `${button} bg-danger px-5 font-bold text-bg hover:bg-danger/85`;
export const card = "rounded-2xl border border-line/50 bg-surface p-5 sm:p-6";
const heroBackground = (tone: "action" | "danger") => `radial-gradient(120% 140% at 0% 0%, color-mix(in oklab, var(--color-${tone}) 22%, transparent), transparent 55%), radial-gradient(90% 120% at 100% 0%, color-mix(in oklab, var(--color-action) 10%, transparent), transparent 60%), var(--color-surface)`;

/** The one header every admin page uses: icon tile, title, a line about the page, then badges and actions. */
export function AdminHeader({ icon: Icon, title, description, actions, children, tone = "action", className = "", level = 1 }: {
  icon: ComponentType<{ className?: string; "aria-hidden"?: boolean }>; title: ReactNode; description?: ReactNode;
  actions?: ReactNode; children?: ReactNode; tone?: "action" | "danger"; className?: string; /** 2 where the page already has its own h1. */ level?: 1 | 2;
}) {
  const Heading = level === 1 ? "h1" : "h2";
  return <><AdminBack /><header className={`relative rounded-3xl border border-line/50 p-5 sm:p-8 ${className}`} style={{ background: heroBackground(tone) }}>
    <div className="flex flex-wrap items-start gap-4">
      <span className={`grid size-12 shrink-0 place-items-center rounded-2xl shadow-lg sm:size-14 ${tone === "danger" ? "bg-danger text-bg" : "bg-action text-action-ink"}`}><Icon className="size-6 sm:size-7" aria-hidden /></span>
      <div className="min-w-0 flex-1 basis-56">
        <Heading className="text-3xl font-extrabold tracking-tight [overflow-wrap:anywhere] sm:text-4xl">{title}</Heading>
        {description && <div className="mt-2 max-w-2xl text-sm text-muted sm:text-base">{description}</div>}
        {children && <div className="mt-4 flex flex-wrap items-center gap-2">{children}</div>}
      </div>
      {actions && <div className="flex flex-wrap items-center gap-2">{actions}</div>}
    </div>
  </header></>;
}

/** From a section that has no place of its own in the menu to the page it opens from. */
function AdminBack() {
  const tab = useSearchParams().get("tab"), place = adminPlaceOf(tab);
  if (!tab || tab.toLowerCase() === place || place !== "more" && place !== "plugins") return null;
  return <Link href={`/app/manage?tab=${place}`} className="inline-flex min-h-11 items-center gap-2 text-sm font-semibold text-muted hover:text-fg"><ArrowLeft className="size-4" aria-hidden />{place === "more" ? "More" : "Plugins"}</Link>;
}

/** A small status pill with a dot. */
export function Badge({ tone = "muted", children, title, pulse }: { tone?: "action" | "warn" | "danger" | "muted"; children: ReactNode; title?: string; pulse?: boolean }) {
  const look = { action: "bg-action/15 text-action", warn: "bg-warn/15 text-warn", danger: "bg-danger/15 text-danger", muted: "bg-elevated text-muted" }[tone];
  return <span title={title} className={`inline-flex items-center gap-1.5 rounded-full px-2.5 py-1 text-xs font-semibold ${look}`}>
    {tone !== "muted" && <span className={`size-1.5 rounded-full bg-current ${pulse ? "animate-pulse motion-reduce:animate-none" : ""}`} aria-hidden />}{children}</span>;
}

export function Field({ label, hint, children }: { label: string; hint?: string; children: ReactNode }) {
  return <label className="block"><span className="mb-2 flex justify-between gap-2 text-xs font-bold text-muted">{label}{hint && <span className="font-normal text-faint">{hint}</span>}</span>{children}</label>;
}

export function Problems({ error }: { error: StationError }) {
  return <div role="alert" className="rounded-2xl border border-danger/40 bg-danger/10 p-4 text-sm">
    <p className="font-semibold text-danger">{error.message}</p>
    {!!error.problems.length && <ul className="mt-3 max-h-72 space-y-2 overflow-y-auto">{error.problems.map((problem, key) => <li key={key} className="flex flex-wrap gap-x-2">
      <code className="rounded bg-bg/60 px-1.5 py-0.5 font-mono text-xs text-warn">{problem.path}</code><span className="text-fg/90">{problem.message}</span></li>)}</ul>}
  </div>;
}

/** What to tell an AI whose answer was refused. */
export const problemsFor = (error: StationError) => `Mint refused your answer. Fix every problem below and answer with the complete JSON again, with nothing else around it.\n\n${error.problems.map((problem) => `- ${problem.path}: ${problem.message}`).join("\n")}`;
export const asError = (failure: unknown) => failure instanceof StationError ? failure : new StationError(failure instanceof Error ? failure.message : "Try again.");
