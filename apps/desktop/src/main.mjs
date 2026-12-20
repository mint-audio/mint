// The Windows app: a window around the Expo app (`apps/mobile`, built for the browser), and everything that
// needs the computer itself: files, the sign-in, media buttons, the tray, Discord and updates.
import { app, BrowserWindow, dialog, ipcMain, Menu, nativeTheme, net, protocol, safeStorage, screen, session, shell } from "electron";
import { readFileSync } from "node:fs";
import { hostname } from "node:os";
import { join } from "node:path";
import { createDiscord } from "./discord.mjs";
import { createFiles } from "./files.mjs";
import { HOST, SCHEME, serve } from "./page.mjs";
import { createRecords } from "./records.mjs";
import { createSettings } from "./settings.mjs";
import { createTray } from "./tray.mjs";
import { createUpdates } from "./updates.mjs";
import { bearers, isStudio, isWeb } from "./requests.mjs";

const root = app.getAppPath();
const own = (() => { try { return JSON.parse(readFileSync(join(root, "build.json"), "utf8")); } catch { return {}; } })();
const HIDDEN = "--hidden";
/** A trial run keeps its files away from a real Mint, and changes nothing in Windows. */
const trial = process.env.MINT_DESKTOP_DATA;
if (trial) app.setPath("userData", trial);
app.setAppUserModelId("audio.mint.desktop");

protocol.registerSchemesAsPrivileged([{ scheme: SCHEME, privileges: { standard: true, secure: true, supportFetchAPI: true, stream: true, codeCache: true } }]);

