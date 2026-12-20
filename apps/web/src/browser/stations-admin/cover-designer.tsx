import { pictureUrl } from "@mint/client/picture";
import { ImageOff, Shuffle } from "lucide-react";
import { COVER_PALETTES, COVER_PATTERNS, type Cover } from "@mint/client/stations";
import { MintCover } from "@/components/app/mint-cover";
import { Field, field, focus, ghost } from "./shared";

const pick = <T,>(items: readonly T[]) => items[Math.floor(Math.random() * items.length)]!;

/** Live cover editor: type, colours, pattern and an optional photo from the station's own songs. */
export function CoverDesigner({ cover, photos, onChange }: { cover: Cover; photos: string[]; onChange: (cover: Cover) => void }) {
  const set = (part: Partial<Cover>) => onChange({ ...cover, ...part });
  const shuffle = () => { const [paper, ink, accent] = pick(COVER_PALETTES); set({ paper, ink, accent, pattern: pick(COVER_PATTERNS) }); };
  return <div className="space-y-5">
    <MintCover cover={cover} className="mx-auto w-full max-w-72 shadow-floating" />
    <button type="button" onClick={shuffle} className={`${ghost} w-full`}><Shuffle className="size-4" aria-hidden />Surprise me</button>
    <Field label="Cover text" hint="Up to 4 lines"><textarea rows={2} maxLength={40} className={field} value={cover.title} onChange={(event) => set({ title: event.target.value })} /></Field>
    <Field label="Corner text"><input maxLength={20} className={field} value={cover.caption} onChange={(event) => set({ caption: event.target.value })} /></Field>
    <fieldset><legend className="mb-2 text-xs font-bold text-muted">Colours</legend>
      <div className="grid grid-cols-8 gap-2">{COVER_PALETTES.map(([paper, ink, accent]) => {
        const on = cover.paper === paper && cover.ink === ink && cover.accent === accent;
        return <button key={paper} type="button" aria-pressed={on} aria-label={`Palette ${paper}`} onClick={() => set({ paper, ink, accent })}
          className={`relative aspect-square overflow-hidden rounded-full ${focus} ${on ? "ring-2 ring-fg ring-offset-2 ring-offset-surface" : ""}`} style={{ background: `linear-gradient(135deg, ${paper} 50%, ${accent} 50%)` }}>
          <span className="absolute inset-[34%] rounded-full" style={{ background: ink }} /></button>;
      })}</div>
      <div className="mt-3 grid grid-cols-3 gap-2">{([["paper", "Background"], ["ink", "Text"], ["accent", "Pattern"]] as const).map(([key, label]) =>
        <label key={key} className="flex items-center gap-2 rounded-xl bg-bg/60 p-1.5 text-xs text-muted ring-1 ring-line/60">
          <input type="color" aria-label={`${label} colour`} value={cover[key]} onChange={(event) => set({ [key]: event.target.value })} className="size-8 shrink-0 cursor-pointer rounded-lg border-0 bg-transparent p-0" />
          <span className="truncate">{label}</span></label>)}</div>
    </fieldset>
    <fieldset><legend className="mb-2 text-xs font-bold text-muted">Pattern</legend>
      <div className="grid grid-cols-5 gap-2">{COVER_PATTERNS.map((pattern) => <button key={pattern} type="button" aria-label={pattern} title={pattern} aria-pressed={cover.pattern === pattern} onClick={() => set({ pattern })}
        className={`overflow-hidden rounded-lg ${focus} ${cover.pattern === pattern ? "ring-2 ring-fg ring-offset-2 ring-offset-surface" : "opacity-75 hover:opacity-100"}`}>
        <MintCover cover={{ ...cover, title: "", caption: "", photo: null, pattern }} className="cover-swatch" /></button>)}</div>
    </fieldset>
    {photos.length > 0 && <fieldset><legend className="mb-2 text-xs font-bold text-muted">Photo</legend>
      <div className="flex gap-2 overflow-x-auto p-1">
        <button type="button" aria-label="No photo" aria-pressed={!cover.photo} onClick={() => set({ photo: null })} className={`grid size-14 shrink-0 place-items-center rounded-lg bg-elevated text-muted ${focus} ${cover.photo ? "" : "ring-2 ring-fg"}`}><ImageOff className="size-5" aria-hidden /></button>
        {photos.map((photo) => <button key={photo} type="button" aria-label="Use this artwork" aria-pressed={cover.photo === photo} onClick={() => set({ photo })}
          className={`size-14 shrink-0 overflow-hidden rounded-lg ${focus} ${cover.photo === photo ? "ring-2 ring-fg" : "opacity-75 hover:opacity-100"}`}>
          <img src={pictureUrl(photo)} alt="" loading="lazy" referrerPolicy="no-referrer" className="size-full object-cover" /></button>)}
      </div></fieldset>}
  </div>;
}
