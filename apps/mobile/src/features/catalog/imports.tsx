// The web's import store, shared: tap any song and it plays, adding it to Mint first if needed.
import React, { createContext, useContext, useEffect, useRef, useState, useSyncExternalStore, type ReactNode } from "react";
import type { AddSong, Client, Player, Track } from "../../types";
import { canControl } from "../../../../web/src/browser/jam-state";
import { JamContext, useSocialPlayer } from "../social/jam";
import type { Song } from "../discover/data";
import { ImportStore, type ImportSnapshot, type ImportSong } from "../../services/catalog";

export const importSong = (song: Song): ImportSong => ({
  videoId: song.videoId ?? null, title: song.title, artist: song.artist, thumbnail_url: song.thumb, importable: !!song.context,
  library: (song.listed ?? song.library ?? null) as ImportSong["library"],
});

/** Lets a menu or heart use a catalog song: it is added to Mint first, without touching what is playing. */
export function addSong(store: ImportStore | null, song: Song): AddSong | undefined {
  const { context } = song;
  if (!store || !song.videoId || !context) return undefined;
  return {
    id: () => store.ensureTrack(importSong(song), context),
    track: () => store.ensurePlayable(importSong(song), context).then(item => item as Track),
  };
}

const Context = createContext<ImportStore | null>(null);

export function ImportProvider({ client, player: own, notify, report, children }: {
  client: Client; player: Player; notify(text: string): void; /** Tells administrators about a fault in Mint. */ report?(message: string): void; children: ReactNode;
}) {
  const [store] = useState(() => new ImportStore({ play: () => undefined, append: () => undefined, fetcher: client.fetch }));
  // Songs found during a Jam belong in the Jam, like everything else that is played.
  const player = useSocialPlayer(own), session = useContext(JamContext);
  const live = useRef({ player, session, report });
  live.current = { player, session, report };
  useEffect(() => store.connect({
    play: items => live.current.player.play(items as Track[]),
    append: items => {
      const { player, session } = live.current;
      if (session?.jam) void session.add(items as Track[], { quiet: true });
      else items.forEach(item => player.enqueue(item as Track));
    },
    single: () => !!live.current.session?.jam && !canControl(live.current.session.jam),
    onFailure: (_title, message) => notify(message),
    report: message => live.current.report?.(message),
  }), [store, notify]);
  useEffect(() => {
    const unsubscribe = store.subscribe(() => live.current.player.holdAutoplay?.(store.getSnapshot().pending));
    store.resume();
    return () => { store.dispose(); unsubscribe(); };
  }, [store]);
  const jam = session?.jam, joined = useRef<string>(undefined);
  useEffect(() => {
    // A lost connection only hides the Jam for a while.
    if (!jam && client.offline?.()) return;
    // Songs still on their way were meant for this listener's own queue, or for a Jam that is over. A host brings theirs along.
    if (jam?.id !== joined.current && !jam?.isHost) store.stop();
    joined.current = jam?.id;
  }, [store, client, jam?.id]);
  const last = useRef({ id: null as string | null, position: 0, duration: 0 });
  const id = player.current?.id ?? null;
  useEffect(() => {
    const before = last.current;
    if (id !== before.id) store.playerTrackChanged(id, !!before.id && before.duration > 0 && before.position >= before.duration - 5, !!live.current.session?.jam);
    last.current = { id, position: player.position, duration: player.duration };
  }, [store, id, player.position, player.duration]);
  return <Context.Provider value={store}>{children}</Context.Provider>;
}

const empty: ImportSnapshot = { entries: {}, pendingPlay: null, waiting: null, pending: false, active: 0, linked: new Set() };
const none = () => () => {};
const getEmpty = () => empty;

export function useImportStore() {
  return useContext(Context);
}

/** Re-renders when any import changes. */
export function useImports() {
  const store = useImportStore();
  return useSyncExternalStore(store?.subscribe ?? none, store?.getSnapshot ?? getEmpty, store?.getSnapshot ?? getEmpty);
}
