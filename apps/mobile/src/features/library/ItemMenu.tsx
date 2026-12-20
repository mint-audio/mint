// The dots on anything in Your Library: pin, move, rename and remove that item.
import React, { useState } from "react";
import { FeatureActions } from "../plugins/actions";
import { ActivityIndicator, View } from "react-native";
import { Text } from "../../ui/text";
import { Check, Folder as FolderIcon, FolderX, Pencil, Pin, Layers, PinOff, Share, Trash2 } from "../../ui/icons";
import { pinPath, removeLabels, type PinKind } from "@mint/client/library";
import type { ScreenProps } from "../../types";
import type { Entry } from "../../screens/LibraryScreen";
import { Button, Field } from "../../ui/primitives";
import { colors as c } from "../../ui/theme";
import { sharePage } from "../../ui/share";
import { Sheet, SheetRow, useSheet } from "../../ui/sheets";
import { toggleStation } from "../stations/store";
import { music, type Folder } from "./data";
import { PlaylistMenu } from "./PlaylistMenu";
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

export function MoveSheet({ title, current, folders, create, move, close }: {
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

/** A playlist has the same menu here as on its page, where what needs its songs opens. */
export function ItemMenu({ entry, ...props }: MenuProps & { entry: Entry; folders: Folder[] }) {
  const { playlist } = entry, { screen, refresh, close } = props;
  if (!playlist) return <OtherMenu entry={entry} {...props} />;
  const at = (page: string) => () => screen.go({ kind: "playlist", id: playlist.id, title: playlist.title, page });
  return <PlaylistMenu screen={screen} about={playlist} title={playlist.title} list={{ kind: "playlist", id: playlist.id, title: playlist.title, thumb: entry.covers?.[0] }} refresh={refresh} close={close}
    acts={{ add: at("add"), order: at("order"), edit: at("edit"), rules: at("edit"), share: at("members"), enhance: at("enhance") }} />;
}

function OtherMenu({ entry, screen, refresh, close }: MenuProps & { entry: Entry; folders: Folder[] }) {
  const { client, notify, offline } = screen;
  const open = useSheet();
  const { id, title, kind, pinned } = entry;
  const blend = `/api/blends/${encodeURIComponent(id)}`;
  const change = (request: Promise<unknown>) => request.then(refresh);
  const run = (request: () => Promise<unknown>) => { close(); change(request()).catch(error => notify(message(error))); };
  const rename = (name: string) => change(client.request(`${blend}/rename`, "POST", { name }));
  function remove() {
    if (kind === "blend") return confirm(`Leave ${title}?`, "You’ll need an invitation to join again.", "Leave", () => run(() => client.request(`${blend}/leave`, "POST", {})));
    run(() => kind === "station" ? toggleStation(client, id)
      : client.request(`${music}/${kind === "album" ? "albums" : "artist-follows"}/${encodeURIComponent(id)}`, "DELETE"));
  }
  const share = sharePage(screen, { kind, id }, title);
  const versions = useVersionsOffered(client, offline || kind !== "album") && kind === "album";
  return <Sheet close={close} title={title}>
    {offline && <Text style={[s.muted, { paddingHorizontal: 20, paddingBottom: 8 }]}>Connect to Mint to change your library.</Text>}
    <SheetRow label={pinned ? "Unpin" : "Pin to top"} icon={icon(pinned ? PinOff : Pin)} disabled={offline}
      onPress={() => run(() => client.request(`${music}/${pinPath(kind as PinKind, id)}`, pinned ? "DELETE" : "PUT"))} />
    {kind === "blend" && <SheetRow label="Rename" icon={icon(Pencil)} disabled={offline}
      onPress={() => open(done => <NameSheet title={`Rename ${title}`} label="Name" initial={title} max={60} save={rename} close={done} />)} />}
    {share && <SheetRow label="Share" icon={icon(Share)} onPress={() => { close(); share(); }} />}
    {versions && <SheetRow label="Versions" icon={icon(Layers)} onPress={() => open(done => <AlbumVersionsSheet screen={screen} album={albumRef(id)} close={done} />)} />}
    {kind === "album" && <FeatureActions screen={screen} kind="album" id={id} title={title} close={close} />}
    <SheetRow label={removeLabels[kind as PinKind]} icon={icon(Trash2, c.danger)} disabled={offline} onPress={remove} />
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
