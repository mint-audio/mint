import Slider from "@react-native-community/slider";
import React, { useRef, useState, useSyncExternalStore } from "react";
import { Pressable, View } from "react-native";
import { Switch } from "../../ui/switch";
import { fieldStart, fieldTrouble, savesAtOnce, writtenValues, type Act, type Field, type FieldValue, type FieldValues, type SavedValues } from "@mint/client/feature-ui";
import { FEATURE_OFFLINE } from "@mint/client/features";
import { Button, Chip, fieldStyles } from "../../ui/primitives";
import { Text, TextInput } from "../../ui/text";
import { colors as c } from "../../ui/theme";
import { says } from "./load";
import { f } from "./styles";
import { useSurface } from "./surface";

/** "730" and "7:30" are times too. */
const asTime = (text: string) => { const [, hours, minutes] = /^\s*(\d{1,2})[:.]?(\d{2})\s*$/.exec(text) ?? []; return hours && minutes ? `${hours.padStart(2, "0")}:${minutes}` : text; };

/** One field of a form or of a plugin's settings. */
export function FieldInput({ field, value, error, disabled, onChange, onDone, removed, onRemove }: { field: Field; value: FieldValue | undefined; error?: string; disabled?: boolean; onChange(value: FieldValue | undefined): void; onDone?(): void; /** A saved secret goes away with the next save. */ removed?: boolean; onRemove?(remove: boolean): void }) {
  // A number being written isn't always one yet.
  const [written, setWritten] = useState<string>();
  const below = error ? <Text accessibilityRole="alert" style={f.error}>{error}</Text> : field.help ? <Text style={f.note}>{field.help}</Text> : null;
  if (field.kind === "switch") return <View style={{ flexDirection: "row", alignItems: "center", gap: 16, minHeight: 44 }}><View style={[f.grow, { gap: 3 }]}><Text style={f.label}>{field.label}</Text>{below}</View>
    <Switch accessibilityLabel={field.label} trackColor={{ true: c.mint }} value={value === true} disabled={disabled} onValueChange={onChange} /></View>;
  const input = (props: React.ComponentProps<typeof TextInput>) => <TextInput accessibilityLabel={field.label} placeholderTextColor={c.muted} autoCapitalize="none" editable={!disabled} style={[fieldStyles.input, !!error && f.wrong]} {...props} />;
  const body = (() => {
    switch (field.kind) {
      case "choice": return <View accessibilityLabel={field.label} style={[f.buttons, disabled && { opacity: 0.5 }]}>{field.options.map(option => <Chip key={option.value} label={option.label} active={option.value === value} onPress={() => { if (!disabled) onChange(option.value); }} />)}</View>;
      case "slider": return <Slider accessibilityLabel={field.label} style={{ height: 44 }} minimumTrackTintColor={c.mint} maximumTrackTintColor={c.line} thumbTintColor={c.text} disabled={disabled} minimumValue={field.min} maximumValue={field.max} step={field.step}
        value={Number(value ?? field.min)} onValueChange={next => onChange(Number(next.toFixed(4)))} />;
      case "text": return input({ maxLength: field.max, placeholder: field.placeholder, autoCapitalize: "sentences", multiline: field.long, value: String(value ?? ""), onChangeText: onChange, ...field.long ? { style: [fieldStyles.input, { minHeight: 110, textAlignVertical: "top" }, !!error && f.wrong] } : { onSubmitEditing: onDone, returnKeyType: "done" } });
      case "number": return input({ keyboardType: "decimal-pad", value: written ?? (value === undefined ? "" : String(value)), onBlur: () => setWritten(undefined), onSubmitEditing: onDone,
        onChangeText: text => { setWritten(text); const next = Number(text.replace(",", ".")); onChange(text.trim() ? next : undefined); } });
      case "time": return input({ placeholder: "07:30", keyboardType: "numbers-and-punctuation", maxLength: 5, value: written ?? String(value ?? ""), onBlur: () => setWritten(undefined), onSubmitEditing: onDone, onChangeText: text => { setWritten(text); onChange(asTime(text) || undefined); } });
      case "secret": return input({ secureTextEntry: true, autoCorrect: false, autoComplete: "off", placeholder: removed ? "Goes away when you save." : field.saved ? "Saved. Write a new one to change it." : "", value: String(value ?? ""), onChangeText: text => onChange(text || undefined), onSubmitEditing: onDone });
    }
  })();
  return <View style={{ gap: 8 }}><View style={{ flexDirection: "row", justifyContent: "space-between", gap: 12 }}><Text style={[f.label, { flexShrink: 1 }]}>{field.label}</Text>{field.kind === "slider" && <Text style={f.quiet}>{String(value ?? field.min)}</Text>}</View>{body}{below}
    {field.kind === "secret" && onRemove && field.saved && !field.needed && <Pressable accessibilityRole="button" accessibilityLabel={`${removed ? "Keep" : "Remove"}: ${field.label}`} onPress={() => onRemove(!removed)} style={f.again}><Text style={f.strong}>{removed ? "Keep it" : "Remove"}</Text></Pressable>}</View>;
}

