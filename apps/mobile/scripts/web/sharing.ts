// expo-sharing for the browser: a shared file is saved instead.
import { handOver } from "./files";
export const isAvailableAsync = async () => true;
export async function shareAsync(uri: string, _options?: unknown) { await handOver(uri, decodeURIComponent(uri.split("/").pop() || "Mint")); }
