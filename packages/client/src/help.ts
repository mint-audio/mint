/** Mint's help, as `/api/help` gives it. */
export type HelpArticle = { slug: string; title: string; summary: string; topic: string; admin: boolean };
export type HelpList = { articles: HelpArticle[]; /** Where to write to. */ contact: string | null; assistant: boolean; signedIn: boolean };
export type HelpPage = HelpArticle & { body: string; voted: boolean | null; more: HelpArticle[] };

const order = ["Start here", "Playing music", "Your library", "Make something", "Together", "Make it yours", "Assistant", "Account", "Fix a problem"];
export function topics(articles: HelpArticle[]) {
  const groups = new Map<string, HelpArticle[]>();
  for (const article of articles) groups.set(article.topic, [...groups.get(article.topic) ?? [], article]);
  const place = (topic: string) => { const at = order.indexOf(topic); return at < 0 ? order.length : at; };
  return [...groups].map(([topic, list]) => ({ topic, articles: list })).sort((a, b) => place(a.topic) - place(b.topic) || a.topic.localeCompare(b.topic));
}
export const helpSearch = (query: string, typing: boolean) => `/api/help/search?${new URLSearchParams({ q: query, ...typing ? { typing: "1" } : {} })}`;
