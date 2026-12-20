// The dots on anything in Your Library: pin, move, rename and remove that item.
import React, { useState } from "react";
import { FeatureActions } from "../plugins/actions";
import { ActivityIndicator, View } from "react-native";
import { Text } from "../../ui/text";
import { canShow, showLabel } from "@mint/client/profiles";
import { Check, Folder as FolderIcon, FolderInput, FolderX, Pencil, Pin, Layers, PinOff, Share, Trash2, UserRound } from "../../ui/icons";
import { pinPath, removeLabels } from "@mint/client/library";
import { canEditPlaylist } from "@mint/client/playlists";
import type { ScreenProps } from "../../types";
import type { Entry } from "../../screens/LibraryScreen";
import { Button, Field } from "../../ui/primitives";
import { colors as c } from "../../ui/theme";
import { sharePage } from "../../ui/share";
import { Sheet, SheetRow, useSheet } from "../../ui/sheets";
import { toggleStation } from "../stations/store";
import { music, playlistPath, type Folder, type Playlist } from "./data";
import { confirm, message } from "./hooks";
import { s } from "./styles";
import { albumRef } from "@mint/client/versions";
import { AlbumVersionsSheet, useVersionsOffered } from "../../ui/versions";

const icon = (Icon: typeof Pin, color = c.strong) => <Icon size={22} color={color} />;

/** Runs one change at a time and keeps its error in the sheet. */
function useSaving(close: () => void) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  async function save(action: () => Promise<unknown>) {
    if (busy) return;
    setBusy(true);
    setError("");
    try { await action(); close(); } catch (failure) { setError(message(failure)); setBusy(false); }
  }
  return { busy, error, save };
}

/** Tall, so the keyboard never covers the field. */
export function NameSheet({ title, label, initial, max, action = "Save", save: apply, close }: {
  title: string; label: string; initial: string; max: number; action?: string; save(name: string): Promise<unknown>; close(): void;
}) {
  const [name, setName] = useState(initial);
  const { busy, error, save } = useSaving(close);
  return <Sheet close={close} title={title} tall>
    <View style={{ gap: 12, paddingHorizontal: 20 }}>
      <Field label={label} value={name} max={max} change={setName} />
      {!!error && <Text accessibilityRole="alert" style={s.error}>{error}</Text>}
      <Button label={action} primary disabled={busy || !name.trim()} onPress={() => void save(() => apply(name.trim()))} />
    </View>
  </Sheet>;
}

function MoveSheet({ title, current, folders, create, move, close }: {
  title: string; current: string | null; folders: Folder[];
  create(title: string): Promise<{ id: string }>; move(folderId: string | null): Promise<unknown>; close(): void;
}) {
  const [name, setName] = useState("");
  const { busy, error, save } = useSaving(close);
  return <Sheet close={close} title={`Move ${title}`} tall>
    <View style={{ gap: 12, paddingHorizontal: 20, paddingBottom: 8 }}>
      <View style={s.row}>
        <View style={s.grow}><Field label="New folder" value={name} max={100} change={setName} /></View>
        <Button label="Create" primary disabled={busy || !name.trim()} onPress={() => void save(async () => move((await create(name.trim())).id))} />
      </View>
      {!!error && <Text accessibilityRole="alert" style={s.error}>{error}</Text>}
      {busy && <ActivityIndicator color={c.mint} />}
    </View>
    {[{ id: null, title: "No folder" }, ...folders].map(folder => <SheetRow key={folder.id ?? "none"} label={folder.title} disabled={busy}
      icon={icon(folder.id ? FolderIcon : FolderX)} trailing={folder.id === current ? icon(Check, c.mint) : undefined}
      onPress={() => void save(async () => { if (folder.id !== current) await move(folder.id); })} />)}
  </Sheet>;
}

type MenuProps = { screen: ScreenProps; refresh(): void; close(): void };

