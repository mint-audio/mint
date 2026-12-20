/** "ready": the server has this song with the singer on channels of their own. "none": Sing lowers the voice itself. */
export type SingCopy = "none" | "available" | "working" | "ready" | "failed";

export const singCopy = (id: string) => `/api/player/sing/${encodeURIComponent(id)}`;
export const singFile = (id: string) => `${singCopy(id)}/file`;

/** How often to look while a copy is being made. */
export const SING_LOOK_MS = 2000;
/** A song waits for its copy at most this long. */
export const SING_WAIT_MS = 180_000;
const FINAL_MS = 60_000;

/** Asks for copies of songs, and doesn't ask again while the answer can't have changed. */
export function singCopies(ask: (id: string) => Promise<{ state: SingCopy }>, now = Date.now) {
  const known = new Map<string, { state: SingCopy; at: number }>();
  return {
    async want(id: string): Promise<SingCopy> {
      const last = known.get(id);
      if (last && (last.state === "ready" || now() - last.at < (last.state === "none" || last.state === "failed" ? FINAL_MS : SING_LOOK_MS / 2))) return last.state;
      // An older server, or no connection: Basic.
      const { state } = await ask(id).catch(() => ({ state: "none" as const }));
      known.set(id, { state, at: now() });
      return state;
    },
    /** The copy didn't play. */
    forget: (id: string) => { known.set(id, { state: "failed", at: now() }); },
  };
}
