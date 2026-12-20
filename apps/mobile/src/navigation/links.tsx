// Mint links that open the app: `mint://<server>/app/…`, the web address of a page with another scheme.
import { useContext, useEffect, useRef } from "react";
import { Linking } from "react-native";
import { linkTarget } from "@mint/client/links";
import { linkRoute } from "./linkRoute";
import { usePlayerSheet } from "../ui/playerSheet";
import { useSheet } from "../ui/sheets";
import { Context } from "./RootNavigator";

/** The last link, until someone is signed in and the pages are there to show it. */
let waiting: string | null = null;
let opened = () => {};
const receive = (url?: string | null) => {
  if (!url || !linkTarget(url)) return;
  waiting = url;
  opened();
};
void Linking.getInitialURL().then(receive, () => {});
Linking.addEventListener("url", ({ url }) => receive(url));

/** Opens links above whatever is showing. `ready` once pages can be pushed. */
export function IncomingLinks({ ready }: { ready: boolean }) {
  const { client, notify, push } = useContext(Context)!;
  const player = usePlayerSheet();
  const sheet = useSheet();
  const open = useRef(() => {});
  open.current = () => {
    const target = waiting && linkTarget(waiting);
    waiting = null;
    if (!target) return;
    if (target.host !== client.server.replace(/^https?:\/\//i, "").toLowerCase()) return notify(`That link is for another Mint: ${target.host}`);
    sheet(null);
    if (player.visible) player.close();
    push.current(linkRoute(target));
  };
  useEffect(() => {
    if (!ready) return;
    opened = () => open.current();
    opened();
    return () => { opened = () => {}; };
  }, [ready]);
  return null;
}
