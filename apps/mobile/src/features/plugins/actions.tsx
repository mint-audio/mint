import React from "react";
import { askActions, canAct, NONE_SAVED, openActions, savedOfAlbum } from "@mint/client/features";
import type { Client, ScreenProps } from "../../types";
import { SheetRow } from "../../ui/sheets";
import { colors as c } from "../../ui/theme";
import { useStage } from "../apps/stage";
import { catalog, encode, localAlbumPath, type LocalPage } from "../discover/data";
import { FeatureGlyph } from "./icons";
import { says, useFeatures } from "./load";
import { useDetachedRun } from "./surface";

/** An album's songs, found as "Add to playlist" finds them. */
const albumSongs = async (client: Client, id: string) => /^(al_|[\da-f]{8}-)/i.test(id) ? (await client.request<LocalPage>(localAlbumPath(id))).items.map(track => track.id)
  : savedOfAlbum(await client.request<unknown>(`${catalog}/album/${encode(id)}`));

/** Whether features add anything to the menu of an album. */
export const useAlbumActions = (id: string) => { const found = askActions(useFeatures(), "album").length > 0; return found && canAct("album", id); };

/** Entries that a page of a plugin takes from there, such as a mix from a song. */
export function FeatureOpenings({ kind, id, title, close }: { kind: "song"; id: string; title: string; close(): void }) {
  const features = useFeatures(), stage = useStage();
  if (!stage.able) return null;
  return openActions(features, kind).map(({ feature, action }) => <SheetRow key={`${feature.id}:${action.id}`} label={action.name} icon={<FeatureGlyph icon={action.icon} size={24} color={c.strong} />}
    onPress={() => { close(); stage.tap(feature.id, { action: action.id, page: action.opens!, about: { kind, id, title, songs: [id] } }); }} />);
}

/** What features add to the menu of a song or an album, known before the menu opens. */
export function FeatureActions({ screen, kind, id, title, close }: { screen: ScreenProps; kind: "song" | "album"; id: string; title: string; close(): void }) {
  const features = useFeatures(), run = useDetachedRun(screen);
  if (!canAct(kind, id)) return null;
  return askActions(features, kind).map(({ feature, action }) => <SheetRow key={`${feature.id}:${action.id}`} label={action.name} icon={<FeatureGlyph icon={action.icon} size={24} color={c.strong} />} disabled={screen.offline}
    onPress={() => {
      close();
      void (kind === "song" ? Promise.resolve([id]) : albumSongs(screen.client, id)).then(songs => songs.length ? run({ feature, from: { place: "menu" }, about: { kind, id, title, songs: songs.slice(0, 100) } }, action.id) : screen.notify(NONE_SAVED), error => screen.notify(says(error)));
    }} />);
}
