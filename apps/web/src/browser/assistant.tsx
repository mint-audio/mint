import { useCallback, useEffect, useRef, useState, useSyncExternalStore, type FormEvent } from "react";
import { ArrowUp, Check, History, Loader2, Plus, Sparkles, Square, Trash2, TriangleAlert, X } from "lucide-react";
import { askedDetails, createAssistant, ideas, type Request } from "@mint/client/assistant";
import { PlayerPanel } from "@/components/app/player-panels";
import { overlayOpen } from "@/lib/shortcuts";
import { navigate, usePathname } from "./navigation";
import { RichText } from "./rich-text";

export const mintRequest: Request = async <T,>(path: string, method = "GET", body?: unknown) => {
  const response = await fetch(path, { method, credentials: "same-origin", mode: "same-origin", cache: "no-store",
    ...(body === undefined ? {} : { headers: { "content-type": "application/json" }, body: JSON.stringify(body) }) });
  if (response.status === 401) window.dispatchEvent(new Event("mint:session-expired"));
  const answer = await response.json().catch(() => null) as (T & { error?: string }) | null;
  if (!response.ok || !answer) throw new Error(answer?.error ?? "Mint couldn’t be reached. Try again.");
  return answer;
};

const assistant = createAssistant(mintRequest, () => window.dispatchEvent(new Event("mint:music-changed")));
/** Whether the panel is open, and what is already written in it. */
let panel: { open: boolean; draft: string } = { open: false, draft: "" };
const watchers = new Set<() => void>();
const show = (next: Partial<typeof panel>) => { panel = { ...panel, ...next }; for (const watcher of watchers) watcher(); };
const usePanel = () => useSyncExternalStore((watcher) => { watchers.add(watcher); return () => { watchers.delete(watcher); }; }, () => panel, () => panel);

export const useAssistant = () => useSyncExternalStore(assistant.subscribe, assistant.get, assistant.get);
/** Opens a new conversation beside the page. With `send` the words go off at once. */
export function askMint(text = "", send = false) {
  if (text && !assistant.get().busy) assistant.fresh();
  show({ open: true, draft: send ? "" : text });
  if (send && text) void assistant.say(text, window.location.pathname + window.location.search);
}

const round = "grid size-11 shrink-0 place-items-center rounded-full focus-visible:outline-2 focus-visible:outline-mint disabled:opacity-40";

/** Nothing at all on a Mint without an assistant. */
export function AssistantButton({ wide = false }: { wide?: boolean }) {
  const { enabled, busy } = useAssistant(), { open } = usePanel();
  if (!enabled) return null;
  const toggle = () => open ? show({ open: false }) : askMint();
  return <button type="button" onClick={toggle} aria-expanded={open} aria-label="Ask Mint" title="Ask Mint (J)"
    className={wide ? `flex min-h-12 w-full items-center justify-center gap-4 rounded-xl px-2 text-sm font-semibold transition-colors lg:justify-start lg:px-4 ${open ? "bg-elevated text-fg" : "text-muted hover:bg-surface hover:text-fg"}`
      : `${round} text-muted hover:text-fg`}>
    {busy && !open ? <Loader2 className="size-5 animate-spin text-mint" aria-hidden /> : <Sparkles className="size-5" aria-hidden />}
    {wide && <span className="place-name hidden lg:inline">Ask Mint</span>}
  </button>;
}

