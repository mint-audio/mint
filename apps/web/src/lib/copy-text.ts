/** Copies text. The phone app's page has no clipboard of its own, but still copies a selection. */
export async function copyText(text: string): Promise<boolean> {
  try { await navigator.clipboard.writeText(text); return true; } catch { /* the old way */ }
  const area = document.createElement("textarea"), focused = document.activeElement;
  area.value = text; area.readOnly = true;
  area.style.cssText = "position:fixed;inset:0 auto auto 0;opacity:0";
  // An open dialog keeps everything outside of it from being selected.
  (document.querySelector("dialog[open]") ?? document.body).append(area);
  area.select();
  try { return document.execCommand("copy"); } catch { return false; } finally { area.remove(); if (focused instanceof HTMLElement) focused.focus(); }
}
