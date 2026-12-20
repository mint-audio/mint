"use client";

import { useEffect, useRef, useState } from "react";
import { Share } from "lucide-react";
import { CARD, lyricCard, type Rgb } from "@mint/client/lyric-card";
import type { PlayerItem } from "@/lib/player-protocol";
import { canvasPicture, loadImage, sharePictures } from "@/lib/share-picture";
import { Dialog } from "../ui/interactive";

function averageColor(image: HTMLImageElement): Rgb {
  const canvas = document.createElement("canvas");
  canvas.width = canvas.height = 16;
  const context = canvas.getContext("2d")!;
  context.drawImage(image, 0, 0, 16, 16);
  const { data } = context.getImageData(0, 0, 16, 16);
  const sum = (channel: number) => { let total = 0; for (let i = channel; i < data.length; i += 4) total += data[i]!; return total / 256; };
  return [sum(0), sum(1), sum(2)];
}

async function paint(line: string, track: PlayerItem): Promise<File> {
  const image = track.thumb ? await loadImage(track.thumb) : null;
  const card = lyricCard({ line, title: track.title, artist: track.artist ?? "", art: Boolean(image), color: image ? averageColor(image) : undefined });
  const canvas = document.createElement("canvas");
  canvas.width = CARD.width; canvas.height = CARD.height;
  const context = canvas.getContext("2d");
  if (!context) throw new Error("The image couldn’t be created.");
  const gradient = context.createLinearGradient(0, 0, CARD.width * 0.5, CARD.height);
  gradient.addColorStop(0, card.from); gradient.addColorStop(1, card.to);
  context.fillStyle = gradient;
  context.fillRect(0, 0, CARD.width, CARD.height);
  context.fillStyle = "#fff";
  for (const text of card.texts) {
    context.globalAlpha = text.opacity;
    context.font = `${text.weight} ${text.size}px "Inter", "Helvetica Neue", Arial, sans-serif`;
    // The layout guesses widths; an unusually wide font gets squeezed instead of cut.
    context.fillText(text.text, text.x, text.y, CARD.width - CARD.art.x - text.x);
  }
  context.globalAlpha = 1;
  if (image) {
    const { x, y, size, radius } = CARD.art, side = Math.min(image.naturalWidth, image.naturalHeight);
    context.beginPath(); context.roundRect(x, y, size, size, radius); context.clip();
    context.drawImage(image, (image.naturalWidth - side) / 2, (image.naturalHeight - side) / 2, side, side, x, y, size, size);
  }
  return new File([await canvasPicture(canvas)], "mint-lyric.png", { type: "image/png" });
}

/** One lyric line as a picture in the cover's colour. Sharing needs a fresh tap, so the picture is ready before the button is. */
export function LyricCardDialog({ line, track, close }: { line: string; track: PlayerItem; close: () => void }) {
  const [picture, setPicture] = useState<{ file: File; url: string } | null>(null);
  const [failed, setFailed] = useState(false);
  const [saved, setSaved] = useState(false);
  useEffect(() => {
    let url: string | undefined, gone = false;
    paint(line, track).then((file) => { if (!gone) setPicture({ file, url: url = URL.createObjectURL(file) }); }, () => { if (!gone) setFailed(true); });
    return () => { gone = true; if (url) URL.revokeObjectURL(url); };
  }, [line, track]);
  const share = async () => {
    if (!picture) return;
    const outcome = await sharePictures([picture.file]);
    if (outcome === "downloaded") setSaved(true);
    if (outcome === "shared") close();
  };
  const pressed = useRef(false);
  // Keys and drags stay here instead of reaching the player behind. Letting go of the line that was held
  // counts as a click on the backdrop, which would close this again.
  return <div onKeyDown={(event) => event.stopPropagation()} onPointerDown={(event) => { pressed.current = true; event.stopPropagation(); }}
    onClickCapture={(event) => { if (!pressed.current && event.detail > 0) event.stopPropagation(); }}><Dialog open onOpenChange={(open) => { if (!open) close(); }} title="Share lyric" className="max-w-sm">
    {failed ? <p role="alert" className="py-16 text-center text-sm text-muted">The picture couldn’t be made. Close this and try again.</p>
      : <div className="mx-auto grid w-full max-w-64 place-items-center overflow-hidden rounded-xl bg-hover" style={{ aspectRatio: `${CARD.width} / ${CARD.height}` }}>
        {picture ? <img src={picture.url} alt={`“${line}” from ${track.title}`} className="size-full" /> : <span role="status" className="text-sm text-muted">Making your picture…</span>}
      </div>}
    <button type="button" data-autofocus disabled={!picture} onClick={() => void share()}
      className="mt-5 inline-flex min-h-12 w-full items-center justify-center gap-2 rounded-full bg-mint px-6 font-bold text-mint-ink hover:bg-mint-strong disabled:opacity-50"><Share className="size-4" aria-hidden />{saved ? "Picture saved" : "Share"}</button>
    <p className="mt-3 text-center text-xs text-muted">Hold any line to share that one.</p>
  </Dialog></div>;
}
