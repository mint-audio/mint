import { s } from "./styles";
import React, { useCallback, useRef, useState } from "react";
import { useFocusEffect } from "@react-navigation/native";
import { ListPlus } from "../../ui/icons";
import type { ScreenProps } from "../../types";
import { ActionIcon } from "../../ui/headers";
import { ActivityIndicator, View } from "react-native";
import { Text } from "../../ui/text";
import { Button, Chip, Field } from "../../ui/primitives";
import { colors as c } from "../../ui/theme";
import { choose, fieldsFor, isChosen, smartChoices, smartPresets, smartRules, type SmartPreset, type SmartRules } from "@mint/client/smart-playlists";
import { plural } from "@mint/client/library";
import type { Playlist } from "./data";
import { message } from "./hooks";

function RuleFields({ rules, saved, set }: { rules: SmartRules; saved: SmartRules; set(rules: SmartRules): void }) {
  const [more, setMore] = useState(false);
  return <>
    {smartChoices.map(({ label, options }) => <View key={label} style={{ gap: 8 }}>
      <Text style={s.name}>{label}</Text>
      <View style={s.wrap}>{options.map(option => <Chip key={option.label} label={option.label} active={isChosen(rules, option)}
        onPress={() => set(choose(rules, option))} />)}</View>
    </View>)}
    <View style={s.wrap}><Chip label={more ? "Less" : "More"} onPress={() => setMore(!more)} /></View>
    {more && fieldsFor(saved).map(({ key, label, max, numeric }) => <View key={key} style={{ gap: 4 }}>
      <Text style={s.muted}>{label}</Text>
      <Field label={label} value={String(rules[key] ?? "")} change={value => set({ ...rules, [key]: value })} max={max} numeric={!!numeric} />
    </View>)}
  </>;
}

export function PlaylistForm({ initial, fixed, busy, save, close }: {
  initial?: Playlist; fixed?: boolean; busy: boolean; close(): void;
  save(data: { title: string; description: string; rules?: SmartRules; artworkUrl?: null }): void;
}) {
  const [title, setTitle] = useState(initial?.title ?? "");
  const [description, setDescription] = useState(initial?.description ?? "");
  const [albumCovers, setAlbumCovers] = useState(false);
  const [preset, setPreset] = useState<SmartPreset>();
  const [edited, setEdited] = useState(initial?.rules);
  const rules = initial ? edited : preset?.rules;
  const [error, setError] = useState("");
  /** A ready-made list brings its name until another one is typed. */
  function pick(next: SmartPreset) {
    const chosen = next === preset ? undefined : next;
    if (!title.trim() || title === preset?.title) setTitle(chosen?.title ?? "");
    setPreset(chosen);
  }
  function submit() {
    try {
      setError("");
      save({ title: title.trim(), description, ...(rules && { rules: smartRules(rules) }),
        ...(albumCovers && { artworkUrl: null }) });
    } catch (e) { setError(message(e)); }
  }
  return <View style={s.panel}>
    <Text style={s.heading}>{initial ? "Edit playlist" : "New playlist"}</Text>
    <Field label="Playlist name" value={title} change={setTitle} />
    <Field label="Description" value={description} max={2000} multiline change={setDescription} />
    {!!initial?.artworkUrl && <View style={s.wrap}><Chip label="Use album covers" active={albumCovers} onPress={() => setAlbumCovers(!albumCovers)} /></View>}
    {!initial && !fixed && <View style={{ gap: 8 }}>
      <Text style={s.name}>Let Mint fill it</Text>
      <View style={s.wrap}>{smartPresets.map(item => <Chip key={item.id} label={item.title} active={preset === item} onPress={() => pick(item)} />)}</View>
    </View>}
    {edited && initial?.rules && <RuleFields rules={edited} saved={initial.rules} set={setEdited} />}
    {!!error && <Text style={s.error}>{error}</Text>}
    <View style={s.wrap}>
      <Button label={initial ? "Save" : fixed ? "Create and add" : "Create"} primary disabled={!title.trim() || busy} onPress={submit} />
      <Button label="Cancel" disabled={busy} onPress={close} />
    </View>
  </View>;
}

/** Takes every song of an album or list to the Playlists page, to choose where they go. */
export function AddToPlaylist({ screen, title, thumb, from, disabled, ids }: {
  screen: ScreenProps; title: string; thumb?: string; /** A playlist, which is not offered. */ from?: string; disabled?: boolean; ids(): Promise<string[]>;
}) {
  const [busy, setBusy] = useState(false);
  // A page left while its songs load must not open another one.
  const here = useRef(true);
  useFocusEffect(useCallback(() => { here.current = true; return () => { here.current = false; }; }, []));
  async function press() {
    setBusy(true);
    try {
      const songs = await ids();
      if (!here.current) return;
      if (songs.length) screen.go({ kind: "playlists", adding: { title, detail: plural(songs.length, "song"), thumb, ids: songs, from }, title: "Add to playlist" });
      else screen.notify("There are no songs to add.");
    } catch (error) { if (here.current) screen.notify(message(error)); }
    finally { setBusy(false); }
  }
  return <ActionIcon label={`Add ${title} to a playlist`} disabled={disabled || busy || screen.offline} onPress={() => void press()}>
    {busy ? <ActivityIndicator color={c.mint} /> : <ListPlus size={24} color={c.muted} />}
  </ActionIcon>;
}
