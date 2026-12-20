import NetInfo, { type NetInfoState } from "@react-native-community/netinfo";

/** Mobile data, or Wi-Fi that costs money such as a phone's hotspot. */
export const isMetered = (state: NetInfoState) =>
  state.type === "cellular" || !!(state.details && "isConnectionExpensive" in state.details && state.details.isConnectionExpensive);

let now = false;
// Listened to here and not only in the app's screens, because a car plays without them.
NetInfo.addEventListener(state => { now = isMetered(state); });
export const metered = () => now;
