// Errors and screen counts for the Health page, sent to the listener's own server. Unsent events
// are written to disk at once, so a crash is reported on the next start. Crashes JavaScript never sees
// (native code, the UI thread, freezes) are noted by plugins/crash/MintCrash.kt and read here.
import { desktop } from "../desktop/bridge";
import React, { Component, type ReactNode } from "react";
import { AppState, Platform, Pressable, StyleSheet, Text, View } from "react-native";
import { createTelemetry, type TelemetryEvent } from "@mint/client/telemetry";
import { File, Paths } from "expo-file-system";
import type { Client } from "../types";
import { database } from "./client";
import app from "../../app.json";

/** Small notes that outlive the app. */
function note<T>(name: string) {
  return {
    read(): T | undefined {
      try {
        const row = database.getFirstSync<{ value: string }>("SELECT value FROM records WHERE scope='health' AND name=?", name);
        return row ? JSON.parse(row.value) as T : undefined;
      } catch { return undefined; }
    },
    write(value: T) {
      try { database.runSync("INSERT OR REPLACE INTO records VALUES('health',?,?)", name, JSON.stringify(value)); } catch { /* Reporting must never break the app. */ }
    },
  };
}
const unsent = note<TelemetryEvent[]>("events");
/** What the running app was doing, for a crash that leaves no time to ask. */
const run = note<{ release: string; trail: string[]; fatal?: string }>("run");
const release = process.env.EXPO_PUBLIC_MINT_RELEASE ?? "development";
let client: Client | undefined;

const reporter = createTelemetry({
  app: "mobile", release, platform: desktop ? `Mint ${desktop.version} on Windows` : `Mint ${app.version} on ${Platform.OS} ${String(Platform.Version ?? "")}`.trim(),
  load: unsent.read,
  save: unsent.write,
  async send(body) {
    if (!client) return false;
    await client.request("/api/telemetry", "POST", body);
    return true;
  },
});

/** Reports crashes from earlier runs, once. */
function reportCrashes() {
  if (Platform.OS !== "android") return;
  try {
    const file = new File(Paths.document, "mint-crashes.json");
    if (!file.exists) return;
    const crashes = JSON.parse(file.textSync()) as { title: string; stack: string }[];
    file.delete();
    const last = run.read();
    for (const { title, stack } of crashes) {
      // A JavaScript error that closed the app was already reported, with a better stack.
      if (last?.fatal && `${title}\n${stack}`.includes(last.fatal)) continue;
      const from = last && last.release !== release ? `App release: ${last.release}\n` : "";
      reporter.error(title, { kind: "crash", where: last?.trail.findLast(step => step.startsWith("screen:")) ?? "start", details: from + stack, before: last?.trail ?? [] });
    }
  } catch { /* Reporting must never break the app. */ }
}
reportCrashes();

export const health = {
  ...reporter,
  screen(name: string) { reporter.screen(name); run.write({ release, trail: reporter.trail() }); },
  step(text: string) { reporter.step(text); run.write({ release, trail: reporter.trail() }); },
  connect(next: Client) {
    client = next;
    reporter.opened();
    const state = AppState.addEventListener("change", value => { if (value !== "active") void reporter.flush(); });
    return () => { state.remove(); if (client === next) client = undefined; };
  },
};

type Handler = (error: unknown, fatal?: boolean) => void;
const errors = (globalThis as { ErrorUtils?: { getGlobalHandler(): Handler; setGlobalHandler(handler: Handler): void } }).ErrorUtils;
if (errors?.setGlobalHandler) {
  const before = errors.getGlobalHandler?.();
  errors.setGlobalHandler((error, fatal) => {
    reporter.error(error, { kind: fatal ? "crash" : "error" });
    if (fatal) run.write({ release, trail: reporter.trail(), fatal: error instanceof Error ? error.message : String(error) });
    before?.(error, fatal);
  });
}
const hermes = (globalThis as { HermesInternal?: { enablePromiseRejectionTracker?(options: object): void } }).HermesInternal;
if (!__DEV__) hermes?.enablePromiseRejectionTracker?.({ allRejections: true, onUnhandled: (_: number, error: unknown) => reporter.error(error) });

/** Keeps a broken screen from closing the app. */
export class CrashScreen extends Component<{ children: ReactNode }, { failed: boolean }> {
  state = { failed: false };
  static getDerivedStateFromError() { return { failed: true }; }
  componentDidCatch(error: unknown, info: { componentStack?: string | null }) {
    reporter.error(error, { kind: "crash", details: info.componentStack ?? "" });
    void reporter.flush();
  }
  render() {
    if (!this.state.failed) return this.props.children;
    return <View style={styles.page}>
      <Text style={styles.title}>Something went wrong</Text>
      <Text style={styles.text}>Mint hit a problem and will tell your server about it.</Text>
      <Pressable accessibilityRole="button" onPress={() => this.setState({ failed: false })} style={styles.button}><Text style={styles.label}>Try again</Text></Pressable>
    </View>;
  }
}

const styles = StyleSheet.create({
  page: { flex: 1, alignItems: "center", justifyContent: "center", gap: 12, padding: 32, backgroundColor: "#111314" },
  title: { color: "#f4f6f1", fontSize: 24, fontWeight: "800" },
  text: { color: "#aebab0", fontSize: 15, textAlign: "center" },
  button: { marginTop: 12, minHeight: 48, justifyContent: "center", paddingHorizontal: 28, borderRadius: 24, backgroundColor: "#3fe0a0" },
  label: { color: "#06281c", fontSize: 16, fontWeight: "800" },
});
