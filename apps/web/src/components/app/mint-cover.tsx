import { pictureUrl } from "@mint/client/picture";
import clsx from "clsx";
import { useTheme } from "@/lib/theme";
import type { CSSProperties } from "react";
import { COVER_PATTERN_OPACITY, coverShapes, coverTitleScale, type Cover } from "@mint/client/stations";

/** Mint's generated cover art: big type over a pattern, at any size. */
export function MintCover({ cover: made, className }: { cover: Cover; className?: string }) {
  const { colors, layout } = useTheme().theme;
  // Themes that redraw covers in their own colours do it to these too.
  const cover = layout.covers === "dither" || layout.covers === "tone" ? { ...made, paper: colors.elevated, ink: colors.text, accent: colors.line } : made;
  const paint = (name?: "accent" | "paper") => name ? cover[name] || cover.paper : "none";
  return <div aria-hidden className={clsx("discovery-cover", className)}
    style={{ "--cover-paper": cover.paper, "--cover-ink": cover.ink, "--cover-title": `${coverTitleScale(cover.title) * 100}cqw` } as CSSProperties}>
    {cover.photo && <img src={pictureUrl(cover.photo)} alt="" loading="lazy" decoding="async" referrerPolicy="no-referrer" className="discovery-cover-photo" />}
    <svg viewBox="0 0 300 300" className="discovery-cover-shape" style={{ opacity: COVER_PATTERN_OPACITY }} aria-hidden>
      {coverShapes(cover.pattern).map((shape, key) => "d" in shape
        ? <path key={key} d={shape.d} fill={paint(shape.fill)} stroke={paint(shape.stroke)} strokeWidth={shape.width} opacity={shape.opacity} />
        : <circle key={key} cx={shape.cx} cy={shape.cy} r={shape.r} fill={paint(shape.fill)} stroke={paint(shape.stroke)} strokeWidth={shape.width} opacity={shape.opacity} />)}
    </svg>
    <div className="discovery-cover-text">
      <span className="discovery-cover-title">{cover.title}</span>
      <span className="discovery-cover-credit"><span>mint</span><span>{cover.caption}</span></span>
    </div>
  </div>;
}
