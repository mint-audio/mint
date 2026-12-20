export type ChartProvider = "apple" | "listenbrainz" | "audius";
export interface ChartDefinition {
  id: string; provider: ChartProvider; providerName: string; title: string; territory: string;
  description: string; url: string; country?: string; genre?: string;
}
export const CHARTS: ChartDefinition[] = [
  ...[["us", "United States"], ["gb", "United Kingdom"], ["ca", "Canada"], ["au", "Australia"], ["jp", "Japan"], ["de", "Germany"], ["fr", "France"]].map(([country, territory]) => ({
    id: `apple-${country}`, provider: "apple" as const, providerName: "Apple Music", title: `${territory} Top 50`,
    territory: territory!, country: country!, description: "Historical storefront chart. Rankings are unavailable.",
    url: "https://rss.marketingtools.apple.com/",
  })),
  { id: "listenbrainz-week", provider: "listenbrainz", providerName: "ListenBrainz", title: "Community Top 50",
    territory: "Worldwide · ListenBrainz listeners", description: "Historical community chart. Rankings are unavailable.",
    url: "https://listenbrainz.org/charts/" },
  ...[undefined, "Electronic", "Hip-Hop/Rap", "Pop", "Rock", "Jazz"].map((genre) => ({
    id: genre ? `audius-${genre.toLowerCase().replace(/[^a-z]+/g, "-")}` : "audius-week",
    provider: "audius" as const, providerName: "Audius", title: genre ? `${genre} trending` : "Independent Top 50",
    territory: "Worldwide · Audius", genre, description: "Historical trending chart. Rankings are unavailable.",
    url: "https://audius.co/trending",
  })),
];
