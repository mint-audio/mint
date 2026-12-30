// Admin portal → Plugins: services that bring their own music. Each is one web address, or a program that the launcher installed on the server.
import { useCallback, useEffect, useState, type FormEvent } from "react";
import { AlertTriangle, Blocks, Check, Loader2, Plus, Trash2 } from "lucide-react";
import { Dialog, Switch } from "@/components/ui/interactive";
import { useToast } from "@/components/ui/toast";
import { usePictureTries } from "@/lib/covers";
import { mintRequest } from "./assistant";
import { browserSession, type BrowserUser } from "./auth-api";
import { FeatureAdminLine } from "./features/admin";
import { useFeature } from "./features/api";
import { FeatureGlyph } from "./features/icons";
import Link from "./link";
import { ago } from "./server-health";
import { AdminHeader, dangerFill, Field, field, panel, primary, secondary } from "./stations-admin/shared";

type About = { key: string; name: string; version: string; description: string; logo: string | null; host: string; url: string; /** On the owner's own network. */ private: boolean;
  /** Those of a plugin that the launcher runs are "music", "download" and "video". */ resources: ("catalog" | "meta" | "stream" | "lyrics" | "music" | "download" | "video")[]; shelves: string[]; search: boolean };
/** A program runs next to Mint and has no address; the launcher installs and removes it. */
type Plugin = Omit<About, "host" | "url"> & { host: string | null; program?: boolean; /** It adds pages and more of its own. */ feature?: { id: string } | null; /** "launcher": it isn't in Mint's own list. */ managed?: string | null; /** It brings playlists and likes from elsewhere. */ import?: boolean; /** It connects Mint with other apps; what it hears and does there. */ link?: { says: string[] } | null; id: string; enabled: boolean; songs: number; trouble: string | null; troubleAt: string | null };
const at = "/api/admin/plugins";
/** Search and the rest show or hide themselves by what the plugins offer. */
const noticed = () => void browserSession().catch(() => undefined);
/** Those in Mint's own list can be turned on and off here, also programs. The launcher alone decides about the others. */
const listed = ({ id, managed }: Plugin) => managed !== "launcher" || /^[0-9a-f-]{36}$/i.test(id);
/** A plugin that the launcher runs may say less about itself. */
const complete = (plugin: Partial<Plugin> & Pick<Plugin, "id" | "name">): Plugin => ({ key: plugin.id, version: "", description: "", logo: null, host: null, private: false, resources: [], shelves: [], search: false, enabled: true, songs: 0, trouble: null, troubleAt: null, ...plugin });
const says = (failure: unknown) => failure instanceof Error ? failure.message : "That didn’t work. Try again.";

/** What somebody gets from it, in the words of the app. */
export function brings({ resources, shelves, search }: Pick<About, "resources" | "shelves" | "search">): string[] {
  const has = (name: About["resources"][number]) => resources.includes(name);
  return [shelves.length && has("catalog") && `${shelves.length} ${shelves.length === 1 ? "shelf" : "shelves"} on Home`, (search && has("catalog") || has("music")) && "Search results", (has("stream") || has("download")) && "Songs to play", has("video") && "Music videos", has("lyrics") && "Lyrics"].filter((text) => typeof text === "string");
}

function Logo({ plugin }: { plugin: Pick<Plugin, "logo" | "name" | "feature"> }) {
  const { missing, failed } = usePictureTries(plugin.logo), feature = useFeature(plugin.feature?.id ?? "");
  return plugin.logo && !missing ? <img src={plugin.logo} alt="" onError={failed} className="size-14 shrink-0 rounded-2xl bg-hover object-cover" />
    : <span aria-hidden className="grid size-14 shrink-0 place-items-center rounded-2xl bg-hover text-muted">{feature ? <FeatureGlyph icon={feature.icon} className="size-6" /> : <Blocks className="size-6" />}</span>;
}

const Brings = ({ plugin }: { plugin: Pick<About, "resources" | "shelves" | "search"> }) => <ul aria-label="Brings" className="mt-3 flex flex-wrap gap-2">{brings(plugin).map((text) => <li key={text} className="flex items-center gap-1.5 rounded-full bg-hover px-3 py-1 text-xs font-semibold"><Check className="size-3.5 text-mint" aria-hidden />{text}</li>)}</ul>;

/** What a plugin that connects Mint with other apps hears of members, and does for them. */
export const Linked = ({ says }: { says: string[] }) => says.length ? <ul aria-label="Hears and does" className="mt-3 space-y-1 text-sm text-muted">{says.map((line) => <li key={line}>{line}</li>)}</ul> : null;

