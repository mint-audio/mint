/** An address that may be opened in the browser. */
export function isWeb(url) {
  try { return ["https:", "http:"].includes(new URL(url).protocol); } catch { return false; }
}

/** Pages of plugins: the only ones of the server that open inside the app. */
export function isStudio(address) {
  try { const url = new URL(address); return isWeb(address) && /^\/(api\/app-auth\/studio|app\/mix(\/.*)?|app\/plugin(\/[\w~-][\w.~-]*){2,3})$/.test(url.pathname); } catch { return false; }
}

const PRIVATE = /^\/api\/(player\/(audio|video|sing)|artwork)\//;

/**
 * Makes the page's requests look like a phone's: no origin of its own, no cookies. Sounds and pictures that the page
 * puts in an <audio> or <img> can't carry the sign-in, so they get the one this page last used with that server.
 */
export function bearers() {
  const tokens = new Map();
  return {
    /** For the studio, which opens with the sign-in of this server and no other. */
    signIn: address => { const token = tokens.get(new URL(address).origin); return token ? { Authorization: token } : {}; },
    dress(address, given) {
      const url = new URL(address), server = `${url.protocol.replace("ws", "http")}//${url.host}`;
      const headers = {};
      for (const [name, value] of Object.entries(given)) if (!/^(origin|referer|cookie|sec-fetch-.*)$/i.test(name)) headers[name] = value;
      if (!/^\/(api|ws)(\/|$)/.test(url.pathname)) return headers;
      const key = Object.keys(headers).find(name => name.toLowerCase() === "authorization");
      if (key) { if (/^Bearer ma_/.test(headers[key])) tokens.set(server, headers[key]); }
      else if (PRIVATE.test(url.pathname) && tokens.has(server)) headers.Authorization = tokens.get(server);
      // Signing in and live events have to name the server they are for.
      headers.Origin = server;
      return headers;
    },
  };
}
