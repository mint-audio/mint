/** A short outage (a restart, a lost connection) is waited out this long before anyone is told. */
export const OUTAGE_GRACE = 2 * 60_000;

/** The server couldn't answer, as opposed to answering no. */
export const unanswered = (status: number) => status >= 500 || status === 408 || status === 429;

export function createOutage(now: () => number = Date.now) {
  let since: number | null = null, told = false;
  return {
    over() { since = null; told = false; },
    /** True once per outage, when it has lasted too long to keep quiet about. */
    lasted() {
      since ??= now();
      if (told || now() - since < OUTAGE_GRACE) return false;
      return told = true;
    },
  };
}
