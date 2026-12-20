/** Settings → Look: pick a theme, make one, share it. A theme that is being made shows on the whole app at once. */
import { askMint, useAssistant } from "./assistant";
import { useEffect, useState, type CSSProperties, type ReactNode } from "react";
import { Bot, Check, Copy, Pencil, Plus, Share2, Trash2, X } from "lucide-react";
import * as z from "zod";
import { CARDS, COLORS, COVERS, EDGES, FEATURES, FONTS, FRAMES, LOOKS, NAVS, PLAYERS, TEXTURES, THEMES, WORDS, hardToRead, mintTheme, readTheme, themeBrief, themeFromText, withoutCode, type Theme } from "@mint/client/theme";
import { Switch } from "@/components/ui/interactive";
import { useToast } from "@/components/ui/toast";
import { ConfirmDialog } from "@/components/ui/confirm-dialog";
import { applyGame, useGamePack } from "@/lib/game-pack";
import { putBack, themeVars, tryOn, useTheme, wear, wearServer } from "@/lib/theme";

const listSchema = z.object({ server: z.unknown(), themes: z.array(z.object({ id: z.uuid(), theme: z.unknown(), shared: z.boolean(), by: z.string().nullable() })) });
type Saved = { id: string; theme: Theme; shared: boolean; by: string | null };

async function ask(path: string, method = "GET", data?: object): Promise<unknown> {
  const response = await fetch(path, { method, credentials: "same-origin", cache: "no-store", signal: AbortSignal.timeout(30_000),
    ...(data && { headers: { "content-type": "application/json" }, body: JSON.stringify(data) }) });
  const body: unknown = await response.json().catch(() => null);
  if (!response.ok) throw new Error(z.object({ error: z.string() }).safeParse(body).data?.error ?? "Themes are unavailable. Try again.");
  return body;
}
const trouble = (failure: unknown) => failure instanceof Error && failure.name === "Error" ? failure.message : "Couldn’t reach Mint. Try again.";

const button = "inline-flex min-h-11 items-center justify-center gap-2 rounded-full px-4 text-sm font-semibold focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-mint disabled:opacity-40";
const quiet = `${button} bg-elevated hover:bg-hover`;
const main = `${button} bg-mint text-mint-ink`;

/** A small window of the app in that theme. */
function Preview({ theme }: { theme: Theme }) {
  const c = theme.colors, vars = themeVars(theme);
  const radius = (size: number) => size * theme.roundness;
  return <span aria-hidden className="block overflow-hidden" style={{ ...vars, fontFamily: vars["--font-sans"], background: c.bg, color: c.text, borderRadius: radius(10) } as CSSProperties}>
    <span className="flex h-28" style={{ background: `var(--theme-glow), var(--theme-texture), ${c.surface}` }}>
      <span className="flex w-10 flex-col items-center gap-2 pt-2.5" style={{ background: c.bg }}>
        <span className="text-sm leading-none" style={{ color: c.accent }}>{theme.app.mark || "●"}</span>
        {[0, 1, 2].map((at) => <span key={at} className="size-4" style={{ background: at ? c.elevated : c.accent, borderRadius: radius(4) }} />)}
      </span>
      <span className="flex min-w-0 flex-1 flex-col gap-2 p-2.5 text-left">
        <span className="truncate text-sm font-bold" style={{ fontFamily: vars["--font-heading"] }}>{theme.app.name}</span>
        <span className="flex gap-1.5">{[0, 1, 2].map((at) => <span key={at} className="aspect-square flex-1" style={{ background: at === 1 ? c.hover : c.elevated, borderRadius: radius(6), boxShadow: vars["--theme-edge"] }} />)}</span>
      </span>
    </span>
    <span className="flex h-7 items-center gap-2 px-2.5" style={{ background: c.bg }}>
      <span className="size-3.5" style={{ background: c.accent, borderRadius: theme.roundness >= 0.8 ? 99 : radius(6) }} />
      <span className="h-1 flex-1" style={{ background: `linear-gradient(90deg, ${c.accent} 40%, ${c.line} 40%)`, borderRadius: radius(4) }} />
    </span>
  </span>;
}

