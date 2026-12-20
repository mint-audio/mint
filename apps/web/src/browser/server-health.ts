import { formatBytes } from "@/lib/format";

export type Backup = { lastAt: number | null; problem: "failed" | "never" | "old" | "copy" | null };
export type Storage = { total: number; free: number; songs: number | null; reserve: number; problem: "full" | "low" | null };
export type Server = {
  /** Whether the launcher runs as a service, which restarts, updates and backs up Mint. */ watched: boolean;
  parts: { name: string; /** What a plugin is called. */ label?: string | null; down: boolean; restarts: number; lastAt: number | null }[];
  signIns: string[];
  /** Plugins whose sign-in expired. Missing from older servers. */
  accounts?: { id: string; name: string }[];
  failedAt: number | null;
  update: { state: "ready" | "planned" | "automatic" | "installing"; changes: string[]; at: number | null } | null;
  /** The apps this server builds, and what it offers now. Missing from older servers. */
  apps?: App[];
  /** What there is to know about plugins that were installed on the server. Missing from older servers. */
  plugins?: PluginNote[];
};
type PluginNote = { what: "update" | "failed" | "unusable" | "source"; id: string; name: string; version: string | null; at: number | null; why: string | null };
type App = { name: string; state: "current" | "waiting" | "building" | "failed"; version: string | null; at: number | null; /** Why it failed. */ why: string | null };

const partNames: Record<string, string> = {
  postgres: "The database", redis: "Live sync", media: "Audio streaming", mintd: "Mint", caddy: "The web server", cloudflared: "The internet connection",
};
const githubExpired = "The GitHub sign-in expired, so updates can’t be found. Run “mint login” on the server, then “mint update --check”.";
const accountExpired = ({ id, name }: { id: string; name: string }) =>
  `The ${name} sign-in expired, so some songs can’t be added. Run “mint plugins login ${id}” on the server.`;

/** Expired sign-ins: GitHub's, then each plugin's. An older launcher only gives ids, which then stand for the name. */
function signInProblems({ signIns = [], accounts = [] }: Server) {
  const named = new Set(accounts.map(({ id }) => id));
  return [
    ...(signIns.includes("github") ? [githubExpired] : []),
    ...accounts.map(accountExpired),
    ...signIns.filter((id) => id !== "github" && !named.has(id)).map((id) => accountExpired({ id, name: id })),
  ];
}

const appNames: Record<string, { label: string; users: string }> = {
  android: { label: "Android app", users: "Phones keep" }, windows: { label: "Windows app", users: "Computers keep" },
};

export function ago(at: number) {
  const minutes = Math.round((Date.now() - at) / 60_000);
  return minutes < 1 ? "just now" : minutes < 60 ? `${minutes} min ago` : minutes < 1440 ? `${Math.round(minutes / 60)} h ago` : `${Math.round(minutes / 1440)} d ago`;
}

function backupProblem({ lastAt, problem }: Backup) {
  const last = lastAt === null ? "" : ago(lastAt);
  return problem === "never" ? "No backup yet. Run “mint service install” on the server to get one every night."
    : problem === "failed" ? `The last backup failed. ${last ? `The newest good one is from ${last}.` : "There is none yet."} Run “mint status” on the server to see why.`
    : problem === "old" ? `The last backup was ${last}. Run “mint service install” on the server to get one every night.`
    : problem === "copy" ? `Last backup ${last}, but the copy to the second folder failed. Check that its drive is connected.` : null;
}

function appProblem({ name, state, at, why }: App) {
  const app = appNames[name];
  if (!app || state !== "failed") return null;
  return `The ${app.label} couldn’t be updated${why ? `: ${why.replace(/[.\s]+$/, "")}` : ""}. ${at === null ? "There is none to download yet." : `${app.users} the version from ${ago(at)}.`} Run “mint apps build ${name}” on the server to try again.`;
}

const partName = (name: string, label?: string | null) => partNames[name] ?? label ?? name.charAt(0).toUpperCase() + name.slice(1);

function pluginProblem({ what, id, name, version, at, why }: PluginNote) {
  const reason = why ? `: ${why.replace(/[.\s]+$/, "")}` : "";
  return what === "failed" ? `The update of the plugin ${name} to ${version}${at === null ? "" : ` ${ago(at)}`} didn’t work, so the version before stays in use${reason}. Run “mint plugins update ${id}” on the server to try again.`
    : what === "unusable" ? `The installed plugin ${name} isn’t used${reason}.`
    : what === "source" ? `${name}, where plugins come from, hasn’t worked for over a week${reason}. Run “mint source” on the server.` : null;
}

/** New versions of plugins. Only the server itself can install them. */
export function pluginLines(server?: Server | null): string[] {
  return (server?.plugins ?? []).filter(({ what }) => what === "update")
    .map(({ id, name, version, why }) => `Plugin ${name}: version ${version} is there. ${why ? `It wants more than before: ${why}` : `Run “mint plugins update ${id}” on the server.`}`);
}

/** One line for each app the server builds, except a failed one, which is a problem. */
export function appLines(server?: Server | null): string[] {
  return (server?.apps ?? []).flatMap(({ name, state, version, at }) => {
    const label = appNames[name]?.label;
    if (!label || state === "failed") return [];
    if (state === "building") return [`Building the new ${label}…`];
    const offered = version && `${label} ${version}${at === null ? "" : ` · updated ${ago(at)}`}`;
    if (state === "waiting") return [offered ? `${offered} · a new one gets built soon` : `The ${label} gets built soon`];
    return offered ? [offered] : [];
  });
}

/** What needs attention on the server itself, most urgent first. */
export function serverProblems({ server, backup, storage }: { server?: Server | null; backup?: Backup | null; storage?: Storage | null }): string[] {
  const unwatched = server?.watched === false;
  return [
    ...(server?.parts ?? []).map(({ name, label, down, restarts, lastAt }) => `${partName(name, label)} ${down ? "isn’t working. Mint keeps trying to start it."
      : `stopped and was restarted${restarts > 1 ? ` ${restarts} times in the last day, most recently` : ""} ${lastAt === null ? "" : ago(lastAt)}.`} Run “mint logs ${name}” on the server to see why.`),
    storage?.problem === "full" ? `Downloads are paused until more than ${formatBytes(storage.reserve)} is free. Music keeps playing.`
      : storage?.problem === "low" ? `Space is getting low. Downloads pause when less than ${formatBytes(storage.reserve)} is free.` : null,
    server?.failedAt ? `The update ${ago(server.failedAt)} didn’t work, so Mint stayed on the version it had.` : null,
    unwatched ? "Nothing restarts Mint if it stops, and there are no nightly backups. Run “mint service install” on the server." : null,
    backup && !(unwatched && (backup.problem === "never" || backup.problem === "old")) ? backupProblem(backup) : null,
    ...(server ? signInProblems(server) : []),
    ...(server?.apps ?? []).map(appProblem),
    ...(server?.plugins ?? []).map(pluginProblem),
  ].filter((text) => text !== null);
}
