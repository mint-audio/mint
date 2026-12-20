import { useSyncExternalStore } from "react";
import type { PlayerCommand, PlayerState } from "./player-protocol";

/**
 * A thin seam between the player UI and the Jam host (which lives in the browser shell). While a Jam is active the host
 * claims transport commands so they go to the shared session instead of the local engine; the host's own commands
 * bypass the claim.
 */
export type JamBadge = { active: boolean; name: string; members: number; canControl: boolean; canAdd: boolean;
  /** The emoji to offer; none while nobody else is there. */
  reactions: readonly string[] };
export type JamHandlers = {
  /** Return true when the Jam took the command. */
  intercept: (command: PlayerCommand) => boolean;
  /** Whether the listener may move or remove this queued song. Pass the state being drawn, or the latest known one is used. */
  mayEdit: (queueId: string, state?: Omit<PlayerState, "time">) => boolean;
  open: () => void;
  start: () => void;
  react: (emoji: string) => void;
  /** Songs of an earlier play that have only now been found join the queue without a message each. */
  addFound: (trackIds: string[]) => void;
};

const idle: JamBadge = { active: false, name: "", members: 0, canControl: true, canAdd: true, reactions: [] };
let badge = idle;
let handlers: JamHandlers | null = null;
let bypassing = 0;
const listeners = new Set<() => void>();
const watchers = new Set<(emoji: string) => void>();

export const jamBridge = {
  /** Null outside a Jam. */
  setBadge(jam: JamBadge | null) {
    const next = jam ?? idle;
    if (next.reactions.join() === badge.reactions.join() && next.active === badge.active && next.name === badge.name && next.members === badge.members && next.canControl === badge.canControl && next.canAdd === badge.canAdd) return;
    badge = next;
    listeners.forEach((listener) => listener());
  },
  register(next: JamHandlers | null) { handlers = next; },
  /** Called by the player for every command; false means run it locally. */
  intercept(command: PlayerCommand) { return !bypassing && badge.active && !!handlers && handlers.intercept(command); },
  mayEdit(queueId: string, state?: Omit<PlayerState, "time">) { return !badge.active || !handlers || handlers.mayEdit(queueId, state); },
  /** Runs `run` (which must issue its command synchronously) without the Jam claiming it. */
  bypass<T>(run: () => T): T {
    bypassing++;
    try { return run(); } finally { bypassing--; }
  },
  active: () => badge.active,
  open() { handlers?.open(); },
  start() { handlers?.start(); },
  react(emoji: string) { handlers?.react(emoji); },
  /** Someone reacted, here or elsewhere. */
  showReaction(emoji: string) { watchers.forEach((show) => show(emoji)); },
  onReaction(show: (emoji: string) => void) { watchers.add(show); return () => { watchers.delete(show); }; },
  addFound(trackIds: string[]) { handlers?.addFound(trackIds); },
};

export function useJamBadge() {
  return useSyncExternalStore((listener) => { listeners.add(listener); return () => { listeners.delete(listener); }; }, () => badge, () => idle);
}
