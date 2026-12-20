const key = "mint:device-name";
/** The longest name the server keeps. */
const MAX = 80;

/** A short, human label for this browser ("Chrome on Windows"). */
export function deviceLabel(agent = typeof navigator === "undefined" ? "" : navigator.userAgent) {
  const os = /iPad/.test(agent) ? "iPad" : /iPhone/.test(agent) ? "iPhone" : /Android/.test(agent) ? "Android" : /Windows/.test(agent) ? "Windows"
    : /Mac OS X/.test(agent) ? "Mac" : /CrOS/.test(agent) ? "Chromebook" : /Linux/.test(agent) ? "Linux" : "";
  const browser = /Edg(?:A|iOS)?\//.test(agent) ? "Edge" : /OPR\//.test(agent) ? "Opera" : /SamsungBrowser\//.test(agent) ? "Samsung Internet"
    : /(?:Firefox|FxiOS)\//.test(agent) ? "Firefox" : /(?:Chrome|CriOS)\//.test(agent) ? "Chrome" : /Safari\//.test(agent) ? "Safari" : "Browser";
  return os ? `${browser} on ${os}` : browser;
}

/** The name someone gave this browser, or its label. The server forgets a browser when it closes, so the browser remembers. */
export function deviceName() {
  try { return localStorage.getItem(key)?.slice(0, MAX) || deviceLabel(); }
  catch { return deviceLabel(); }
}

export function saveDeviceName(name: string) {
  try {
    if (name === deviceLabel()) localStorage.removeItem(key);
    else localStorage.setItem(key, name);
  } catch { /* Without storage the name lasts until this tab closes. */ }
}
