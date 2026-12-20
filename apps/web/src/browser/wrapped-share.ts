import { artworkUrl, shareText, type Slide, type WrappedReport } from "@mint/client/wrapped";
import { canvasPicture, loadImage, sharePictures, type ShareOutcome } from "@/lib/share-picture";

const WIDTH = 1080;
const HEIGHT = 1920;
const font = '"Inter", "Helvetica Neue", Arial, sans-serif';

function wrap(context: CanvasRenderingContext2D, text: string, maxWidth: number, maxLines: number) {
  const lines: string[] = [];
  let line = "";
  for (const word of text.split(/\s+/)) {
    const next = line ? `${line} ${word}` : word;
    if (context.measureText(next).width <= maxWidth || !line) line = next;
    else { lines.push(line); line = word; }
  }
  if (line) lines.push(line);
  if (lines.length > maxLines) {
    const kept = lines.slice(0, maxLines);
    kept[maxLines - 1] = `${kept[maxLines - 1]!.replace(/[\s.,]+$/, "")}…`;
    return kept;
  }
  return lines;
}

function clip(context: CanvasRenderingContext2D, text: string, maxWidth: number) {
  if (context.measureText(text).width <= maxWidth) return text;
  let trimmed = text;
  while (trimmed.length > 1 && context.measureText(`${trimmed}…`).width > maxWidth) trimmed = trimmed.slice(0, -1);
  return `${trimmed}…`;
}

export async function renderSlide(slide: Slide): Promise<Blob> {
  const canvas = document.createElement("canvas");
  canvas.width = WIDTH;
  canvas.height = HEIGHT;
  const context = canvas.getContext("2d");
  if (!context) throw new Error("Canvas isn’t available in this browser.");
  const { theme } = slide;
  const gradient = context.createLinearGradient(0, 0, WIDTH * 0.6, HEIGHT);
  gradient.addColorStop(0, theme.from);
  gradient.addColorStop(1, theme.to);
  context.fillStyle = gradient;
  context.fillRect(0, 0, WIDTH, HEIGHT);
  const glow = context.createRadialGradient(WIDTH * 0.85, HEIGHT * 0.12, 0, WIDTH * 0.85, HEIGHT * 0.12, 700);
  glow.addColorStop(0, `${theme.accent}55`);
  glow.addColorStop(1, `${theme.accent}00`);
  context.fillStyle = glow;
  context.fillRect(0, 0, WIDTH, HEIGHT);

  const margin = 96;
  const inner = WIDTH - margin * 2;
  context.textBaseline = "alphabetic";
  context.fillStyle = theme.ink;
  context.font = `800 40px ${font}`;
  context.fillText(slide.brand ?? "MINT WRAPPED", margin, 150);

  let y = 330;
  if (slide.kicker) {
    context.fillStyle = theme.accent;
    context.font = `700 48px ${font}`;
    for (const line of wrap(context, slide.kicker, inner, 2)) { context.fillText(line, margin, y); y += 62; }
    y += 30;
  }
  if (slide.art) {
    const image = await loadImage(slide.art);
    const size = 560;
    const x = margin;
    context.save();
    context.shadowColor = "#0008";
    context.shadowBlur = 60;
    context.shadowOffsetY = 24;
    context.beginPath();
    context.roundRect(x, y, size, size, 28);
    context.clip();
    if (image) context.drawImage(image, x, y, size, size);
    else { context.fillStyle = `${theme.accent}33`; context.fillRect(x, y, size, size); }
    context.restore();
    y += size + 80;
  }
  if (slide.big) {
    context.fillStyle = theme.ink;
    let size = 220;
    context.font = `900 ${size}px ${font}`;
    while (context.measureText(slide.big).width > inner && size > 90) { size -= 10; context.font = `900 ${size}px ${font}`; }
    y += size * 0.8;
    context.fillText(slide.big, margin, y);
    y += 40;
    if (slide.bigLabel) {
      context.fillStyle = theme.accent;
      context.font = `700 56px ${font}`;
      y += 56;
      context.fillText(slide.bigLabel, margin, y);
      y += 60;
    }
  }
  if (slide.headline) {
    context.fillStyle = theme.ink;
    context.font = `900 ${slide.headline.length > 28 ? 84 : 104}px ${font}`;
    const lineHeight = slide.headline.length > 28 ? 96 : 118;
    y += lineHeight * 0.7;
    for (const line of wrap(context, slide.headline, inner, 4)) { context.fillText(line, margin, y); y += lineHeight; }
  }
  if (slide.body) {
    context.fillStyle = theme.ink;
    context.globalAlpha = 0.9;
    context.font = `500 52px ${font}`;
    y += 30;
    for (const line of wrap(context, slide.body, inner, 6)) { y += 70; context.fillText(line, margin, y); }
    context.globalAlpha = 1;
  }
  if (slide.rows?.length) {
    y += 70;
    for (const row of slide.rows) {
      context.fillStyle = theme.accent;
      context.font = `900 64px ${font}`;
      context.fillText(String(row.rank), margin, y + 20);
      context.fillStyle = theme.ink;
      context.font = `800 54px ${font}`;
      context.fillText(clip(context, row.title, inner - 120), margin + 100, y);
      if (row.subtitle) {
        context.globalAlpha = 0.8;
        context.font = `500 40px ${font}`;
        context.fillText(clip(context, row.subtitle, inner - 120), margin + 100, y + 56);
        context.globalAlpha = 1;
      }
      y += 140;
    }
  }
  context.fillStyle = theme.ink;
  context.globalAlpha = 0.85;
  context.font = `700 40px ${font}`;
  context.fillText("Made with Mint", margin, HEIGHT - 110);
  context.globalAlpha = 1;

  return await canvasPicture(canvas);
}

export async function shareSlides(slides: Slide[], report: WrappedReport, text = `${shareText(report)} #MintWrapped`): Promise<ShareOutcome> {
  const blobs = await Promise.all(slides.map(renderSlide));
  return sharePictures(blobs.map((blob, index) => new File([blob], `mint-wrapped-${report.year}-${index + 1}.png`, { type: "image/png" })), text);
}

export { artworkUrl };
