// "Connect to a device", as Spotify does: the current device on top, every other player below.
// Tap a player to move playback there. Play, pause, skip and seek stay in the player itself, which follows the device.
import { HERE } from "../../desktop/bridge";
import React, { useEffect, useRef, useState } from "react";
import { ActivityIndicator, Platform, Pressable, StyleSheet, View } from "react-native";
import { Text } from "../../ui/text";
import Slider from "@react-native-community/slider";
import { CircleCheck, CirclePlus, Airplay, Laptop, Settings2, Smartphone, Speaker, Tv, Volume2 } from "../../ui/icons";
import { deviceLook } from "../../../../../packages/client/src/devices.ts";
import type { ScreenProps } from "../../types";
import type { NativePlayer } from "../player/engine";
import { Sheet, SheetRow, sheetStyles } from "../../ui/sheets";
import { cast, useCast } from "./cast";
import { colors, styles as themed, tint } from "../../ui/theme";
import { VideoAirPlayButton } from "expo-video";
import { control, localId, type Device } from "../settings/sync";

const looks = { phone: Smartphone, computer: Laptop, speaker: Speaker };
const icon = (device: { name: string }, color: string) => {
  const Icon = looks[deviceLook(device.name)];
  return <Icon size={26} color={color} />;
};

export function DevicesSheet({ screen, close }: { screen: ScreenProps; close(): void }) {
  const { client, offline, notify, devices } = screen;
  const player = screen.player as NativePlayer;
  const [busy, setBusy] = useState<string>();
  const here = localId(client);
  const sliding = useRef(false);
  // The list is a few seconds behind what was just tapped here.
  const [tapped, setTapped] = useState<{ id: string; on: boolean; at: number }>();
  const isAlong = (device: Device) => tapped?.id === device.id && Date.now() - tapped.at < 12000 ? tapped.on : !!device.state.along;

  const { speakers, speaker } = useCast();
  useEffect(() => { if (offline) return; cast.search(true); return () => cast.search(false); }, [offline]);

  /** Speakers play what this phone has, so music from another device comes here first. */
  async function toSpeaker(id: string, name: string) {
    setBusy(id);
    try {
      if (player.device && here) await control(client, here, "receive");
      await cast.connect(id);
      notify(`Playing on ${name}`); close();
    } catch (error) { notify(error instanceof Error ? error.message : "That speaker didn’t answer."); }
    finally { setBusy(undefined); }
  }

  async function act(id: string, action: string, done: string) {
    setBusy(id);
    try { await control(client, id, action); notify(done); close(); }
    catch (error) { notify(error instanceof Error ? error.message : "That device didn’t respond."); }
    finally { setBusy(undefined); }
  }

  /** Plays the same on another device as well, in step. */
  async function together(device: Device) {
    const on = !isAlong(device);
    setBusy(device.id);
    try {
      await control(client, device.id, "along", on ? 1 : 0);
      setTapped({ id: device.id, on, at: Date.now() });
    } catch (error) { notify(error instanceof Error ? error.message : "That device didn’t respond."); }
    finally { setBusy(undefined); }
  }
  const also = (device?: Device) => {
    if (!device || !player.current) return null;
    if (busy === device.id) return <ActivityIndicator color={colors.mint} />;
    const on = isAlong(device), name = device.id === here ? `this ${HERE}` : device.name;
    return <Pressable accessibilityRole="button" accessibilityState={{ selected: on }} disabled={!!busy} hitSlop={12} onPress={() => void together(device)}
      accessibilityLabel={on ? `Stop playing on ${name}` : `Play on ${name} too`}>
      {on ? <CircleCheck size={26} color={colors.mint} /> : <CirclePlus size={26} color={tint(0.7)} />}
    </Pressable>;
  };

  const online = (devices ?? []).filter(device => device.online);
  const remote = player.device;
  const others = online.filter(device => device.id !== here && device.id !== remote?.id);
  const phone = online.find(device => device.id === here)?.name ?? `This ${HERE}`;
  return <Sheet close={close} title="Connect to a device">
    <View style={styles.current}>
      <View style={styles.currentIcon}>{remote ? icon(remote, colors.onStrong) : speaker ? <Speaker size={28} color={colors.onStrong} /> : <Smartphone size={28} color={colors.onStrong} />}</View>
      <View style={{ flex: 1 }}>
        <Text style={styles.currentLabel}>{player.playing ? "Playing on" : "Current device"}</Text>
        <Text numberOfLines={1} style={styles.currentName}>{remote ? remote.name : speaker ?? phone}</Text>
        {!!player.current && <Text numberOfLines={1} style={styles.currentSong}>{player.current.title} · {player.current.artist}</Text>}
      </View>
    </View>
    <View style={styles.volume}>
      <Volume2 size={18} color={tint(0.7)} />
      <Slider accessibilityLabel={remote ? `${remote.name} volume` : "Volume"} style={{ flex: 1, height: 36 }} value={player.volume} maximumValue={100}
        minimumTrackTintColor={colors.mint} maximumTrackTintColor={tint(0.25)} thumbTintColor={colors.strong}
        onSlidingStart={() => { sliding.current = true; }}
        onValueChange={volume => { if (sliding.current) player.configure({ volume }); }}
        onSlidingComplete={volume => { sliding.current = false; player.configure({ volume }); }} />
    </View>
    <Text style={styles.section}>Select a device</Text>
    {!devices && !offline && <ActivityIndicator style={{ margin: 24 }} color={colors.mint} />}
    {offline && <Text style={styles.empty}>Connect to Mint to see your devices.</Text>}
    {remote && here && <SheetRow icon={<Smartphone size={26} color={colors.strong} />} label={`This ${HERE}`} detail={phone} disabled={!!busy}
      onPress={() => void act(here, "receive", `Playing on this ${HERE}`)} trailing={also(online.find(device => device.id === here))} />}
    {!remote && !!speaker && <SheetRow icon={<Smartphone size={26} color={colors.strong} />} label={`This ${HERE}`} detail={phone} disabled={!!busy}
      onPress={() => { cast.disconnect(true); close(); }} />}
    {Platform.OS === "ios" && !offline && !remote && <View>
      <SheetRow icon={<Airplay size={26} color={colors.strong} />} label="AirPlay" detail="Speakers and TVs near you" onPress={() => {}} />
      <VideoAirPlayButton prioritizeVideoDevices={false} tint="transparent" activeTint="transparent" style={StyleSheet.absoluteFill} />
    </View>}
    {speakers.filter(item => item.name !== speaker).map(item => <SheetRow key={item.id} label={item.name} detail="Speaker near you"
      icon={item.tv ? <Tv size={26} color={colors.strong} /> : <Speaker size={26} color={colors.strong} />} disabled={!!busy || offline || !player.current}
      onPress={() => void toSpeaker(item.id, item.name)} trailing={busy === item.id ? <ActivityIndicator color={colors.mint} /> : null} />)}
    {devices && !others.length && !remote && !speakers.length && !speaker && <Text style={styles.empty}>No other players are open. Open Mint in a browser or on another phone and it shows up here.</Text>}
    {others.map(device => <SheetRow key={device.id} icon={icon(device, colors.strong)} label={device.name}
      detail={isAlong(device) ? "Playing together" : device.state.playing ? "Also playing" : "Ready"} disabled={!!busy || !here || !player.current}
      onPress={() => void act(device.id, remote ? "receive" : "move", `Playing on ${device.name}`)}
      trailing={also(device)} />)}
    <SheetRow icon={<Settings2 size={22} color={tint(0.7)} />} label="Manage devices" detail="Rename or disconnect"
      onPress={() => { close(); screen.go({ kind: "devices", title: "Devices" }); }} />
    {!!others.length && <Text style={styles.hint}>Keep Mint open on the other device to control it.</Text>}
  </Sheet>;
}