function Card({ theme, about, on, onPick, children }: { theme: Theme; about: string; on: boolean; onPick(): void; children?: ReactNode }) {
  return <li className="relative min-w-0">
    <button type="button" aria-pressed={on} aria-label={`Use ${theme.name}`} onClick={onPick}
      className={`theme-card theme-edge block w-full rounded-xl p-1.5 text-left focus-visible:outline-2 focus-visible:outline-mint ${on ? "bg-mint text-mint-ink" : "bg-elevated hover:bg-hover"}`}>
      <Preview theme={theme} />
      <span className={`flex items-center gap-2 px-1.5 pt-2 pb-1 ${children ? "pr-24" : ""}`}>
        <span className="min-w-0 flex-1"><span className="block truncate text-sm font-bold">{theme.name}</span><span className={`block truncate text-xs ${on ? "" : "text-muted"}`}>{about}</span></span>
        {on && !children && <Check aria-hidden className="size-5 shrink-0" />}
      </span>
    </button>
    {children && <span className={`absolute right-1 bottom-1.5 flex ${on ? "text-mint-ink" : "text-muted"}`}>{children}</span>}
  </li>;
}
const icon = "grid size-11 place-items-center rounded-full hover:bg-black/15 focus-visible:outline-2 focus-visible:outline-mint";
const grid = "grid grid-cols-2 gap-3 sm:grid-cols-3";

export function Themes({ admin }: { admin: boolean }) {
  const worn = useTheme();
  const { showToast } = useToast();
  const [saved, setSaved] = useState<Saved[]>([]);
  const [server, setServer] = useState<Theme | null>(null);
  const [error, setError] = useState("");
  const [editing, setEditing] = useState<{ id: string | null; theme: Theme; shared: boolean } | null>(null);
  const [leaving, setLeaving] = useState<Saved | null>(null);
  const [asking, setAsking] = useState(false);
  const { enabled: assistant } = useAssistant();

  const load = async () => {
    try {
      const body = listSchema.parse(await ask("/api/themes"));
      setServer(readTheme(body.server));
      setSaved(body.themes.flatMap((item) => { const theme = readTheme(item.theme); return theme ? [{ ...item, theme }] : []; }));
      setError("");
    } catch (failure) { setError(trouble(failure)); }
  };
  // The assistant makes themes too.
  useEffect(() => { const again = () => void load(); again(); window.addEventListener("mint:music-changed", again); return () => window.removeEventListener("mint:music-changed", again); }, []);

  const start = (theme: Theme) => { setAsking(false); setEditing({ id: null, shared: false, theme: { ...theme, name: `My ${theme.name}`.slice(0, 40) } }); };
  const remove = async (item: Saved) => {
    setLeaving(null);
    try { await ask(`/api/themes/${item.id}`, "DELETE"); if (worn.id === item.id) wearServer(); await load(); } catch (failure) { showToast(trouble(failure)); }
  };
  const forEveryone = async (theme: Theme | null) => {
    try { await ask("/api/admin/theme", "PUT", { theme }); setServer(theme); showToast(theme ? `New visitors now see ${theme.name}.` : "New visitors now see Mint’s own look."); }
    catch (failure) { showToast(trouble(failure)); }
  };

  if (editing) return <Editor {...editing} onDone={(id, theme) => { setEditing(null); if (id) { wear(id, theme, true); void load(); } else putBack(); }} />;
  const mine = saved.filter(({ by }) => !by), others = saved.filter(({ by }) => by);
  return <div className="space-y-8">
    <section aria-label="Themes">
      <div className="mb-3 flex flex-wrap gap-2">
        <button type="button" className={main} onClick={() => start(worn.theme)}><Plus aria-hidden className="size-5" />Make your own</button>
        <button type="button" className={quiet} aria-expanded={asking} onClick={() => assistant ? askMint("Make me a theme that feels like ") : setAsking(!asking)}><Bot aria-hidden className="size-5" />Ask an AI</button>
      </div>
      {asking && <AskAi onTheme={(theme) => { setAsking(false); setEditing({ id: null, shared: false, theme }); }} onClose={() => setAsking(false)} />}
      <ul className={grid}>{THEMES.map(({ id, about, theme }) => <Card key={id} theme={theme} about={about} on={worn.id === id || (worn.id === "server" && !server && id === "mint")} onPick={() => wear(id, theme, true)} />)}</ul>
    </section>
    {worn.theme.look === "blocks" && <GamePack admin={admin} />}
    {error && <p role="alert" className="text-sm text-danger">{error}</p>}
    {mine.length > 0 && <section aria-labelledby="my-themes"><h3 id="my-themes" className="mb-3 text-lg font-bold">Yours</h3>
      <ul className={grid}>{mine.map((item) => <Card key={item.id} theme={item.theme} about={item.shared ? "Shared" : "Only you"} on={worn.id === item.id} onPick={() => wear(item.id, item.theme, true)}>
        <button type="button" className={icon} aria-label={`Edit ${item.theme.name}`} onClick={() => setEditing(item)}><Pencil aria-hidden className="size-4" /></button>
        <button type="button" className={icon} aria-label={`Delete ${item.theme.name}`} onClick={() => setLeaving(item)}><Trash2 aria-hidden className="size-4" /></button>
      </Card>)}</ul></section>}
    {others.length > 0 && <section aria-labelledby="member-themes"><h3 id="member-themes" className="mb-3 text-lg font-bold">From other members</h3>
      <ul className={grid}>{others.map((item) => <Card key={item.id} theme={item.theme} about={`By ${item.by}`} on={worn.id === item.id} onPick={() => wear(item.id, item.theme)} />)}</ul></section>}
    {leaving && <ConfirmDialog open onClose={() => setLeaving(null)} title={`Delete “${leaving.theme.name}”?`} description="Devices that use it keep it until they change." confirmLabel="Delete" onConfirm={() => remove(leaving)} />}
    {admin && <section aria-labelledby="server-theme" className="theme-edge flex flex-wrap items-center justify-between gap-3 rounded-xl bg-elevated p-4">
      <div className="min-w-0"><h3 id="server-theme" className="font-bold">Everyone’s starting look</h3>
        <p className="text-sm text-muted">{server ? `${server.name}, for` : "Mint’s own look, for"} the sign-in page and anyone who hasn’t picked a theme.</p></div>
      <div className="flex flex-wrap gap-2">
        <button type="button" className={main} onClick={() => void forEveryone(worn.theme)}>Use {worn.theme.name}</button>
        {server && <button type="button" className={`${button} hover:bg-hover`} onClick={() => void forEveryone(null)}>Back to Mint</button>}
      </div>
    </section>}
  </div>;
}

