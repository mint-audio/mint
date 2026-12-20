import {
  legacyCollectionDetailHref, legacyCollectionsHref, legacyDevicesHref, legacyDiscoverDestination,
  legacyDownloadsHref, legacyHistoryHref, legacyLibraryHref, legacyLikedHref, legacyManageHref,
  legacyMusicHref, legacySpotifyHref, resolveBrowserSettingsSection,
} from "@/lib/app-routes";
import type { PlayerCollection } from "@/lib/player-protocol";
import { mixFor } from "@mint/client/home";

export function browserSettingsSection(search: URLSearchParams) {
  const section = search.get("section");
  if (section?.toLowerCase() === "services" || (!section && (search.has("spotify_import") || search.has("spotify_import_error")))) return "services";
  return resolveBrowserSettingsSection(section);
}

export type AdminKind = "admin-more" | "admin-plans" | "admin-accounts" | "admin-analysis" | "admin-jobs" | "admin-workers" | "admin-reports" | "admin-stations" | "admin-health" | "admin-wrapped" | "admin-help" | "admin-plugins" | "admin-sources";
export type BrowserRoute =
  | { kind: "home" | "search" | "now-playing" | "settings" | "public-home" | "plans" | "plans-done" | "plan" | "login" | "request-access" | "wrapped" | "support" }
  | { kind: AdminKind }
  | { kind: "support-article"; slug: string }
  | { kind: "plugin"; id: string; page: string; item?: string }
  | { kind: "admin-plugin"; id: string }
  | { kind: "library"; collection?: PlayerCollection }
  | { kind: "collections"; tab: "playlists" | "likes" }
  | { kind: "collection"; id: string }
  | { kind: "artist"; id: string }
  | { kind: "song"; id: string }
  | { kind: "people" }
  | { kind: "member"; id: string; around?: "followers" | "following" }
  | { kind: "album"; id: string }
  | { kind: "stations" }
  | { kind: "connect" }
  | { kind: "station"; id: string }
  | { kind: "mix"; id: string }
  | { kind: "jam"; code: string }
  | { kind: "blend-join"; code: string }
  | { kind: "playlist-join"; code: string }
  | { kind: "blend"; id: string }
  | { kind: "unavailable"; title: string }
  | { kind: "legal"; page: string }
  | { kind: "redirect"; href: string }
  | { kind: "not-found" };

/** Links shared before charts became stations. */
const chartStations: Record<string, string> = { global: "top-100-global", us: "top-100-united-states", kr: "top-100-south-korea" };