const mintLink = args => args.find(arg => /^mint:\/\//i.test(arg) && arg.length < 2000);
if (!app.requestSingleInstanceLock()) app.quit();
else void start();

async function start() {
  let window, leaving = false, link = mintLink(process.argv), tray;
  const show = () => { if (!window) return; if (window.isMinimized()) window.restore(); window.show(); window.focus(); };
  const tell = (channel, value) => { if (window && !window.isDestroyed()) window.webContents.send(channel, value); };
  app.on("second-instance", (_event, args) => { const next = mintLink(args); if (next) tell("link", next); show(); });
  app.on("before-quit", () => { leaving = true; });
  await app.whenReady();
  if (app.isPackaged && !trial) app.setAsDefaultProtocolClient("mint");

  const data = app.getPath("userData");
  const settings = createSettings(join(data, "settings.json"));
  const files = createFiles(join(data, "files"), (url, options) => net.fetch(url, { ...options, credentials: "omit", redirect: "error", cache: "no-store", bypassCustomProtocolHandlers: true }));
  const records = createRecords(join(data, "mint.db"));
  const discord = createDiscord();
  const updates = createUpdates({ own, fetch: net.fetch, folder: app.getPath("temp"), quit: () => { leaving = true; app.quit(); } });
  protocol.handle(SCHEME, serve(join(root, "page"), files.root));
  const known = bearers();
  guard(session.defaultSession, known);
  shortcuts();

  const press = command => tell("command", command);
  tray = createTray({ assets: join(root, "assets"), press, show, quit: () => { leaving = true; app.quit(); } });
  applyLogin();

  ipcMain.on("start", event => { event.returnValue = { records: records.all(), settings: settings.all(), name: hostname(), build: own.build, release: own.release, version: app.getVersion(), files: files.address, free: files.free(), link: link ?? null }; link = undefined; });
  ipcMain.on("records", (_event, changes) => records.write(changes));
  ipcMain.on("files-now", (event, name, ...args) => { try { event.returnValue = { value: files.now(name, ...args) }; } catch (error) { event.returnValue = { error: error.message }; } });
  ipcMain.handle("files", (_event, name, ...args) => files.later(name, ...args));
  ipcMain.handle("save-as", async (_event, uri, name) => {
    const picked = await dialog.showSaveDialog(window, { defaultPath: join(app.getPath("downloads"), name) });
    if (picked.canceled || !picked.filePath) return false;
    await files.copyOut(uri, picked.filePath);
    return true;
  });
  ipcMain.handle("secret", (_event, name, value) => {
    const kept = settings.secrets();
    if (value === undefined) {
      try { return kept[name] ? safeStorage.decryptString(Buffer.from(kept[name], "base64")) : null; }
      // Another Windows account, or a copied folder: sign in again.
      catch { return null; }
    }
    if (value === null) delete kept[name];
    else if (!safeStorage.isEncryptionAvailable()) throw new Error("Windows can’t keep your sign-in safe right now.");
    else kept[name] = safeStorage.encryptString(value).toString("base64");
    settings.keepSecrets(kept);
    return null;
  });
  ipcMain.on("player", (_event, now) => { tray.player(window, now); discord.show(settings.all().discord ? now : null); });
  ipcMain.on("settings", (_event, next) => { settings.change(next); applyLogin(); });
  ipcMain.on("window", (_event, what) => {
    if (what.colors) { window.setTitleBarOverlay({ color: "#00000000", symbolColor: what.colors.text, height: 44 }); window.setBackgroundColor(what.colors.bg); nativeTheme.themeSource = what.colors.light ? "light" : "dark"; }
    if (what.small !== undefined) small(what.small);
  });
  ipcMain.handle("update", (_event, server) => updates.install(server));

  /** The whole app in a corner above other windows: at this width it shows its phone layout. */
  function small(on) {
    if (on) {
      if (!window.isAlwaysOnTop()) settings.change({ bounds: window.getNormalBounds(), maximized: window.isMaximized() });
      window.unmaximize();
      window.setMinimumSize(340, 480);
      window.setSize(380, 680);
      window.setAlwaysOnTop(true, "floating");
    } else {
      const { bounds, maximized } = settings.all();
      window.setAlwaysOnTop(false);
      window.setMinimumSize(380, 560);
      window.setBounds(bounds ?? { width: 1280, height: 820 });
      if (maximized) window.maximize();
    }
    tell("small", on);
  }

  function applyLogin() {
    if (app.isPackaged && !trial && process.platform === "win32") app.setLoginItemSettings({ openAtLogin: settings.all().startup, args: [HIDDEN] });
  }

  const { bounds, maximized } = settings.all();
  window = new BrowserWindow({
    width: 1280, height: 820, ...onScreen(bounds), minWidth: 380, minHeight: 560, show: false, backgroundColor: "#111314", title: "Mint", icon: join(root, "assets/icon.ico"),
    titleBarStyle: "hidden", titleBarOverlay: { color: "#00000000", symbolColor: "#f4f6f1", height: 44 },
    webPreferences: {
      preload: join(root, "src/preload.cjs"), contextIsolation: true, sandbox: true, nodeIntegration: false, backgroundThrottling: false, spellcheck: false, autoplayPolicy: "no-user-gesture-required",
      // The page is our own and only runs its own scripts (see page.mjs), but talks to the listener's server, which
      // doesn't know this app's address. Asking it for permission before every request would double the wait.
      webSecurity: false,
      // Only for pages that plugins draw themselves; see `studio`.
      webviewTag: true,
    },
  });
  studio(window, known);
  window.on("close", event => {
    if (!window.isAlwaysOnTop()) settings.change({ bounds: window.getNormalBounds(), maximized: window.isMaximized() });
    if (!leaving && settings.all().tray) { event.preventDefault(); window.hide(); }
  });
  window.on("closed", () => app.quit());
  window.webContents.on("will-navigate", event => event.preventDefault());
  window.webContents.setWindowOpenHandler(({ url }) => { if (isWeb(url)) void shell.openExternal(url); return { action: "deny" }; });
  window.webContents.on("render-process-gone", (_event, { reason }) => { if (reason !== "clean-exit" && !leaving) window.reload(); });
  if (!process.argv.includes(HIDDEN)) window.once("ready-to-show", () => window.show());
  if (maximized) { window.maximize(); if (process.argv.includes(HIDDEN)) window.hide(); }
  await window.loadURL(`${SCHEME}://${HOST}/`);
}

/** What the page may ask of the browser it runs in, and how its requests look to the server. */
function guard(session, known) {
  const allowed = new Set(["fullscreen", "clipboard-sanitized-write", "speaker-selection"]);
  session.setPermissionRequestHandler((_page, permission, answer) => answer(allowed.has(permission)));
  session.setPermissionCheckHandler((_page, permission) => allowed.has(permission));
  session.webRequest.onBeforeSendHeaders({ urls: ["https://*/*", "wss://*/*", "http://localhost/*", "http://127.0.0.1/*", "ws://localhost/*", "ws://127.0.0.1/*"] },
    (details, done) => done({ requestHeaders: known.dress(details.url, details.requestHeaders) }));
  // Lets the page's equalizer hear the songs it plays. And keeps songs out of the browser's cache: there, a song that
  // is being kept ahead and the same song about to play would wait for each other, up to 20 seconds.
  session.webRequest.onHeadersReceived({ urls: ["https://*/api/player/*", "http://localhost/api/player/*", "http://127.0.0.1/api/player/*"] },
    (details, done) => done({ responseHeaders: { ...Object.fromEntries(Object.entries(details.responseHeaders ?? {}).filter(([name]) => !/^(access-control-allow-origin|cache-control)$/i.test(name))), "Cache-Control": ["no-store"], "Access-Control-Allow-Origin": [`${SCHEME}://${HOST}`] } }));
}

/** Pages of plugins are a page of the listener's server. It gets a browser of its own that goes nowhere else. */
function studio(window, known) {
  const own = session.fromPartition("mix"), allowed = new Set(["fullscreen", "clipboard-sanitized-write"]);
  own.setPermissionRequestHandler((_page, permission, answer) => answer(allowed.has(permission)));
  own.setPermissionCheckHandler((_page, permission) => allowed.has(permission));
  own.webRequest.onBeforeSendHeaders({ urls: ["https://*/api/app-auth/studio*", "http://localhost/api/app-auth/studio*", "http://127.0.0.1/api/app-auth/studio*"] },
    (details, done) => done({ requestHeaders: { ...details.requestHeaders, ...known.signIn(details.url) } }));
  window.webContents.on("will-attach-webview", (event, preferences, { src, partition }) => {
    if (!isStudio(src) || partition !== "mix") return event.preventDefault();
    Object.assign(preferences, { preload: join(root, "src/studio.cjs"), nodeIntegration: false, contextIsolation: true, sandbox: true, webSecurity: true, webviewTag: false, backgroundThrottling: false, autoplayPolicy: "no-user-gesture-required" });
  });
  window.webContents.on("did-attach-webview", (_event, page) => {
    page.on("will-navigate", event => { if (!isStudio(event.url)) event.preventDefault(); });
    page.setWindowOpenHandler(({ url }) => { if (isWeb(url)) void shell.openExternal(url); return { action: "deny" }; });
  });
}

/** Copy, paste, zoom and full screen. The menu itself is never shown. */
function shortcuts() {
  Menu.setApplicationMenu(Menu.buildFromTemplate([
    { role: "editMenu" },
    { label: "View", submenu: [{ role: "zoomIn" }, { role: "zoomIn", accelerator: "CommandOrControl+=" }, { role: "zoomOut" }, { role: "resetZoom" }, { role: "togglefullscreen" },
      ...app.isPackaged ? [] : [{ role: "toggleDevTools" }, { role: "reload" }]] },
  ]));
}

/** The last place of the window, unless that screen is gone. */
function onScreen(bounds) {
  if (!bounds) return {};
  return { width: Math.max(380, bounds.width), height: Math.max(560, bounds.height), ...visible(bounds) && { x: bounds.x, y: bounds.y } };
}

const visible = ({ x, y, width }) => screen.getAllDisplays().some(({ workArea: at }) => x + width > at.x + 80 && x < at.x + at.width - 80 && y >= at.y - 10 && y < at.y + at.height - 60);