/** Blocks can wear the real game's pictures, from the copy you own. They never leave this device. */
function GamePack({ admin }: { admin: boolean }) {
  const pack = useGamePack();
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const pick = async (file?: File) => {
    if (!file) return;
    setBusy(true); setError("");
    try { await applyGame(file); } catch (failure) { setError(failure instanceof Error ? failure.message : "That file couldn’t be read."); }
    setBusy(false);
  };
  return <section aria-labelledby="game-pack" className="theme-edge flex flex-wrap items-center justify-between gap-3 rounded-xl bg-elevated p-4">
    <div className="min-w-0 flex-1 basis-64"><h3 id="game-pack" className="font-bold">Your game’s textures</h3>
      <p className="text-sm">{pack ? `Using ${pack}.` : "Pick a resource pack (.zip) or the game’s own .jar from .minecraft/versions."} A file you pick stays on this device.{admin && !pack && " To give everyone here the real textures, set Game textures to auto in the launcher."}</p>
      {error && <p role="alert" className="text-sm text-danger">{error}</p>}</div>
    <div className="flex flex-wrap gap-2">
      <label className={`${main} cursor-pointer focus-within:outline-2`}>{busy ? "Reading…" : pack ? "Change" : "Choose a file"}<input type="file" accept=".zip,.jar" className="sr-only" disabled={busy} onChange={(event) => { void pick(event.target.files?.[0]); event.target.value = ""; }} /></label>
      {pack && <button type="button" className={quiet} onClick={() => void applyGame(null)}>Remove</button>}
    </div>
  </section>;
}