export function AssistantHost() {
  const { enabled } = useAssistant(), { open } = usePanel();
  useEffect(() => { void assistant.load(); return () => { assistant.fresh(); show({ open: false, draft: "" }); }; }, []);
  useEffect(() => {
    if (!enabled) return;
    const key = (event: KeyboardEvent) => {
      const at = event.target;
      if (event.key.toLowerCase() !== "j" || event.metaKey || event.ctrlKey || event.altKey || event.defaultPrevented || overlayOpen()
        || at instanceof HTMLElement && (at.isContentEditable || at.matches("input:not([type=range]),textarea,select"))) return;
      event.preventDefault();
      if (panel.open) show({ open: false }); else askMint();
    };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, [enabled]);
  // The support page sends people here.
  useEffect(() => {
    if (!enabled || new URLSearchParams(window.location.search).get("ask") !== "1") return;
    navigate(window.location.pathname, true);
    askMint();
  }, [enabled]);
  const close = useCallback(() => show({ open: false }), []);
  return enabled && open ? <PlayerPanel title="Ask Mint" close={close} flush><Conversation /></PlayerPanel> : null;
}

function Conversation() {
  const state = useAssistant(), { draft } = usePanel(), path = usePathname();
  const [past, setPast] = useState(false);
  const end = useRef<HTMLDivElement>(null), box = useRef<HTMLTextAreaElement>(null);
  const page = path + (typeof window === "undefined" ? "" : window.location.search);
  const { messages, live, ask, busy, error, left } = state;
  useEffect(() => { end.current?.scrollIntoView({ block: "end" }); }, [messages.length, live?.text, live?.doing, ask, error]);
  useEffect(() => { box.current?.focus(); }, [draft, past]);
  const send = (text: string) => { show({ draft: "" }); void assistant.say(text, page).then((sent) => { if (!sent) show({ draft: text }); }); };
  const submit = (event: FormEvent) => { event.preventDefault(); if (draft.trim() && !busy) send(draft); };
  if (past) return <Past back={() => setPast(false)} />;
  return <>
    <div className="min-h-0 flex-1 overflow-y-auto px-5 py-4 scrollbar-thin" role="log" aria-label="Conversation" aria-busy={busy}>
      {!messages.length && !busy ? <div className="flex min-h-full flex-col justify-end gap-2">
        <span aria-hidden className="mb-2 grid size-14 place-items-center rounded-2xl bg-[linear-gradient(135deg,#3fe0a0,#1f8fff)] text-black shadow-raised"><Sparkles className="size-7" /></span>
        <h3 className="text-2xl font-extrabold tracking-tight">What can I do for you?</h3>
        <p className="mb-3 text-sm text-muted">Playlists, mixes, themes, questions about Mint. Say it your way.</p>
        {ideas(page).map((idea) => <button key={idea} type="button" onClick={() => send(idea)} className="rounded-2xl bg-elevated px-4 py-3 text-left text-sm font-semibold hover:bg-hover focus-visible:outline-2 focus-visible:outline-mint">{idea}</button>)}
      </div> : <div className="space-y-4 text-[15px]">
        {messages.map((said, at) => said.kind === "you" ? <p key={at} className="ml-10 w-fit justify-self-end whitespace-pre-wrap break-words rounded-2xl rounded-br-md bg-elevated px-4 py-2.5 select-text">{said.text}</p>
          : said.kind === "step" ? <p key={at} className="flex items-center gap-2 text-sm text-muted">{said.failed ? <X className="size-4 text-warn" aria-label="Didn’t work" /> : <Check className="size-4 text-mint" aria-hidden />}{said.text}</p>
          : said.trouble ? <p key={at} role="alert" className="flex gap-2 rounded-xl bg-warn/10 px-4 py-3 text-sm text-warn"><TriangleAlert className="mt-0.5 size-4 shrink-0" aria-hidden />{said.text}</p>
          : <RichText key={at} text={said.text} className="select-text" />)}
        {busy && (live?.text ? <RichText text={live.text} /> : <p className="flex items-center gap-2 text-sm text-muted" role="status"><Loader2 className="size-4 animate-spin text-mint" aria-hidden />{live?.doing || "Thinking"}…</p>)}
        {ask && !busy && <div role="group" aria-label="Mint asks" className="rounded-2xl border border-warn/40 bg-elevated p-4">
          <p className="font-bold">{ask.title}?</p>
          <dl className="mt-1 space-y-0.5 text-sm text-muted">{askedDetails(ask).map(({ name, value }) => <div key={name} className="flex gap-2"><dt>{name}</dt><dd className="min-w-0 truncate text-fg">{value}</dd></div>)}</dl>
          <div className="mt-3 flex gap-2"><button type="button" onClick={() => void assistant.answer(true)} className="min-h-11 flex-1 rounded-full bg-mint px-4 text-sm font-bold text-mint-ink hover:bg-mint-strong">Yes, do it</button>
            <button type="button" onClick={() => void assistant.answer(false)} className="min-h-11 flex-1 rounded-full bg-hover px-4 text-sm font-bold">No</button></div></div>}
        {error && <p role="alert" className="text-sm text-danger">{error}</p>}
      </div>}
      <div ref={end} />
    </div>
    <form onSubmit={submit} className="border-t border-line p-3">
      <div className="flex items-end gap-1 rounded-3xl bg-elevated p-1 pl-4 ring-1 ring-line/60 focus-within:ring-mint">
        <textarea ref={box} rows={1} maxLength={4000} aria-label="Message" placeholder="Ask for anything" value={draft} onChange={(event) => show({ draft: event.target.value })}
          onKeyDown={(event) => { if (event.key === "Enter" && !event.shiftKey && !event.nativeEvent.isComposing) submit(event); }}
          className="max-h-40 min-h-11 min-w-0 flex-1 resize-none bg-transparent py-2.5 text-[15px] outline-none [field-sizing:content] placeholder:text-faint" />
        {busy ? <button type="button" aria-label="Stop" onClick={() => void assistant.stop()} className={`${round} bg-hover`}><Square className="size-4 fill-current" aria-hidden /></button>
          : <button aria-label="Send" disabled={!draft.trim()} className={`${round} bg-mint text-mint-ink`}><ArrowUp className="size-5" aria-hidden /></button>}
      </div>
      <div className="mt-1 flex items-center text-xs text-muted">
        <button type="button" className="inline-flex min-h-11 items-center gap-1.5 rounded-full px-2 hover:text-fg" onClick={() => { setPast(true); void assistant.list(); }}><History className="size-4" aria-hidden />Earlier</button>
        {!!messages.length && <button type="button" className="inline-flex min-h-11 items-center gap-1.5 rounded-full px-2 hover:text-fg" onClick={() => assistant.fresh()}><Plus className="size-4" aria-hidden />New</button>}
        <span className="ml-auto px-2">{left <= 10 ? `${left} left today` : "It can be wrong. Check what matters."}</span></div>
    </form>
  </>;
}

function Past({ back }: { back: () => void }) {
  const { chats } = useAssistant();
  return <div className="min-h-0 flex-1 overflow-y-auto p-3">
    <button type="button" className="min-h-11 rounded-full px-3 text-sm font-semibold text-mint" onClick={back}>Back</button>
    {chats.length ? <ul>{chats.map((chat) => <li key={chat.id} className="flex items-center rounded-xl hover:bg-elevated">
      <button type="button" className="min-h-14 min-w-0 flex-1 px-3 text-left" onClick={() => { assistant.open(chat.id); back(); }}><span className="block truncate text-sm font-semibold">{chat.title}</span>
        <span className="block text-xs text-muted">{new Date(chat.at).toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" })}</span></button>
      <button type="button" aria-label={`Delete ${chat.title}`} className={`${round} text-muted hover:text-danger`} onClick={() => void assistant.forget(chat.id)}><Trash2 className="size-4" aria-hidden /></button></li>)}</ul>
      : <p className="px-3 py-4 text-sm text-muted">No conversations yet.</p>}
  </div>;
}