/** The shelves of this page, by what a plugin does, so that everybody's plugins find their place. The first that fits counts. */
const SHELVES: { title: string; text: string; fits(plugin: Pick<Plugin, "resources" | "feature" | "import" | "link">): boolean }[] = [
  { title: "Where music comes from", text: "Songs to find and play.", fits: ({ resources }) => ["catalog", "stream", "music", "download", "video"].some((name) => (resources as string[]).includes(name)) },
  { title: "Bring what you have", text: "Playlists and likes from other services.", fits: ({ import: brings }) => !!brings },
  { title: "New things to do", text: "Pages and features of their own.", fits: ({ feature }) => !!feature },
  { title: "Lyrics and details", text: "What there is to know about a song.", fits: ({ resources }) => resources.includes("lyrics") || resources.includes("meta") },
  { title: "Together with other apps", text: "What happens here reaches them, and they can do things here.", fits: ({ link }) => !!link },
  { title: "Other", text: "", fits: () => true },
];
export function shelved<T extends Pick<Plugin, "resources" | "feature" | "import" | "link" | "name">>(plugins: T[]) {
  const left = [...plugins].sort((a, b) => a.name.localeCompare(b.name));
  return SHELVES.map(({ title, text, fits }) => ({ title, text, plugins: left.filter(fits).map((plugin) => left.splice(left.indexOf(plugin), 1)[0]!) })).filter(({ plugins }) => plugins.length);
}

const command = "rounded-md bg-hover px-2 py-1 font-mono text-[0.8em] whitespace-nowrap text-fg select-all";

export function BrowserPluginsAdmin({ user }: { user: BrowserUser }) {
  const { showToast } = useToast();
  const [plugins, setPlugins] = useState<Plugin[] | null>(null), [error, setError] = useState(""), [adding, setAdding] = useState(false), [leaving, setLeaving] = useState<Plugin | null>(null), [busy, setBusy] = useState("");
  const load = useCallback(() => mintRequest<{ plugins: Plugin[] }>(at).then(({ plugins }) => { setPlugins(plugins.map(complete)); setError(""); }, (failure: unknown) => setError(says(failure))), []);
  useEffect(() => { if (user.role === "admin") void load(); }, [load, user.role]);
  if (user.role !== "admin") return <p role="status" className="text-muted">An administrator account is required for this page.</p>;
  const run = async (plugin: Plugin, method: string, body: unknown, done: string) => {
    setBusy(plugin.id);
    try { await mintRequest(`${at}/${plugin.id}`, method, body); showToast(done, "success"); setLeaving(null); await load(); noticed(); } catch (failure) { showToast(says(failure), "error"); } finally { setBusy(""); }
  };
  return <section className="@container mx-auto max-w-5xl space-y-6 pb-10">
    <AdminHeader icon={Blocks} title="Plugins" description="More music from other places, and new features for everybody. Their songs work like any other: mix them, sing along, keep them."
      actions={<>{plugins?.some(({ resources }) => resources.length > 0) && <Link href="/app/manage?tab=sources" className={secondary}>Sources</Link>}<button type="button" className={primary} onClick={() => setAdding(true)}><Plus className="size-4" aria-hidden />Add a plugin</button></>} />
    {error && <div role="alert" className={panel}><p>{error}</p><button type="button" className={`${secondary} mt-3`} onClick={() => void load()}>Try again</button></div>}
    {!plugins ? !error && <div aria-label="Loading" className="h-40 animate-pulse rounded-2xl bg-elevated" />
      : !plugins.length ? <div className={`${panel} grid justify-items-center gap-3 py-14 text-center`}><Blocks className="size-10 text-muted" aria-hidden /><h2 className="text-xl font-bold">No plugins yet</h2>
        <p className="max-w-md text-muted">Mint plays the music on this server. For free and open music from the web too, run this on the server:</p>
        <p><code className={command}>mint plugins install free-music</code></p>
        <p className="max-w-md text-muted">Other plugins are one web address: add it here and it’s there for everyone. Or <Link href="/support/plugins" className="underline">write your own</Link> in a few lines.</p></div>
      : <div className="space-y-9">{shelved(plugins).map((shelf) => <section key={shelf.title} aria-label={shelf.title}><h2 className="text-xl font-bold">{shelf.title}</h2>{shelf.text && <p className="text-muted">{shelf.text}</p>}
      <ul className="mt-4 grid grid-cols-1 gap-4 @3xl:grid-cols-2">{shelf.plugins.map((plugin) => <li key={plugin.id} className={`${panel} flex min-w-0 flex-col`}>
        <div className="flex items-start gap-4"><Logo plugin={plugin} /><div className="min-w-0 flex-1"><h3 className="truncate text-lg font-bold">{plugin.name}</h3><p className="truncate text-sm text-muted">{plugin.program || plugin.managed === "launcher" ? "Runs on this server" : plugin.host}{plugin.private && !plugin.program && plugin.managed !== "launcher" ? " · Your network" : ""}{plugin.version ? ` · ${plugin.version}` : ""}</p></div>
          {listed(plugin) && <Switch checked={plugin.enabled} label={`Use ${plugin.name}`} disabled={busy === plugin.id} onCheckedChange={(enabled) => void run(plugin, "PUT", { enabled }, enabled ? `${plugin.name} is on` : `${plugin.name} is off`)} />}</div>
        {plugin.description && <p className="mt-3 text-sm text-muted">{plugin.description}</p>}
        {brings(plugin).length > 0 && <Brings plugin={plugin} />}
        {plugin.feature && <FeatureAdminLine id={plugin.feature.id} />}
        {plugin.link && <Linked says={plugin.link.says} />}
        {plugin.trouble && plugin.enabled && <p role="status" className="mt-3 flex items-start gap-2 text-sm text-warn"><AlertTriangle className="mt-0.5 size-4 shrink-0" aria-hidden /><span>{plugin.trouble}{plugin.troubleAt ? ` (${ago(Date.parse(plugin.troubleAt))})` : ""}</span></p>}
        <div className="mt-auto flex items-center justify-between gap-3 pt-4"><p className="text-sm text-muted tabular-nums">{plugin.songs ? `${plugin.songs.toLocaleString()} ${plugin.songs === 1 ? "song" : "songs"} kept here` : listed(plugin) && plugin.resources.length ? "No songs kept yet" : ""}</p>
          {!listed(plugin) ? <p className="text-right text-sm text-muted">Managed in the launcher</p> : plugin.program ? <p className="text-right text-sm text-muted">Remove it in the launcher</p> : <button type="button" aria-label={`Remove ${plugin.name}`} title="Remove" className="grid size-11 place-items-center rounded-full text-muted hover:bg-hover hover:text-fg" onClick={() => setLeaving(plugin)}><Trash2 className="size-4" aria-hidden /></button>}</div></li>)}</ul></section>)}</div>}
    {adding && <Adder close={() => setAdding(false)} added={(name) => { setAdding(false); showToast(`${name} is on. Its music is on Home.`, "success"); void load().then(noticed); }} />}
    {leaving && <Dialog open title={`Remove ${leaving.name}?`} onOpenChange={() => setLeaving(null)}><p className="text-muted">Its shelves and search results go away. The {leaving.songs ? `${leaving.songs.toLocaleString()} ` : ""}songs people already added stay in Mint.</p>
      <div className="mt-5 flex justify-end gap-2"><button type="button" className={secondary} onClick={() => setLeaving(null)}>Keep it</button><button type="button" className={dangerFill} disabled={!!busy} onClick={() => void run(leaving, "DELETE", undefined, `${leaving.name} is gone`)}>Remove</button></div></Dialog>}
  </section>;
}

