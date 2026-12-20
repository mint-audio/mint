import { useEffect } from "react";
import { useSearchParams } from "@/browser/navigation";

type Toast = (message: string, tone?: "neutral" | "success" | "error") => void;

/** The one Share action for every menu: the phone's share sheet on a touch screen, else it copies the link. */
export function shareItem(title: string, path: string, showToast: Toast) {
  const sheet = typeof navigator !== "undefined" && typeof navigator.share === "function" && window.matchMedia("(pointer: coarse)").matches;
  return { label: sheet ? "Share" : "Copy link", onSelect: () => {
    const url = `${window.location.origin}${path}`;
    if (sheet) {
      void navigator.share({ title, text: title, url }).catch((failure: unknown) => { if ((failure as Error)?.name !== "AbortError") showToast("Couldn’t share the link.", "error"); });
      return;
    }
    // Browsers only offer the clipboard on HTTPS and localhost.
    const copied = navigator.clipboard ? navigator.clipboard.writeText(url) : Promise.reject(new Error("No clipboard"));
    void copied.then(() => showToast("Link copied", "success"), () => { window.prompt("Copy this link", url); });
  } };
}

/** Marks the song a link points to with the `shared-song` class, and brings it into view once its list is there. */
export function useSharedSong(ready: boolean) {
  const id = useSearchParams().get("song");
  useEffect(() => {
    if (!id || !ready) return;
    const frame = requestAnimationFrame(() => document.querySelector(".shared-song")?.scrollIntoView({ block: "center" }));
    return () => cancelAnimationFrame(frame);
  }, [id, ready]);
  return (...ids: (string | null | undefined)[]) => !!id && ids.includes(id) ? "shared-song" : "";
}
