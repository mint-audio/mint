import { s } from "./styles";
import { useWide } from "../../hooks/useRoom";
import { useRef, useState, type ReactNode } from "react";
import { Pressable, ScrollView, View } from "react-native";
import { Text } from "../../ui/text";
import Ionicons from "@expo/vector-icons/Ionicons";
import type { ScreenProps } from "../../types";
import { colors } from "../../ui/theme";

export function Page({ children }: { children: ReactNode }) {
  return <ScrollView automaticallyAdjustKeyboardInsets keyboardShouldPersistTaps="handled" contentContainerStyle={[s.page, useWide() && { width: "100%", maxWidth: 820, alignSelf: "center" }]}>
    {children}
  </ScrollView>;
}

export type RowProps = {
  title: string; detail?: string; icon?: keyof typeof Ionicons.glyphMap; /** In place of `icon`. */ glyph?: ReactNode; checked?: boolean;
  onPress(): void; disabled?: boolean;
};

export function Row({ title, detail, icon, glyph, checked, onPress, disabled }: RowProps) {
  return <Pressable accessibilityRole={checked === undefined ? "button" : "checkbox"}
    accessibilityState={{ checked, disabled }} disabled={disabled} onPress={onPress}
    style={({ pressed }) => [s.row, s.touch, pressed && s.pressed, disabled && s.disabled]}>
    {glyph}{icon && <Ionicons name={icon} color={colors.mint} size={23} />}
    <View style={s.grow}>
      <Text style={s.name}>{title}</Text>
      {detail ? <Text style={s.note}>{detail}</Text> : null}
    </View>
    <Ionicons name={checked === undefined ? "chevron-forward" : checked ? "checkbox" : "square-outline"}
      size={22} color={checked ? colors.mint : colors.muted} />
  </Pressable>;
}

export function useAction(notify: ScreenProps["notify"]) {
  const [busy, setBusy] = useState(false);
  const pending = useRef(false);
  const run = async (action: () => Promise<void>) => {
    if (pending.current) return;
    pending.current = true;
    setBusy(true);
    try { await action(); }
    catch (error) { notify(error instanceof Error ? error.message : "Couldn't reach Mint. Try again."); }
    finally { pending.current = false; setBusy(false); }
  };
  return { busy, run };
}
