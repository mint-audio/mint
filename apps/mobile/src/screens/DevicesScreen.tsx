import { HERE } from "../desktop/bridge";
import { Page, useAction } from "../features/settings/ui";
import { s } from "../features/settings/styles";
import { useEffect, useState } from "react";
import { useIsFocused } from "@react-navigation/native";
import { ActivityIndicator, Alert, View } from "react-native";
import { Text, TextInput } from "../ui/text";
import Ionicons from "@expo/vector-icons/Ionicons";
import type { Client, ScreenProps } from "../types";
import { Button } from "../ui/primitives";
import { colors } from "../ui/theme";
import { control, localId, type Device } from "../features/settings/sync";
import type { OtherApps } from "../../../../packages/client/src/devices.ts";

// Ignore obsolete reads when a mutation, refresh or navigation supersedes them.
export function useResource<T>(client: Client, path: string, offline: boolean, poll: boolean) {
  const [data, setData] = useState<T>();
  const [error, setError] = useState("");
  const [revision, setRevision] = useState(0);
  useEffect(() => {
    if (offline) return;
    let active = true, timer: ReturnType<typeof setTimeout>;
    async function load() {
      try {
        const result = await client.request<T>(path);
        if (active) { setData(result); setError(""); }
      } catch (reason) {
        if (active) setError(reason instanceof Error ? reason.message : "Could not load this page.");
      } finally {
        if (active && poll) timer = setTimeout(load, 5000);
      }
    }
    void load();
    return () => { active = false; clearTimeout(timer); };
  }, [client, path, offline, poll, revision]);
  const refresh = () => setRevision(v => v + 1);
  const status = offline ? <Text style={s.note}>Connect to Mint to see this.</Text>
    : error ? <View style={s.card}><Text accessibilityRole="alert" style={s.error}>{error}</Text><Button label="Try again" onPress={refresh} /></View>
    : !data ? <ActivityIndicator color={colors.mint} /> : null;
  return { data, setData, refresh, status };
}

export function Devices(props: ScreenProps) {
  const { client, offline, notify } = props;
  const { busy, run } = useAction(notify);
  const { data, refresh, status } = useResource<Device[]>(client, "/api/devices", offline, useIsFocused());
  const id = localId(client);
  const peers = data?.filter(device => device.id !== id && device.online && device.state.queueLength);
  return <Page>
    <Text style={s.note}>To play on another device, tap the device button in the player.</Text>
    {status}
    {busy && <ActivityIndicator color={colors.mint} />}
    {data?.length === 0 && !offline && <Text style={s.note}>No other devices yet. Open Mint on one and it shows up here.</Text>}
    {data?.map(device => <DeviceCard key={device.id} device={device} here={device.id === id}
      client={client} canReceive={!!peers?.length}
      disabled={busy || offline} perform={action => run(async () => { await action(); refresh(); })} />)}
    <View style={s.card}>
      <Text style={s.note}>Lost a device, or don't see it here? Sign out everywhere except this {HERE}.</Text>
      <Button label="Sign out everywhere else" disabled={busy || offline} onPress={() => Alert.alert("Sign out everywhere else?",
        "Every other phone, browser and app will need to sign in again.", [
          { text: "Cancel", style: "cancel" },
          { text: "Sign out", style: "destructive", onPress: () => void run(async () => {
            await client.request("/api/browser-auth/sign-out-others", "POST", {});
            notify("Signed out everywhere else");
            refresh();
          }) },
        ])} />
    </View>
    <OtherMusicApps {...props} />
  </Page>;
}

