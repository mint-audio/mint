import { HERE, desktop, type DesktopSettings } from "../desktop/bridge";
import { changeDesktop, desktopSettings, useDiscord } from "../desktop/useDesktop";
import { useState } from "react";
import { Row, Page, useAction } from "../features/settings/ui";
import { s } from "../features/settings/styles";
import { Profile } from "../features/social/profile";
import { UpdateRow } from "../features/settings/update";
import { View } from "react-native";
import { Text, TextInput } from "../ui/text";
import { Directory } from "expo-file-system";
import { ThemeSheet } from "../features/settings/ThemeSheet";
import { LookSheet } from "../features/settings/LookSheet";
import { SoundSheet } from "../features/player/SoundSheet";
import type { NativePlayer } from "../features/player/engine";
import { useSheet } from "../ui/sheets";
import type { ScreenProps } from "../types";
import { DATA_SAVER } from "../services/client";
import { Button } from "../ui/primitives";
import { FeatureSettingsRow } from "../features/plugins/settings";
import { useSources } from "../features/sources";
import { colors } from "../ui/theme";
import { hasChoice } from "@mint/client/choosing";
import { useMySources } from "./SourcesScreen";
import { membershipLine } from "@mint/client/billing";
import { usePlan } from "../features/plan/state";

export function Account({ client, go, logout, offline, notify, player }: ScreenProps) {
  const { billing } = usePlan(), { imports } = useSources(), { mine } = useMySources(client, offline);
  const sheet = useSheet(), { device } = player as NativePlayer;
  const [saver, setSaver] = useState(() => !!client.read<boolean>(DATA_SAVER));
  const { busy, run } = useAction(notify);
  async function saveData() {
    const response = await client.fetch("/api/music/export");
    if (!response.ok) throw new Error("Your data couldn't be saved. Try again.");
    // Reading it as text may drop the mark that tells spreadsheets about accents.
    const data = `\uFEFF${(await response.text()).replace(/^\uFEFF/, "")}`;
    let folder: Directory;
    try { folder = await Directory.pickDirectoryAsync(); }
    catch (error) {
      if (/cancel/i.test(String(error))) return;
      throw error;
    }
    folder.createFile(`mint-music-${Date.now()}.csv`, "text/csv").write(data);
    notify("Saved to the folder you chose");
  }
  return <Page>
    <Profile client={client} offline={offline} notify={notify} go={go} />
    <View style={s.card}>
      {!!billing?.available && (billing.selling || billing.paying) && <Row icon="card-outline" title="Your plan" detail={membershipLine(billing)} onPress={() => go({ kind: "plan" })} />}
      <Row icon="options-outline" title="Sound" disabled={!!device} detail={device ? `Play on this ${HERE} to change its sound` : "Equalizer, crossfade, even volume and speed"}
        onPress={() => sheet(close => <SoundSheet close={close} />)} />
      {hasChoice(mine) && <Row icon="git-branch-outline" title="Where songs come from" detail="Best quality, fastest or your own order" onPress={() => go({ kind: "sources" })} />}
      <Row icon="color-palette-outline" title="Theme" detail="Change how the whole app looks"
        onPress={() => sheet(close => <ThemeSheet client={client} offline={offline} notify={notify} close={close} />)} />
      <Row icon="sparkles-outline" title="Look" detail="Moving colors, cover and player bar"
        onPress={() => sheet(close => <LookSheet close={close} />)} />
      {!desktop && <Row icon="cellular-outline" title="Data saver" detail="Uses less mobile data. Full quality on Wi-Fi." checked={saver}
        onPress={() => { client.write(DATA_SAVER, !saver); setSaver(!saver); }} />}
      <Row icon="phone-portrait-outline" title="Devices" detail="Rename a device or sign it out" onPress={() => go({ kind: "devices" })} />
      {imports && <Row icon="musical-notes-outline" title="Import music" detail="Bring your playlists and songs" onPress={() => go({ kind: "imports" })} />}
      <FeatureSettingsRow go={go} />
      <Row icon="document-text-outline" title={busy ? "Saving your data…" : "Save my data"} disabled={busy || offline}
        detail={offline ? "Connect to Mint to do this" : "Your likes, playlists and history in one file"} onPress={() => run(saveData)} />
    </View>
    {!!desktop && <ThisComputer client={client} />}
    <View style={s.card}>
      <Text style={s.title}>About Mint</Text>
      <Text style={s.note}>Your self-hosted music library.</Text>
      <UpdateRow client={client} offline={offline} notify={notify} />
      <Row icon="help-buoy-outline" title="Help" detail="How everything works" onPress={() => go({ kind: "help" })} />
      <Row icon="flag-outline" title="Report a problem" detail="Tell the people who run this Mint" onPress={() => go({ kind: "report" })} />
    </View>
    <AccountForm client={client} offline={offline} icon="key-outline" title="Change password" action="Save password" saving="Saving…"
      path="/api/browser-auth/password" fields={["current", "password", "confirm"]}
      note="Use at least 10 characters. This signs you out on your other devices." onDone={() => notify("Password changed")} />
    <Button label="Sign out" onPress={() => logout()} />
    <AccountForm client={client} offline={offline} icon="trash-outline" title="Delete account" action="Delete for good" saving="Deleting…"
      path="/api/browser-auth/delete-account" fields={["current"]}
      note="Your likes, playlists and listening history are deleted for good. Playlists you share stay with the people in them." onDone={() => logout(true)} />
  </Page>;
}

