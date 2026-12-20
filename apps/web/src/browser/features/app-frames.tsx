import { useCallback, useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import type { AppOpen, AppPlay } from "@mint/client/app-page";
import { albumPath, artistPath } from "@mint/client/links";
import { artworkUrl } from "@mint/client/wrapped";
import { useLike } from "@/components/app/like-button";
import { likesStore } from "@/components/app/likes-store";
import { usePlayer } from "@/components/app/player";
import { openPlaylistPicker } from "@/components/app/playlist-picker";
import { ConfirmDialog } from "@/components/ui/confirm-dialog";
import { useToast } from "@/components/ui/toast";
import { trackPlayerItem } from "@/lib/player-protocol";
import { keyFocus } from "@/lib/shortcuts";
import { askMint, useAssistant } from "../assistant";
import { navigate } from "../navigation";
import { apps, useApps, type Services } from "./apps";
import { useFeatures } from "./api";

const openPage = (open: AppOpen) => navigate(open.to === "home" ? "/app" : open.to === "search" ? "/app/search" : open.to === "library" ? "/app/collection" : open.to === "liked" ? "/app/collection?tab=likes"
  : open.to === "playlist" ? `/app/collection/${open.id}` : open.to === "song" ? `/app/song/${open.id}` : open.to === "album" ? albumPath(open.id) : open.to === "artist" ? artistPath(open.id) : "/app");

/** Everything a page of a plugin can ask of the app around it. `own` are the phone app's own ways. */
export function useAppServices(own?: Partial<Services>) {
  const player = usePlayer(), { showToast } = useToast(), { enabled } = useAssistant();
  const [question, setQuestion] = useState<{ title: string; text?: string; yes: string; danger: boolean; done: (yes: boolean) => void } | null>(null);
  const [liking, setLiking] = useState<{ id: string; title: string; done: (liked: boolean) => void } | null>(null);
  const latest = useRef({ player, showToast, own });
  useEffect(() => { latest.current = { player, showToast, own }; });
  useEffect(() => {
    const play = (play: AppPlay) => {
      const { player } = latest.current;
      if (!player) return;
      if ("song" in play) void player.command({ action: "play", item: trackPlayerItem({ ...play.song, album: play.song.album ?? null, artworkUrl: play.song.art ? artworkUrl(play.song.id) : "" }) });
      else if (play.list.kind === "queue") { if (play.flow) void player.command({ action: "mix" }); }
      else void player.command({ action: "collection", collection: play.list.kind === "playlist" ? { kind: "playlist", id: play.list.id } : { kind: "native-liked", id: "" }, ...(play.flow ? { shuffle: true, mix: true } as const : { shuffle: false } as const) });
    };
    const services: Services = {
      toast: (text, tone, button) => latest.current.showToast(text, tone, button),
      confirm: (next) => new Promise((done) => setQuestion({ ...next, done })),
      like: (song) => new Promise((done) => setLiking({ ...song, done })),
      menu: (song, x, y) => latest.current.player?.menu(trackPlayerItem({ ...song, album: song.album ?? null, artworkUrl: song.art ? artworkUrl(song.id) : "" }), { x, y }),
      add: (title, songs) => openPlaylistPicker({ title, trackIds: async () => songs, knownTrackIds: songs.length === 1 ? songs : undefined, nameNewAfterTitle: songs.length === 1 }),
      play, open: openPage,
      save: (address, _, name) => { const link = document.createElement("a"); link.href = address; link.download = name; link.click(); },
      assistant: enabled ? askMint : null, ...latest.current.own,
    };
    apps.services = services;
    return () => { if (apps.services === services) apps.services = null; };
  }, [enabled]);
  return <>
    <ConfirmDialog open={!!question} title={question?.title ?? ""} description={question?.text ?? ""} confirmLabel={question?.yes ?? "OK"} tone={question?.danger ? "danger" : "primary"} onClose={() => { question?.done(false); setQuestion(null); }} onConfirm={() => { question?.done(true); setQuestion(null); }} />
    {liking && <Like key={liking.id} {...liking} over={() => setLiking(null)} />}
  </>;
}

/** A like from inside a page goes the same way as any heart of Mint's. */
function Like({ id, title, done, over }: { id: string; title: string; done: (liked: boolean) => void; over: () => void }) {
  const { toggle } = useLike({ trackId: id }, title), once = useRef(false);
  useEffect(() => {
    if (once.current) return;
    once.current = true;
    void likesStore().load().then(() => toggle()).finally(() => { done(likesStore().isLiked({ trackId: id })); over(); });
  // Only this one press.
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  return null;
}

/** The frames themselves. They are as large as the window, so that a page has the widths of Mint and its dialogs the whole
 * window; only what lies over Mint's own page is let through. Nothing is drawn until a page is needed. */
export function AppFrames({ children }: { children?: ReactNode }) {
  const { frames, shown } = useApps(), place = useRef<HTMLSpanElement>(null), [box, setBox] = useState<DOMRect | null>(null), any = frames.length > 0;
  useLayoutEffect(() => {
    const content = place.current?.parentElement;
    if (!content || !any) return;
    const measure = () => { const main = content.querySelector(":scope > main") ?? content, next = main.getBoundingClientRect(); setBox(next); apps.place({ top: next.top, left: next.left, width: next.width, height: next.height }); };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(content); observer.observe(document.documentElement);
    return () => observer.disconnect();
  }, [any, shown]);
  // Keys that Mint has no use for may be the page's, wherever the focus is.
  useEffect(() => {
    if (!shown) return;
    const key = (event: KeyboardEvent) => { if (event.isTrusted && !event.defaultPrevented && !event.ctrlKey && !event.metaKey && !event.altKey && /^[0-9a-z]$/i.test(event.key) && keyFocus(event.target, false)) apps.key(event); };
    window.addEventListener("keydown", key); window.addEventListener("keyup", key);
    return () => { window.removeEventListener("keydown", key); window.removeEventListener("keyup", key); };
  }, [shown]);
  return <><span ref={place} hidden />{children}{frames.map(({ key, src, ready, covering, feature }) => {
    const seen = shown?.key === key && ready, pane = box && `inset(${box.top}px ${Math.max(0, innerWidth - box.right)}px ${Math.max(0, innerHeight - box.bottom)}px ${box.left}px)`;
    return src && <AppFrame key={`${key} ${src}`} name={key} src={src} title={feature} covering={covering} style={{ visibility: seen || covering && ready ? "visible" : "hidden", clipPath: covering ? "none" : pane ?? undefined, zIndex: covering ? 90 : undefined }} />;
  })}</>;
}
function AppFrame({ name, src, title, covering, style }: { name: string; src: string; title: string; covering: boolean; style: React.CSSProperties }) {
  const features = useFeatures(), frame = useRef<HTMLIFrameElement>(null);
  const loaded = useCallback(() => { if (frame.current) apps.attach(name, frame.current); }, [name]);
  return <iframe ref={frame} data-app-page={name} data-covering={covering || undefined} title={features.find(({ id }) => id === title)?.name ?? title} src={src} onLoad={loaded} sandbox="allow-scripts allow-forms" allow="autoplay" referrerPolicy="no-referrer" tabIndex={style.visibility === "hidden" ? -1 : 0} aria-hidden={style.visibility === "hidden" || undefined}
    className="app-frame fixed inset-0 block h-dvh w-dvw border-0 bg-transparent" style={style} />;
}

