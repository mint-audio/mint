import React, { useState } from "react";
import { Pressable, StyleSheet, View, ActivityIndicator } from "react-native";
import { Text } from "./text";
import { ArrowDownCircle, ListEnd, MoreHorizontal } from "./icons";
import type { AddSong, RemoveSong, ScreenProps, Track } from "../types";
import { colors, styles as themed } from "./theme";
import { Art, ArtistLine, ArtistNames } from "./primitives";
import { LikeButton } from "./likeButton";
import { Swipe } from "./swipe";
import { onRightClick, over } from "../hooks/useRoom";
import { addSong, useImportStore } from "../features/catalog/imports";
import type { Song } from "../features/discover/data";
import type { SongStatus } from "../services/catalog";

const sets = new WeakMap<readonly Track[], Set<string>>();
/** The ids of a list that is asked about once for every row. */
function idsOf(tracks: readonly Track[]) {
  let ids = sets.get(tracks);
  if (!ids) sets.set(tracks, ids = new Set(tracks.map(track => track.id)));
  return ids;
}

/** Whether a song's row looks the same on both: a song that starts elsewhere or another like doesn't redraw the whole list. */
export const sameRow = (a: ScreenProps, b: ScreenProps, id: string) => a === b || a.client === b.client && a.offline === b.offline &&
  (a.player.current?.id === id) === (b.player.current?.id === id) && a.liked.has(id) === b.liked.has(id) &&
  idsOf(a.downloads).has(id) === idsOf(b.downloads).has(id);

/**
 * A song row, as the web's SongRow: 48 pt art, title and artist, like and options. A song not in Mint yet
 * has no `id` or only a known one, and `add` puts it in Mint when the heart or menu needs it there.
 */
export function TrackRow({ track, screen, add, remove, note, missing, working, disabled, swipe, onPress }: {
  track: Track; screen: ScreenProps; add?: AddSong; /** Offered in its menu. */ remove?: RemoveSong; /** Shown before the artist. */ note?: string; /** It can't be played or added. */ missing?: boolean;
  working?: boolean; disabled?: boolean; /** Swiping right adds it to the queue. Not for rows that scroll sideways. */ swipe?: boolean; onPress(): void;
}) {
  const [saving, setSaving] = useState(false);
  const current = screen.player.current?.id === track.id;
  const liked = saving || screen.liked.has(track.id);
  const downloaded = idsOf(screen.downloads).has(track.id);
  const blocked = missing || !!add && screen.offline;
  const away = screen.offline && !downloaded;
  async function like() {
    if (!add || liked) { if (!saving) screen.like(track); return; }
    setSaving(true);
    try { screen.like({ ...track, id: await add.id() }, true); }
    catch (error) { screen.notify((error as Error).message); }
    finally { setSaving(false); }
  }
  const row = <View style={[trackRowStyles.row, (blocked || away) && { opacity: 0.4 }]} {...!blocked && onRightClick(() => screen.actions(track, add, remove))}>
    <Pressable accessibilityRole="button" accessibilityLabel={`${track.title}${track.explicit ? ", explicit" : ""}, ${track.artist || track.album || "Unknown artist"}`}
      accessibilityHint={away ? "Not downloaded" : blocked ? undefined : "Play song. Hold for more options."} accessibilityState={{ disabled: blocked, busy: working }}
      disabled={blocked} onLongPress={() => screen.actions(track, add, remove)} onPress={onPress}
      style={state => [trackRowStyles.track, disabled && { opacity: 0.5 }, (state.pressed || over(state)) && { backgroundColor: colors.hover }]}>
      <View>
        <Art uri={screen.client.url(track.thumb)} size={48} radius={4} />
        {working && <View style={trackRowStyles.working}><ActivityIndicator size="small" color={colors.mint} /></View>}
      </View>
      <View style={{ flex: 1, minWidth: 0 }}>
        <Text numberOfLines={1} style={{ color: current ? colors.mint : colors.text, fontSize: 16, fontWeight: "600" }}>{track.title}</Text>
        <View style={{ flexDirection: "row", alignItems: "center", gap: 4, marginTop: 2 }}>
          {downloaded && <ArrowDownCircle color={colors.mint} size={14} />}
          <ArtistLine explicit={track.explicit} also={track.also} style={{ flexShrink: 1, color: colors.muted, fontSize: 14 }}>{note ? `${note} · ` : ""}{track.artist ? blocked ? track.artist : <ArtistNames track={track} go={screen.go} /> : track.album || "Unknown artist"}</ArtistLine>
        </View>
      </View>
    </Pressable>
    {!missing && <><LikeButton on={liked} label={liked ? `Remove ${track.title} from Liked Songs` : `Save ${track.title} to Liked Songs`}
      disabled={blocked} onPress={() => void like()} size={16} style={trackRowStyles.small} />
    <Pressable accessibilityRole="button" accessibilityLabel={`More options for ${track.title}`} disabled={blocked}
      onPress={() => screen.actions(track, add, remove)} style={trackRowStyles.quiet}>
      <MoreHorizontal size={16} color={colors.muted} />
    </Pressable></>}
  </View>;
  return swipe && !add && !blocked && !disabled ? <Swipe color={colors.mint} icon={<ListEnd size={22} color={colors.ink} />}
    onSwipe={() => { screen.notify("Added to queue"); screen.player.enqueue(track); }}>{row}</Swipe> : row;
}

export const trackRowStyles = themed(() => ({
  row: { flexDirection: "row", alignItems: "center" },
  track: { flex: 1, minWidth: 0, flexDirection: "row", alignItems: "center", gap: 12, minHeight: 56, paddingVertical: 4, paddingHorizontal: 8, marginLeft: -8, borderRadius: 12 },
  working: { ...StyleSheet.absoluteFillObject, alignItems: "center", justifyContent: "center", borderRadius: 4, backgroundColor: "rgba(0,0,0,0.5)" },
  small: { width: 36, height: 36, borderRadius: 18, alignItems: "center", justifyContent: "center" },
  quiet: { width: 44, height: 44, borderRadius: 22, alignItems: "center", justifyContent: "center" },
}));

/** A catalog or library song. Tapping plays it; songs not in Mint yet are added first, as on the web. */
export function SongRow({ screen, song, id, status, pending, track, note, swipe, onPress }: {
  screen: ScreenProps; song: Song; /** Its id in Mint, when known. */ id?: string; status: SongStatus; pending?: boolean; track?: Track; /** Shown before the artist. */ note?: string; swipe?: boolean; onPress(): void;
}) {
  const store = useImportStore();
  // The album page it is listed on, for its menu; what plays stays as it is.
  const albumId = song.albumId ?? (song.context && "albumId" in song.context ? song.context.albumId : undefined);
  if (track) return <TrackRow screen={screen} track={{ ...track, albumId: track.albumId ?? albumId }} note={note} swipe={swipe} onPress={onPress} />;
  const { library: _library, listed: _listed, videoId, context: _context, ...details } = song;
  const add = addSong(store, song);
  return <TrackRow screen={screen} track={{ ...details, albumId, id: id ?? "", videoId: videoId ?? undefined }} add={add} note={note} missing={!add || status === "unavailable"}
    working={pending || status === "importing" || status === "preparing"} onPress={onPress} />;
}
