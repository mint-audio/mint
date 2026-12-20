// The little Markdown of Mint's help and its assistant, drawn with the app's own text.
import React, { useMemo } from "react";
import { View } from "react-native";
import { blocks, type Span } from "@mint/client/markdown";
import { Text } from "./text";
import { colors, styles as themed, tint } from "./theme";

const words = (spans: Span[], open: (href: string) => void) => spans.map((span, at) => <Text key={at} onPress={span.href ? () => open(span.href!) : undefined} accessibilityRole={span.href ? "link" : undefined}
  style={[span.bold && r.bold, span.italic && { fontStyle: "italic" }, span.code && r.code, span.href && r.link]}>{span.text}</Text>);

export function RichText({ text, open }: { text: string; open(href: string): void }) {
  const parts = useMemo(() => blocks(text), [text]);
  return <View style={{ gap: 10 }}>{parts.map((block, at) => {
    switch (block.kind) {
      case "heading": return <Text key={at} accessibilityRole="header" style={r.heading}>{words(block.spans, open)}</Text>;
      case "code": return <Text key={at} selectable style={[r.text, r.block]}>{block.text}</Text>;
      case "list": return <View key={at} style={{ gap: 6 }}>{block.items.map((item, n) => <View key={n} style={{ flexDirection: "row", gap: 10 }}>
        <Text style={[r.text, r.mark]}>{block.ordered ? `${n + 1}.` : "•"}</Text><Text selectable style={[r.text, { flex: 1 }]}>{words(item, open)}</Text></View>)}</View>;
      case "table": return <View key={at} style={{ gap: 8 }}>{block.rows.slice(1).map((row, y) => <View key={y} style={r.row}>{row.map((cell, x) => <Text key={x} style={[r.text, !x && r.bold]}>{words(cell, open)}</Text>)}</View>)}</View>;
      default: return <Text key={at} selectable style={[r.text, block.kind === "quote" && { color: colors.muted }]}>{words(block.spans, open)}</Text>;
    }
  })}</View>;
}

const r = themed(() => ({
  text: { color: colors.text, fontSize: 16, lineHeight: 24 },
  bold: { fontWeight: "700", color: colors.strong },
  heading: { color: colors.strong, fontSize: 19, lineHeight: 25, fontWeight: "800", paddingTop: 10 },
  code: { fontFamily: "monospace", fontSize: 14, backgroundColor: tint(0.1) },
  block: { fontFamily: "monospace", fontSize: 13, backgroundColor: tint(0.08), padding: 12, borderRadius: 10 },
  link: { color: colors.mint, fontWeight: "600", textDecorationLine: "underline" },
  mark: { color: colors.muted, minWidth: 14 },
  row: { borderBottomWidth: 1, borderBottomColor: tint(0.1), paddingBottom: 8 },
}));
