import { saveFile } from "./save-file";

export async function loadImage(url: string): Promise<HTMLImageElement | null> {
  try {
    const response = await fetch(url, { credentials: "same-origin", mode: "cors" });
    if (!response.ok) return null;
    const bitmap = URL.createObjectURL(await response.blob());
    return await new Promise((resolve) => {
      const image = new Image();
      image.onload = () => { URL.revokeObjectURL(bitmap); resolve(image); };
      image.onerror = () => { URL.revokeObjectURL(bitmap); resolve(null); };
      image.src = bitmap;
    });
  } catch { return null; }
}

export const canvasPicture = (canvas: HTMLCanvasElement) => new Promise<Blob>((resolve, reject) =>
  canvas.toBlob((blob) => blob ? resolve(blob) : reject(new Error("The image couldn’t be created.")), "image/png"));

export type ShareOutcome = "shared" | "downloaded" | "cancelled";

/** The device's share sheet, or a download where there is none. Must run straight from a tap. */
export async function sharePictures(files: File[], text?: string): Promise<ShareOutcome> {
  if (navigator.canShare?.({ files })) {
    try {
      await navigator.share({ files, text });
      return "shared";
    } catch (failure) {
      if (failure instanceof DOMException && failure.name === "AbortError") return "cancelled";
    }
  }
  files.forEach((file) => saveFile(file, file.name));
  return "downloaded";
}
