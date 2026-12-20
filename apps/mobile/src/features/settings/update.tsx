import { useEffect, useState } from "react";
import { AppState, Linking, Platform, Pressable, View } from "react-native";
import Ionicons from "@expo/vector-icons/Ionicons";
import { ANDROID_APP, PHONE_APP, newerBuild } from "@mint/client/phone-app";
import { desktop } from "../../desktop/bridge";
import type { ScreenProps } from "../../types";
import { usePage } from "../../hooks/useRequest";
import { colors } from "../../ui/theme";
import { s } from "./styles";
import { Row } from "./ui";

type Props = Pick<ScreenProps, "client" | "offline" | "notify">;

/** The newer app this server offers, and the way to it: the phone's browser downloads it and Android installs it. The
 * Windows app does both itself and starts again. */
function useUpdate({ client, notify }: Props) {
  const own = desktop ? desktop.build : Platform.OS === "android" ? process.env.EXPO_PUBLIC_MINT_BUILD : undefined;
  const page = usePage(client, own ? PHONE_APP : ""), build = newerBuild(own, page.data, desktop ? "windows" : "android");
  const { retry } = page;
  // Home stays open for days, so looking once when it opens isn't enough.
  useEffect(() => {
    if (!own) return;
    const back = AppState.addEventListener("change", next => { if (next === "active") retry(); });
    const timer = setInterval(retry, 60 * 60_000);
    return () => { back.remove(); clearInterval(timer); };
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [own, client]);
  const [busy, setBusy] = useState(false);
  const open = () => {
    if (!desktop) return void Linking.openURL(client.server + ANDROID_APP).catch(() => notify("Couldn’t open your browser."));
    setBusy(true);
    desktop.update(client.server).catch((error: Error) => { setBusy(false); notify(error.message.replace(/^Error invoking remote method '[^']*': (Error: )?/, "")); });
  };
  const detail = busy ? "Downloading. Mint starts again by itself." : desktop ? "A new version is ready. Mint starts again by itself." : "A new version is ready. Open the download to install it.";
  return { own, build, open, busy, detail, page };
}

export function UpdateRow(props: Props) {
  const { own, build, open, busy, detail, page } = useUpdate(props);
  if (!own) return null;
  if (!build) return <Row icon="checkmark-circle-outline" title="Check for updates" disabled={props.offline} onPress={page.retry}
    detail={props.offline ? "Connect to Mint to do this" : page.refreshing ? "Checking…" : page.failed ? "Couldn’t check. Tap to try again." : `You have the newest version (build ${own})`} />;
  return <Row icon="arrow-down-circle-outline" title="Update Mint" disabled={busy || props.offline} onPress={open}
    detail={props.offline ? "Connect to Mint to do this" : detail} />;
}

/** The same on Home, until it is closed or installed. */
export function UpdateCard(props: Props) {
  const { build, open, busy, detail } = useUpdate(props);
  const [closed, close] = useState(() => props.client.read<number>("updateClosed"));
  if (!build || props.offline || closed === build) return null;
  return <View style={[s.card, s.row, { marginBottom: 20, paddingVertical: 8 }]}>
    <View style={{ flex: 1 }}><Row icon="arrow-down-circle-outline" title="Update Mint" detail={desktop ? detail : "A new version is ready"} disabled={busy} onPress={open} /></View>
    <Pressable accessibilityRole="button" accessibilityLabel="Not now" hitSlop={12}
      onPress={() => { props.client.write("updateClosed", build); close(build); }}>
      <Ionicons name="close" size={22} color={colors.muted} />
    </Pressable>
  </View>;
}