function ThisComputer({ client }: Pick<ScreenProps, "client">) {
  const [kept, setKept] = useState(desktopSettings), discord = useDiscord(client);
  const row = (name: keyof DesktopSettings, icon: "albums-outline" | "power-outline" | "logo-discord", title: string, detail: string) =>
    <Row icon={icon} title={title} detail={detail} checked={kept[name]} onPress={() => { changeDesktop({ [name]: !kept[name] }); setKept({ ...kept, [name]: !kept[name] }); }} />;
  return <View style={s.card}>
    <Text style={s.title}>This computer</Text>
    {row("tray", "albums-outline", "Keep playing when closed", "Mint stays beside the clock when you close its window")}
    {row("startup", "power-outline", "Start with Windows", "Opens beside the clock when you sign in to Windows")}
    {!!discord && row("discord", "logo-discord", "Show on Discord", "Your friends on Discord see what you’re listening to")}
  </View>;
}

const passwords = { current: "Current password", password: "New password", confirm: "Confirm new password" };

/** A row that opens a short form asking for the current password. */
function AccountForm({ client, offline, icon, title, note, action, saving, path, fields, onDone }: Pick<ScreenProps, "client" | "offline"> & {
  icon: "key-outline" | "trash-outline"; title: string; note: string; action: string; saving: string; path: string;
  fields: (keyof typeof passwords)[]; onDone(): void;
}) {
  const [open, setOpen] = useState(false);
  const [values, setValues] = useState<Partial<typeof passwords>>({});
  const [error, setError] = useState("");
  const { busy, run } = useAction(setError);
  const toggle = () => { setOpen(!open); setValues({}); setError(""); };
  return <View style={s.card}>
    <Row icon={icon} title={title} detail={offline ? "Connect to Mint to do this" : undefined}
      disabled={busy || offline} onPress={toggle} />
    {open && <>
      {fields.map(key => <TextInput key={key} style={s.input} accessibilityLabel={passwords[key]} placeholder={passwords[key]}
        placeholderTextColor={colors.muted} secureTextEntry autoCapitalize="none" autoCorrect={false} editable={!busy}
        autoComplete={key === "current" ? "current-password" : "new-password"} value={values[key] ?? ""}
        onChangeText={text => setValues(old => ({ ...old, [key]: text }))} />)}
      <Text style={s.note}>{note}</Text>
      {!!error && <Text accessibilityRole="alert" style={s.error}>{error}</Text>}
      <Button primary label={busy ? saving : action} disabled={busy || offline || fields.some(key => !values[key])}
        onPress={() => run(async () => {
          setError("");
          await client.request(path, "POST", values);
          toggle();
          onDone();
        })} />
    </>}
  </View>;
}
