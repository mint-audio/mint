const libraryTabs: Record<string, string> = {
  album: "album",
  albums: "album",
  artist: "artist",
  artists: "artist",
  song: "track",
  songs: "track",
  track: "track",
  tracks: "track",
  playlist: "playlist",
  playlists: "playlist",
};

export type ManageTab = "requests" | "reports" | "jobs" | "workers" | "analysis" | "matching" | "catalog" | "stations" | "health" | "wrapped" | "help" | "plans" | "plugins" | "sources" | "more";
export type ManageTabId = ManageTab;

export const listeningDestinations = [
  { href: "/app", label: "Home" },
  { href: "/app/search", label: "Search" },
  { href: "/app/people", label: "People" },
  { href: "/app/collection", label: "Your Library" },
] as const;

const validManageTabs = new Set<ManageTab>(["requests", "reports", "jobs", "workers", "analysis", "matching", "catalog", "stations", "health", "wrapped", "help", "plans", "plugins", "sources", "more"]);

function withQuery(path: string, params: URLSearchParams) {
  const query = params.toString();
  return query ? `${path}?${query}` : path;
}

/** Sections of the browser settings page, in display order. Legacy-only sections fall back to Account. */
export const browserSettingsSections = ["account", "playback", "sources", "look", "history", "devices", "plugins", "agents", "about"] as const;
export type BrowserSettingsSectionId = (typeof browserSettingsSections)[number];

/** Returns null when no section is requested so narrow screens can show the section list. */
export function resolveBrowserSettingsSection(section?: string | null): BrowserSettingsSectionId | null {
  if (section == null || section === "") return null;
  const normalized = section.toLowerCase();
  return (browserSettingsSections as readonly string[]).includes(normalized)
    ? normalized as BrowserSettingsSectionId : "account";
}

export function resolveManageTab(tab?: string | null): ManageTab {
  const normalized = tab?.toLowerCase() as ManageTab | undefined;
  if (normalized?.startsWith("plugin:")) return "plugins";
  if (tab && ["spotify", "youtube"].includes(tab.toLowerCase())) return "plugins";
  return normalized && validManageTabs.has(normalized) ? normalized : "requests";
}

/** The place of the admin portal that a section belongs to, which is also where its way back leads. */
export function adminPlaceOf(tab?: string | null): "requests" | "plugins" | "jobs" | "health" | "more" {
  if (tab?.toLowerCase() === "dj") return "plugins";
  const open = resolveManageTab(tab);
  return open === "sources" ? "plugins" : open === "requests" || open === "plugins" || open === "jobs" || open === "health" ? open : "more";
}

export function legacyMusicHref(params: URLSearchParams) {
  const next = new URLSearchParams(params);
  const view = next.get("view");
  if (view === "now-playing") return "/app/now-playing";
  if (view === "search") {
    const search = new URLSearchParams();
    const query = next.get("q");
    if (query) search.set("q", query);
    return withQuery("/app/search", search);
  }

  next.delete("view");
  if (view === "library" && !next.has("type")) next.set("type", "album");
  if (next.get("kind") === "album" && next.has("id")) {
    const id = encodeURIComponent(next.get("id")!);
    next.delete("kind");
    next.delete("id");
    return withQuery(`/app/library/albums/${id}`, next);
  }
  if (next.get("kind") === "artist" && next.has("id")) {
    const id = encodeURIComponent(next.get("id")!);
    next.delete("kind");
    next.delete("id");
    return withQuery(`/app/library/artists/${id}`, next);
  }
  return withQuery("/app/library", next);
}

export function legacyLibraryHref(params: URLSearchParams) {
  const next = new URLSearchParams(params);
  const tab = next.get("tab");
  if (tab) {
    next.delete("tab");
    const type = libraryTabs[tab.toLowerCase()];
    if (type) next.set("type", type);
  }
  return withQuery("/app/library", next);
}

