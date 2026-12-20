import React, { useMemo, useState } from "react";
import { Alert, Share, StyleSheet, View } from "react-native";
import { Text, TextInput } from "../../ui/text";
import Svg, { Path, Rect } from "react-native-svg";
import { toQR } from "toqr";
import { qrPath } from "../../../../../packages/client/src/qr.ts";
import { peopleLine } from "../../../../web/src/browser/jam-state";
import type { Person } from "@mint/client/people";
import { Button } from "../../ui/primitives";
import { confirm } from "../library/hooks";
import { colors, styles as themed } from "../../ui/theme";
import { Avatar } from "./avatar";

export const s = themed(() => ({
  page: { padding: 16, gap: 16, paddingBottom: 40 },
  card: { padding: 16, gap: 12, backgroundColor: colors.surface, borderRadius: 20 },
  sheet: { paddingHorizontal: 20, paddingBottom: 12, gap: 14 },
  stack: { gap: 12 },
  row: { flexDirection: "row", alignItems: "center", gap: 8 },
  wrap: { flexDirection: "row", flexWrap: "wrap", gap: 8 },
  title: { color: colors.text, fontWeight: "800", fontSize: 22 },
  name: { color: colors.text, fontWeight: "600", fontSize: 16, flexShrink: 1 },
  hint: { color: colors.muted, lineHeight: 21 },
  accent: { color: colors.mint, fontWeight: "700" },
  input: { borderWidth: 1, borderColor: colors.line, color: colors.text, borderRadius: 14, padding: 13, fontSize: 16 },
}));

export function Join({ kind, busy, submit }: { kind: "Jam" | "Blend"; busy: boolean; submit(code: string): void }) {
  const [input, setInput] = useState("");
  const code = (input.match(/\/app\/(?:jam|blend)\/([a-z0-9-]+)/i)?.[1] ?? input).toUpperCase().replace(/[^A-Z0-9]/g, "");
  const label = `${kind} code or link`;
  return <View style={s.stack}>
    <TextInput style={s.input} value={input} onChangeText={setInput} accessibilityLabel={label} placeholder={label}
      autoCorrect={false} autoCapitalize="characters" placeholderTextColor={colors.muted} />
    <Button label={kind === "Jam" ? "Find Jam" : "Preview Blend"} disabled={busy || !code}
      onPress={() => submit(code)} />
  </View>;
}

/** Made on the phone, so the invite goes nowhere but the screen. */
function Qr({ text, label }: { text: string; label: string }) {
  const { box, path } = useMemo(() => qrPath(toQR(text)), [text]);
  return <View accessible accessibilityRole="image" accessibilityLabel={label} style={{ alignSelf: "center" }}>
    <Svg width={184} height={184} viewBox={`0 0 ${box} ${box}`}>
      <Rect width={box} height={box} rx={1.5} fill="#fff" />
      <Path d={path} fill="#04140d" />
    </Svg>
  </View>;
}

/** Who is in a Jam: faces, then names. */
export function People({ people }: { people: Person[] }) {
  return <View style={s.row}>
    <View style={{ flexDirection: "row" }}>{people.slice(0, 5).map((person, i) =>
      <Avatar key={person.userId} person={person} style={i ? { marginLeft: -10 } : undefined} />)}</View>
    <Text style={[s.hint, { flex: 1 }]}>{peopleLine(people)} listening</Text>
  </View>;
}

export function Invite({ kind, server, name, code, busy, rename, rotate }: {
  kind: "Jam" | "Blend"; server: string; name: string; code: string; busy: boolean;
  rename?: (name: string) => void; rotate?: () => void;
}) {
  const [draft, setDraft] = useState<string>();
  const link = `${server}/app/${kind.toLowerCase()}/${encodeURIComponent(code)}`;
  return <View style={s.stack}>
    <Text style={s.title}>{name}</Text>
    <Qr text={link} label={`QR code that opens the invite for ${name}`} />
    <Text selectable style={s.accent}>Invite code · {code}</Text>
    <View style={s.wrap}>
      <Button label="Share invite" primary onPress={() => {
        void Share.share({ message: `Join my Mint ${kind}: ${link}` }).catch(() => Alert.alert("Couldn’t share the invite."));
      }} />
      {rename && <Button label={draft == null ? "Rename" : "Cancel"} onPress={() => setDraft(draft == null ? name : undefined)} />}
      {rotate && <Button label="New code" disabled={busy} onPress={() =>
        confirm("Replace invite code?", "Existing links will stop working.", "Replace", rotate)} />}
    </View>
    {draft != null && rename && <View style={s.row}>
      <TextInput style={[s.input, { flex: 1 }]} accessibilityLabel={`${kind} name`} maxLength={60}
        value={draft} onChangeText={setDraft} />
      <Button label="Save" disabled={!draft.trim() || busy} onPress={() => { rename(draft.trim()); setDraft(undefined); }} />
    </View>}
  </View>;
}
