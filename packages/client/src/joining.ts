/** Joining a Mint server, the same way from the browser and the phone. */

/** The page an invite opens. The secret follows `#` so it stays out of server logs. */
export const inviteLink = (server: string, invite: string) => `${server}/request-access#invite=${invite}`;

/** Opens the same invite in the phone app, with the server filled in. */
export const appInviteLink = (server: string, invite: string) => `mint://join?server=${encodeURIComponent(server)}&invite=${invite}`;

/** Reads either link, also from the middle of a pasted message. */
export function readInvite(text: string): { server: string; invite: string } | null {
  const app = /mint:\/\/join\/?\?server=([^&\s]+)&invite=([\w-]{43})(?![\w-])/.exec(text);
  const web = /(https?:\/\/[^/\s?#]+)\/request-access\/?#invite=([\w-]{43})(?![\w-])/.exec(text);
  try {
    if (app) return { server: decodeURIComponent(app[1]!), invite: app[2]! };
  } catch { return null; }
  return web ? { server: web[1]!, invite: web[2]! } : null;
}

/** Signing in is limited to eight tries in 15 minutes; waiting leaves some for the person themselves. */
export const APPROVAL_CHECK_MS = 3 * 60_000;

/**
 * Keeps trying to sign in someone who asked to join, until an admin lets them in. `refused` hears why it is not working
 * yet; `final` means trying again is pointless, because the email belongs to an account with another password.
 */
export function awaitApproval<T>(signIn: () => Promise<T>, approved: (session: T) => void, refused: (message: string, final: boolean) => void) {
  let last = Date.now(), busy = false, stopped = false;
  function stop() { stopped = true; clearInterval(timer); }
  async function attempt(asked: boolean) {
    if (busy || stopped) return;
    busy = true; last = Date.now();
    try {
      const session = await signIn();
      if (!stopped) { stop(); approved(session); }
    } catch (error) {
      if (stopped) return;
      const status = (error as { status?: number }).status, final = status === 400 || status === 401;
      if (final) stop();
      // A busy or unreachable server mends itself, so it is only worth a word to someone who pressed the button.
      if (final || asked || status === 403) refused(error instanceof Error ? error.message : "Could not connect to Mint.", final);
    } finally { busy = false; }
  }
  // Reading the clock, not counting on one long timer, catches up at once after a hidden tab or a sleeping phone.
  const timer = setInterval(() => { if (Date.now() - last >= APPROVAL_CHECK_MS) void attempt(false); }, 5000);
  return { check: () => attempt(true), stop };
}
