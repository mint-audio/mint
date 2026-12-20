import { StyleSheet } from "react-native";
import { colors, styles as themed } from "../../ui/theme";

export const s = themed(() => ({
  page: { padding: 18, gap: 16, paddingBottom: 60 },
  card: { backgroundColor: colors.surface, borderRadius: 20, padding: 16, gap: 12 },
  row: { flexDirection: "row", gap: 13, alignItems: "center" },
  controls: { flexDirection: "row", flexWrap: "wrap", alignItems: "center", gap: 8 },
  grow: { flex: 1, gap: 3 },
  touch: { minHeight: 48, paddingVertical: 6, borderRadius: 10 },
  pressed: { backgroundColor: colors.raised },
  disabled: { opacity: 0.65 },
  title: { color: colors.text, fontSize: 20, fontWeight: "800" },
  name: { color: colors.text, fontSize: 16, fontWeight: "600" },
  note: { color: colors.muted, fontSize: 14, lineHeight: 20 },
  error: { color: colors.danger, fontSize: 15 },
  input: { backgroundColor: colors.raised, minHeight: 50, padding: 14, borderRadius: 14, color: colors.text, fontSize: 16 },
  message: { minHeight: 130, textAlignVertical: "top" },
}));
