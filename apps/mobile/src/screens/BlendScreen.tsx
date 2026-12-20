// One Blend, laid out like any other playlist.
import React, { useCallback, useMemo, useRef, useState } from "react";
import { ActivityIndicator, FlatList, View } from "react-native";
import { Text } from "../ui/text";
import { useFocusEffect } from "@react-navigation/native";
import { LogOut, Pencil, RefreshCw, UserPlus } from "../ui/icons";
import { coverUrls, plural } from "@mint/client/library";
import { attributionLabel, blendFull, memberNames, refreshNote, type BlendFilter, type BlendView } from "../../../web/src/browser/blend-state";
import { NameSheet } from "../features/library/ItemMenu";
import { confirm, Failure, message } from "../features/library/hooks";
import { s } from "../features/library/styles";
import { Invite } from "../features/social/controls";
import { InviteByName } from "../features/social/people";
import { asTrack } from "../features/social/jam";
import { shuffleSongs } from "@mint/client/queue";
import type { ScreenProps } from "../types";
import { ActionIcon, CollectionHeader, MoreGlyph } from "../ui/headers";
import { usePageScroll } from "../ui/pageHeader";
import { Art, Chip } from "../ui/primitives";
import { TrackRow } from "../ui/rows";
import { Sheet, SheetRow, useSheet } from "../ui/sheets";
import { colors as c } from "../ui/theme";
import { useWash } from "../ui/wash";

const labels: Record<BlendFilter, string> = { all: "All", both: "Shared", member: "Favorites", discovery: "Discoveries" };

/** Share the invite; its creator can replace the code. */
function InviteCard({ screen, blend, update }: { screen: ScreenProps; blend: BlendView; update(path: string, body: object): Promise<BlendView> }) {
  const [code, setCode] = useState(blend.code);
  const [busy, setBusy] = useState(false);
  const rotate = () => {
    setBusy(true);
    update("/code", { rotate: true }).then(next => setCode(next.code), error => screen.notify(message(error))).finally(() => setBusy(false));
  };
  return <View style={{ gap: 14 }}>
    <Invite kind="Blend" server={screen.client.server} name={blend.name} code={code} busy={busy} rotate={blend.isCreator ? rotate : undefined} />
    <InviteByName kind="blend" id={blend.id} inside={blend.members} />
  </View>;
}