export function browserRoute(pathname: string, search: URLSearchParams, isAdmin = false): BrowserRoute {
  const path = pathname.length > 1 ? pathname.replace(/\/+$/, "") : pathname;
  switch (path) {
    case "/": return { kind: "public-home" };
    case "/oauth/authorize": return { kind: "connect" };
    case "/browse": case "/activity": case "/charts": return { kind: "public-home" };
    case "/plans/done": return { kind: "plans-done" };
    case "/plans": return { kind: "plans" };
    case "/app/plan": return { kind: "plan" };
    case "/support": case "/help": return { kind: "support" };
    case "/login": return { kind: "login" };
    case "/request-access": return { kind: "request-access" };
    case "/app": return { kind: "home" };
    case "/app/search": {
      const chart = chartStations[search.get("chart") ?? ""];
      return chart ? { kind: "redirect", href: `/app/stations/${chart}` } : { kind: "search" };
    }
    case "/app/stations": return { kind: "stations" };
    // Mix was a place of Mint's own before it was a plugin, and keeps its address.
    case "/app/mix": return { kind: "plugin", id: "mix", page: "mix" };
    case "/app/gta": return { kind: "redirect", href: "/app/stations" };
    case "/app/now-playing": return { kind: "now-playing" };
    case "/app/settings": return { kind: "settings" };
    case "/app/wrapped": return { kind: "wrapped" };
    case "/app/library": {
      const canonical = legacyLibraryHref(search);
      return canonical === `/app/library${search.size ? `?${search}` : ""}`
        ? { kind: "library" } : { kind: "redirect", href: canonical };
    }
    case "/app/music": return { kind: "redirect", href: legacyMusicHref(search) };
    case "/app/discover": return { kind: "redirect", href: legacyDiscoverDestination(search) };
    case "/app/collections": return { kind: "redirect", href: legacyCollectionsHref(search) };
    case "/app/downloads": return { kind: "redirect", href: legacyDownloadsHref(search) };
    case "/app/history": return { kind: "redirect", href: legacyHistoryHref(search) };
    case "/app/liked": return { kind: "redirect", href: legacyLikedHref(search) };
    case "/app/spotify": return { kind: "redirect", href: legacySpotifyHref(search) };
    case "/app/devices": return { kind: "redirect", href: legacyDevicesHref(search) };
    case "/app/admin": return { kind: "redirect", href: legacyManageHref("admin", isAdmin, search) };
    case "/app/admin/analysis": return { kind: "redirect", href: legacyManageHref("analysis", isAdmin, search) };
    case "/app/admin/matching": return { kind: "redirect", href: legacyManageHref("matching", isAdmin, search) };
    case "/app/jobs": return { kind: "redirect", href: legacyManageHref("jobs", isAdmin, search) };
    case "/app/workers": return { kind: "redirect", href: legacyManageHref("workers", isAdmin, search) };
    case "/app/collection": {
      const tab = search.get("tab")?.toLowerCase();
      const source = search.get("source")?.toLowerCase();
      if (tab === "history") return { kind: "redirect", href: legacyHistoryHref() };
      // Old tabs (albums, folders, collaborative…) all land on the one playlists page; downloads aren't in the browser app.
      if (tab === "downloads") return { kind: "unavailable", title: "Your Library" };
      if ((!tab && (search.has("kind") || search.has("track"))) || (source && !["all", "mint"].includes(source))) {
        return { kind: "unavailable", title: "Your Library" };
      }
      return { kind: "collections", tab: tab === "likes" ? "likes" : "playlists" };
    }
    case "/app/discover/charts": return { kind: "unavailable", title: "Charts" };
    case "/app/discover/mixes": return { kind: "mix", id: mixFor(search.get("mode")).id };
    case "/app/manage":
      if (/^plugin:[a-z0-9_-]{1,40}$/i.test(search.get("tab") ?? "")) return { kind: "admin-plugin", id: search.get("tab")!.slice(7) };
      if (search.get("tab")?.toLowerCase() === "analysis") return { kind: "admin-analysis" };
      if (search.get("tab")?.toLowerCase() === "reports") return { kind: "admin-reports" };
      if (search.get("tab")?.toLowerCase() === "more") return { kind: "admin-more" };
      if (search.get("tab")?.toLowerCase() === "health") return { kind: "admin-health" };
      if (search.get("tab")?.toLowerCase() === "stations") return { kind: "admin-stations" };
      if (search.get("tab")?.toLowerCase() === "wrapped") return { kind: "admin-wrapped" };
      if (search.get("tab")?.toLowerCase() === "help") return { kind: "admin-help" };
      if (search.get("tab")?.toLowerCase() === "plugins") return { kind: "admin-plugins" };
      if (search.get("tab")?.toLowerCase() === "sources") return { kind: "admin-sources" };
      if (search.get("tab")?.toLowerCase() === "plans") return { kind: "admin-plans" };
      // Where the DJ was while it was a part of Mint.
      if (search.get("tab")?.toLowerCase() === "dj") return { kind: "admin-plugin", id: "dj" };
      if (search.get("tab")?.toLowerCase() === "jobs") return { kind: "admin-jobs" };
      if (search.get("tab")?.toLowerCase() === "workers") return { kind: "admin-workers" };
      // Where imports were set up while they were a part of Mint.
      if (["spotify", "youtube"].includes(search.get("tab")?.toLowerCase() ?? "")) return { kind: "admin-plugins" };
      return !search.has("tab") || search.get("tab")?.toLowerCase() === "requests"
        ? { kind: "admin-accounts" } : { kind: "unavailable", title: "Admin portal" };
  }
  const article = /^\/support\/([a-z0-9-]{1,60})$/.exec(path);
  const plugin = /^\/app\/plugin\/([a-z0-9_-]{1,40})\/([a-z0-9_-]{1,40})(?:\/([A-Za-z0-9_-]{1,100}))?$/.exec(path);
  if (plugin) return { kind: "plugin", id: plugin[1]!, page: plugin[2]!, item: plugin[3] };
  const legal = /^\/legal\/([a-z]+)$/.exec(path);
  if (legal) return { kind: "legal", page: legal[1]! };
  if (article) return { kind: "support-article", slug: article[1]! };
  const match = /^\/app\/library\/(albums|artists)\/([^/]+)$/.exec(path);
  if (match) {
    try {
      return { kind: "library", collection: { kind: match[1] === "albums" ? "album" : "artist", id: decodeURIComponent(match[2]!) } };
    } catch { return { kind: "not-found" }; }
  }
  const jam = /^\/app\/jam\/([A-Za-z0-9-]{3,24})$/.exec(path);
  if (jam) return { kind: "jam", code: jam[1]!.replace(/-/g, "").toUpperCase() };
  const blendJoin = /^\/app\/blend\/([A-Za-z0-9-]{3,40})$/.exec(path);
  if (blendJoin) return { kind: "blend-join", code: blendJoin[1]!.replace(/-/g, "").toUpperCase() };
  const playlistJoin = /^\/app\/playlist\/([A-Za-z0-9]{12})$/.exec(path);
  if (playlistJoin) return { kind: "playlist-join", code: playlistJoin[1]!.toUpperCase() };
  const blend = /^\/app\/blends\/([A-Za-z0-9_-]{1,80})$/.exec(path);
  if (blend) return { kind: "blend", id: blend[1]! };
  if (path === "/app/blends") return { kind: "redirect", href: "/app/collection" };
  const station = /^\/app\/(stations|gta)\/([a-z0-9-]{1,64})$/.exec(path);
  if (station) return station[1] === "gta" ? { kind: "redirect", href: `/app/stations/${station[2]}` } : { kind: "station", id: station[2]! };
  const studio = /^\/app\/mix\/([0-9a-f-]{36})$/i.exec(path);
  if (studio) return { kind: "plugin", id: "mix", page: "mix", item: studio[1]!.toLowerCase() };
  if (path === "/app/people") return { kind: "people" };
  const member = /^\/app\/people\/([0-9a-f-]{36})(?:\/(followers|following))?$/i.exec(path);
  if (member) return { kind: "member", id: member[1]!.toLowerCase(), around: member[2] as "followers" | "following" | undefined };
  const song = /^\/app\/song\/([0-9a-f-]{36})$/i.exec(path);
  if (song) return { kind: "song", id: song[1]!.toLowerCase() };
  const catalog = /^\/app\/(artist|album)\/([^/]+)$/.exec(path);
  if (catalog) {
    const id = catalog[2]!;
    if (catalog[1] === "artist" ? /^(?:MPLA)?UC[A-Za-z0-9_-]{1,124}$/.test(id) : /^MPRE[A-Za-z0-9_-]{1,60}$/.test(id)) {
      return { kind: catalog[1] as "artist" | "album", id };
    }
    return { kind: "not-found" };
  }
  const legacyCollection = /^\/app\/collections\/([^/]+)$/.exec(path);
  if (legacyCollection) {
    try { return { kind: "redirect", href: legacyCollectionDetailHref(decodeURIComponent(legacyCollection[1]!), search) }; }
    catch { return { kind: "not-found" }; }
  }
  const collection = /^\/app\/collection\/([^/]+)$/.exec(path);
  if (collection) {
    try { return { kind: "collection", id: decodeURIComponent(collection[1]!) }; }
    catch { return { kind: "not-found" }; }
  }
  if (/^\/app\/playlists\/[^/]+$/.test(path) || /^\/app\/spotify\/[^/]+$/.test(path)) {
    return { kind: "unavailable", title: "Imported playlist" };
  }
  if (/^\/app\/discover\/charts\/[^/]+$/.test(path)) return { kind: "unavailable", title: "Chart" };
  return { kind: "not-found" };
}
