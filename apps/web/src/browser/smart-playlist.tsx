import React, { useState } from "react";
import { Sparkles } from "lucide-react";
import { choose, fieldsFor, isChosen, smartChoices, smartPresets, smartRules, type SmartPreset, type SmartRules } from "@mint/client/smart-playlists";
import { Dialog } from "@/components/ui/interactive";
import { changePlaylist, errorMessage, pillButton, primaryButton } from "./playlist-actions";

/** One click makes a playlist that Mint keeps filled. */
export function SmartStarts({ onPick }: { onPick: (preset: SmartPreset) => Promise<unknown> }) {
  const [busy, setBusy] = useState("");
  const [error, setError] = useState("");
  const pick = async (preset: SmartPreset) => {
    setBusy(preset.id); setError("");
    try { await onPick(preset); } catch (failure) { setError(errorMessage(failure)); setBusy(""); }
  };
  return <section aria-labelledby="smart-starts-heading" className="mt-8">
    <h2 id="smart-starts-heading" className="text-xl font-bold">Let Mint fill it</h2>
    <p className="mt-1 text-sm text-muted">These stay up to date by themselves.</p>
    <div className="mt-3 flex flex-wrap gap-2">
      {smartPresets.map((preset) => <button key={preset.id} type="button" disabled={!!busy} aria-busy={busy === preset.id || undefined} className={pillButton} onClick={() => void pick(preset)}>
        <Sparkles className="size-4 text-mint" aria-hidden />{preset.title}
      </button>)}
    </div>
    {error && <p role="alert" className="mt-3 text-sm text-warn">{error}</p>}
  </section>;
}

/** What Mint puts in a smart playlist. */
export function SmartRulesDialog({ id, saved, onClose }: { id: string; saved: SmartRules; onClose: () => void }) {
  const [rules, setRules] = useState(saved);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const save = async () => {
    setBusy(true); setError("");
    try { await changePlaylist(id, { action: "update", rules: smartRules(rules) }); onClose(); }
    catch (failure) { setError(errorMessage(failure)); setBusy(false); }
  };
  return <Dialog open onOpenChange={(open) => { if (!open) onClose(); }} title="What’s in this playlist">
    <form noValidate className="grid gap-4" onSubmit={(event) => { event.preventDefault(); if (!busy) void save(); }}>
      {smartChoices.map(({ label, options }) => <div key={label} role="group" aria-label={label}>
        <p className="mb-2 text-sm font-semibold">{label}</p>
        <div className="flex flex-wrap gap-2">{options.map((option) => {
          const active = isChosen(rules, option);
          return <button key={option.label} type="button" aria-pressed={active} onClick={() => setRules(choose(rules, option))}
            className={`min-h-10 rounded-full px-4 text-sm font-semibold focus-visible:outline-2 focus-visible:outline-mint ${active ? "bg-mint text-mint-ink" : "bg-surface hover:bg-hover"}`}>{option.label}</button>;
        })}</div>
      </div>)}
      <details>
        <summary className="flex min-h-11 cursor-pointer items-center text-sm font-semibold">More</summary>
        <div className="mt-2 grid gap-3 sm:grid-cols-2">{fieldsFor(saved).map(({ key, label, max, numeric }) => <label key={key} className="grid gap-1 text-sm">{label}
          <input value={String(rules[key] ?? "")} maxLength={max} inputMode={numeric ? "decimal" : undefined} onChange={(event) => setRules({ ...rules, [key]: event.target.value })}
            className="ui-field min-h-11 rounded-control bg-surface px-3" />
        </label>)}</div>
      </details>
      {error && <p role="alert" className="text-sm text-warn">{error}</p>}
      <div className="flex justify-end gap-2">
        <button type="button" className={pillButton} onClick={onClose}>Cancel</button>
        <button type="submit" className={primaryButton} disabled={busy}>{busy ? "Saving…" : "Save"}</button>
      </div>
    </form>
  </Dialog>;
}
