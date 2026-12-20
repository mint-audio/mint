/** Where the music provider keeps its pictures. Mint's server keeps its own copies of these. */
export const pictureHosts: ReadonlySet<string> = new Set(["lh3.googleusercontent.com", "yt3.ggpht.com", "yt3.googleusercontent.com", "i.ytimg.com"]);

/** The address to show a picture from: the server's copy for a provider's picture, and any other address as it is. */
export function pictureUrl(url: string): string {
  return pictureHosts.has(/^https:\/\/([^/?#]+)/.exec(url)?.[1] ?? "") ? `/api/image?url=${encodeURIComponent(url)}` : url;
}

/** A picture of a plugin's, which only Mint's server fetches. */
export const pluginPicture = (url: string) => url.length <= 2048 && /^\/api\/plugins\/[0-9a-f-]{36}\/picture\?[A-Za-z0-9_.~%=&*+-]+$/.test(url);

/** How long to wait before a picture is tried again after it failed this often, in milliseconds; null gives up. Plugins' pictures come from places that may just be slow. */
export const pictureAgain = (url: string, failures: number): number | null => pluginPicture(url.replace(/^https?:\/\/[^/]+/, "")) ? [2000, 8000, 30_000][failures - 1] ?? null : null;
