import { FEATURE_GONE } from "@mint/client/features";
import Link from "../link";
import { useEffect, useState, type ReactNode } from "react";

/** True once something takes longer than a moment, so that quick pages never flash. */
export function useLate(waiting: boolean, after = 300) {
  const [late, setLate] = useState(false);
  useEffect(() => {
    if (!waiting) return setLate(false);
    const timer = window.setTimeout(() => setLate(true), after);
    return () => window.clearTimeout(timer);
  }, [waiting, after]);
  return waiting && late;
}

/** One sentence in the middle of a page, and what can be done. */
export function Said({ title, children }: { title: string; children: ReactNode }) {
  return <section role="status" className="flex flex-col items-center px-4 py-24 text-center"><h1 className="text-2xl font-bold">{title}</h1><div className="mt-6">{children}</div></section>;
}
export const FeatureGone = () => <Said title={FEATURE_GONE}><Link href="/app" className="inline-flex min-h-11 items-center rounded-full bg-mint px-5 text-sm font-bold text-mint-ink hover:bg-mint-strong focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-mint">Go to Home</Link></Said>;
