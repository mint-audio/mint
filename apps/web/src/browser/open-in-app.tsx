import { useEffect, useState } from "react";
import { appLink, linkTarget } from "@mint/client/links";
import { ANDROID_APP, PHONE_APP, phoneApp } from "@mint/client/phone-app";
import { usePathname } from "./navigation";

/** The app link for a page opened from a shared link, also while its visitor still has to sign in. */
export function sharedLink(href: string) {
  const url = new URL(href);
  const page = url.pathname === "/login" ? url.searchParams.get("next") ?? "" : url.pathname + url.search;
  const link = url.origin + page;
  return page.startsWith("/app/") && linkTarget(link) ? appLink(link) : null;
}

// Only the page Mint was opened on counts: following a link inside Mint adds to the history.
const landing = typeof window !== "undefined" && typeof navigator !== "undefined" && /Android/i.test(navigator.userAgent ?? "") && !window.matchMedia?.("(display-mode: standalone)").matches
  ? { link: sharedLink(window.location.href), length: window.history.length } : null;

/** On an Android phone, a shared link can go on in the app. */
export function OpenInApp({ className = "" }: { className?: string }) {
  usePathname();
  const [offered, setOffered] = useState(false);
  const [tried, setTried] = useState(false);
  useEffect(() => {
    if (!landing?.link) return;
    const controller = new AbortController();
    fetch(PHONE_APP, { signal: controller.signal }).then(async (response) => setOffered(response.ok && !!phoneApp.parse(await response.json()).android))
      .catch(() => undefined);
    return () => controller.abort();
  }, []);
  if (!offered || !landing?.link || window.history.length !== landing.length) return null;
  return <div className={`flex items-center gap-3 bg-elevated px-5 py-2 text-sm ${className}`}>
    <p className="min-w-0 flex-1 text-muted">{tried ? <>Didn’t open? <a href={ANDROID_APP} download className="font-semibold text-fg underline">Get the app</a></> : "Have the Mint app?"}</p>
    <a href={landing.link} onClick={() => setTried(true)} className="inline-flex min-h-11 shrink-0 items-center rounded-full bg-mint px-5 font-bold text-mint-ink">Open in Mint</a>
  </div>;
}