function AskAi({ onTheme, onClose }: { onTheme(theme: Theme): void; onClose(): void }) {
  const [wish, setWish] = useState("");
  const [answer, setAnswer] = useState("");
  const [copied, setCopied] = useState(false);
  const [error, setError] = useState("");
  const copy = async () => { try { await navigator.clipboard.writeText(themeBrief(wish)); setCopied(true); } catch { setError("Couldn’t copy. Allow clipboard access and try again."); } };
  const field = "mt-1 block w-full rounded-lg border border-line/60 bg-bg px-3 py-2 text-fg";
  return <div className="theme-edge mb-5 space-y-4 rounded-xl bg-elevated p-4">
    <div className="flex items-start justify-between gap-3"><h3 className="font-bold">Let an AI design it</h3><button type="button" aria-label="Close" className="-mt-2 -mr-2 grid size-11 place-items-center rounded-full hover:bg-hover" onClick={onClose}><X aria-hidden className="size-5" /></button></div>
    <label className="block text-sm font-semibold">What should it feel like?
      <input className={field} value={wish} maxLength={300} placeholder="A rainy Tokyo arcade at 2 am" onChange={(event) => { setWish(event.target.value); setCopied(false); }} /></label>
    <button type="button" className={main} onClick={() => void copy()}>{copied ? <Check aria-hidden className="size-5" /> : <Copy aria-hidden className="size-5" />}{copied ? "Copied — paste it to your AI" : "Copy the question"}</button>
    <label className="block text-sm font-semibold">Paste the answer
      <textarea className={`${field} font-mono text-xs`} rows={4} value={answer} onChange={(event) => { setAnswer(event.target.value); setError(""); }} /></label>
    {error && <p role="alert" className="text-sm text-danger">{error}</p>}
    <button type="button" className={quiet} disabled={!answer.trim()} onClick={() => { const theme = themeFromText(answer); if (theme) onTheme(theme); else setError("That isn’t a theme yet. Paste the whole answer, including the braces."); }}>Try it on</button>
  </div>;
}

function Choice<T extends string>({ label, options, value, onChange }: { label: string; options: readonly { id: T; title: string }[]; value: T; onChange(value: T): void }) {
  return <div role="group" aria-label={label}><p className="mb-1.5 text-sm font-semibold">{label}</p>
    <div className="flex flex-wrap gap-1.5">{options.map(({ id, title }) => <button key={id} type="button" aria-pressed={id === value} onClick={() => onChange(id)}
      className={`min-h-11 rounded-full px-4 text-sm font-semibold ${id === value ? "bg-mint text-mint-ink" : "bg-elevated hover:bg-hover"}`}>{title}</button>)}</div></div>;
}
function Slide({ label, value, min, max, step = 0.05, onChange }: { label: string; value: number; min: number; max: number; step?: number; onChange(value: number): void }) {
  return <label className="block text-sm font-semibold">{label}
    <input type="range" className="block h-11 w-full accent-mint" min={min} max={max} step={step} value={value} onChange={(event) => onChange(Number(event.target.value))} /></label>;
}

