import { useMemo } from "react";
import { blocks, type Span } from "@mint/client/markdown";
import Link from "./link";

const link = "font-semibold text-mint underline decoration-mint/40 underline-offset-4 hover:decoration-mint";

type Open = (href: string) => void;
function Words({ spans, open }: { spans: Span[]; open?: Open }) {
  return spans.map((span, at) => {
    const text = span.code ? <code className="rounded bg-elevated px-1.5 py-0.5 font-mono text-[0.9em]">{span.text}</code> : span.bold ? <strong className="font-bold text-fg">{span.text}</strong> : span.italic ? <em>{span.text}</em> : span.text;
    if (!span.href || open && !/^https:/i.test(span.href)) return <span key={at}>{text}</span>;
    if (open) return <a key={at} href={span.href} target="_blank" rel="noreferrer" className={link} onClick={(event) => { event.preventDefault(); open(span.href!); }}>{text}</a>;
    return span.href.startsWith("/") ? <Link key={at} href={span.href} className={link}>{text}</Link> : <a key={at} href={span.href} target="_blank" rel="noreferrer" className={link}>{text}</a>;
  });
}

/** What the help and the assistant write. Only known parts are drawn, so nothing in the text can do anything. */
export function RichText({ text, className = "", open }: { text: string; className?: string; /** Is asked to open links, and only gets those to other sites. For text that isn't Mint's own. */ open?: Open }) {
  const parts = useMemo(() => blocks(text), [text]);
  return <div className={`space-y-3 break-words leading-relaxed ${className}`}>{parts.map((block, at) => {
    switch (block.kind) {
      case "heading": return <h2 key={at} className="pt-3 text-[1.15em] font-bold text-fg first:pt-0"><Words spans={block.spans} open={open} /></h2>;
      case "quote": return <blockquote key={at} className="border-l-2 border-mint pl-4 text-muted"><Words spans={block.spans} open={open} /></blockquote>;
      case "code": return <pre key={at} className="select-text overflow-x-auto rounded-xl bg-bg/70 p-4 font-mono text-xs">{block.text}</pre>;
      case "table": return <div key={at} className="overflow-x-auto"><table className="w-full text-left text-sm"><tbody>{block.rows.map((row, y) => <tr key={y} className="border-b border-line/50 align-top">{row.map((cell, x) => y ? <td key={x} className="py-2 pr-4"><Words spans={cell} open={open} /></td> : <th key={x} className="py-2 pr-4"><Words spans={cell} open={open} /></th>)}</tr>)}</tbody></table></div>;
      case "list": { const Tag = block.ordered ? "ol" : "ul"; return <Tag key={at} className={`space-y-1.5 pl-5 ${block.ordered ? "list-decimal" : "list-disc"} marker:text-muted`}>{block.items.map((item, n) => <li key={n} className="pl-1"><Words spans={item} open={open} /></li>)}</Tag>; }
      default: return <p key={at}><Words spans={block.spans} open={open} /></p>;
    }
  })}</div>;
}
