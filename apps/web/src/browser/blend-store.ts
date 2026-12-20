import { useEffect, useState } from "react";
import { BLENDS_CHANGED, listBlends } from "./blend-api";
import type { BlendSummary } from "./blend-state";

/** The member's Blends, refreshed on changes, focus and every minute while visible. Failures keep the last list. */
export function useBlends(enabled = true) {
  const [blends, setBlends] = useState<BlendSummary[]>([]);
  const [loaded, setLoaded] = useState(false);
  const [error, setError] = useState(false);
  useEffect(() => {
    if (!enabled) return;
    let controller = new AbortController();
    const load = () => {
      if (document.visibilityState === "hidden") return;
      controller.abort(); controller = new AbortController();
      const signal = controller.signal;
      void listBlends(signal).then((list) => { if (!signal.aborted) { setBlends(list); setError(false); setLoaded(true); } })
        .catch(() => { if (!signal.aborted) { setError(true); setLoaded(true); } });
    };
    load();
    const timer = window.setInterval(load, 60_000);
    window.addEventListener(BLENDS_CHANGED, load);
    window.addEventListener("focus", load);
    document.addEventListener("visibilitychange", load);
    return () => {
      controller.abort(); window.clearInterval(timer);
      window.removeEventListener(BLENDS_CHANGED, load); window.removeEventListener("focus", load); document.removeEventListener("visibilitychange", load);
    };
  }, [enabled]);
  return { blends, loaded, error };
}
