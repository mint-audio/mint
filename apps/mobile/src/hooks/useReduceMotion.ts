import { useSyncExternalStore } from "react";
import { AccessibilityInfo } from "react-native";

let reduced = false, started = false;
const listeners = new Set<() => void>();
function set(next: boolean) {
  if (next === reduced) return;
  reduced = next;
  listeners.forEach(listener => listener());
}
function subscribe(listener: () => void) {
  listeners.add(listener);
  if (!started) {
    started = true;
    AccessibilityInfo.addEventListener("reduceMotionChanged", set);
    void AccessibilityInfo.isReduceMotionEnabled().then(set, () => {});
  }
  return () => { listeners.delete(listener); };
}

/** The phone's Reduce Motion setting. Reanimated follows it by itself, so this is for everything else that moves. */
export const useReduceMotion = () => useSyncExternalStore(subscribe, () => reduced);
