// Metro swaps this in for expo-secure-store when bundling for the browser. The Windows app keeps the sign-in
// encrypted for this Windows account; the browser preview runs on loopback, where localStorage will do.
import { desktop } from "../../src/desktop/bridge";

export const WHEN_UNLOCKED_THIS_DEVICE_ONLY = 0;
export const AFTER_FIRST_UNLOCK = 1;
const prefix = "mint.preview.secure.";
export const getItemAsync = async (key: string) => desktop ? desktop.secret(key) : localStorage.getItem(prefix + key);
export async function setItemAsync(key: string, value: string, _options?: unknown) { if (desktop) await desktop.secret(key, value); else localStorage.setItem(prefix + key, value); }
export async function deleteItemAsync(key: string) { if (desktop) await desktop.secret(key, null); else localStorage.removeItem(prefix + key); }
export async function isAvailableAsync() { return true; }
