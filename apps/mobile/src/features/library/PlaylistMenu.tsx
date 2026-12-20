// The menu of a playlist: the same entries, in the same order and words, as on the web. Its page adds what it can do there.
import React, { type ReactNode } from "react";
import { Text } from "../../ui/text";
import { openActions } from "@mint/client/features";
import { playlistMenu, removeQuestion, SAVED, type PlaylistAbout, type PlaylistAct } from "@mint/client/playlist-menu";
import { showDone } from "@mint/client/profiles";
import type { ScreenProps } from "../../types";
import { ArrowUpDown, Copy, FolderInput, Globe, Layers, ListPlus, Lock, LogOut, Pencil, Pin, PinOff, Play, Plus, Share, Shuffle, SlidersHorizontal, Sparkles, ThumbsDown, Trash2 } from "../../ui/icons";
import { Sheet, SheetRow, useSheet } from "../../ui/sheets";
import { colors as c } from "../../ui/theme";
import { useStage } from "../apps/stage";
import { FeatureGlyph } from "../plugins/icons";
import { useFeatures } from "../plugins/load";
import { DownloadRow } from "./DownloadButton";
import { addAll } from "./controls";
import { loadPages, mergePages, music, playlistPath, playlists, type Collections, type Detail, type Folder, type Playlist } from "./data";
import type { List } from "./downloads";
import { confirm, message } from "./hooks";
import { MoveSheet } from "./ItemMenu";
import { s } from "./styles";

const icons: Record<Exclude<PlaylistAct, "plugin" | "download">, typeof Pin> = {
  play: Play, shuffle: Shuffle, save: Plus, enhance: Sparkles, add: Plus, addTo: ListPlus, order: ArrowUpDown, edit: Pencil, rules: SlidersHorizontal, covers: Layers, share: Share,
  visibility: Globe, pin: Pin, folder: FolderInput, copy: Copy, keepOut: ThumbsDown, leave: LogOut, delete: Trash2,
};
/** These work with what is on this phone. */
const offlineToo = new Set<PlaylistAct>(["play", "shuffle"]);

/** `acts` are what the place it opens from can do; the rest is the same everywhere. */
export function PlaylistMenu({ screen, about, title, list, songs, acts, refresh, gone, close }: {
  screen: ScreenProps; about: PlaylistAbout & Partial<Pick<Playlist, "id">> & { folderId?: string | null }; title: string; list: List; /** Every song's id, when the page has them. */ songs?: () => Promise<string[]>;
  acts: Partial<Record<PlaylistAct, () => void>>; refresh(): void; /** After it was deleted or left. */ gone?(): void; close(): void;
}) {
  const { client, notify, offline, go } = screen, open = useSheet(), stage = useStage(), features = useFeatures();
  const id = about.id ?? "", path = playlistPath(id), owner = about.role === "owner";
  const addTo = () => void addAll({ screen, title, thumb: list.thumb, from: id || undefined, ids: songs ?? (async () => mergePages(await loadPages(client, path)).rows.map(row => row.track.id)) });
  const run = (request: () => Promise<unknown>, done?: string, then: () => void = refresh) => void request().then(() => { if (done) notify(done); then(); }, error => notify(message(error)));
  // What is shown may be a few minutes old, so the revision is read again.
  const edit = async (body: object) => client.request(path, "PATCH", { revision: (await client.request<Playlist>(`${path}?page=0`)).revision, ...body });
  const organize = (to: { pinned?: boolean; folderId?: string | null }) => client.request(`${path}/organization`, "PATCH", { pinned: !!about.pinned, folderId: about.folderId ?? null, ...to });
  const remove = () => {
    const ask = removeQuestion(title, owner);
    confirm(ask.title, ask.text, ask.action, () => run(() => owner ? edit({ action: "delete" }) : client.request(path, "PATCH", { action: "leave" }), undefined, gone ?? refresh));
  };
  const folder = () => run(async () => {
    const { folders } = await client.request<Collections>(playlists);
    open(done => <MoveSheet title={title} current={about.folderId ?? null} folders={folders as Folder[]} close={done}
      create={name => client.request<{ id: string }>(`${music}/folders`, "POST", { title: name })} move={folderId => organize({ folderId }).then(refresh)} />);
  }, undefined, () => {});
  const can: Partial<Record<PlaylistAct, () => void>> = {
    save: () => run(() => client.request(path, "PATCH", { action: "save" }), SAVED),
    addTo, download: () => {},
    covers: () => run(() => edit({ action: "update", artworkUrl: null })),
    visibility: () => run(() => client.request(path, "PATCH", { action: "profile", shown: !about.onProfile }), showDone(!about.onProfile)),
    pin: () => run(() => organize({ pinned: !about.pinned })),
    copy: () => { const name = `${title.slice(0, 193)} (copy)`; run(async () => { const made = await client.request<{ id: string }>(playlists, "POST", { title: name, sourceCollectionId: id }); go({ kind: "playlist", id: made.id, title: name }); }); },
    folder, leave: remove, delete: remove, ...acts,
  };
  const openings = (stage.able ? openActions(features, "playlist") : []).map(({ feature, action }) => ({ key: `${feature.id}:${action.id}`, label: action.name, icon: action.icon,
    press: () => stage.tap(feature.id, { action: action.id, page: action.opens!, about: id ? { kind: "playlist", id, title } : { kind: "liked", title } }) }));
  const row = (label: string, icon: ReactNode, press: () => void, off = false, key = label) => <SheetRow key={key} label={label} icon={icon} disabled={off} onPress={() => { close(); press(); }} />;
  return <Sheet close={close} title={title}>
    {offline && <Text style={[s.muted, { paddingHorizontal: 20, paddingBottom: 8 }]}>Connect to Mint to change your library.</Text>}
    {playlistMenu(about, can, openings).map(({ key, act, label, danger, opening }) => {
      if (opening) return row(label, <FeatureGlyph icon={opening.icon} size={22} color={c.strong} />, opening.press, offline, key);
      if (act === "download") return <DownloadRow key={key} screen={screen} list={list} close={close} />;
      const Icon = act === "visibility" && about.onProfile ? Lock : act === "pin" && about.pinned ? PinOff : icons[act as keyof typeof icons];
      return row(label, <Icon size={22} color={danger ? c.danger : act === "enhance" && about.enhanced ? c.mint : c.strong} />, can[act]!, offline && !offlineToo.has(act), key);
    })}
  </Sheet>;
}

export const aboutPlaylist = ({ id, role, rules, onProfile, saved, pinned, folderId, artworkUrl }: Detail) => ({ id, role, rules, onProfile, saved, pinned, folderId, artworkUrl });
