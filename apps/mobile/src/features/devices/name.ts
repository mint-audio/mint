import { Platform } from "react-native";
import { desktop } from "../../desktop/bridge";
import type { Client } from "../../types";

/** The name other devices show: the listener's own, or "Pixel 10 Pro" rather than "Mint · Android". */
export const phoneName = (client: Client) => client.read<string>("deviceName") || (
  Platform.OS === "android" ? (Platform.constants as { Model?: string }).Model || "Android phone"
    : Platform.OS === "ios" ? (Platform.isPad ? "iPad" : "iPhone") : desktop?.name ?? "Mint app preview");
