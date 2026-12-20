import { ArrowLeft } from "lucide-react";
import { useEffect, useState } from "react";
import type { LegalPage } from "@mint/client/billing";
import { mintRequest } from "./assistant";
import Link from "./link";
import { RichText } from "./rich-text";

/** Terms, privacy and the rest, as whoever runs this Mint published them. */
export function LegalText({ kind }: { kind: string }) {
  const [state, setState] = useState<{ page?: LegalPage & { body: string }; error?: string }>({});
  useEffect(() => {
    let active = true;
    mintRequest<LegalPage & { body: string }>(`/api/legal/${encodeURIComponent(kind)}`).then((page) => { if (active) setState({ page }); }, (failure: unknown) => { if (active) setState({ error: failure instanceof Error ? failure.message : "This page couldn’t load." }); });
    return () => { active = false; };
  }, [kind]);
  const { page, error } = state;
  return <article className="mx-auto max-w-3xl px-5 py-10 sm:px-8 sm:py-14">
    <Link href="/" className="-ml-2 inline-flex min-h-11 items-center gap-1.5 rounded-full px-2 text-sm font-semibold text-muted hover:text-fg"><ArrowLeft className="size-5" aria-hidden />Start</Link>
    {error ? <h1 role="alert" className="mt-6 text-3xl font-bold">{error}</h1> : !page ? <div aria-label="Loading" className="mt-6 h-96 animate-pulse rounded-3xl bg-white/10" /> : <>
      <h1 className="mt-4 text-4xl font-extrabold tracking-tight sm:text-5xl">{page.title}</h1><p className="mt-3 text-muted">Version {page.version}, {new Date(page.publishedAt).toLocaleDateString(undefined, { day: "numeric", month: "long", year: "numeric" })}</p>
      <RichText text={page.body} className="mt-8 text-[17px]" /></>}
  </article>;
}
