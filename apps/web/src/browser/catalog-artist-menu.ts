import { useCallback } from "react";
import type { ActionMenuItem } from "@/components/app/action-menu";
import { usePlayer } from "@/components/app/player";
import { useToast } from "@/components/ui/toast";
import { useBrowserActions } from "@/lib/browser-actions";
import { shareItem } from "@/lib/share-link";
import { artistPath } from "@mint/client/links";
import { canFollow, canRadio } from "@mint/client/plugins";
import { followStore } from "./artist-follows";

export type CatalogArtistRef = { id: string; name: string; thumbnailUrl?: string | null };

/** Follow or unfollow, and for a followed artist a way to add their older music too. */
export function followItems(artist: CatalogArtistRef, showToast: ReturnType<typeof useToast>["showToast"]): ActionMenuItem[] {
  if (!canFollow(artist.id)) return [];
  const followed = followStore.get(artist.id);
  const failed = (failure: unknown) => showToast(failure instanceof Error ? failure.message : "That didn’t work.", "error");
  return [
    { label: followed ? "Unfollow artist" : "Follow artist", onSelect: () => void followStore.toggle(artist)
      .then((now) => showToast(now ? `Following ${artist.name}` : `Unfollowed ${artist.name}`, now ? "success" : "neutral")).catch(failed) },
    ...(followed && !followed.everything ? [{ label: "Add everything to your library", onSelect: () => void followStore.addEverything(artist.id)
      .then(() => showToast(`Adding everything by ${artist.name}. This takes a while.`, "success")).catch(failed) }] : []),
  ];
}

/** Menu for a catalog artist shown as a tile or search result: the artist page's radio, follow and link actions. */
export function useCatalogArtistMenu() {
  const actions = useBrowserActions();
  const player = usePlayer();
  const { showToast } = useToast();
  return useCallback((artist: CatalogArtistRef) => (): ActionMenuItem[] => {
    return [
      ...(canRadio(artist.id) ? [{ label: "Start artist radio", disabled: !actions || !player?.ready,
        onSelect: () => actions?.startRadio({ kind: "artist", title: artist.name, artistId: artist.id, artistName: artist.name }) }] : []),
      ...followItems(artist, showToast),
      shareItem(artist.name, artistPath(artist.id), showToast),
    ];
  }, [actions, player, showToast]);
}
