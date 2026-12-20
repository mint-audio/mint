import { useRef, useState, type FormEvent } from "react";
import { ChevronRight, Loader2 } from "lucide-react";
import { featureErasePath, featureSettingsPath, readFeatureSettings, type Feature, type FeatureSettings as Mine } from "@mint/client/features";
import { savesAtOnce, writtenValues, type Field, type FieldValue, type SavedValues } from "@mint/client/feature-ui";
import { Switch } from "@/components/ui/interactive";
import { Button } from "@/components/ui/primitives";
import { ConfirmDialog } from "@/components/ui/confirm-dialog";
import { useToast } from "@/components/ui/toast";
import { browserSession } from "../auth-api";
import Link from "../link";
import { FeatureError, featureRequest, useFeatures } from "./api";
import { featureCardClass } from "./blocks";
import { FieldInput, useFields } from "./form";
import { FeatureGlyph } from "./icons";
import { useFeatureData } from "./load";
import { pageHref } from "./surface";

const row = "flex min-h-14 items-center gap-4 px-4 py-3 sm:px-5";
const says = (error: unknown) => error instanceof Error ? error.message : "That didn’t work. Try again.";

/** Fields that are kept: what is flipped or picked at once, what is written with one button. Nothing is locked while it is
 * on its way, so whoever uses the keyboard stays where they are. */
export function SavedFields({ fields, save }: { fields: Field[]; save: (values: SavedValues) => Promise<unknown> }) {
  const form = useFields(fields), [saving, setSaving] = useState(0), last = useRef<Promise<void>>(Promise.resolve());
  // One after the other, so that the newest answer is the last one.
  const keep = (values: SavedValues) => {
    setSaving((count) => count + 1);
    last.current = last.current.then(() => save(values)).then(() => form.sent(values), (error: unknown) => {
      const field = error instanceof FeatureError ? error.field : undefined;
      form.sent(Object.fromEntries(fields.flatMap((one) => one.id in values && savesAtOnce(one) ? [[one.id, values[one.id]!]] : [])));
      form.setTrouble({ ...(field ? { field } : {}), error: says(error) });
    }).then(() => setSaving((count) => count - 1));
  };
  const change = (field: Field, value: FieldValue | undefined) => {
    // A secret that isn't written after all stays as it was.
    if (field.kind === "secret" && value === undefined) return form.drop(field.id);
    form.set(field.id, value);
    if (savesAtOnce(field) && value !== undefined) keep({ [field.id]: value });
  };
  const submit = (event: FormEvent) => {
    event.preventDefault();
    if (form.changed && form.check()) keep(writtenValues(fields, form.values, form.cleared));
  };
  const { trouble } = form, loose = trouble && !fields.some(({ id }) => id === trouble.field);
  return <form noValidate onSubmit={submit} className="space-y-5">
    {fields.map((field) => <FieldInput key={field.id} field={field} value={form.values[field.id]} error={trouble?.field === field.id ? trouble.error : undefined} onChange={(value) => change(field, value)}
      removed={form.cleared.includes(field.id)} onRemove={(remove) => remove ? form.set(field.id, undefined) : form.drop(field.id)} />)}
    {loose && <p role="alert" className="text-sm text-danger">{trouble.error}</p>}
    {!fields.every(savesAtOnce) && <Button type="submit" variant="secondary" aria-busy={saving > 0 || undefined} disabled={!form.changed && !saving} className="rounded-full">{saving ? "Saving…" : "Save"}</Button>}
  </form>;
}

function FeatureCardSettings({ feature }: { feature: Feature }) {
  const { showToast } = useToast(), [busy, setBusy] = useState(false), [erasing, setErasing] = useState(false), at = featureSettingsPath(feature.id), home = feature.pages.find(({ menu, admin }) => menu && !admin);
  const { data, error, reload, set } = useFeatureData<Mine>({ path: at, key: `settings:${feature.id}`, id: feature.id, place: "settings", read: readFeatureSettings });
  const put = async (body: unknown) => set(readFeatureSettings(await featureRequest(at, "PUT", body)));
  const turn = async (change: { on?: boolean; notices?: boolean }) => {
    if (busy) return;
    setBusy(true);
    try { await put(change); await browserSession().catch(() => undefined); } catch (failure) { showToast(says(failure), "error"); } finally { setBusy(false); }
  };
  const erase = async () => {
    setBusy(true);
    try { await featureRequest(featureErasePath(feature.id), "POST", {}); setErasing(false); showToast(`${feature.name} forgot you.`, "success"); reload(); await browserSession().catch(() => undefined); } catch (failure) { showToast(says(failure), "error"); } finally { setBusy(false); }
  };
  const on = data?.on ?? feature.on;
  return <section aria-label={feature.name} className={`${featureCardClass} divide-y divide-line/50`}>
    <div className={row}><FeatureGlyph icon={feature.icon} className="size-6 shrink-0 text-mint" /><h3 className="min-w-0 flex-1 break-words text-lg font-bold">Use {feature.name}</h3><Switch label={`Use ${feature.name}`} checked={on} onCheckedChange={(next) => void turn({ on: next })} /></div>
    {!data && (error ? <p role="status" className={`${row} text-sm text-muted`}><span>{error.message}</span><button type="button" onClick={reload} className="min-h-11 font-semibold text-fg hover:underline">Try again</button></p> : <p role="status" className={`${row} text-sm text-muted`}><Loader2 className="size-4 animate-spin motion-reduce:animate-none" aria-hidden />Loading…</p>)}
    {on && home && <Link href={pageHref(feature, home.id)} className={`${row} text-sm font-semibold hover:bg-elevated/60`}><span className="min-w-0 flex-1">Open {feature.name}</span><ChevronRight className="size-5 shrink-0 text-muted" aria-hidden /></Link>}
    {data && on && <>
      {feature.notices && <div className={row}><p className="min-w-0 flex-1 text-sm font-semibold">Messages from {feature.name}</p><Switch label={`Messages from ${feature.name}`} checked={data.notices} onCheckedChange={(notices) => void turn({ notices })} /></div>}
      {data.fields.length > 0 && <div className="px-4 py-4 sm:px-5"><SavedFields fields={data.fields} save={(values) => put({ values })} /></div>}
    </>}
    {data && data.knows.length > 0 && <div className="px-4 py-4 text-sm sm:px-5"><h4 className="font-semibold">What it learns</h4><ul className="mt-1 space-y-1 text-muted">{data.knows.map((line) => <li key={line}>{line}</li>)}</ul></div>}
    {data && <button type="button" onClick={() => setErasing(true)} className={`${row} w-full text-left text-sm font-semibold text-danger hover:bg-elevated/60`}>Erase my data</button>}
    <ConfirmDialog open={erasing} onOpenChange={setErasing} busy={busy} title={`Erase your data in ${feature.name}?`} description={`Everything ${feature.name} keeps about you goes away, with your settings and messages. This can’t be undone.`} confirmLabel="Erase" onConfirm={() => void erase()} />
  </section>;
}

/** Settings → Plugins: those this member may use, also the ones turned off. */
export const FeatureSettings = () => <div className="space-y-6">{useFeatures().map((feature) => <FeatureCardSettings key={feature.id} feature={feature} />)}</div>;
