import clsx from "clsx";
import { useId, useState, useSyncExternalStore, type FormEvent } from "react";
import { fieldStart, fieldTrouble, type Act, type Field, type FieldValue, type FieldValues, type SavedValues } from "@mint/client/feature-ui";
import { Switch } from "@/components/ui/interactive";
import { Button, Input } from "@/components/ui/primitives";
import { useSurface } from "./surface";

const box = "ui-field min-h-11 w-full rounded-control bg-elevated px-4 text-fg ring-1 placeholder:text-faint focus-visible:ring-2 focus-visible:ring-action";

/** One field of a form or of a plugin's settings. */
export function FieldInput({ field, value, error, disabled, onChange, removed, onRemove }: { field: Field; value: FieldValue | undefined; error?: string; disabled?: boolean; onChange: (value: FieldValue | undefined) => void; /** A saved secret goes away with the next save. */ removed?: boolean; onRemove?: (remove: boolean) => void }) {
  const id = useId(), help = error ?? field.help, said = help ? `${id}-help` : undefined;
  const below = help && <p id={said} role={error ? "alert" : undefined} className={clsx("mt-1.5 text-sm", error ? "text-danger" : "text-muted")}>{help}</p>;
  const usual = { label: field.label, name: field.id, hint: field.help, error, disabled };
  switch (field.kind) {
    case "switch": return <div className="flex min-h-11 items-center gap-4"><div className="min-w-0 flex-1"><p className="text-sm font-semibold">{field.label}</p>{below}</div><Switch label={field.label} checked={value === true} disabled={disabled} onCheckedChange={onChange} /></div>;
    case "choice": return <div><label htmlFor={id} className="mb-1.5 block text-sm font-semibold text-fg">{field.label}</label>
      <select id={id} className={clsx(box, error ? "ring-danger" : "ring-line hover:ring-faint")} aria-describedby={said} aria-invalid={!!error || undefined} disabled={disabled} value={String(value ?? "")} onChange={(event) => onChange(event.target.value)}>
        {value === undefined && <option value="" disabled>Choose…</option>}{field.options.map((option) => <option key={option.value} value={option.value}>{option.label}</option>)}</select>{below}</div>;
    case "text": return field.long ? <div><label htmlFor={id} className="mb-1.5 block text-sm font-semibold text-fg">{field.label}</label>
      <textarea id={id} rows={4} className={clsx(box, "py-3", error ? "ring-danger" : "ring-line hover:ring-faint")} maxLength={field.max} placeholder={field.placeholder} aria-describedby={said} aria-invalid={!!error || undefined} disabled={disabled} value={String(value ?? "")} onChange={(event) => onChange(event.target.value)} />{below}</div>
      : <Input {...usual} maxLength={field.max} placeholder={field.placeholder} autoComplete="off" value={String(value ?? "")} onChange={(event) => onChange(event.target.value)} />;
    case "number": return <Input {...usual} type="number" inputMode="decimal" min={field.min} max={field.max} step={field.step} value={value === undefined ? "" : Number(value)} onChange={(event) => onChange(event.target.value === "" ? undefined : event.target.valueAsNumber)} />;
    case "slider": return <div><label htmlFor={id} className="flex items-baseline justify-between gap-3 text-sm font-semibold text-fg"><span>{field.label}</span><output htmlFor={id} className="tabular-nums text-muted">{String(value ?? field.min)}</output></label>
      <input id={id} type="range" className="block h-11 w-full accent-mint" min={field.min} max={field.max} step={field.step} aria-describedby={said} disabled={disabled} value={Number(value ?? field.min)} onChange={(event) => onChange(Number(event.target.value))} />{below}</div>;
    case "time": return <Input {...usual} type="time" value={String(value ?? "")} onChange={(event) => onChange(event.target.value || undefined)} />;
    case "secret": return <div><Input {...usual} type="password" autoComplete="new-password" placeholder={removed ? "Goes away when you save." : field.saved ? "Saved. Write a new one to change it." : ""} value={String(value ?? "")} onChange={(event) => onChange(event.target.value || undefined)} />
      {onRemove && field.saved && !field.needed && <button type="button" aria-label={`${removed ? "Keep" : "Remove"}: ${field.label}`} onClick={() => onRemove(!removed)} className="min-h-11 text-sm font-semibold text-fg hover:underline focus-visible:outline-2 focus-visible:outline-mint">{removed ? "Keep it" : "Remove"}</button>}</div>;
  }
}

export function useFields(fields: Field[]) {
  // What the server says anew is taken over, except for what is being changed.
  const [changed, setChanged] = useState<FieldValues>({}), [cleared, setCleared] = useState<string[]>([]), [trouble, setTrouble] = useState<{ field?: string; error: string } | null>(null);
  const start = fieldStart(fields), values: FieldValues = { ...start, ...changed };
  for (const id of cleared) delete values[id];
  return {
    values, cleared, changed: Object.keys(changed).length > 0 || cleared.length > 0, trouble, setTrouble,
    set(id: string, value: FieldValue | undefined) {
      setTrouble((old) => old?.field === id || !old?.field ? null : old);
      setChanged(({ [id]: _old, ...rest }) => value === undefined ? rest : { ...rest, [id]: value });
      setCleared((old) => value === undefined ? [...old, id] : old.filter((one) => one !== id));
    },
    /** Back to what the server said. */
    drop(id: string) { setChanged(({ [id]: _old, ...rest }) => rest); setCleared((old) => old.filter((one) => one !== id)); },
    /** The same for what was sent, except for what is another by now. */
    sent(values: SavedValues) { setChanged((old) => Object.fromEntries(Object.entries(old).filter(([id, value]) => !(id in values) || values[id] !== value))); setCleared((old) => old.filter((id) => values[id] !== null)); },
    reset() { setChanged({}); setCleared([]); setTrouble(null); },
    check() { const wrong = fieldTrouble(fields, values); setTrouble(wrong); return !wrong; },
  };
}

export function FeatureForm({ fields, button, at, ...act }: { fields: Field[]; button: string; at: string } & Act) {
  const { run } = useSurface(), form = useFields(fields), key = `${at}:form`;
  const busy = useSyncExternalStore(run.subscribe, () => run.busy(key), () => false);
  const submit = async (event: FormEvent) => {
    event.preventDefault();
    if (!form.check()) return;
    const sent = await run.send(key, act, form.values);
    if (!sent) return;
    if (sent.ok) form.reset(); else form.setTrouble(sent);
  };
  const { trouble } = form, loose = trouble && !fields.some(({ id }) => id === trouble.field);
  return <form noValidate onSubmit={(event) => void submit(event)} className="max-w-xl space-y-5">
    {fields.map((field) => <FieldInput key={field.id} field={field} value={form.values[field.id]} error={trouble?.field === field.id ? trouble.error : undefined} disabled={busy} onChange={(value) => form.set(field.id, value)} />)}
    {loose && <p role="alert" className="text-sm text-danger">{trouble.error}</p>}
    <Button type="submit" loading={busy} className="rounded-full">{button}</Button>
  </form>;
}
