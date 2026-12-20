/** What happens when something of a feature is pressed. Both apps hand in what they can do; the order of things, asking
 * first, and pressing only once are the same everywhere. */
import { readReply, type Act, type Ask, type FieldValues, type MintPlace, type Screen, type Sheet, type SongRef, type Tap } from "./feature-ui";
import { featureActPath, type ActAbout, type ActBody, type ActFrom, type Feature } from "./features";

/** What an app does for a feature. */
export type FeatureHands = {
  feature: Pick<Feature, "id" | "name">; from: ActFrom; about?: ActAbout;
  /** The app's look, as `featureLook` says it: an answer may hold a page. */ look?: string;
  request(path: string, method?: string, body?: unknown): Promise<unknown>;
  /** A short message. With `open` it offers to go there. */ say(message: string, failed?: boolean, open?: () => void): void;
  ask(ask: Ask): Promise<boolean>;
  /** `instead` of the page it was pressed on. */ page(page: string, item?: string, instead?: boolean): void; open(place: MintPlace): void; album(id: string): void; artist(id: string): void;
  web(url: string): void; play(songs: SongRef[], at: number): unknown; queue(songs: SongRef[]): unknown;
  /** Makes a playlist of the member's and answers with how to open it. */ playlist(name: string, songs: string[]): Promise<() => void>;
  /** Null when the device already said so itself. */ copy(text: string): Promise<boolean | null>; /** The web address of a page of this feature. */ link(page: string, item?: string): string;
  sheet(sheet: Sheet): void; /** Closes the sheet. */ close(): void;
  /** Shows a page without asking again. */ show(screen: Screen): void; reload(): unknown;
  /** Offline, only what needs no plugin works. */ offline?: boolean;
};
/** How a press went. A message about one field belongs under it. */
export type Sent = { ok: true } | { ok: false; error: string; field?: string };
export const FEATURE_LATER = "That didn’t work. Try again.";

const press = () => globalThis.crypto?.randomUUID?.() ?? "10000000-1000-4000-8000-100000000000".replace(/[018]/g, (digit) => (Number(digit) ^ Math.random() * 16 >> Number(digit) / 4).toString(16));
const trouble = (error: unknown) => error instanceof Error && error.message ? error.message : FEATURE_LATER;

/** Runs the buttons of one page, panel or card. `hands` is asked anew each time, so it may change while this stays. */
export function createFeatureRun(hands: () => FeatureHands, makeId: () => string = press) {
  const busy = new Set<string>(), watchers = new Set<() => void>();
  let version = 0;
  const changed = () => { version++; for (const watcher of [...watchers]) watcher(); };

  async function go(tap: Tap): Promise<Sent> {
    const does = hands();
    switch (tap.do) {
      case "page": does.page(tap.page, tap.item, tap.instead); break;
      case "open": does.open(tap.open); break;
      case "album": does.album(tap.id); break;
      case "artist": does.artist(tap.id); break;
      case "web": does.web(tap.url); break;
      case "play": await does.play(tap.songs, tap.at); break;
      case "queue": await does.queue(tap.songs); break;
      case "playlist": { const open = await does.playlist(tap.name, tap.songs); does.say(`“${tap.name}” is in Your Library`, false, open); break; }
      case "copy": case "link": {
        const copied = await does.copy(tap.do === "copy" ? tap.text : does.link(tap.page, tap.item));
        if (copied !== null) does.say(copied ? tap.do === "copy" ? "Copied" : "Link copied" : "Couldn’t copy that.", !copied);
        break;
      }
      case "sheet": does.sheet(tap.sheet); break;
      case "act": return send(tap);
    }
    return { ok: true };
  }
  async function send({ act, with: more, ask }: Act, input?: FieldValues): Promise<Sent> {
    const does = hands();
    if (ask && !await does.ask(ask)) return { ok: true };
    const body: ActBody = { act, ...(more ? { with: more } : {}), ...(input ? { input } : {}), from: does.from, ...(does.about ? { about: does.about } : {}), press: makeId() };
    const reply = readReply(await does.request(featureActPath(does.feature.id, does.look), "POST", body)), now = hands();
    if (reply.say) now.say(reply.say);
    if (reply.close) now.close();
    if (reply.screen) now.show(reply.screen);
    else if (reply.refresh) void now.reload();
    for (const tap of reply.do) await go(tap);
    return { ok: true };
  }
  /** One at a time for each `key`: a second press while the first waits does nothing. */
  async function once(key: string, run: () => Promise<Sent>): Promise<Sent | null> {
    if (busy.has(key)) return null;
    busy.add(key); changed();
    try { return await run(); }
    catch (error) {
      const field = (error as { field?: unknown } | null)?.field;
      return { ok: false, error: trouble(error), ...(typeof field === "string" ? { field } : {}) };
    } finally { busy.delete(key); changed(); }
  }
  return {
    busy: (key: string) => busy.has(key),
    subscribe: (watcher: () => void) => { watchers.add(watcher); return () => { watchers.delete(watcher); }; },
    version: () => version,
    /** A button, a card, a row or a spot. */
    async press(key: string, tap: Tap) {
      const sent = await once(key, () => go(tap));
      if (sent && !sent.ok) hands().say(sent.error, true);
    },
    /** A form or a switch, which shows itself what went wrong. Null when it was already on its way. */
    send: (key: string, act: Act, input: FieldValues) => once(key, () => send(act, input)),
  };
}
export type FeatureRun = ReturnType<typeof createFeatureRun>;
/** Whether a tap works without reaching the plugin. */
export const tapWorksOffline = (tap: Tap) => ["open", "copy", "link", "sheet", "page", "play", "queue"].includes(tap.do);
