import type { WorkerView } from "./workers-admin-api";

export function formatBytes(bytes: number) {
  if (!(bytes > 0)) return "0 B";
  const units = ["B", "KB", "MB", "GB", "TB"];
  const i = Math.min(units.length - 1, Math.floor(Math.log(bytes) / Math.log(1024)));
  const value = bytes / 1024 ** i;
  return `${value >= 100 || i === 0 ? Math.round(value) : value.toFixed(1)} ${units[i]}`;
}

export function relativeTime(iso: string | null, now: number) {
  if (!iso) return "never";
  const secs = Math.max(0, Math.round((now - Date.parse(iso)) / 1000));
  if (Number.isNaN(secs)) return "never";
  if (secs < 10) return "just now";
  if (secs < 60) return `${secs}s ago`;
  if (secs < 3600) return `${Math.floor(secs / 60)}m ago`;
  if (secs < 86400) return `${Math.floor(secs / 3600)}h ago`;
  return `${Math.floor(secs / 86400)}d ago`;
}

const parts = (v: string) => v.replace(/^v/i, "").split(/[.+-]/).map((p) => Number.parseInt(p, 10) || 0);
export function isNewerVersion(latest: string | null, current: string | null) {
  if (!latest || !current) return false;
  const a = parts(latest), b = parts(current);
  for (let i = 0; i < Math.max(a.length, b.length); i++) {
    if ((a[i] ?? 0) !== (b[i] ?? 0)) return (a[i] ?? 0) > (b[i] ?? 0);
  }
  return false;
}

export function phaseLabel(phase: string, kind: "acquisition" | "analysis") {
  switch (phase) {
    case "downloading": return "Downloading";
    case "uploading": return "Uploading";
    case "analyzing": return "Analyzing";
    default: return kind === "analysis" ? "Analyzing" : "Working";
  }
}

// null = indeterminate; accepts 0..1 fractions or 0..100 percentages
export function progressPercent(progress: number | null) {
  if (progress == null || !Number.isFinite(progress)) return null;
  return Math.max(0, Math.min(100, Math.round(progress <= 1 ? progress * 100 : progress)));
}

export function defaultWorkerName(existing: readonly string[]) {
  const taken = new Set(existing.map((name) => name.trim().toLowerCase()));
  let n = existing.length + 1;
  while (taken.has(`volunteer ${n}`)) n++;
  return `Volunteer ${n}`;
}

export type Platform = "windows" | "mac" | "linux";
export function detectPlatform(userAgent: string): Platform {
  if (/windows/i.test(userAgent)) return "windows";
  if (/mac os|macintosh/i.test(userAgent) && !/iphone|ipad/i.test(userAgent)) return "mac";
  return "linux";
}

export function osLabel(worker: Pick<WorkerView, "os" | "arch">) {
  const os = worker.os?.toLowerCase();
  const name = os === "macos" || os === "darwin" ? "macOS" : os === "windows" ? "Windows" : os === "linux" ? "Linux" : worker.os;
  return [name, worker.arch].filter(Boolean).join(" · ") || "Not reported yet";
}

export type WorkerStatus = "online" | "offline" | "disabled" | "waiting";
export function workerStatus(worker: Pick<WorkerView, "status" | "online" | "lastSeenAt">): WorkerStatus {
  if (worker.status === "disabled") return "disabled";
  if (worker.online) return "online";
  return worker.lastSeenAt ? "offline" : "waiting";
}

// Analysis needs mint-dsp tooling that is not shipped for Windows
export function capabilityState(worker: WorkerView, kind: "acquisition" | "analysis"): "active" | "paused" | "unsupported" | "unknown" {
  if (!worker.capabilities) return "unknown";
  if (!worker.capabilities[kind]) return "unsupported";
  return worker.kinds[kind] ? "active" : "paused";
}
