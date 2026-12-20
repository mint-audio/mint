"use client";

import { useEffect, useState } from "react";
import { Check, ListPlus } from "lucide-react";
import { queueTitle, saveAsPlaylist } from "@mint/client/playlists";
import { useRouter } from "@/browser/navigation";
import { useToast } from "@/components/ui/toast";
import { musicRequest } from "@/lib/music-client";

/** A queue kept on the server, which may be longer than what is loaded here, or its songs. */
export type QueueSource = { queueId?: string; trackIds: string[] };

/** Keeps the whole queue, played songs included, as a new playlist. */
export function SaveQueueButton({ source, name }: { source: () => QueueSource; name?: string }) {
  const router = useRouter();
  const { showToast } = useToast();
  const [state, setState] = useState<"" | "saving" | "saved">("");
  useEffect(() => {
    if (state !== "saved") return;
    const timer = window.setTimeout(() => setState(""), 4000);
    return () => window.clearTimeout(timer);
  }, [state]);
  const save = async () => {
    setState("saving");
    try {
      const { queueId, trackIds } = source(), title = queueTitle(name);
      const { id } = queueId ? await musicRequest<{ id: string }>("collections", "POST", { title, sourceQueueId: queueId })
        : await saveAsPlaylist(musicRequest, title, trackIds);
      setState("saved");
      showToast(`Saved as ${title}`, "success", { label: "View", onAction: () => router.push(`/app/collection/${encodeURIComponent(id)}`) });
    } catch (failure) {
      setState("");
      showToast(failure instanceof TypeError ? "Check your connection and try again." : failure instanceof Error ? failure.message : "The queue couldn’t be saved. Try again.", "error");
    }
  };
  return <button type="button" disabled={!!state} onClick={() => void save()}
    className="inline-flex min-h-11 shrink-0 items-center gap-1.5 rounded-full px-3 text-xs font-semibold text-muted hover:bg-hover hover:text-fg focus-visible:outline-2 focus-visible:outline-mint">
    {state === "saved" ? <Check className="size-4 text-mint" aria-hidden /> : <ListPlus className="size-4" aria-hidden />}
    {state === "saving" ? "Saving…" : state === "saved" ? "Saved" : "Save as playlist"}
  </button>;
}
