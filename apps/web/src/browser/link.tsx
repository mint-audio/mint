import { forwardRef, type AnchorHTMLAttributes, type MouseEvent } from "react";
import { navigate } from "./navigation";

type Props = AnchorHTMLAttributes<HTMLAnchorElement> & {
  href: string;
  replace?: boolean;
  scroll?: boolean;
  prefetch?: boolean | null;
};

const Link = forwardRef<HTMLAnchorElement, Props>(function Link(
  { href, replace, scroll, prefetch: _prefetch, onClick, target, download, ...props }, ref,
) {
  let url: URL | null = null;
  try {
    const candidate = new URL(href, typeof window === "undefined" ? "https://mint.invalid" : window.location.href);
    if (candidate.protocol === "http:" || candidate.protocol === "https:") url = candidate;
  } catch {
    // Invalid destinations are rendered without a navigable href.
  }

  const click = (event: MouseEvent<HTMLAnchorElement>) => {
    onClick?.(event);
    if (!url) { event.preventDefault(); return; }
    if (event.defaultPrevented || event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey ||
        event.altKey || download || (target && target !== "_self") || url.origin !== window.location.origin) return;
    event.preventDefault();
    navigate(`${url.pathname}${url.search}${url.hash}`, replace, { scroll });
  };
  return <a {...props} ref={ref} href={url ? href : undefined} target={target} download={download}
    aria-disabled={!url || props["aria-disabled"] || undefined} onClick={click} />;
});

export default Link;
