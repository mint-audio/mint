// Lock screen, notification and widget buttons (see plugins/withMintRemote.js). The engine handles previous and
// next itself unless a Jam registered onSkip. Only Android has the heart and the widget: the heart goes to whoever
// registered onLike, and the liked state is pushed back so the heart is filled or not.
import { Platform } from "react-native";
import { requireOptionalNativeModule } from "expo-modules-core";

type Native = { setMintLiked?(liked: boolean | null): void; mintOutput?(): { id: string; name: string } | null; mintWidgetClear?(): void; mintWidgetResume?(): boolean };
const native = Platform.OS !== "web" ? requireOptionalNativeModule<Native>("ExpoAudio") : null;
let likeHandler: (() => void) | undefined;
let leadHandler: ((command: "next" | "previous") => void) | undefined;
let skipHandler: ((command: "next" | "previous") => void) | undefined;

export const remote = {
  onLike(fn: () => void) {
    likeHandler = fn;
    return () => { if (likeHandler === fn) likeHandler = undefined; };
  },
  onSkip(fn: (command: "next" | "previous") => void) {
    skipHandler = fn;
    return () => { if (skipHandler === fn) skipHandler = undefined; };
  },
  /** Another device leads while this phone plays along, so next and previous are for that one. */
  onLead(fn: (command: "next" | "previous") => void) {
    leadHandler = fn;
    return () => { if (leadHandler === fn) leadHandler = undefined; };
  },
  /** A Jam decides what plays. */
  get inJam() { return !!skipHandler; },
  /** Returns false when the engine should act on the button itself. */
  press(command: string) {
    if (command === "like") { likeHandler?.(); return true; }
    const skip = skipHandler ?? leadHandler;
    if (!skip || (command !== "next" && command !== "previous")) return false;
    skip(command);
    return true;
  },
  /** null hides the heart. */
  setLiked(liked: boolean | null) { try { native?.setMintLiked?.(liked); } catch { /* older native build */ } },
  /** The headphones, speaker or car playing the music; the "output" command says when it changes. */
  output() { try { return native?.mintOutput?.() ?? undefined; } catch { return undefined; /* older native build */ } },
  /** Takes the last song off the widget after signing out. */
  clearWidget() { try { native?.mintWidgetClear?.(); } catch { /* older native build */ } },
  /** True once after Play on the widget had to open Mint first. */
  takeResume() { try { return native?.mintWidgetResume?.() ?? false; } catch { return false; } },
};
