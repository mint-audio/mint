import clsx from "clsx";
import type { FeatureIcon } from "@mint/client/feature-icons";
import type { FeatureColors } from "@mint/client/feature-ui";
import { useCover, usePictureTries } from "@/lib/covers";
import { FeatureGlyph } from "./icons";

/** A picture in its own shape, worn as the theme wears covers. */
export function FeaturePicture({ src, alt, ratio, className }: { src: string; alt: string; ratio: number; className?: string }) {
  const { missing, failed } = usePictureTries(src), shown = useCover(missing ? null : src, true);
  return <div className={clsx("relative overflow-hidden bg-elevated", className)} style={{ aspectRatio: ratio }}>
    {shown && <img src={shown} alt={alt} decoding="async" onError={failed} className="cover-picture size-full object-cover" />}
    {!shown && alt && <span className="sr-only">{alt}</span>}
  </div>;
}

/** Stands where a cover would be, in the feature's own colours. */
export function FeatureSleeve({ icon, colors, className }: { icon: FeatureIcon; colors: FeatureColors; className?: string }) {
  return <div aria-hidden className={clsx("feature-sleeve liked-sleeve grid aspect-square shrink-0 place-items-center overflow-hidden", className)} style={{ "--feature-from": colors[0], "--feature-to": colors[1] } as React.CSSProperties}><FeatureGlyph icon={icon} className="size-2/5" /></div>;
}
