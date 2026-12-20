/** Parts only some themes have: scenery behind everything, and window title bars. */
import { useFeatures } from "./features/api";
import { useEffect, useState } from "react";
import { MintMark } from "@/components/logo";
import { useTheme } from "@/lib/theme";
import { navigate } from "./navigation";

export function LookScene() {
  const { look } = useTheme().theme;
  return look === "plain" ? null : <div aria-hidden className="look-scene"><i />{["front", "right", "back", "left"].map((side) => <b key={side} data-side={side} />)}</div>;
}

const titles: Partial<Record<string, string>> = { home: "", search: "Search", collections: "Your Library", collection: "Playlist", library: "Library", member: "Profile", album: "Album", artist: "Artist", song: "Song", stations: "Stations", station: "Station", settings: "Settings", wrapped: "Wrapped" };

export function WindowBar({ route, plugin }: { route: string; /** The plugin whose page is open. */ plugin?: string }) {
  const { theme } = useTheme(), feature = useFeatures().find(({ id }) => id === plugin);
  if (theme.layout.frame !== "window") return null;
  const title = titles[route] ?? feature?.name ?? (route.startsWith("admin") ? "Admin portal" : "");
  return <div className="window-bar">
    <MintMark className="size-4 shrink-0" />
    <span className="min-w-0 flex-1 truncate">{title ? `${title} - ` : ""}{theme.app.name}</span>
    <button type="button" aria-label="Back" title="Back" onClick={() => window.history.back()}>_</button>
    <button type="button" aria-label="Full screen" title="Full screen" onClick={() => void (document.fullscreenElement ? document.exitFullscreen() : document.documentElement.requestFullscreen()).catch(() => undefined)}>□</button>
    <button type="button" aria-label="Home" title="Home" onClick={() => navigate("/app")}>×</button>
  </div>;
}

/** The time in a corner of the taskbar. */
export function Clock() {
  const [now, setNow] = useState(() => new Date());
  useEffect(() => { const timer = setInterval(() => setNow(new Date()), 10_000); return () => clearInterval(timer); }, []);
  return <time className="look-clock">{now.toLocaleTimeString([], { hour: "numeric", minute: "2-digit" })}</time>;
}