const styles = themed(() => ({
  current: { flexDirection: "row", alignItems: "center", gap: 14, marginHorizontal: 16, marginTop: 4, padding: 14, borderRadius: 16,
    backgroundColor: "rgba(63,224,160,0.14)" },
  currentIcon: { width: 48, height: 48, borderRadius: 12, backgroundColor: colors.mint, alignItems: "center", justifyContent: "center" },
  currentLabel: { color: colors.mint, fontSize: 12, fontWeight: "800", letterSpacing: 0.6, textTransform: "uppercase" },
  currentName: { color: colors.strong, fontSize: 17, fontWeight: "800", marginTop: 2 },
  currentSong: { color: tint(0.65), fontSize: 13, marginTop: 2 },
  volume: { flexDirection: "row", alignItems: "center", gap: 10, paddingHorizontal: 24, paddingTop: 8 },
  section: { color: colors.strong, fontSize: 16, fontWeight: "800", paddingHorizontal: 20, paddingTop: 20, paddingBottom: 4 },
  empty: { ...sheetStyles.rowDetail, fontSize: 14, lineHeight: 20, paddingHorizontal: 20, paddingVertical: 12 },
  hint: { color: tint(0.5), fontSize: 12, paddingHorizontal: 20, paddingTop: 8 },
}));
