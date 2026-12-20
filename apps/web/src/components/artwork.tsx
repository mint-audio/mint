"use client";

import { pictureUrl } from "@mint/client/picture";
import type { TrackView } from "@mint/core/events";
import { useCover, usePictureTries } from "@/lib/covers";
import clsx from "clsx";
import { Music2 } from "lucide-react";
import * as React from "react";
import { useEffect, useState } from "react";

const softened = new Map<string, string | null>();

/** Shrinks the cover to a tiny image. The browser's smooth upscale is the blur, which is far cheaper than a CSS blur over a screen-sized image. */
function soften(src: string): Promise<string | null> {
  return new Promise((resolve) => {
    const image = new Image();
    image.decoding = "async";
    image.onerror = () => resolve(null);
    image.onload = () => {
      try {
        let width = image.naturalWidth, height = image.naturalHeight;
        if (!width || !height) return resolve(null);
        let source: CanvasImageSource = image;
        // Halving keeps the shrink smooth; one big jump aliases.
        while (width > 64 || height > 64) {
          width = Math.max(1, Math.ceil(width / 2)); height = Math.max(1, Math.ceil(height / 2));
          const step = document.createElement("canvas");
          step.width = width; step.height = height;
          step.getContext("2d")!.drawImage(source, 0, 0, width, height);
          source = step;
        }
        const out = document.createElement("canvas");
        out.width = width; out.height = height;
        out.getContext("2d")!.drawImage(source, 0, 0, width, height);
        resolve(out.toDataURL("image/png"));
      } catch {
        resolve(null);
      }
    };
    image.src = pictureUrl(src);
  });
}

/** Reuses the existing artwork URL/cache; never samples pixels or calls an external color service. */
function SoftImage({ src }: { src?: string | null }) {
  const [failed, setFailed] = useState<string | null>(null);
  const [ready, setReady] = useState<{ src: string; soft: string | null } | null>(null);
  useEffect(() => {
    if (!src || softened.has(src)) return;
    let cancelled = false;
    void soften(src).then((soft) => {
      if (softened.size > 60) softened.clear();
      softened.set(src, soft);
      if (!cancelled) setReady({ src, soft });
    });
    return () => { cancelled = true; };
  }, [src]);
  const current = !src ? null : softened.has(src) ? { soft: softened.get(src) ?? null } : ready?.src === src ? ready : null;
  return src && failed !== src && current ? (
    <img src={current.soft ?? pictureUrl(src)} alt="" loading="eager" decoding="async" referrerPolicy="no-referrer"
      className={current.soft ? "atmosphere-soft" : "atmosphere-raw"} onError={() => setFailed(src)} />
  ) : null;
}

/** Two drifting, out-of-focus covers. */
export function ArtworkLava({ src, under = src }: { src?: string | null; under?: string | null }) {
  return <div className="artwork-lava"><SoftImage src={src} /><SoftImage src={under} /></div>;
}

export function ArtworkAtmosphere({ src, page = false }: { src?: string | null; page?: boolean }) {
  return (
    <div className={clsx("artwork-atmosphere", page && "artwork-atmosphere-page")} aria-hidden="true">
      {page ? <ArtworkLava src={src} /> : <SoftImage src={src} />}
    </div>
  );
}

/** Library artwork (or an explicit playlist cover); unavailable art gets a quiet tile. */
export function Artwork({ track, className, eager }: { track: Pick<TrackView, "artworkUrl">; className?: string; eager?: boolean }) {
  const { missing, failed } = usePictureTries(track.artworkUrl);
  const src = missing ? null : track.artworkUrl || null;
  const shown = useCover(src, eager);
  return (
    <div className={clsx("relative aspect-square shrink-0 overflow-hidden rounded-md bg-elevated", className)}>
      {src ? shown && (
        <img
          src={shown}
          alt=""
          loading={eager ? "eager" : "lazy"}
          decoding="async"
          referrerPolicy="no-referrer"
          onError={failed}
          className="cover-picture size-full object-cover"
        />
      ) : (
        <div className="grid size-full place-items-center text-faint">
          <Music2 className="size-1/3" aria-hidden />
        </div>
      )}
    </div>
  );
}

/** A playlist's cover from `coverUrls`: one picture, four albums, or `icon` when there is nothing to show. */
export function PlaylistCover({ urls, icon, className, eager }: { urls: readonly string[]; icon?: React.ReactNode; className?: string; eager?: boolean }) {
  if (urls.length < 4) return urls[0] || !icon ? <Artwork track={{ artworkUrl: urls[0] ?? "" }} eager={eager} className={className} />
    : <span aria-hidden className={clsx("grid aspect-square shrink-0 place-items-center rounded-md bg-elevated text-muted", className)}>{icon}</span>;
  return <span aria-hidden className={clsx("grid aspect-square shrink-0 grid-cols-2 grid-rows-2 overflow-hidden rounded-md bg-elevated", className)}>
    {urls.slice(0, 4).map((url) => <Artwork key={url} track={{ artworkUrl: url }} eager={eager} className="size-full rounded-none" />)}
  </span>;
}
