/** The little Markdown that Mint's help and its assistant write, as data each app draws with its own parts. Never HTML. */

export type Span = { text: string; bold?: boolean; italic?: boolean; code?: boolean; href?: string };
export type Block =
  | { kind: "heading" | "text" | "quote"; spans: Span[] }
  | { kind: "list"; ordered: boolean; items: Span[][] }
  | { kind: "code"; text: string }
  | { kind: "table"; rows: Span[][][] };

/** A page of Mint or a web address. Anything else, such as `javascript:`, is only text. */
export const safeHref = (href: string) => /^\/(?!\/)[^\s\\]*$/.test(href) || /^https:\/\/[^\s]+$/.test(href) || /^mailto:[^\s]+@[^\s]+$/.test(href) ? href : undefined;

export function spans(text: string): Span[] {
  const out: Span[] = [];
  const pattern = /\*\*(.+?)\*\*|`([^`]+)`|\[([^\]]+)\]\(([^)\s]+)\)|\*(?=\S)([^*]+?)(?<=\S)\*/g;
  let at = 0;
  for (const match of text.matchAll(pattern)) {
    if (match.index > at) out.push({ text: text.slice(at, match.index) });
    const [whole, bold, code, label, href, italic] = match;
    if (bold !== undefined) out.push(...spans(bold).map((span) => ({ ...span, bold: true })));
    else if (italic !== undefined) out.push(...spans(italic).map((span) => ({ ...span, italic: true })));
    else if (code !== undefined) out.push({ text: code, code: true });
    else { const safe = safeHref(href!); out.push(...spans(label!).map((span) => safe ? { ...span, href: safe } : span)); }
    at = match.index + whole.length;
  }
  if (at < text.length) out.push({ text: text.slice(at) });
  return out;
}

export function blocks(source: string): Block[] {
  const out: Block[] = [], lines = source.replace(/\r/g, "").split("\n");
  let words: string[] = [];
  const flush = () => { if (words.length) out.push({ kind: "text", spans: spans(words.join(" ")) }); words = []; };
  for (let at = 0; at < lines.length; at++) {
    const line = lines[at]!, item = /^\s*(?:[-*]|(\d+)[.)])\s+(.*)$/.exec(line);
    if (line.startsWith("```")) {
      flush();
      const code: string[] = [];
      while (++at < lines.length && !lines[at]!.startsWith("```")) code.push(lines[at]!);
      out.push({ kind: "code", text: code.join("\n") });
    } else if (/^#{1,6}\s/.test(line)) { flush(); out.push({ kind: "heading", spans: spans(line.replace(/^#+\s+/, "").trim()) }); }
    else if (line.startsWith("> ")) { flush(); out.push({ kind: "quote", spans: spans(line.slice(2)) }); }
    else if (line.startsWith("|")) {
      flush();
      const rows: Span[][][] = [];
      for (; at < lines.length && lines[at]!.startsWith("|"); at++) if (!/^\|[\s:|-]+\|\s*$/.test(lines[at]!)) rows.push(lines[at]!.trim().replace(/^\||\|$/g, "").split("|").map((cell) => spans(cell.trim())));
      at--;
      out.push({ kind: "table", rows });
    } else if (item) {
      flush();
      const last = out.at(-1), ordered = item[1] !== undefined, content = spans(item[2]!);
      if (last?.kind === "list" && last.ordered === ordered) last.items.push(content); else out.push({ kind: "list", ordered, items: [content] });
    } else if (!line.trim()) flush();
    else words.push(line.trim());
  }
  flush();
  return out;
}