export function legacyDiscoverHref(params: URLSearchParams) {
  const next = new URLSearchParams(params);
  const chart = next.get("chart");
  if (chart) {
    next.delete("chart");
    return withQuery(`/app/discover/charts/${encodeURIComponent(chart)}`, next);
  }
  const tab = next.get("tab");
  if (tab === "charts") {
    return "/app/search#charts";
  }
  if (tab === "mixes" || next.has("mode") || next.has("seed")) {
    next.delete("tab");
    return withQuery("/app/discover/mixes", next);
  }
  return null;
}

export function legacyDiscoverDestination(params: URLSearchParams) {
  return legacyDiscoverHref(params) ?? "/app/search";
}

export function legacyCollectionsHref(params: URLSearchParams = new URLSearchParams()) {
  const next = new URLSearchParams(params);
  return withQuery("/app/collection", next);
}

export function legacyCollectionDetailHref(id: string, params: URLSearchParams = new URLSearchParams()) {
  const next = new URLSearchParams(params);
  return withQuery(`/app/collection/${encodeURIComponent(id)}`, next);
}

export function legacyLikedHref(params: URLSearchParams = new URLSearchParams()) {
  const next = new URLSearchParams(params);
  next.set("tab", "likes");
  return withQuery("/app/collection", next);
}

export function legacyDownloadsHref(params: URLSearchParams = new URLSearchParams()) {
  const next = new URLSearchParams(params);
  next.set("tab", "downloads");
  return withQuery("/app/collection", next);
}

export function legacyHistoryHref(params: URLSearchParams = new URLSearchParams()) {
  const next = new URLSearchParams(params);
  next.delete("tab");
  next.set("section", "history");
  return withQuery("/app/settings", next);
}

export function legacySpotifyHref(params: URLSearchParams = new URLSearchParams()) {
  if (params.has("error") || params.has("linked")) {
    const next = new URLSearchParams();
    next.set("section", "services");
    if (params.get("error")) next.set("spotify_error", params.get("error")!);
    if (params.get("linked")) next.set("spotify_linked", params.get("linked")!);
    return withQuery("/app/settings", next);
  }
  const next = new URLSearchParams(params);
  next.set("tab", "playlists");
  next.set("source", "spotify");
  return withQuery("/app/collection", next);
}

export function legacyDevicesHref(params: URLSearchParams = new URLSearchParams()) {
  const next = new URLSearchParams(params);
  next.set("section", "devices");
  return withQuery("/app/settings", next);
}

export function legacyManageHref(
  tab: ManageTab | "admin",
  isAdmin: boolean,
  params: URLSearchParams = new URLSearchParams(),
) {
  if (!isAdmin) {
    if (tab === "jobs") return "/app/collection?tab=likes";
    if (tab === "workers") return "/app/settings?section=services";
    return "/app";
  }
  const next = new URLSearchParams(params);
  if (tab !== "requests" && tab !== "admin") next.set("tab", tab);
  else next.delete("tab");
  return withQuery("/app/manage", next);
}

export function isAppDestinationActive(pathname: string, href: string) {
  if (href === "/app/search" && pathname.startsWith("/app/discover/charts/")) return true;
  if (href === "/app/collection" || href === "/app/collections") {
    return [
      "/app/collection",
      "/app/collections",
      "/app/library",
      "/app/liked",
      "/app/spotify",
      "/app/downloads",
      "/app/history",
      "/app/playlists",
    ].some((route) => pathname === route || pathname.startsWith(`${route}/`));
  }
  if (href === "/app/settings") {
    return pathname === "/app/settings" || pathname.startsWith("/app/settings/") || pathname === "/app/devices";
  }
  if (href === "/app/manage") {
    return ["/app/manage", "/app/admin", "/app/jobs", "/app/workers"].some(
      (route) => pathname === route || pathname.startsWith(`${route}/`),
    );
  }
  if (href === "/app") return pathname === href;
  return pathname === href || pathname.startsWith(`${href}/`);
}

export function isAdminWorkspace(pathname: string, isAdmin: boolean) {
  return isAdmin && isAppDestinationActive(pathname, "/app/manage");
}
