// Which theme this phone wears. It belongs to the phone, not to an account, so the sign-in page has it too.
import { useSyncExternalStore } from "react";
import * as Font from "expo-font";
import { mintTheme, readTheme, withoutCode, type FontId, type Theme } from "@mint/client/theme";
import { database } from "../../services/client";
import { health } from "../../services/health";
import { applyTheme, onTheme, themeVersion, worn } from "../../ui/theme";
import { fontFamily } from "../../ui/text";
import { wearGame, type GamePictures } from "../../ui/looks";
import type { Client } from "../../types";

const SCOPE = "device";
function read<T>(name: string): T | null {
  try { return JSON.parse(database.getFirstSync<{ value: string }>("SELECT value FROM records WHERE scope=? AND name=?", SCOPE, name)?.value ?? "null") as T; } catch { return null; }
}
function write(name: string, value: unknown) {
  if (value) database.runSync("INSERT OR REPLACE INTO records VALUES(?,?,?)", SCOPE, name, JSON.stringify(value));
  else database.runSync("DELETE FROM records WHERE scope=? AND name=?", SCOPE, name);
}

/** Only the type a theme asks for is loaded. */
const FILES: Record<Exclude<FontId, "usual">, { 400: () => number; 700?: () => number }> = {
  pixel: { 400: () => require("@expo-google-fonts/pixelify-sans/400Regular/PixelifySans_400Regular.ttf"), 700: () => require("@expo-google-fonts/pixelify-sans/700Bold/PixelifySans_700Bold.ttf") },
  // From @fontsource/monocraft (SIL Open Font License 1.1), as a file Android can read.
  block: { 400: () => require("../../../assets/fonts/Monocraft-400.ttf"), 700: () => require("../../../assets/fonts/Monocraft-700.ttf") },
  terminal: { 400: () => require("@expo-google-fonts/vt323/400Regular/VT323_400Regular.ttf") },
  mono: { 400: () => require("@expo-google-fonts/jetbrains-mono/400Regular/JetBrainsMono_400Regular.ttf"), 700: () => require("@expo-google-fonts/jetbrains-mono/700Bold/JetBrainsMono_700Bold.ttf") },
  serif: { 400: () => require("@expo-google-fonts/lora/400Regular/Lora_400Regular.ttf"), 700: () => require("@expo-google-fonts/lora/700Bold/Lora_700Bold.ttf") },
  round: { 400: () => require("@expo-google-fonts/nunito/400Regular/Nunito_400Regular.ttf"), 700: () => require("@expo-google-fonts/nunito/700Bold/Nunito_700Bold.ttf") },
  wide: { 400: () => require("@expo-google-fonts/orbitron/400Regular/Orbitron_400Regular.ttf"), 700: () => require("@expo-google-fonts/orbitron/700Bold/Orbitron_700Bold.ttf") },
  hand: { 400: () => require("@expo-google-fonts/patrick-hand/400Regular/PatrickHand_400Regular.ttf") },
};

/** Text drawn before its font is there keeps the system's, so the font comes first. */
async function show(theme: Theme) {
  const fonts = [...new Set([theme.font, theme.heading])].flatMap(id => id === "usual" ? [] : [
    [fontFamily(id, false), FILES[id][400]()] as const, ...FILES[id][700] ? [[fontFamily(id, true), FILES[id][700]!()] as const] : [],
  ]);
  if (fonts.length) await Font.loadAsync(Object.fromEntries(fonts));
  applyTheme(theme);
}

type Worn = { id: string; theme: Theme };
/** `server` is what this Mint opens with, until somebody picks a theme. */
function kept(): Worn {
  const own = read<Worn>("theme"), theme = readTheme(own?.theme);
  return own && theme ? { id: own.id, theme } : { id: "server", theme: readTheme(read("serverTheme")) ?? mintTheme };
}
export const wornId = () => kept().id;

/** Before anything is drawn. A theme that can't be loaded must never keep the app from opening. */
export const dress = () => show(kept().theme).catch(error => health.error(error, { where: "theme" }));

export async function wear(id: string, theme: Theme) {
  const next = { id, theme: withoutCode(theme) };
  await show(next.theme);
  write("theme", next);
}

/** What the server opens with, asked for once per start. */
export function serverTheme(theme: unknown) {
  const next = readTheme(theme);
  if (JSON.stringify(next) === JSON.stringify(readTheme(read("serverTheme")))) return;
  write("serverTheme", next);
  if (wornId() === "server") void dress();
}

/** The game's pictures for the Blocks theme, asked for once per start and kept on this phone. */
let asked = false;
export async function gamePictures(client: Pick<Client, "request">) {
  if (worn().look !== "blocks" || asked) return;
  asked = true;
  wearGame(read<GamePictures>("gamePictures"));
  try {
    const { pictures } = await client.request<{ pictures: GamePictures | null }>("/api/themes/game/phone");
    write("gamePictures", pictures);
    wearGame(pictures);
  } catch { asked = false; /* Offline, or a server without them: what is kept stays. */ }
}

/** Changes with the theme. Use it as a key where everything below should be drawn again. */
export const useThemeVersion = () => useSyncExternalStore(onTheme, themeVersion, themeVersion);
