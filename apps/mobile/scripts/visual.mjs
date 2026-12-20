import { execFileSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { setTimeout as wait } from "node:timers/promises";

const [action, label] = process.argv.slice(2);
const sdk = process.env.ANDROID_HOME || join(process.env.HOME ?? process.env.USERPROFILE, "Android", "Sdk");
const binary = process.env.MINT_ADB || join(sdk, "platform-tools", process.platform === "win32" ? "adb.exe" : "adb");
const serial = process.env.MINT_EMULATOR || "emulator-5554";
if (!/^emulator-\d+$/.test(serial)) throw new Error("Choose an Android emulator, not a physical phone.");
function adb(...args) {
  return execFileSync(binary, ["-s", serial, ...args], {
    timeout: 90000, maxBuffer: 12 * 1024 * 1024,
  });
}
if (adb("emu", "avd", "name").toString().split("\n")[0].trim() !== "Mint") {
  throw new Error("Only the dedicated Mint AVD can be used.");
}
function foreground() {
  const focus = adb("shell", "dumpsys", "window").toString().split("\n").find(line => line.includes("mCurrentFocus="));
  if (!/ (host\.exp\.exponent|audio\.mint\.mobile)\//.test(focus ?? "")) {
    throw new Error("Open Mint or Expo Go in the dedicated Mint emulator first.");
  }
}
function controls() {
  foreground();
  return adb("exec-out", "uiautomator", "dump", "/dev/tty").toString().match(/<node [^>]+>/g) ?? [];
}
function tap(name, edit = false) {
  const node = controls().find(tag => (!edit || tag.includes('class="android.widget.EditText"')) &&
    [...tag.matchAll(/(?:content-desc|text)="([^"]*)"/g)].some(match => match[1].split(", ")[0] === name));
  const bounds = node?.match(/bounds="\[(\d+),(\d+)\]\[(\d+),(\d+)\]"/);
  if (!bounds) throw new Error(`Control not visible: ${name}`);
  const [, left, top, right, bottom] = bounds.map(Number);
  foreground();
  adb("shell", "input", "tap", String(Math.floor((left + right) / 2)), String(Math.floor((top + bottom) / 2)));
}
if (action === "open" || action === "native") {
  for (const port of [8081, 8099, 8098]) adb("reverse", `tcp:${port}`, `tcp:${port}`);
  const target = action === "native" ? ["-n", "audio.mint.mobile/.MainActivity"] :
    ["-a", "android.intent.action.VIEW", "-d", "exp://127.0.0.1:8081", "host.exp.exponent"];
  console.log(adb("shell", "am", "start", "-W", ...target).toString());
} else if (action === "demo") {
  if (label && label !== "rust") throw new Error("Use demo or demo rust.");
  const fields = controls().filter(tag => tag.includes('class="android.widget.EditText"'));
  if (fields.length !== 3 || fields.some(tag => !/ text="(https:\/\/music.example.com)?"/.test(tag))) {
    throw new Error("Start on the empty Mint sign-in screen.");
  }
  const server = label === "rust" ? "http://127.0.0.1:8098" : "http://127.0.0.1:8099";
  for (const [name, value] of [["Mint server", server], ["Email", "demo@example.test"], ["Password", "demo"]]) {
    tap(name, true);
    adb("shell", "input", "text", value);
    if (adb("shell", "dumpsys", "input_method").toString().includes("mInputShown=true")) adb("shell", "input", "keyevent", "BACK");
  }
  tap("Sign in");
} else if (action === "capture") {
  capture(label);
} else if (action === "tour") {
  if (!controls().some(tag => tag.includes('text="Blue Hour"'))) throw new Error("Open the preview Home screen first.");
  capture("home");
  for (const [name, file] of [["Search", "search"], ["Your Library", "library"], ["Home"], ["Blue Hour", "album"], ["Back"]]) {
    tap(name);
    await wait(850);
    if (file) capture(file);
  }
} else if (action === "tap") {
  tap(label);
} else {
  throw new Error("Usage: npm run visual -- open | native | demo [rust] | tour | capture <name> | tap <accessible label>");
}
function capture(name) {
  if (!/^[a-z0-9][a-z0-9_-]{0,60}$/i.test(name ?? "")) throw new Error("Provide a short screenshot name.");
  foreground();
  const image = adb("exec-out", "screencap", "-p");
  foreground();
  if (image.toString("ascii", 1, 4) !== "PNG" || image.subarray(-8, -4).toString("ascii") !== "IEND") {
    throw new Error("Emulator did not produce a complete PNG.");
  }
  const dir = resolve(".expo/visual");
  mkdirSync(dir, { recursive: true, mode: 0o700 });
  const file = resolve(dir, `${name}.png`);
  writeFileSync(file, image, { mode: 0o600 });
  console.log(`${file} · ${image.readUInt32BE(16)} × ${image.readUInt32BE(20)}`);
}
