import { ExternalLink } from "lucide-react";
import { originLines, type Origin } from "@mint/client/plugins";
import { describedLines, type Also, type Described } from "@mint/client/plugin-links";

function Linked({ text, href }: { text: string; href: string | null }) {
  return href ? <a href={href} target="_blank" rel="noreferrer" className="inline-flex items-center gap-1 rounded font-semibold text-fg hover:underline focus-visible:outline-2 focus-visible:outline-mint">
    {text}<ExternalLink className="size-3.5 shrink-0 text-muted" aria-label="opens the source" /></a> : <span className="font-semibold text-fg">{text}</span>;
}

/** Where a song came from and its licence, who describes it and who else has it, in a song's details. */
export function OriginDetails({ origin, described = null, also = [] }: { origin: Origin | null; described?: Described | null; also?: readonly Also[] }) {
  const lines = [...origin ? originLines(origin) : [], ...describedLines(described, also).map((line) => ({ ...line, href: null }))];
  if (!lines.length) return null;
  return <dl aria-label="Where this song is from" className="grid grid-cols-[auto_1fr] gap-x-5 gap-y-2 text-sm">
    {lines.map((line, index) => <div key={index} className="contents">
      <dt className="text-muted">{line.label}</dt><dd className="min-w-0 break-words"><Linked {...line} /></dd>
    </div>)}
  </dl>;
}

/** The same on one line, below an album, a playlist or an artist. */
export function OriginLine({ origin }: { origin: Origin }) {
  return <p className="mt-8 flex flex-wrap items-center gap-x-5 gap-y-1 px-2 text-sm text-muted">
    {originLines(origin).map((line) => <span key={line.label}>{line.label} <Linked {...line} /></span>)}
  </p>;
}