export function useFields(fields: Field[]) {
  // What the server says anew is taken over, except for what is being changed.
  const [changed, setChanged] = useState<FieldValues>({}), [cleared, setCleared] = useState<string[]>([]), [trouble, setTrouble] = useState<{ field?: string; error: string } | null>(null);
  const values: FieldValues = { ...fieldStart(fields), ...changed };
  for (const id of cleared) delete values[id];
  return {
    values, cleared, changed: Object.keys(changed).length > 0 || cleared.length > 0, trouble, setTrouble,
    set(id: string, value: FieldValue | undefined) {
      setTrouble(old => old?.field === id || !old?.field ? null : old);
      setChanged(({ [id]: _old, ...rest }) => value === undefined ? rest : { ...rest, [id]: value });
      setCleared(old => value === undefined ? [...old, id] : old.filter(one => one !== id));
    },
    /** Back to what the server said. */
    drop(id: string) { setChanged(({ [id]: _old, ...rest }) => rest); setCleared(old => old.filter(one => one !== id)); },
    /** The same for what was sent, except for what is another by now. */
    sent(values: SavedValues) { setChanged(old => Object.fromEntries(Object.entries(old).filter(([id, value]) => !(id in values) || values[id] !== value))); setCleared(old => old.filter(id => values[id] !== null)); },
    reset() { setChanged({}); setCleared([]); setTrouble(null); },
    check() { const wrong = fieldTrouble(fields, values); setTrouble(wrong); return !wrong; },
  };
}
const Fields = ({ fields, form, busy = false, change, done, secrets }: { fields: Field[]; form: ReturnType<typeof useFields>; busy?: boolean; change(field: Field, value: FieldValue | undefined): void; done(): void; /** Saved ones can be taken away. */ secrets?: boolean }) => <>
  {fields.map(field => <FieldInput key={field.id} field={field} value={form.values[field.id]} error={form.trouble?.field === field.id ? form.trouble.error : undefined} disabled={busy} onChange={value => change(field, value)} onDone={done}
    removed={form.cleared.includes(field.id)} onRemove={secrets ? remove => { if (remove) form.set(field.id, undefined); else form.drop(field.id); } : undefined} />)}
  {form.trouble && !fields.some(({ id }) => id === form.trouble!.field) && <Text accessibilityRole="alert" style={f.error}>{form.trouble.error}</Text>}
</>;

export function FeatureForm({ fields, button, at, ...act }: { fields: Field[]; button: string; at: string } & Act) {
  const { run, screen } = useSurface(), form = useFields(fields), key = `${at}:form`, busy = useSyncExternalStore(run.subscribe, () => run.busy(key), () => false);
  async function send() {
    if (screen.offline) return screen.notify(FEATURE_OFFLINE);
    if (!form.check()) return;
    const sent = await run.send(key, act, form.values);
    if (sent?.ok) form.reset(); else if (sent) form.setTrouble(sent);
  }
  return <View style={{ gap: 18, maxWidth: 560 }}><Fields fields={fields} form={form} busy={busy} change={(field, value) => form.set(field.id, value)} done={() => void send()} />
    <View style={[{ flexDirection: "row" }, screen.offline && { opacity: 0.45 }]}><Button primary label={button} disabled={busy} onPress={() => void send()} /></View></View>;
}

/** Fields that are kept: what is flipped or picked at once, what is written with one button. Nothing is locked while it is
 * on its way, so the keyboard stays. */
export function SavedFields({ fields, save }: { fields: Field[]; save(values: SavedValues): Promise<unknown> }) {
  const form = useFields(fields), [saving, setSaving] = useState(0), last = useRef<Promise<void>>(Promise.resolve());
  // One after the other, so that the newest answer is the last one.
  function keep(values: SavedValues) {
    setSaving(count => count + 1);
    last.current = last.current.then(() => save(values)).then(() => form.sent(values), (error: unknown) => {
      const { field } = error as { field?: string };
      form.sent(Object.fromEntries(fields.flatMap(one => one.id in values && savesAtOnce(one) ? [[one.id, values[one.id]!]] : [])));
      form.setTrouble({ ...field ? { field } : {}, error: says(error) });
    }).then(() => setSaving(count => count - 1));
  }
  function change(field: Field, value: FieldValue | undefined) {
    // A secret that isn't written after all stays as it was.
    if (field.kind === "secret" && value === undefined) return form.drop(field.id);
    form.set(field.id, value);
    if (savesAtOnce(field) && value !== undefined) keep({ [field.id]: value });
  }
  const submit = () => { if (form.changed && form.check()) keep(writtenValues(fields, form.values, form.cleared)); };
  return <View style={{ gap: 18 }}><Fields fields={fields} form={form} change={change} done={submit} secrets />
    {!fields.every(savesAtOnce) && <View style={{ flexDirection: "row" }}><Button label={saving ? "Saving…" : "Save"} disabled={!form.changed && !saving} onPress={submit} /></View>}</View>;
}
