import { createContext, useContext, useEffect, useRef, useState, useSyncExternalStore, type ReactNode } from "react";
import { useLivePlayer } from "@/components/app/player";
import { useRealtime } from "@/components/realtime";
import { useToast } from "@/components/ui/toast";
import { health } from "./health";
import { jamBridge, useJamBadge } from "@/lib/jam-bridge";
import { ImportStore, type ImportSnapshot } from "./import-store";

const Context = createContext<ImportStore | null>(null);
/** Exposed for rendering rows against a specific store (tests, previews). */
export const ImportStoreContext = Context;

/** Shares one catalog import store across search, artist and album pages for the signed-in member. */
export function ImportStoreProvider({ children }: { children: ReactNode }) {
  const player = useLivePlayer();
  const { showToast } = useToast();
  const command = player?.command;
  const { active: inJam, canControl } = useJamBadge();
  const [store] = useState(() => new ImportStore({ play: () => undefined, append: () => undefined }));
  useEffect(() => store.connect({
    play: (items) => void command?.({ action: "items", items }),
    append: (items) => inJam ? jamBridge.addFound(items.map((item) => item.id)) : void (async () => {
      for (const item of items) await command?.({ action: "add-to-queue", item });
    })(),
    onFailure: (_title, message) => showToast(message, "error"),
    report: (message) => health.error(message, { critical: true }),
    single: () => inJam && !canControl,
  }), [store, command, showToast, inJam, canControl]);
  useEffect(() => {
    store.resume();
    return () => store.dispose();
  }, [store]);
  useRealtime((event) => {
    if (event?.type === "track") store.trackUpdate(event.data.id, event.data.stage, event.data.progress);
  });
  const state = player?.state;
  const previous = useRef<{ id: string | null; time: number; duration: number }>({ id: null, time: 0, duration: 0 });
  const trackId = state?.track?.id ?? null;
  useEffect(() => {
    const last = previous.current;
    if (trackId !== last.id) {
      // A song ending on its own isn't the listener choosing something else.
      const natural = !!last.id && last.duration > 0 && last.time >= last.duration - 5;
      store.playerTrackChanged(trackId, natural, inJam);
    }
    previous.current = { id: trackId, time: state?.time ?? 0, duration: state?.duration ?? 0 };
  }, [store, trackId, state?.time, state?.duration, inJam]);
  return <Context.Provider value={store}>{children}</Context.Provider>;
}

export function useImportStore() {
  return useContext(Context);
}

const emptySnapshot: ImportSnapshot = { entries: {}, pendingPlay: null, waiting: null, pending: false, active: 0, linked: new Set() };
const subscribeNone = () => () => {};
const getEmpty = () => emptySnapshot;

export function useImports() {
  const store = useImportStore();
  return useSyncExternalStore(store?.subscribe ?? subscribeNone, store?.getSnapshot ?? getEmpty, store?.getSnapshot ?? getEmpty);
}
