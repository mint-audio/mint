// The menu for one song, opened from any list and from Now Playing.
import React from "react";
import { View } from "react-native";
import { Text } from "./text";
import { ArrowDownCircle, AudioLines, Ban, CircleCheck, CircleX, Disc3, Flag, Heart, Info, ListEnd, ListPlus, ListStart, Moon, Radio, Share, SlidersHorizontal, Layers, Trash2, UserRound, type LucideIcon } from "./icons";
import { blocked, blockDone, blockLabel, blockPath, type Blocks, type BlockTarget } from "@mint/client/taste";
import type { AddSong, RemoveSong, ScreenProps, Track } from "../types";
import { useRadio } from "../features/catalog/radio";
import { useDescribedArtist } from "../features/catalog/describedArtist";
import { sleepLabel } from "@mint/client/sleep";
import type { NativePlayer } from "../features/player/engine";
import { SoundSheet } from "../features/player/SoundSheet";
import { SleepSheet } from "../features/player/SleepSheet";
import { Art, ArtistLine } from "./primitives";
import { likeTap } from "./likeButton";
import { SongDetails } from "./origin";
import { albumRef } from "@mint/client/versions";
import { SongVersionsSheet, useVersionsOffered } from "./versions";
import { FeatureActions, FeatureOpenings } from "../features/plugins/actions";
import { shareSong } from "./share";
import { colors } from "./theme";
import { artistPlayerId, splitArtists } from "@mint/client/playback";
import { Sheet, SheetRow, sheetStyles, useSheet } from "./sheets";

export function Actions({ screen, track, add, remove, from, close }: {
  screen: ScreenProps; track: Track; /** For a song not in Mint yet. */ add?: AddSong; remove(t: Track): Promise<void>; /** Takes it out of the list it is in. */ from?: RemoveSong; close(): void;
}) {
  const { player, go, client, notify } = screen;
  const { sleep, sleepAt, device } = player as NativePlayer;
  const radio = useRadio(screen);
  // A saved song that is linked belongs to the artist of the song that describes it.
  const described = useDescribedArtist(client, add ? null : track.id), artistId = described ?? track.artistId;
  const credited = splitArtists(track.artist);
  // Everyone on a song of the library has a page of their own.
  const artists = artistId?.startsWith("ar_") && credited.length > 1 ? credited.slice(0, 5).map(name => ({ id: artistPlayerId(name), name, label: `Go to ${name}` }))
    : artistId ? [{ id: artistId, name: track.artist, label: "Go to artist" }] : [];
  const saved = screen.downloads.some(t => t.id === track.id);
  const liked = screen.liked.has(track.id);
  const blocks = client.read<Blocks>("get:/api/music/preferences") ?? {};
  const versions = useVersionsOffered(client, screen.offline);
  async function block(target: BlockTarget, on: boolean) {
    await client.request(blockPath(track.id, target), on ? "PUT" : "DELETE");
    await client.request("/api/music/preferences");
    notify(blockDone(target === "song" ? `“${track.title}”` : track.artist, on),
      on ? () => void block(target, false).catch(() => notify("That didn’t save. Try again.")) : undefined);
  }
  function row(Icon: LucideIcon, label: string, action: () => unknown, filled?: boolean) {
    return <SheetRow icon={<Icon size={24} color={filled ? colors.mint : colors.strong} fill={filled ? colors.mint : "none"} />} label={label} onPress={async () => {
      close();
      try { await action(); } catch (error) { notify(error instanceof Error ? error.message : "Try again."); }
    }} />;
  }
  const open = useSheet();
  const queue = (label: string, done: string, next: boolean) => row(next ? ListStart : ListEnd, label, async () => {
    if (!add) return player.enqueue(track, next);
    notify(`Getting “${track.title}”…`);
    const ready = await add.track();
    notify(done);
    player.enqueue(ready, next);
  });
  return <Sheet close={close} header={<View style={sheetStyles.trackHead}>
      <Art uri={client.url(track.thumb)} size={52} radius={6} />
      <View style={{ flex: 1 }}><Text numberOfLines={1} style={sheetStyles.trackTitle}>{track.title}</Text>
        <ArtistLine explicit={track.explicit} style={sheetStyles.trackArtist}>{track.artist}</ArtistLine></View>
    </View>}>
          {row(Heart, liked ? "Remove from Liked Songs" : "Save to Liked Songs", async () => {
            likeTap();
            if (add && !liked) screen.like({ ...track, id: await add.id() }, true); else screen.like(track);
          }, liked)}
          {screen.route.kind === "player" && sleep && row(Moon, sleepAt ? `Sleep timer · ${sleepLabel(sleepAt)}` : "Sleep timer", () =>
            open(done => <SleepSheet close={done} />))}
          {screen.route.kind === "player" && !device && row(SlidersHorizontal, "Sound", () =>
            open(done => <SoundSheet close={done} />))}
          {queue("Play next", "Playing next", true)}
          {queue("Add to queue", "Added to queue", false)}
          {row(ListPlus, "Add to playlist", async () =>
            go({ kind: "playlists", adding: { title: track.title, detail: track.artist, thumb: track.thumb, ids: [add ? await add.id() : track.id] }, title: "Add to playlist" }))}
          {row(saved ? Trash2 : ArrowDownCircle, saved ? "Remove download" : "Download", async () => {
            if (saved) await remove(track);
            else {
              if (add) notify("Downloading…");
              if (!await screen.download(add ? { ...await add.track(), videoId: track.videoId } : track)) return;
            }
            notify(saved ? "Removed from downloads" : "Ready offline");
          })}
          {!add && row(Radio, "Start radio", () => radio(described ? { artist: described } : { track }))}
          {!add && !screen.offline && <FeatureOpenings kind="song" id={track.id} title={track.title} close={close} />}
          {track.albumId && row(Disc3, "Go to album", () => go({ kind: "album", id: track.albumId, title: track.album }))}
          {artists.map(({ id, name, label }) => <React.Fragment key={id}>{row(UserRound, label, () => go({ kind: "artist", id, title: name }))}</React.Fragment>)}
          {row(Share, "Share", () => shareSong(screen, track, screen.route.kind === "album" ? screen.route.id : undefined))}
          {versions && row(Layers, "Versions", () => open(done => <SongVersionsSheet screen={screen} close={done}
            song={add ? () => add.id() : track.id} album={track.albumId ? albumRef(track.albumId) : null} />))}
          {row(Info, "Song details", () => open(done => <SongDetails screen={screen} track={track} close={done} />))}
          {!add && (["song", "artist"] as const).map(target => {
            if (target === "artist" && !track.artist) return null;
            const on = blocked(blocks, target === "song" ? { id: track.id } : { artist: track.artist });
            return <React.Fragment key={target}>{row(on ? CircleCheck : Ban, blockLabel(target, on), () => block(target, !on))}</React.Fragment>;
          })}
          {!add && <FeatureActions screen={screen} kind="song" id={track.id} title={track.title} close={close} />}
          {!add && row(Flag, "Report a problem", () => go({ kind: "report", title: "Report a problem", track }))}
          {from && row(CircleX, from.label, from.run)}
  </Sheet>;
}
