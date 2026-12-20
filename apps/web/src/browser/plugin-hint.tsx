import { onlyLibrary, PLUGIN_HINT } from "@mint/client/plugins";
import { useAdminActions } from "@/lib/browser-actions";
import Link from "./link";
import { useSources } from "./sources";

const link = "rounded font-semibold text-fg underline underline-offset-4 hover:no-underline focus-visible:outline-2 focus-visible:outline-mint";

/** The same for a Mint that nobody can bring music to from elsewhere. */
export function ImportPluginHint() {
  return useAdminActions() ? <p className="text-sm text-muted">To bring playlists over from a link, or from an account elsewhere, add a plugin for that service. <Link href="/app/manage?tab=plugins" className={link}>See plugins</Link></p> : null;
}

/** One quiet line, for administrators of a Mint without plugins. */
export function PluginHint() {
  const sources = useSources(), admin = useAdminActions();
  if (!admin || !onlyLibrary(sources)) return null;
  return <p className="mt-4 text-sm text-muted">{PLUGIN_HINT} <Link href="/app/manage?tab=plugins" className={link}>See plugins</Link></p>;
}
