// For pages that start or show something a plugin's own page does. The stage itself, with the browser engine it needs, is
// in AppStage.
import { createContext, createElement, useContext, useLayoutEffect, useState, type ReactNode } from "react";
import type { AppPlace, AppTap } from "@mint/client/app-page";
import type { Ask, Sound } from "./bridge";

export type Stage = {
  /** Whether pages with code of a plugin's own can open now. */
  able: boolean;
  sound: Sound | null;
  open(place?: { feature: string } & AppPlace): void;
  /** Somebody chose an entry of a menu that a page takes from there. */
  tap(feature: string, tap: AppTap): void;
  /** Plays a set that a plugin has for the DJ. False when there is none yet; then one is made for the next time. */
  dj(): Promise<boolean>;
  ask(ask: Ask): void;
};
const none: Stage = { able: false, sound: null, open() {}, tap() {}, dj: async () => false, ask() {} };
export const StageContext = createContext<Stage>(none);
export const useStage = () => useContext(StageContext);

const Above = createContext<(stage: Stage) => void>(() => {});
/** Goes around the sheets. They lie over the stage, so they are drawn outside of it, but their entries need it. */
export function StageRoom({ children }: { children: ReactNode }) {
  const [stage, setStage] = useState(none);
  return createElement(Above.Provider, { value: setStage }, createElement(StageContext.Provider, { value: stage }, children));
}
export function useStageForSheets(stage: Stage) {
  const tell = useContext(Above);
  useLayoutEffect(() => { tell(stage); return () => tell(none); }, [tell, stage]);
}
