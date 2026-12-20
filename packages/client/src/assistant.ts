/** The conversation with Mint's assistant, the same on every app. The server does the work; this follows along. */

export type Said = { kind: "you" | "mint" | "step"; text: string; trouble?: boolean; failed?: boolean };
/** Something that waits for a yes. */
export type Asked = { id: string; title: string; details: Record<string, unknown> };
type Live = { revision: number; text: string; doing: string };
type View = { id: string; messages: Said[]; ask: Asked | null; live: Live | null };
export type Chat = { id: string; title: string; at: string };
export type Request = <T>(path: string, method?: string, body?: unknown) => Promise<T>;

export type AssistantState = {
  /** Null until Mint says whether there is one. */ enabled: boolean | null;
  /** Messages left today. */ left: number;
  chat: string | null; messages: Said[]; ask: Asked | null; live: Live | null;
  /** From sending until the answer is whole. */ busy: boolean; error: string; chats: Chat[];
};
const empty = { chat: null, messages: [], ask: null, live: null, busy: false, error: "" };

const message = (failure: unknown) => failure instanceof Error && failure.message ? failure.message : "Mint couldn’t be reached. Try again.";

export function createAssistant(request: Request, /** Something may have changed in the library. */ changed: () => void = () => {}) {
  let state: AssistantState = { ...empty, enabled: null, left: 0, chats: [] };
  // Each conversation that is followed has a number, so an answer that comes late changes nothing.
  let following = 0;
  const listeners = new Set<() => void>();
  const set = (part: Partial<AssistantState>) => { state = { ...state, ...part }; for (const listener of listeners) listener(); };

  async function follow(chat: string) {
    const mine = ++following;
    let seen: number | undefined, failures = 0;
    while (mine === following) {
      try {
        const view = await request<View>(`/api/assistant/chats/${chat}${seen === undefined ? "" : `?seen=${seen}`}`);
        if (mine !== following) return;
        failures = 0;
        set({ chat, messages: view.messages, ask: view.ask, live: view.live, busy: !!view.live, error: "" });
        if (!view.live) { if (view.messages.some(({ kind }) => kind === "step")) changed(); return; }
        seen = view.live.revision;
        // The server answers at every new word; a short rest puts some words together.
        await new Promise((resolve) => setTimeout(resolve, 120));
      } catch (failure) {
        if (mine !== following) return;
        if (++failures > 4) { set({ busy: false, live: null, error: message(failure) }); return; }
        await new Promise((resolve) => setTimeout(resolve, 1000 * failures));
      }
    }
  }

  return {
    get: () => state,
    subscribe(listener: () => void) { listeners.add(listener); return () => { listeners.delete(listener); }; },
    async load() {
      try { const { enabled, left = 0 } = await request<{ enabled: boolean; left?: number }>("/api/assistant"); set({ enabled, left }); }
      catch { if (state.enabled === null) set({ enabled: false }); }
    },
    async list() {
      try { set({ chats: (await request<{ chats: Chat[] }>("/api/assistant/chats")).chats }); } catch { /* the list is an extra */ }
    },
    async say(text: string, page?: string) {
      const said = text.trim();
      if (!said || state.busy) return false;
      const before = state.messages;
      set({ busy: true, error: "", ask: null, messages: [...before, { kind: "you", text: said }] });
      try {
        const { chat } = await request<{ chat: string }>("/api/assistant/messages", "POST", { text: said, ...state.chat ? { chat: state.chat } : {}, ...page ? { page } : {} });
        set({ left: Math.max(0, state.left - 1) });
        void follow(chat);
        return true;
      } catch (failure) { set({ busy: false, messages: before, error: message(failure) }); return false; }
    },
    async answer(allow: boolean) {
      const { chat, ask } = state;
      if (!chat || !ask || state.busy) return;
      set({ busy: true, error: "" });
      try { await request(`/api/assistant/chats/${chat}/answer`, "POST", { id: ask.id, allow }); set({ ask: null }); void follow(chat); }
      catch (failure) { set({ busy: false, error: message(failure) }); }
    },
    async stop() {
      const { chat } = state;
      if (!chat) return;
      try { await request(`/api/assistant/chats/${chat}/stop`, "POST", {}); } catch (failure) { set({ error: message(failure) }); }
      void follow(chat);
    },
    open(chat: string) { set({ ...empty, chat, busy: true }); void follow(chat); },
    fresh() { following++; set(empty); },
    async forget(chat: string) {
      try { await request(`/api/assistant/chats/${chat}`, "DELETE"); } catch (failure) { set({ error: message(failure) }); return; }
      if (state.chat === chat) { following++; set(empty); }
      set({ chats: state.chats.filter(({ id }) => id !== chat) });
    },
  };
}
export type Assistant = ReturnType<typeof createAssistant>;

/** What to try first, by the page it is opened on. */
export function ideas(page = ""): string[] {
  if (/\/mix/.test(page)) return ["Mix my liked songs for a house party", "A mix that starts slow and ends wild", "Which of my songs go well together?"];
  if (/tab=stations/.test(page)) return ["Make a station for a late-night drive", "What would our listeners love but haven’t heard?", "Which stations are never played?"];
  if (/\/manage/.test(page)) return ["What needs my attention today?", "Go through the open reports", "Which downloads failed, and why?"];
  if (/settings/.test(page)) return ["Make a theme like a rainy night in Tokyo", "Why does my music sound quiet?", "How do I move my playlists here?"];
  if (/\/collection/.test(page)) return ["Add ten songs that fit this playlist", "Put this playlist in a better order", "Make a mix of it"];
  return ["Make a playlist for a long drive, nothing slow", "Play something I haven’t heard in a while", "Mix my liked songs for a party", "What have I played most this month?"];
}
/** How an asked-for step reads, without ids. */
export const askedDetails = (ask: Asked) => Object.entries(ask.details)
  .filter(([, value]) => ["string", "number", "boolean"].includes(typeof value) && !/^[0-9a-f-]{36}$/i.test(String(value)))
  .map(([key, value]) => ({ name: key.replace(/([A-Z])/g, " $1").replace(/^./, (first) => first.toUpperCase()), value: String(value).slice(0, 200) }));
