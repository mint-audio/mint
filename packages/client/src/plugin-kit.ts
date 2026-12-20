/** The kit for a plugin's own pages: everything such a page and Mint say to each other, in one file without any import.
 * Copy it into your plugin. Your page runs in a sealed frame, so it can't reach Mint or the internet itself: it asks here.
 *
 *   const mint = await openMint({ go: ({ page, item }) => show(page, item) });
 *   const list = await mint.call<{ plants: Plant[] }>("plants");
 *   mint.ready();
 *
 * docs/writing-plugins.md has an example, docs/feature-plugins.md the rules. */

/** Version of what is said here. Mint keeps speaking every version it ever spoke. */
export const APP_PAGE = 1;

export type AppPlace = { page: string; item?: string };
/** What somebody tapped an entry of yours on. `songs` are ids of Mint's library. */
export type AppTap = { action: string; page: string; about: { kind: "song" | "album" | "artist" | "playlist" | "liked" | "queue"; id?: string; title: string; songs?: string[] } };
export type AppSong = { id: string; title: string; artist: string; album?: string | null; /** It has a cover; `cover(id)` gets it. */ art: boolean };
export type AppList = { id: string; title: string; /** This member can change it. */ edit: boolean; /** Up to four names for `picture`. */ covers: string[] };
/** Sound of your own that plays. Mint pauses its player, shows this where its player is, and puts it on the lock screen. */
export type AppPlaying = {
  /** One sound, such as one mix. */ id: string; title: string; /** Where its name leads. */ page: string; item?: string;
  /** Seconds. */ length: number; at: number; playing: boolean; /** It will play, but is still loading. */ waiting?: boolean;
  /** 1 is as it was made. */ volume?: number; muted?: boolean;
  /** Whose turn it is from which second on. `hue` (0 to 359) colours that part of the bar. */
  songs?: (AppSong & { at: number; hue?: number })[];
  /** What the second line says from which second on. */ notes?: { at: number; text: string }[];
  /** How loud it is from start to end, 0 to 1, for the bar. At most 4000. */ loud?: number[];
  /** The same as one file, which the phone app needs for the lock screen: a path as in `call`. */ file?: string;
};
export type AppDo = { do: "play" | "pause" | "toggle" | "next" | "previous" | "close" } | { do: "seek"; at: number } | { do: "volume"; to: number } | { do: "mute"; on: boolean };
export type AppToast = { text: string; tone?: "neutral" | "success" | "error"; /** A button. The answer says whether it was pressed. */ button?: string };
/** A page of Mint's own. */
export type AppOpen = { to: "home" | "search" | "library" | "liked" } | { to: "song" | "album" | "artist" | "playlist"; id: string; title?: string };
/** One song, or a list; `flow` is an order where each song goes well into the next. `queue` is what comes next already. */
export type AppPlay = { song: AppSong } | { list: { kind: "liked" | "queue" } | { kind: "playlist"; id: string }; flow?: boolean };
export type AppHello = {
  version: number; place: AppPlace | null; /** Where this runs. A phone app has its own player and lock screen. */ inside: "browser" | "app";
  /** Beginning of the addresses for your sound and pictures. Use `fetch`, `media` and `picture` instead. */ media: string;
  /** What `keep` kept on this device. */ kept: Record<string, string>;
  /** Mint has an assistant that `assistant` can open. */ assistant: boolean;
  /** Your plugin may ask about the library: `library` in its `may`. */ library: boolean;
};

/** What Mint asks of your page. Leave out what it has no use for. */
export type AppHandlers = {
  /** Somebody opened one of your pages. Also called once at the start if one is open. */
  go?(place: AppPlace): void;
  /** Somebody tapped an entry of yours. Sound may be started in here. Without this, Mint opens the entry's page. */
  tap?(tap: AppTap): void;
  /** A button of the bar, the lock screen or the keyboard, for sound you told about with `playing`. */
  act?(act: AppDo): void;
  /** Whether somebody sees your page. Draw nothing while they don't; sound goes on. */
  shown?(on: boolean): void;
  /** How loud your sound may be while somebody speaks over it, from 0 to 1. */
  duck?(level: number): void;
  /** Mint's DJ would like a set that can start at once. It speaks over the beginning. Plugins with `dj` only. */
  dj?(): Promise<{ title: string; songs: { title: string; artist: string }[] } | null>;
  /** The way back of a phone: true when you did something with it. */
  back?(): boolean;
  /** Mint looks different now. The stylesheet is in place already. */
  look?(): void;
};