function Editor({ id, theme: first, shared: wasShared, onDone }: { id: string | null; theme: Theme; shared: boolean; onDone(id: string | null, theme: Theme): void }) {
  const [theme, setTheme] = useState(first);
  const [shared, setShared] = useState(wasShared);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const { showToast } = useToast();
  const set = (next: Partial<Theme>) => setTheme((now) => ({ ...now, ...next }));
  const arrange = (next: Partial<Theme["layout"]>) => set({ layout: { ...theme.layout, ...next } });
  useEffect(() => { tryOn(theme); }, [theme]);
  // Leaving the page without saving brings back what was on.
  useEffect(() => putBack, []);
  const problems = hardToRead(theme);
  const save = async () => {
    const ready = readTheme(theme);
    if (!ready) { setError("Give your theme and your app a name."); return; }
    setBusy(true); setError("");
    try {
      const body = z.object({ id: z.uuid() }).parse(await ask(id ? `/api/themes/${id}` : "/api/themes", id ? "PUT" : "POST", { theme: ready, shared }));
      onDone(body.id, ready);
    } catch (failure) { setError(trouble(failure)); setBusy(false); }
  };
  const copy = async () => { try { await navigator.clipboard.writeText(JSON.stringify(withoutCode(theme), null, 2)); showToast("Theme copied. Anyone can paste it under “Ask an AI”."); } catch { showToast("Couldn’t copy the theme."); } };
  const field = "mt-1 block min-h-11 w-full rounded-lg border border-line/60 bg-elevated px-3 font-normal text-fg";
  const group = "space-y-5 border-t border-line/50 pt-5";
  return <div className="space-y-6">
    <p className="text-sm text-muted">Everything you change shows right away. Nobody else sees it until you save.</p>
    <div className="grid gap-4 sm:grid-cols-3">
      <label className="text-sm font-semibold">Theme name<input className={field} maxLength={40} value={theme.name} onChange={(event) => set({ name: event.target.value })} /></label>
      <label className="text-sm font-semibold">App name<input className={field} maxLength={24} value={theme.app.name} onChange={(event) => set({ app: { ...theme.app, name: event.target.value } })} /></label>
      <label className="text-sm font-semibold">Logo (an emoji, or empty for the leaf)<input className={field} maxLength={8} value={theme.app.mark} onChange={(event) => set({ app: { ...theme.app, mark: event.target.value } })} /></label>
    </div>
    <div className={group}><h3 className="text-lg font-bold">Colors</h3>
      <div className="grid grid-cols-2 gap-3 sm:grid-cols-3">{COLORS.map(({ key, title }) => <label key={key} className="flex min-h-11 items-center gap-3 text-sm font-semibold">
        <input type="color" className="size-11 shrink-0 cursor-pointer rounded-lg border border-line bg-transparent p-0.5" value={theme.colors[key]} onChange={(event) => set({ colors: { ...theme.colors, [key]: event.target.value } })} />{title}</label>)}</div>
      {problems.length > 0 && <ul role="status" className="text-sm text-warn">{problems.map((problem) => <li key={problem}>{problem}.</li>)}</ul>}
    </div>
    <div className={group}><h3 className="text-lg font-bold">Type</h3>
      <Choice label="Text" options={FONTS} value={theme.font} onChange={(font) => set({ font })} />
      <Choice label="Headings" options={FONTS} value={theme.heading} onChange={(heading) => set({ heading })} />
      <Slide label="Text size" min={0.85} max={1.25} value={theme.textSize} onChange={(textSize) => set({ textSize })} />
    </div>
    <div className={group}><h3 className="text-lg font-bold">Layout</h3>
      <p className="text-sm text-muted">Where things are, in a window wide enough for it.</p>
      <Choice label="Places" options={NAVS} value={theme.layout.nav} onChange={(nav) => arrange({ nav })} />
      <Choice label="Player" options={PLAYERS} value={theme.layout.player} onChange={(player) => arrange({ player })} />
      <Choice label="Frame" options={FRAMES} value={theme.layout.frame} onChange={(frame) => arrange({ frame })} />
      <Choice label="Albums and playlists" options={CARDS} value={theme.layout.cards} onChange={(cards) => arrange({ cards })} />
      <Choice label="Cover art" options={COVERS} value={theme.layout.covers} onChange={(covers) => arrange({ covers })} />
      <Choice label="Large cards" options={FEATURES} value={theme.layout.features} onChange={(features) => arrange({ features })} />
      <div className="flex items-center justify-between gap-4"><span className="text-sm font-semibold">Pixel icons</span><Switch label="Pixel icons" checked={theme.layout.pixelIcons} onCheckedChange={(pixelIcons) => arrange({ pixelIcons })} /></div>
      <Choice label="Art from" options={LOOKS} value={theme.look} onChange={(look) => set({ look })} />
    </div>
    <div className={group}><h3 className="text-lg font-bold">Words</h3>
      <div className="grid gap-4 sm:grid-cols-3">{WORDS.map(({ key, title }) => <label key={key} className="text-sm font-semibold">{title}
        <input className={field} maxLength={30} placeholder={title} value={theme.words[key]} onChange={(event) => set({ words: { ...theme.words, [key]: event.target.value } })} /></label>)}</div>
    </div>
    <div className={group}><h3 className="text-lg font-bold">Shape</h3>
      <div className="grid gap-x-6 gap-y-2 sm:grid-cols-3">
        <Slide label="Round corners" min={0} max={2} value={theme.roundness} onChange={(roundness) => set({ roundness })} />
        <Slide label="Space" min={0.85} max={1.2} value={theme.spacing} onChange={(spacing) => set({ spacing })} />
        <Slide label="Icon lines" min={1} max={3.5} step={0.25} value={theme.iconWeight} onChange={(iconWeight) => set({ iconWeight })} />
      </div>
      <Choice label="Edges" options={EDGES} value={theme.edge} onChange={(edge) => set({ edge })} />
      <div className="flex items-center justify-between gap-4"><span className="text-sm font-semibold">Sharp icons</span><Switch label="Sharp icons" checked={theme.sharpIcons} onCheckedChange={(sharpIcons) => set({ sharpIcons })} /></div>
    </div>
    <div className={group}><h3 className="text-lg font-bold">Background</h3>
      <div className="flex items-center justify-between gap-4"><span className="text-sm font-semibold">Take colors from album covers</span>
        <Switch label="Take colors from album covers" checked={theme.backdrop === "art"} onCheckedChange={(on) => set({ backdrop: on ? "art" : "theme" })} /></div>
      <Choice label="Texture" options={TEXTURES} value={theme.texture} onChange={(texture) => set({ texture, ...(texture !== "none" && { backdrop: "theme" }) })} />
      <Slide label="Texture strength" min={0} max={1} value={theme.textureStrength} onChange={(textureStrength) => set({ textureStrength })} />
      <div><p className="mb-1.5 text-sm font-semibold">Glow</p><div className="flex flex-wrap items-center gap-2">
        {theme.glow.map((color, at) => <input key={at} type="color" aria-label={`Glow ${at + 1}`} className="size-11 cursor-pointer rounded-lg border border-line bg-transparent p-0.5" value={color} onChange={(event) => set({ glow: theme.glow.map((old, place) => place === at ? event.target.value : old) })} />)}
        {theme.glow.length < 3 && <button type="button" className={quiet} onClick={() => set({ glow: [...theme.glow, theme.colors.accent], backdrop: "theme" })}><Plus aria-hidden className="size-4" />Add</button>}
        {theme.glow.length > 0 && <button type="button" className={`${button} hover:bg-hover`} onClick={() => set({ glow: theme.glow.slice(0, -1) })}>Remove</button>}
      </div></div>
    </div>
    <details className="border-t border-line/50 pt-5"><summary className="min-h-11 cursor-pointer text-lg font-bold">Your own CSS</summary>
      <p className="mb-2 text-sm text-muted">For the browser and the desktop app. It stays with you: people you share the theme with get everything but this.</p>
      <textarea aria-label="Your own CSS" spellCheck={false} rows={8} maxLength={20000} className="block w-full rounded-lg border border-line/60 bg-elevated p-3 font-mono text-xs" value={theme.css} onChange={(event) => set({ css: event.target.value })} /></details>
    <div className="flex items-center justify-between gap-4 border-t border-line/50 pt-5"><div><p className="text-sm font-semibold">Share with other members</p><p className="text-xs text-muted">They can use it, but not change it.</p></div>
      <Switch label="Share with other members" checked={shared} onCheckedChange={setShared} /></div>
    {error && <p role="alert" className="text-sm text-danger">{error}</p>}
    <div className="sticky bottom-0 -mx-2 flex flex-wrap gap-2 rounded-xl bg-surface p-2">
      <button type="button" className={main} disabled={busy} onClick={() => void save()}>{busy ? "Saving…" : "Save and use"}</button>
      <button type="button" className={quiet} onClick={() => onDone(null, theme)}>Cancel</button>
      <button type="button" className={`${button} hover:bg-hover`} onClick={() => void copy()}><Share2 aria-hidden className="size-4" />Copy as text</button>
      <button type="button" className={`${button} hover:bg-hover`} onClick={() => setTheme({ ...mintTheme, name: theme.name })}>Start from Mint</button>
    </div>
  </div>;
}