/** First what it is, then a yes. */
function Adder({ close, added }: { close(): void; added(name: string): void }) {
  const [url, setUrl] = useState(""), [found, setFound] = useState<About | null>(null), [busy, setBusy] = useState(false), [error, setError] = useState("");
  const go = async (event: FormEvent) => {
    event.preventDefault();
    setBusy(true); setError("");
    try {
      if (found) { await mintRequest(at, "POST", { url: found.url }); added(found.name); }
      else setFound((await mintRequest<{ plugin: About }>(`${at}/look`, "POST", { url })).plugin);
    } catch (failure) { setError(says(failure)); } finally { setBusy(false); }
  };
  return <Dialog open title="Add a plugin" onOpenChange={close}><form onSubmit={(event) => void go(event)} className="space-y-4">
    <Field label="Web address"><input className={field} value={url} autoFocus required maxLength={2000} placeholder="https://music.example/manifest.json" autoComplete="off" spellCheck={false} onChange={(event) => { setUrl(event.target.value); setFound(null); setError(""); }} /></Field>
    {found && <div className="rounded-2xl bg-elevated/60 p-4"><div className="flex items-center gap-4"><Logo plugin={found} /><div className="min-w-0"><p className="truncate text-lg font-bold">{found.name}</p><p className="truncate text-sm text-muted">{found.host}{found.version ? ` · ${found.version}` : ""}</p></div></div>
      {found.description && <p className="mt-3 text-sm">{found.description}</p>}<Brings plugin={found} />
      <p className="mt-4 text-sm text-muted">{found.private ? "It runs on your own network. " : ""}It sees what people here search for and play from it{found.resources.includes("lyrics") ? ", and the songs whose lyrics Mint is missing" : ""}, but never who they are. Make sure it may offer its music.</p></div>}
    {error && <p role="alert" className="text-sm text-warn">{error}</p>}
    <div className="flex justify-end gap-2"><button type="button" className={secondary} onClick={close}>Cancel</button><button type="submit" className={primary} disabled={busy || !url.trim()}>{busy && <Loader2 className="size-4 animate-spin" aria-hidden />}{found ? `Add ${found.name}` : "Look it up"}</button></div>
  </form></Dialog>;
}
