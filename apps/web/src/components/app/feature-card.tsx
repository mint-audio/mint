import { pictureUrl } from "@mint/client/picture";
import type { ReactNode } from "react";
import Link from "@/browser/link";
import { PlayFab } from "./shelf";

/** A large colourful card that leads Home: what it is, why, and one tap to play. */
export function FeatureCard({ kicker, title, text, colors, tint, art, href, onOpen, play }: {
  kicker: string; title: string; text?: string | null; colors?: readonly [string, string]; tint?: string | null; art: ReactNode;
  href?: string; onOpen?: () => void; play?: { onPlay: () => void; pending: boolean; disabled: boolean };
}) {
  const cover = "absolute inset-0 rounded-3xl focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-mint";
  return <li className="feature-card group relative isolate flex h-48 w-[min(82vw,21rem)] shrink-0 snap-start flex-col overflow-hidden rounded-3xl bg-elevated p-5 text-white brightness-[.85] saturate-[.88] transition-transform active:scale-[.99] motion-reduce:transition-none @4xl:w-auto @4xl:min-w-0 @4xl:flex-1"
    style={colors && { background: `linear-gradient(135deg, ${colors[0]}, ${colors[1]})` }}>
    {tint && <><img src={pictureUrl(tint)} alt="" aria-hidden referrerPolicy="no-referrer" className="absolute inset-0 -z-10 size-full scale-150 object-cover blur-3xl" /><span className="absolute inset-0 -z-10 bg-black/45" /></>}
    <div aria-hidden className="feature-art pointer-events-none absolute -bottom-6 -right-5 -z-10 size-36 @4xl:size-28 @7xl:size-36 rotate-12 transition-transform duration-300 group-hover:rotate-6 group-hover:scale-105 motion-reduce:transition-none">{art}</div>
    <p className="text-[13px] font-bold text-white/85">{kicker}</p>
    <h2 className="mt-1 line-clamp-2 max-w-[88%] text-2xl font-extrabold leading-tight tracking-tight @4xl:text-xl @7xl:text-[1.7rem]">{title}</h2>
    {text && <p className="mt-auto line-clamp-2 max-w-[54%] text-sm font-medium text-white/90">{text}</p>}
    {(href || onOpen) && (href ? <Link href={href} aria-label={title} className={cover} /> : <button type="button" aria-label={title} onClick={onOpen} className={cover} />)}
    {play && <PlayFab label={title} {...play} className="absolute! bottom-4 right-4 z-10" />}
  </li>;
}
