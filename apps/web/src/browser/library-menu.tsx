import { useState } from "react";
import type { ActionMenuItem } from "@/components/app/action-menu";
import { ConfirmDialog } from "@/components/ui/confirm-dialog";
import { useToast } from "@/components/ui/toast";
import { shareItem } from "@/lib/share-link";
import { albumPath, artistPath, stationLink } from "@mint/client/links";
import { musicRequest } from "@/lib/music-client";
import { pinPath, removeLabels, type PinKind } from "@mint/client/library";
import { albumStore } from "./album-saves";
import { followStore } from "./artist-follows";
import { leaveBlend, renameBlend } from "./blend-api";
import { errorMessage, RenameDialog } from "./playlist-actions";
import { stationStore } from "./stations-api";
import { openVersions, useVersionsOffered } from "./song-versions";
import { albumRef } from "@mint/client/versions";
import { featureAlbumItems } from "./features/actions";

export type LibraryItem = { kind: PinKind; id: string; title: string; pinned: boolean };

/** Pin and remove for any library item that isn't a playlist; Blends can be renamed too. */
export function useItemMenu({ kind, id, title, pinned }: LibraryItem) {
  const { showToast } = useToast();
  const [dialog, setDialog] = useState<"rename" | "leave" | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const close = () => { setDialog(null); setError(""); };
  const run = (action: () => Promise<unknown>) => void action().catch((failure: unknown) => showToast(errorMessage(failure), "error"));
  const finish = async (action: () => Promise<unknown>) => {
    setBusy(true); setError("");
    try { await action(); close(); } catch (failure) { setError(errorMessage(failure)); } finally { setBusy(false); }
  };
  const remove = () => {
    if (kind === "blend") return setDialog("leave");
    run(async () => {
      // The stores toggle, so an item already gone must not be added back.
      if (kind === "album" && albumStore.has(id)) await albumStore.toggle({ id, title, artist: "" });
      if (kind === "artist" && followStore.has(id)) await followStore.toggle({ id, name: title });
      if (kind === "station" && stationStore.has(id)) await stationStore.toggle(id);
    });
  };
  const versions = useVersionsOffered(kind === "album");
  const items: ActionMenuItem[] = [
    { label: pinned ? "Unpin" : "Pin to top", onSelect: () => run(() => musicRequest(pinPath(kind, id), pinned ? "DELETE" : "PUT")) },
    ...(kind === "blend" ? [{ label: "Rename", onSelect: () => setDialog("rename") }] : []),
    ...(kind === "blend" ? [] : [shareItem(title, (kind === "album" ? albumPath : kind === "artist" ? artistPath : stationLink)(id), showToast)]),
    ...(versions ? [{ label: "Versions", onSelect: () => openVersions({ title, album: albumRef(id) }) }] : []),
    ...(kind === "album" ? featureAlbumItems(id, title) : []),
    { label: removeLabels[kind], onSelect: remove, danger: true },
  ];
  const dialogs = <>
    {dialog === "rename" && <RenameDialog heading="Rename Blend" title={title} maxLength={60} busy={busy} error={error} onClose={close}
      onSave={(name) => void finish(() => renameBlend(id, name))} />}
    <ConfirmDialog open={dialog === "leave"} onOpenChange={(open) => { if (!open) close(); }} busy={busy} title={`Leave ${title}?`} confirmLabel="Leave"
      description={<>It disappears from your library. The others keep their Blend.{error && <span role="alert" className="mt-2 block text-warn">{error}</span>}</>}
      onConfirm={() => finish(() => leaveBlend(id))} />
  </>;
  return { items, dialogs };
}
