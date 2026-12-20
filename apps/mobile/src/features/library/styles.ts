import { StyleSheet } from "react-native";
import { colors as c, styles as themed } from "../../ui/theme";

export const s = themed(() => ({
  list: { paddingHorizontal: 16, paddingBottom: 36 },
  section: { gap: 12, paddingVertical: 12 },
  panel: { gap: 12, padding: 16, borderRadius: 20, backgroundColor: c.surface },
  row: { flexDirection: "row", alignItems: "center", gap: 12 },
  wrap: { flexDirection: "row", alignItems: "center", flexWrap: "wrap", gap: 8 },
  grow: { flex: 1, minWidth: 0 },
  title: { color: c.text, fontSize: 30, fontWeight: "800", letterSpacing: -1 },
  heading: { color: c.text, fontSize: 19, fontWeight: "700" },
  name: { color: c.text, fontSize: 16, fontWeight: "600" },
  muted: { color: c.muted, fontSize: 14, lineHeight: 20 },
  error: { color: c.danger, fontSize: 15 },
  input: { backgroundColor: c.raised, color: c.text, borderRadius: 12, padding: 12, fontSize: 16, minHeight: 48 },
  cell: { flexDirection: "row", alignItems: "center", gap: 12, paddingVertical: 9 },
}));
