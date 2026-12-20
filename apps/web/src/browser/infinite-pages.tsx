import React, { useCallback, useEffect, useRef, useState } from "react";

const RELOAD_CHUNK = 4;

/**
 * Loads a collection one server page at a time. `sentinel` is a ref for an element placed after the
 * list; the next page loads when it nears the viewport. Mutations (`mint:music-changed`) refresh
 * every loaded page in place so scroll position and loaded rows are kept.
 * `fetchPage` must be stable (wrap it in `useCallback`), and so must `ignore`, which names mutations that change nothing here.
 */
export function useInfinitePages<P extends { hasMore: boolean }>(fetchPage: (page: number) => Promise<P>, initial: P[] = [], ignore?: (event: Event) => boolean) {
  const [pages, setPages] = useState<P[]>(initial);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState("");
  const count = useRef(initial.length);
  const busy = useRef(false);
  const generation = useRef(0);
  const more = pages.length === 0 || pages[pages.length - 1]!.hasMore;

  const loadMore = useCallback(async () => {
    if (busy.current) return;
    busy.current = true;
    const token = generation.current;
    setLoading(true);
    setError("");
    try {
      const next = await fetchPage(count.current);
      if (token === generation.current) {
        count.current += 1;
        setPages((current) => [...current, next]);
      }
    } catch (failure) {
      if (token === generation.current) setError(failure instanceof Error ? failure.message : "This couldn’t load. Try again.");
    } finally {
      busy.current = false;
      setLoading(false);
    }
  }, [fetchPage]);

  useEffect(() => {
    let active = true;
    let timer = 0;
    const reload = async () => {
      const token = ++generation.current;
      const total = Math.max(count.current, 1);
      const next: P[] = [];
      try {
        for (let start = 0; start < total; start += RELOAD_CHUNK) {
          const chunk = await Promise.all(Array.from({ length: Math.min(RELOAD_CHUNK, total - start) }, (_, offset) => fetchPage(start + offset)));
          next.push(...chunk);
          if (!chunk[chunk.length - 1]!.hasMore) break;
        }
      } catch { return; }
      if (!active || token !== generation.current) return;
      count.current = next.length;
      setPages(next);
    };
    const refresh = (event: Event) => { if (ignore?.(event)) return; window.clearTimeout(timer); timer = window.setTimeout(() => void reload(), 150); };
    window.addEventListener("mint:music-changed", refresh);
    return () => { active = false; window.clearTimeout(timer); window.removeEventListener("mint:music-changed", refresh); };
  }, [fetchPage, ignore]);

  const sentinel = useNearEnd(more && !error, loadMore, pages);

  const retry = useCallback(() => { setError(""); void loadMore(); }, [loadMore]);
  return { pages, more, loading, error, retry, sentinel, loadMore };
}

/** Calls `load` when the element with the returned ref nears the viewport; new `pages` ask again while it stays there. */
export function useNearEnd(active: boolean, load: () => unknown, pages: unknown) {
  const [node, setNode] = useState<HTMLElement | null>(null);
  useEffect(() => {
    if (!node || !active) return;
    const observer = new IntersectionObserver((entries) => {
      if (entries.some((entry) => entry.isIntersecting)) void load();
    }, { rootMargin: "900px 0px" });
    observer.observe(node);
    return () => observer.disconnect();
  }, [node, active, load, pages]);
  return setNode;
}

/** Sits after the list: the scroll trigger plus loading and retry feedback. */
export function PagesFooter({ more, loading, error, retry, sentinel }: {
  more: boolean; loading: boolean; error: string; retry: () => void; sentinel: (node: HTMLElement | null) => void;
}) {
  if (!more && !error) return null;
  return <div ref={sentinel} className="py-6 text-center text-sm text-muted">
    {error ? <p role="alert" className="text-warn">{error}<button type="button" className="ml-2 underline" onClick={retry}>Try again</button></p>
      : loading && <p role="status">Loading more…</p>}
  </div>;
}

/** While `active`, keeps fetching pages until the whole list is loaded, so a search covers every item. */
export function useLoadAllWhile(active: boolean, pager: { more: boolean; loading: boolean; error: string; loadMore: () => Promise<void>; pages: unknown[] }) {
  const { more, loading, error, loadMore, pages } = pager;
  useEffect(() => {
    if (active && more && !loading && !error) void loadMore();
  }, [active, more, loading, error, loadMore, pages]);
}
