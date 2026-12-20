import { useMemo, useSyncExternalStore } from "react";

type NavigateOptions = { scroll?: boolean };

function locationSnapshot() {
  if (typeof window === "undefined") return "/";
  const { pathname, search, hash } = window.location;
  return `${pathname}${search}${hash}`;
}

const locationOrigin = () => typeof window === "undefined" ? "https://mint.invalid" : window.location.origin;

function subscribe(listener: () => void) {
  window.addEventListener("popstate", listener);
  return () => window.removeEventListener("popstate", listener);
}

/** The page one step back, if it was one of Mint's. */
const cameFrom = (): string | undefined => window.history.state?.from;
/** Leaves a page that is gone: back to where one came from if that is it, so that it isn't there twice. */
export function navigateInstead(href: string) {
  if (cameFrom() === href) window.history.back();
  else navigate(href, true);
}

export function navigate(href: string, replace = false, options?: NavigateOptions) {
  const url = new URL(href, window.location.href);
  if (url.origin !== window.location.origin || !["http:", "https:"].includes(url.protocol)) {
    throw new Error("Navigation must stay on this Mint server.");
  }
  const destination = `${url.pathname}${url.search}${url.hash}`;
  if (replace) window.history.replaceState(cameFrom() ? { from: cameFrom() } : null, "", destination);
  else window.history.pushState({ from: locationSnapshot() }, "", destination);
  window.dispatchEvent(new PopStateEvent("popstate", { state: window.history.state }));
  if (options?.scroll !== false) {
    requestAnimationFrame(() => {
      if (url.hash) {
        try {
          document.getElementById(decodeURIComponent(url.hash.slice(1)))?.scrollIntoView();
        } catch {
          // A malformed fragment cannot identify an element.
        }
      } else {
        document.querySelector<HTMLElement>(".listening-content")?.scrollTo(0, 0);
        window.scrollTo(0, 0);
      }
    });
  }
}

const router = {
  push: (href: string, options?: NavigateOptions) => navigate(href, false, options),
  replace: (href: string, options?: NavigateOptions) => navigate(href, true, options),
  back: () => window.history.back(),
  forward: () => window.history.forward(),
  refresh: () => window.dispatchEvent(new PopStateEvent("popstate", { state: window.history.state })),
  prefetch: () => undefined,
};

function useLocation() {
  return useSyncExternalStore(subscribe, locationSnapshot, locationSnapshot);
}

export function usePathname() {
  const location = useLocation();
  return new URL(location, locationOrigin()).pathname;
}

export function useSearchParams() {
  const location = useLocation();
  return useMemo(() => new URL(location, locationOrigin()).searchParams, [location]);
}

export function useRouter() {
  return router;
}

/** Only account routes on this origin are valid post-login destinations. */
export function safeMemberDestination(value: string | null | undefined, origin: string) {
  if (!value || !value.startsWith("/") || value.startsWith("//") || /[\\\u0000-\u001f\u007f]/.test(value)) {
    return "/app";
  }
  try {
    const url = new URL(value, origin);
    if (url.origin !== origin || (url.pathname !== "/app" && url.pathname !== "/oauth/authorize" && !url.pathname.startsWith("/app/"))) return "/app";
    return `${url.pathname}${url.search}${url.hash}`;
  } catch {
    return "/app";
  }
}