/** Something that didn't work, in words for the member. `body` is all that your program said. */
export class MintError extends Error {
  constructor(message: string, readonly status: number, readonly body: Record<string, unknown> = {}) { super(message); }
}

type Message = { n?: number; ask?: string; tell?: string; with?: unknown; is?: unknown; error?: { message: string; status: number; body?: Record<string, unknown> } };
/** What the frame wears: Mint's own stylesheets and everything a theme sets on the page. */
export type AppLook = { attributes: Record<string, string>; sheets: string[]; styles: string[]; pictures: Record<string, Blob> };
/** Where your page is in the window, in pixels. The frame is as large as the window, so that dialogs and widths are as in Mint. */
export type AppBox = { top: number; left: number; width: number; height: number };

const typing = (target: EventTarget | null) => target instanceof Element && !!target.closest("textarea,select,input:not([type=range]),[contenteditable=true],[role=menu],[role=listbox]");
const covering = () => !!document.querySelector("dialog[open],[role=menu],[aria-modal=true]");

export type Mint = Awaited<ReturnType<typeof openMint>>;

/** Waits for Mint and says hello. Call it once, when your page starts. */
export async function openMint(on: AppHandlers = {}) {
  const port = await new Promise<MessagePort>((resolve) => {
    const hear = (event: MessageEvent) => {
      if (event.source !== window.parent || (event.data as { mint?: unknown } | null)?.mint !== APP_PAGE || !event.ports[0]) return;
      removeEventListener("message", hear);
      resolve(event.ports[0]);
    };
    addEventListener("message", hear);
  });
  let count = 0, media = "", place: AppPlace | null = null;
  const waiting = new Map<number, { resolve(value: unknown): void; reject(error: Error): void }>();
  const send = (message: Message, transfer: Transferable[] = []) => port.postMessage(message, transfer);
  const tell = (name: string, what?: unknown) => send({ tell: name, with: what });
  const ask = <T>(name: string, what?: unknown) => new Promise<T>((resolve, reject) => { waiting.set(++count, { resolve: resolve as (value: unknown) => void, reject }); send({ n: count, ask: name, with: what }); });

  // ----- Mint's look -----
  const made = new Map<string, string>();
  const covers = new Map<string, Promise<string | null>>();
  let wearing = "", sheets = new Map<string, HTMLLinkElement>(), box: AppBox | null = null;
  // `--app-top`, `--app-left`, `--app-width` and `--app-height` for your stylesheet.
  const put = () => { for (const [side, size] of Object.entries(box ?? {})) document.documentElement.style.setProperty(`--app-${side}`, `${size}px`); };
  const look = async ({ attributes, sheets: wanted, styles, pictures }: AppLook) => {
    // Pictures a theme drew are Mint's own; here they need an address of their own.
    for (const [name, blob] of Object.entries(pictures)) if (!made.has(name)) made.set(name, URL.createObjectURL(blob));
    const own = (text: string) => text.replace(/blob:[^)"'\s]+/g, (name) => made.get(name) ?? name);
    const root = document.documentElement;
    for (const name of root.getAttributeNames()) if (!(name in attributes) && name !== "data-hidden") root.removeAttribute(name);
    for (const [name, value] of Object.entries(attributes)) root.setAttribute(name, own(value));
    put();
    // A theme may draw covers in its own way.
    const worn = JSON.stringify([attributes.class, attributes.style, attributes["data-theme"], styles]);
    if (worn !== wearing) { wearing = worn; covers.clear(); }
    const old = sheets, loading: Promise<unknown>[] = [];
    sheets = new Map(wanted.map((href) => {
      const known = old.get(href) ?? Object.assign(document.createElement("link"), { rel: "stylesheet", href });
      if (!old.has(href)) loading.push(new Promise((done) => { known.onload = known.onerror = done; }));
      return [href, known];
    }));
    for (const [href, link] of old) if (!sheets.has(href)) link.remove();
    document.querySelectorAll("style[data-mint]").forEach((style) => style.remove());
    // Before anything of the page's own, so that a plugin's stylesheet has the last word.
    document.head.prepend(...sheets.values(), ...styles.map((text) => { const style = document.createElement("style"); style.dataset.mint = ""; style.textContent = own(text); return style; }));
    await Promise.all(loading);
    on.look?.();
  };

  const shown = (is: boolean) => { document.documentElement.toggleAttribute("data-hidden", !is); on.shown?.(is); };
  const asked: Record<string, (what: never) => unknown> = {
    dj: () => on.dj?.() ?? null,
    tap: (tap: AppTap) => { on.tap?.(tap); return !!on.tap; },
    back: () => {
      // An open dialog or menu is closed first, as with Escape.
      if (covering()) { (document.activeElement ?? document.body).dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true })); document.querySelector<HTMLDialogElement>("dialog[open]")?.close(); return true; }
      return on.back?.() ?? false;
    },
  };
  const told: Record<string, (what: never) => void> = {
    go: (next: AppPlace) => { place = next; on.go?.(next); }, act: (act: AppDo) => on.act?.(act), shown, duck: (level: number) => on.duck?.(level),
    look: (next: AppLook) => void look(next), box: (next: AppBox) => { box = next; put(); }, media: (next: string) => { media = next; },
    // A key pressed outside of the frame that Mint has no use for.
    key: ({ type, ...key }: { type: "keydown" | "keyup"; key: string; code: string; repeat: boolean }) => { if (!covering()) window.dispatchEvent(new KeyboardEvent(type, { ...key, bubbles: true, cancelable: true })); },
  };
  // What Mint wants before your code has got its `mint` waits until it has.
  let early: (() => void)[] | null = [];
  const soon = (act: () => void) => { if (early) early.push(act); else act(); };
  const hello = await new Promise<AppHello>((resolve) => {
    port.onmessage = ({ data }: MessageEvent<Message>) => {
      if (data.tell === "hello") { const { look: first, ...rest } = data.with as AppHello & { look: AppLook; box: AppBox | null }; box = data.with ? (data.with as { box: AppBox | null }).box : null; media = rest.media; place = rest.place; void look(first).then(() => resolve(rest)); return; }
      if (data.tell) { soon(() => told[data.tell!]?.(data.with as never)); return; }
      if (data.ask && data.n) {
        const n = data.n;
        soon(() => void Promise.resolve().then(() => asked[data.ask!]?.(data.with as never)).then((is) => send({ n, is: is ?? null }), () => send({ n, is: null })));
        return;
      }
      const wait = waiting.get(data.n!);
      waiting.delete(data.n!);
      if (data.error) wait?.reject(new MintError(data.error.message, data.error.status, data.error.body)); else wait?.resolve(data.is);
    };
  });

  // ----- what the frame would otherwise keep from Mint -----
  let clicked = false, covered = false;
  window.addEventListener("pointerdown", () => { clicked = true; tell("touched"); }, true);
  // Mint's own keys work here as well, unless your page used them.
  window.addEventListener("keydown", (event) => {
    if (event.key === "Tab") clicked = false;
    if (event.defaultPrevented || typing(event.target) || covering()) return;
    const { target, key, code, shiftKey, ctrlKey, metaKey, altKey, repeat } = event, at = target instanceof Element ? target : null;
    if (code === "Space" && !clicked && at?.closest("button,summary,a,[role=button],[role=tab],[role=slider]")) return;
    if (key.startsWith("Arrow") && at?.closest("input,[role=slider],[role=tab],[role=radio]")) return;
    if (code === "Space" || (ctrlKey || metaKey) && key.toLowerCase() === "k") event.preventDefault();
    tell("key", { key, code, shiftKey, ctrlKey, metaKey, altKey, repeat });
  });
  // A dialog needs the whole window, also outside of your page.
  const watch = () => { if (covered !== covering()) { covered = !covered; tell("cover", covered); } };
  new MutationObserver(watch).observe(document.documentElement, { subtree: true, childList: true, attributes: true, attributeFilter: ["open", "role", "aria-modal"] });

  const address = (path: string) => new URL(media + path, location.href).href;
  const again = async () => { media = await ask<string>("media"); };
  const picture = (name: string) => {
    let known = covers.get(name);
    if (!known) covers.set(name, known = ask<Blob | null>("picture", name).then((blob) => blob && URL.createObjectURL(blob), () => { covers.delete(name); return null; }));
    return known;
  };
  const begun = new MessageChannel();
  begun.port1.onmessage = () => { begun.port1.close(); const waited = early ?? []; early = null; if (place) on.go?.(place); for (const act of waited) act(); };
  begun.port2.postMessage(null);
  return {
    hello,
    /** The open page, if one of yours is. */
    get place() { return place; },
    /** Shows your page. Until then Mint shows that it loads. */
    ready: () => tell("ready"),
    /** Asks your program: `call` in docs/feature-plugins.md. Rejects with a MintError that has words for the member. */
    call: <T>(path: string, method: "GET" | "POST" | "PUT" | "DELETE" = "GET", body?: unknown) => ask<T>("call", { path, method, body }),
    /** Gets a file or a piece of one from your program. Use a `range` header for pieces. */
    async fetch(path: string, init?: RequestInit) {
      const first = await fetch(address(path), init).catch((error: unknown) => { if (init?.signal?.aborted) throw error; return null; });
      if (first?.ok) return first;
      // The address was too old, or the connection was gone for a moment.
      await again();
      return fetch(address(path), init);
    },
    /** An address for `<audio>` and `<img>` that works for about an hour. */
    async media(path: string) { if (!(await fetch(address(path), { method: "HEAD" }).catch(() => null))?.ok) await again(); return address(path); },
    /** Opens one of your pages, with its own address. */
    go: (page: string, item?: string, replace = false) => tell("go", { page, item, replace }),
    /** Opens a page of Mint. */
    open: (open: AppOpen) => tell("open", open),
    toast: (toast: AppToast) => ask<boolean>("toast", toast),
    confirm: (question: { title: string; text?: string; yes?: string; danger?: boolean }) => ask<boolean>("confirm", question),
    /** Mint's menu of a song, at a place in your page. */
    songMenu: (song: AppSong, x: number, y: number) => tell("menu", { song, x, y }),
    /** Colours behind your page: of a song's cover, three of your own, or Mint's usual ones. */
    wash: (wash: { song: string } | { colors: [string, string, string] } | null) => tell("wash", wash),
    playing: (now: AppPlaying | null) => tell("playing", now),
    play: (play: AppPlay) => tell("play", play),
    /** Saves a file your program has, on this device. */
    save: (path: string, name: string) => tell("save", { path, name }),
    async copy(text: string) {
      const area = document.createElement("textarea"), focused = document.activeElement;
      area.value = text; area.readOnly = true; area.style.cssText = "position:fixed;inset:0 auto auto 0;opacity:0";
      (document.querySelector("dialog[open]") ?? document.body).append(area);
      area.select();
      let done = false;
      try { done = document.execCommand("copy"); } catch { /* Mint tries too */ }
      area.remove();
      if (focused instanceof HTMLElement) focused.focus();
      return done || ask<boolean>("copy", text);
    },
    /** Remembers a choice on this device. Nothing, or null, forgets it. At most 200 of them with 4000 letters each. */
    keep: (name: string, value: string | null) => { if (value === null) delete hello.kept[name]; else hello.kept[name] = value; tell("keep", { name, value }); },
    /** Opens Mint's assistant with a beginning. */
    assistant: (text: string) => tell("assistant", text),
    /** Address of a song's cover, or of a picture Mint named, as the theme shows it; null when there is none. Ask again
     * after `look`. `plain` is the cover as it is, to take a colour from. */
    cover: (song: string, plain = false) => picture(`${plain ? "plain" : "song"}:${song}`), picture,
    /** The member's library. Plugins with `library` in their `may` only. */
    library: {
      songs: (words = "") => ask<AppSong[]>("songs", words),
      playlists: () => ask<AppList[]>("playlists"),
      /** Lines with their time in milliseconds; empty when Mint has none with times. */
      words: (song: string) => ask<{ time: number; text: string }[]>("words", song),
      liked: (songs: string[]) => ask<string[]>("liked", songs),
      /** Likes a song or takes it back, and says so. Answers how it is now. */
      like: (song: { id: string; title: string }) => ask<boolean>("like", song),
      /** Lets the member put songs on a playlist. */
      addToPlaylist: (title: string, songs: string[]) => tell("add", { title, songs }),
      /** Something in the library changed because of you, such as a new playlist. */
      changed: () => tell("changed"),
    },
  };
}
