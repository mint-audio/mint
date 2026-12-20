import { useEffect, useState } from "react";
import { Check, ClipboardCopy, Loader2, Sparkles } from "lucide-react";
import type { Cover } from "@mint/client/stations";
import { MintCover } from "@/components/app/mint-cover";
import { Switch } from "@/components/ui/interactive";
import { useToast } from "@/components/ui/toast";
import { askMint, useAssistant } from "../assistant";
import { copyText } from "@/lib/copy-text";
import { asError, call, Field, field, panel, primary, Problems, problemsFor, secondary, StationError } from "./shared";

type Brief = { prompt: string; totals: { listeners: number; songs: number; plays: number } };
type Preview = { stations: { id: string; title: string; cover: Cover; category: string; songs: number; known: number; replaces: boolean; sample: { title: string; artist: string }[] }[] };
const ideas = ["A late-night drive", "Deep cuts from our favourite artists", "Sunday morning, slow and warm", "High-energy gym set", "What our listeners would love but haven’t heard"];

/** Two steps: copy a prompt built from what people play here, then paste the agent's answer to check and add it. */
export function AiPanel({ onAdded }: { onAdded: () => void }) {
  const { showToast } = useToast();
  const [idea, setIdea] = useState("");
  const [stations, setStations] = useState(3);
  const [songs, setSongs] = useState(30);
  const [prompt, setPrompt] = useState("");
  const [text, setText] = useState("");
  const [replace, setReplace] = useState(false);
  const [publish, setPublish] = useState(true);
  const [busy, setBusy] = useState("");
  const [error, setError] = useState<StationError | null>(null);
  const [preview, setPreview] = useState<Preview | null>(null);
  const copy = async (value: string, done: string) => {
    const copied = await copyText(value);
    showToast(copied ? done : "Your browser blocked copying. Select the text and copy it.", copied ? "success" : "error");
  };
  const brief = async () => {
    setBusy("brief");
    try { const next = await call<Brief>("/brief", "POST", { idea: idea.trim(), stations, songs }); setPrompt(next.prompt); await copy(next.prompt, "Prompt copied"); }
    catch (failure) { showToast(asError(failure).message, "error"); }
    finally { setBusy(""); }
  };
  // The answer is checked by the server as soon as it is pasted, so nothing is added by surprise.
  useEffect(() => {
    setPreview(null); setError(null);
    if (!text.trim()) return;
    let active = true;
    const timer = window.setTimeout(() => {
      setBusy("check");
      call<Preview>("/import", "POST", { text, check: true, replace, publish: false }).then((next) => { if (active) setPreview(next); },
        (failure: unknown) => { if (active) setError(asError(failure)); }).finally(() => { if (active) setBusy(""); });
    }, 400);
    return () => { active = false; window.clearTimeout(timer); setBusy(""); };
  }, [text, replace]);
  const add = async () => {
    setBusy("add");
    try { await call("/import", "POST", { text, check: false, replace, publish }); showToast(`${preview!.stations.length} ${preview!.stations.length === 1 ? "station" : "stations"} added`, "success"); setText(""); onAdded(); }
    catch (failure) { setPreview(null); setError(asError(failure)); }
    finally { setBusy(""); }
  };
  const report = () => copy(problemsFor(error!), "Problems copied");
  const { enabled } = useAssistant();
  if (enabled) return <section className={`${panel} mx-auto max-w-2xl`} aria-labelledby="ai-ask"><Step n={1} id="ai-ask" title="Tell Mint what to make" detail="It knows what your listeners play most, combined and without names, and adds the stations hidden so you can look first." />
    <div className="space-y-4">
      <textarea rows={3} maxLength={600} aria-label="What should it make?" className={field} value={idea} onChange={(event) => setIdea(event.target.value)} placeholder="Leave empty to let it find what’s missing" />
      <div className="flex flex-wrap gap-2">{ideas.map((item) => <button key={item} type="button" onClick={() => setIdea(item)} className="rounded-full bg-elevated px-3 py-2 text-xs font-semibold text-muted hover:bg-hover hover:text-fg focus-visible:ring-2 focus-visible:ring-action">{item}</button>)}</div>
      <button type="button" className={`${primary} w-full`} onClick={() => askMint(`Make a station for this Mint. ${idea.trim() ? `The idea: ${idea.trim()}` : "Find out what is missing here and choose something our listeners will love."} Keep it hidden until I have seen it.`, true)}><Sparkles className="size-4" aria-hidden />Make it</button></div></section>;
  return <div className="grid items-start gap-6 lg:grid-cols-2">
    <section className={panel} aria-labelledby="ai-ask"><Step n={1} id="ai-ask" title="Ask an AI" detail="Mint writes a prompt with what your listeners play most, combined and without names." />
      <div className="space-y-4">
        <Field label="What should it make?" hint="Optional"><textarea rows={3} maxLength={600} className={field} value={idea} onChange={(event) => setIdea(event.target.value)} placeholder="Leave empty to let it find what’s missing" /></Field>
        <div className="flex flex-wrap gap-2">{ideas.map((item) => <button key={item} type="button" onClick={() => setIdea(item)} className="rounded-full bg-elevated px-3 py-2 text-xs font-semibold text-muted hover:bg-hover hover:text-fg focus-visible:ring-2 focus-visible:ring-action">{item}</button>)}</div>
        <div className="grid grid-cols-2 gap-4">
          <Field label="Stations"><input type="number" min={1} max={20} className={field} value={stations} onChange={(event) => setStations(Math.min(20, Math.max(1, Number(event.target.value) || 1)))} /></Field>
          <Field label="Songs in each"><input type="number" min={5} max={200} className={field} value={songs} onChange={(event) => setSongs(Math.min(200, Math.max(1, Number(event.target.value) || 1)))} /></Field></div>
        <button type="button" className={`${primary} w-full`} disabled={!!busy} onClick={() => void brief()}>{busy === "brief" ? <Loader2 className="size-4 animate-spin" aria-hidden /> : <ClipboardCopy className="size-4" aria-hidden />}Copy prompt</button>
        {prompt && <details className="rounded-xl bg-bg/50 p-3 text-sm"><summary className="cursor-pointer font-semibold">See the prompt</summary><pre className="mt-3 max-h-96 overflow-auto whitespace-pre-wrap text-xs leading-relaxed text-muted">{prompt}</pre></details>}
      </div></section>
    <section className={panel} aria-labelledby="ai-paste"><Step n={2} id="ai-paste" title="Paste its answer" detail="Mint checks the JSON and shows the stations before anything is added." />
      <div className="space-y-4">
        <textarea rows={preview || error ? 5 : 11} spellCheck={false} aria-label="The AI’s answer" className={`${field} font-mono text-xs`} value={text} onChange={(event) => setText(event.target.value)} placeholder={'{ "version": 1, "stations": [ … ] }'} />
        {busy === "check" && <p role="status" className="flex items-center gap-2 text-sm text-muted"><Loader2 className="size-4 animate-spin" aria-hidden />Checking…</p>}
        {error && <><Problems error={error} />{!!error.problems.length && <button type="button" className={`${secondary} w-full`} onClick={() => void report()}><ClipboardCopy className="size-4" aria-hidden />Copy problems for the AI</button>}</>}
        {preview && <ul className="space-y-3">{preview.stations.map((station) => <li key={station.id} className="flex items-center gap-4 rounded-xl bg-bg/50 p-3">
          <MintCover cover={station.cover} className="w-20! shrink-0" /><div className="min-w-0"><h3 className="truncate font-bold">{station.title}</h3>
            <p className="text-xs text-muted">{station.songs} songs · {station.category}{station.replaces && <span className="text-warn"> · Updates existing</span>}</p>
            <p className="mt-1 line-clamp-2 text-xs text-faint">{station.sample.map((song) => `${song.title} – ${song.artist}`).join(", ")}</p></div></li>)}</ul>}
        {text.trim() && <div className="flex flex-wrap gap-x-5"><Switch showLabel checked={replace} onCheckedChange={setReplace} label="Update existing stations" /><Switch showLabel checked={publish} onCheckedChange={setPublish} label="Publish right away" /></div>}
        {preview && <button type="button" className={`${primary} w-full`} disabled={!!busy} onClick={() => void add()}><Check className="size-4" aria-hidden />Add {preview.stations.length} {preview.stations.length === 1 ? "station" : "stations"}</button>}
      </div></section>
  </div>;
}

function Step({ n, id, title, detail }: { n: number; id: string; title: string; detail: string }) {
  return <header className="mb-5 flex gap-3"><span aria-hidden className="grid size-9 shrink-0 place-items-center rounded-full bg-action/15 font-extrabold text-action">{n === 1 ? <Sparkles className="size-4" /> : n}</span>
    <div><h2 id={id} className="text-lg font-bold">{title}</h2><p className="mt-0.5 text-sm text-muted">{detail}</p></div></header>;
}