/** Passwords for Subsonic apps. Shows nothing unless the server allows them. */
function OtherMusicApps({ client, offline, notify }: ScreenProps) {
  const path = "/api/music/other-apps";
  const { busy, run } = useAction(notify);
  const { data, setData } = useResource<OtherApps>(client, path, offline, false);
  const [name, setName] = useState<string>();
  // Kept apart from `data`, which loads again without it after a moment offline, as when switching to the other app.
  const [password, setPassword] = useState<string | null>();
  const change = (method: string, id = "", body?: { name: string }) => run(async () => {
    const next = await client.request<OtherApps>(path + id, method, body);
    setData(next);
    setPassword(next.password);
    setName(undefined);
  });
  if (!data?.enabled) return null;
  const line = (label: string, value: string) => <View>
    <Text style={s.note}>{label}</Text>
    <Text selectable style={s.name}>{value}</Text>
  </View>;
  return <View style={s.card}>
    <Text style={s.title}>Other music apps</Text>
    <Text style={s.note}>Play your library in an app that works with Subsonic, such as Symfonium or Feishin.</Text>
    {password && <>
      <Text style={s.name}>Enter these in the app now. The password won't be shown again. Hold one to copy it.</Text>
      {line("Server", client.server)}
      {line("Username", data.username)}
      {line("Password", password)}
    </>}
    {data.apps.map(app => <View key={app.id} style={s.row}>
      <View style={s.grow}>
        <Text style={s.name}>{app.name}</Text>
        <Text style={s.note}>{app.lastUsedAt ? `Last used ${new Date(app.lastUsedAt).toLocaleString()}` : "Not used yet"}</Text>
      </View>
      <Button label="Disconnect" disabled={busy || offline} onPress={() => Alert.alert(`Disconnect ${app.name}?`, "Its password stops working right away.", [
        { text: "Cancel", style: "cancel" },
        { text: "Disconnect", style: "destructive", onPress: () => void change("DELETE", `/${app.id}`) },
      ])} />
    </View>)}
    {name === undefined ? <Button label="Connect an app" disabled={busy || offline} onPress={() => setName("")} /> : <>
      <TextInput style={s.input} accessibilityLabel="App name" placeholder="App name" placeholderTextColor={colors.muted}
        maxLength={60} autoFocus value={name} onChangeText={setName} />
      <View style={s.controls}>
        <Button label="Make password" primary disabled={busy || offline || !name.trim()} onPress={() => void change("POST", "", { name: name.trim() })} />
        <Button label="Cancel" disabled={busy} onPress={() => setName(undefined)} />
      </View>
    </>}
  </View>;
}

export type DeviceProps = {
  device: Device; client: Client; here: boolean; canReceive: boolean; disabled: boolean;
  perform(action: () => Promise<void>): void;
};

export function DeviceCard({ device, client, here, canReceive, disabled, perform }: DeviceProps) {
  const { id, name, online, state } = device;
  const [draft, setDraft] = useState<string>();
  const command = (action: string) => perform(() => control(client, id, action));
  return <View style={s.card}>
    <View style={s.row}>
      <Ionicons name={here ? "phone-portrait-outline" : "hardware-chip-outline"} color={online ? colors.mint : colors.muted} size={26} />
      <View style={s.grow}>
        <Text style={s.title}>{name}{here && ` · This ${HERE}`}</Text>
        <Text style={s.note}>{online ? state.playing ? "Playing" : "Ready" :
          `Offline · ${new Date(device.lastSeenAt).toLocaleString()}`}</Text>
      </View>
    </View>
    {online && here && canReceive && <Button label={`Play on this ${HERE}`} primary disabled={disabled} onPress={() => command("receive")} />}
    {online && !here && !!state.queueLength && <Button label={state.playing ? "Pause" : "Play"} disabled={disabled}
      onPress={() => command(state.playing ? "pause" : "play")} />}
    {draft !== undefined ? <>
      <TextInput style={s.input} accessibilityLabel="Device name" maxLength={80} autoFocus value={draft} onChangeText={setDraft} />
      <View style={s.controls}>
        <Button label="Save" primary disabled={disabled || !draft.trim()} onPress={() => perform(async () => {
          await client.request(`/api/devices/${id}/rename`, "POST", { name: draft.trim() });
          if (here) client.write("deviceName", draft.trim());
          setDraft(undefined);
        })} />
        <Button label="Cancel" disabled={disabled} onPress={() => setDraft(undefined)} />
      </View>
    </> : <View style={s.controls}>
      <Button label="Rename" disabled={disabled} onPress={() => setDraft(name)} />
      {!here && <Button label="Disconnect" disabled={disabled} onPress={() => Alert.alert(`Disconnect ${name}?`, "It will be signed out of Mint. Signing back in brings it back.", [
        { text: "Cancel", style: "cancel" },
        { text: "Disconnect", style: "destructive", onPress: () => perform(async () => { await client.request(`/api/devices/${id}/revoke`, "POST", {}); }) },
      ])} />}
    </View>}
  </View>;
}