export function BlendPage({ screen }: { screen: ScreenProps }) {
  const { client, route, player, notify, offline, back } = screen;
  const path = `/api/blends/${encodeURIComponent(route.id ?? "")}`;
  const [blend, setBlend] = useState(() => client.read<BlendView>(`get:${path}`));
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [filter, setFilter] = useState<BlendFilter>("all");
  const open = useSheet();
  const scroll = usePageScroll();
  // Only the newest answer counts: a slow read must not undo a rename.
  const ticket = useRef(0);
  const ask = useCallback(async (below = "", body?: object) => {
    const mine = ++ticket.current;
    const next = await client.request<BlendView>(`${path}${below}`, body ? "POST" : "GET", body);
    if (mine === ticket.current) { setBlend(next); setError(""); }
    return next;
  }, [client, path]);
  const load = useCallback(async () => {
    setBusy(true);
    try { await ask(); } catch (failure) { setError(message(failure)); } finally { setBusy(false); }
  }, [ask]);
  const pending = blend?.status === "pending";
  useFocusEffect(useCallback(() => { void load(); }, [load]));
  // Someone may join while the invite is on screen.
  useFocusEffect(useCallback(() => {
    if (!pending || offline) return;
    const timer = setInterval(() => void ask().catch(() => undefined), 8000);
    return () => clearInterval(timer);
  }, [pending, offline, ask]));
  const covers = coverUrls({ artworkUrls: blend?.artworkUrls }).map(url => client.url(url)!);
  useWash({ uri: covers[0] });
  const all = blend?.tracks ?? [];
  const filters = (Object.keys(labels) as BlendFilter[]).filter(id => id === "all" || all.some(song => song.source === id));
  const songs = useMemo(() => all.filter(song => filter === "all" || song.source === filter), [all, filter]);
  const playable = useMemo(() => {
    const saved = offline ? new Set(screen.downloads.map(track => track.id)) : null;
    return songs.map(asTrack).filter(track => !saved || saved.has(track.id));
  }, [songs, offline, screen.downloads]);
  if (!blend) return <View style={s.list}>{error ? <Failure error={error} retry={() => void load()} /> : <ActivityIndicator color={c.mint} accessibilityLabel="Loading Blend" />}</View>;

  const refresh = async () => {
    notify("Refreshing your Blend…");
    try { await ask("/refresh", {}); notify("Blend refreshed"); } catch (failure) { notify(message(failure)); }
  };
  const leave = () => confirm(`Leave ${blend.name}?`, "You’ll need an invitation to join again.", "Leave", () => {
    client.request(`${path}/leave`, "POST", {}).then(back, failure => notify(message(failure)));
  });
  const invite = () => open(close => <Sheet close={close} title="Invite to Blend">
    <View style={{ paddingHorizontal: 20 }}><InviteCard screen={screen} blend={blend} update={ask} /></View>
  </Sheet>);
  const more = () => open(close => <Sheet close={close} title={blend.name}>
    <SheetRow label="Rename" icon={<Pencil size={22} color={c.strong} />} disabled={offline}
      onPress={() => open(done => <NameSheet title={`Rename ${blend.name}`} label="Name" initial={blend.name} max={60} close={done} save={name => ask("/rename", { name })} />)} />
    {!pending && <SheetRow label="Refresh now" icon={<RefreshCw size={22} color={c.strong} />} disabled={offline} onPress={() => { close(); void refresh(); }} />}
    <SheetRow label="Leave Blend" icon={<LogOut size={22} color={c.danger} />} disabled={offline} onPress={() => { close(); leave(); }} />
  </Sheet>);
  const taste = blend.memberTaste.filter(member => member.topArtists.length);
  return <FlatList {...scroll} keyboardShouldPersistTaps="handled" windowSize={9} data={songs} keyExtractor={song => song.trackId} contentContainerStyle={s.list}
    refreshing={false} onRefresh={() => void load()}
    ListHeaderComponent={<View style={s.section}>
      <CollectionHeader uris={covers} title={blend.name} byline={memberNames(blend.members, client.user.id)}
        meta={["Blend", !pending && plural(all.length, "song"), blend.matchPercent != null && `${Math.round(blend.matchPercent)}% match`].filter(Boolean).join(" · ")}
        description={pending ? "Your mix starts when someone joins." : [blend.matchLabel, refreshNote(blend, Date.now())].filter(Boolean).join(" · ")}
        disabled={!playable.length} onPlay={() => player.play(playable)} onShuffle={() => player.play(shuffleSongs(playable))}>
        {!pending && !blendFull(blend) && <ActionIcon label="Invite someone" disabled={offline} onPress={invite}><UserPlus size={24} color={c.muted} /></ActionIcon>}
        <ActionIcon label={`More options for ${blend.name}`} onPress={more}><MoreGlyph /></ActionIcon>
      </CollectionHeader>
      <Failure error={error} retry={() => void load()} />
      {pending && <View style={s.panel}><InviteCard screen={screen} blend={blend} update={ask} /></View>}
      {filters.length > 2 && <View style={s.wrap}>{filters.map(id => <Chip key={id} label={labels[id]} active={filter === id} onPress={() => setFilter(id)} />)}</View>}
    </View>}
    renderItem={({ item }) => {
      const track = asTrack(item);
      const at = playable.findIndex(song => song.id === track.id);
      return <View>
        <TrackRow track={track} screen={screen} disabled={at < 0} onPress={() => player.play(playable, at)} />
        <Text numberOfLines={1} style={[s.muted, { fontSize: 12, marginLeft: 60, marginBottom: 4 }]}>{attributionLabel(item, blend.members, client.user.id)}</Text>
      </View>;
    }}
    ListEmptyComponent={pending || busy ? null : <Text style={s.muted}>Songs appear once everyone has some listening history.</Text>}
    ListFooterComponent={pending || (!taste.length && !blend.sharedArtists.length) ? null : <View style={[s.section, { marginTop: 16 }]}>
      {!!blend.sharedArtists.length && <>
        <Text accessibilityRole="header" style={s.heading}>Artists in common</Text>
        {blend.sharedArtists.map(artist => <View key={artist.name} style={s.row}><Art size={40} round uri={client.url(artist.imageUrl)} /><Text style={s.name}>{artist.name}</Text></View>)}
      </>}
      {!!taste.length && <Text accessibilityRole="header" style={s.heading}>Everyone’s taste</Text>}
      {taste.map(member => <View key={member.userId}>
        <Text style={s.name}>{member.userId === client.user.id ? "You" : member.name}</Text>
        <Text style={s.muted}>{member.topArtists.join(" · ")}</Text>
      </View>)}
    </View>} />;
}
