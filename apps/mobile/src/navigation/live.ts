import { createContext, useContext } from "react";
import type { Shell } from "./RootNavigator";

/** For the player itself, which follows the song as it plays. Pages use the quiet `Context` instead. */
export const LiveContext = createContext<Shell | null>(null);
export const useLivePlayer = () => useContext(LiveContext)!.player;
