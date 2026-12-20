import { useSyncExternalStore } from "react";
import { currentSources, onSources } from "@mint/client/plugins";

/** What this server can do, as its session last said. */
export const useSources = () => useSyncExternalStore(onSources, currentSources, currentSources);
