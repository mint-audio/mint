export const backFallbackHref = "/app/library";

// Returns to the previous page; falls back to the library when there is no history (new tab, direct link).
export function goBack(historyLength: number, router: { push(href: string): void }, history: { back(): void }) {
  if (historyLength > 1) history.back();
  else router.push(backFallbackHref);
}