export function ItemMenu({ entry, folders, screen, refresh, close }: MenuProps & { entry: Entry; folders: Folder[] }) {
  const { client, notify, offline } = screen;
  const open = useSheet();
  const { id, title, kind, pinned, playlist } = entry;
  const path = kind === "playlist" ? playlistPath(id) : "";
  const blend = `/api/blends/${encodeURIComponent(id)}`;
  const change = (request: Promise<unknown>) => request.then(refresh);
  const run = (request: () => Promise<unknown>) => { close(); change(request()).catch(error => notify(message(error))); };
  const organize = (to: { pinned?: boolean; folderId?: string | null }) =>
    client.request(`${path}/organization`, "PATCH", { pinned, folderId: playlist?.folderId ?? null, ...to });
  // The library may be a few minutes old, so the revision is read again.
  const edit = async (body: object) => client.request(path, "PATCH", { revision: (await client.request<Playlist>(`${path}?page=0`)).revision, ...body });
  const owner = playlist?.role === "owner";
  const rename = (name: string) => change(kind === "blend" ? client.request(`${blend}/rename`, "POST", { name }) : edit({ action: "update", title: name }));
  function remove() {
    if (kind === "playlist") return confirm(owner ? `Delete ${title}?` : `Leave ${title}?`,
      owner ? "Removes this playlist for everyone it’s shared with. Songs stay in your library." : "You will lose access to this playlist.",
      owner ? "Delete" : "Leave", () => run(() => owner ? edit({ action: "delete" }) : client.request(path, "PATCH", { action: "leave" })));
    if (kind === "blend") return confirm(`Leave ${title}?`, "You’ll need an invitation to join again.", "Leave", () => run(() => client.request(`${blend}/leave`, "POST", {})));
    run(() => kind === "station" ? toggleStation(client, id)
      : client.request(`${music}/${kind === "album" ? "albums" : "artist-follows"}/${encodeURIComponent(id)}`, "DELETE"));
  }
  const share = sharePage(screen, { kind, id }, title);
  const versions = useVersionsOffered(client, offline || kind !== "album") && kind === "album";
  const removeLabel = kind === "playlist" ? owner ? "Delete playlist" : "Leave playlist" : removeLabels[kind];
  return <Sheet close={close} title={title}>
    {offline && <Text style={[s.muted, { paddingHorizontal: 20, paddingBottom: 8 }]}>Connect to Mint to change your library.</Text>}
    <SheetRow label={pinned ? "Unpin" : "Pin to top"} icon={icon(pinned ? PinOff : Pin)} disabled={offline}
      onPress={() => run(() => kind === "playlist" ? organize({ pinned: !pinned }) : client.request(`${music}/${pinPath(kind, id)}`, pinned ? "DELETE" : "PUT"))} />
    {kind === "playlist" && <SheetRow label="Move to folder" icon={icon(FolderInput)} disabled={offline}
      detail={folders.find(folder => folder.id === playlist?.folderId)?.title}
      onPress={() => open(done => <MoveSheet title={title} current={playlist?.folderId ?? null} folders={folders} close={done}
        create={name => client.request<{ id: string }>(`${music}/folders`, "POST", { title: name })} move={folderId => change(organize({ folderId }))} />)} />}
    {(kind === "blend" || (playlist && canEditPlaylist(playlist))) && <SheetRow label="Rename" icon={icon(Pencil)} disabled={offline}
      onPress={() => open(done => <NameSheet title={`Rename ${title}`} label="Name" initial={title} max={kind === "blend" ? 60 : 200} save={rename} close={done} />)} />}
    {playlist && canShow(playlist) && <SheetRow label={showLabel(!!playlist.onProfile)} icon={icon(UserRound)} disabled={offline}
      onPress={() => run(() => client.request(path, "PATCH", { action: "profile", shown: !playlist.onProfile }))} />}
    {share && <SheetRow label="Share" icon={icon(Share)} onPress={() => { close(); share(); }} />}
    {versions && <SheetRow label="Versions" icon={icon(Layers)} onPress={() => open(done => <AlbumVersionsSheet screen={screen} album={albumRef(id)} close={done} />)} />}
    {kind === "album" && <FeatureActions screen={screen} kind="album" id={id} title={title} close={close} />}
    <SheetRow label={removeLabel} icon={icon(Trash2, c.danger)} disabled={offline} onPress={remove} />
  </Sheet>;
}

export function FolderMenu({ folder, screen, refresh, close }: MenuProps & { folder: Folder }) {
  const { client, notify, offline } = screen;
  const open = useSheet();
  const path = `${music}/folders/${encodeURIComponent(folder.id)}`;
  return <Sheet close={close} title={folder.title}>
    <SheetRow label="Rename folder" icon={icon(Pencil)} disabled={offline} onPress={() => open(done => <NameSheet title={`Rename ${folder.title}`}
      label="Folder name" initial={folder.title} max={100} close={done} save={title => client.request(path, "PATCH", { title }).then(refresh)} />)} />
    <SheetRow label="Delete folder" icon={icon(Trash2, c.danger)} disabled={offline}
      onPress={() => confirm(`Delete ${folder.title}?`, "Its playlists stay in your library.", "Delete", () => {
        close();
        client.request(path, "DELETE").then(refresh, error => notify(message(error)));
      })} />
  </Sheet>;
}
