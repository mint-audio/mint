// expo-file-system/legacy for the browser: real files in the Windows app, nothing at all in the preview.
import { desktop, type FileInfo } from "../../src/desktop/bridge";

const root = desktop?.files;
export const documentDirectory = root ? `${root}documents/` : null;
export const cacheDirectory = root ? `${root}cache/` : null;
export type FileSystemDownloadResult = { uri: string; status: number; headers: Record<string, string>; mimeType: string | null };
export type DownloadResumable = { downloadAsync(): Promise<FileSystemDownloadResult | undefined>; cancelAsync(): Promise<void> };
type Options = { headers?: Record<string, string> };

function bridge() {
  if (!desktop) throw new Error("Files aren’t kept in the browser preview.");
  return desktop;
}
export const getInfoAsync = async (uri: string) => desktop ? await desktop.file("info", uri) as FileInfo & { size: number } : { exists: false as const, uri, isDirectory: false as const };
export const makeDirectoryAsync = async (uri: string, _options?: unknown) => { await bridge().file("make", uri); };
export const moveAsync = async ({ from, to }: { from: string; to: string }) => { await bridge().file("move", from, to); };
export const deleteAsync = async (uri: string, _options?: unknown) => { await desktop?.file("remove", uri); };
export const getFreeDiskStorageAsync = async () => desktop ? await desktop.file("free") as number : Number.MAX_SAFE_INTEGER;
export const downloadAsync = async (url: string, uri: string, options: Options = {}) => await bridge().file("download", url, uri, options.headers) as FileSystemDownloadResult;
let jobs = 0;
export function createDownloadResumable(url: string, uri: string, options: Options = {}): DownloadResumable {
  const job = `job-${++jobs}`;
  return {
    downloadAsync: async () => await bridge().file("download", url, uri, options.headers, job) as FileSystemDownloadResult | undefined,
    async cancelAsync() { await desktop?.file("cancel", job); },
  };
}
