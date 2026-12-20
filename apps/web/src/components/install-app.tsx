import { useEffect, useState } from "react";
import { Download, Monitor } from "lucide-react";
import { ANDROID_APP, PHONE_APP, WINDOWS_APP, phoneApp, type PhoneApp } from "@mint/client/phone-app";
import { JamQr } from "@/browser/jam-qr";

export function InstallApp() {
  const [offer, setOffer] = useState<PhoneApp | "loading" | "failed">("loading");
  const [attempt, retry] = useState(0);
  useEffect(() => {
    const controller = new AbortController();
    fetch(PHONE_APP, { cache: "no-store", signal: controller.signal })
      .then(async (response) => {
        if (!response.ok) throw new Error(`Request failed (${response.status})`);
        setOffer(phoneApp.parse(await response.json()));
      })
      .catch(() => { if (!controller.signal.aborted) setOffer("failed"); });
    return () => controller.abort();
  }, [attempt]);
  if (offer === "loading") return <p role="status" className="text-sm text-muted">Loading…</p>;
  if (offer === "failed") return <p role="alert" className="text-sm text-muted">Couldn’t check for the app.{" "}
    <button type="button" className="font-semibold text-fg underline" onClick={() => { setOffer("loading"); retry(attempt + 1); }}>Try again</button></p>;
  return <div className="space-y-5">
    {offer.windows && <WindowsOffer app={offer.windows} origin={window.location.origin} />}
    <InstallOffer app={offer.android} origin={window.location.origin} />
  </div>;
}

export function WindowsOffer({ app, origin }: { app: NonNullable<PhoneApp["windows"]>; origin: string }) {
  return <div className="space-y-3 text-sm">
    <a href={WINDOWS_APP} download className="inline-flex min-h-11 items-center gap-2 rounded-full bg-mint px-4 py-2 font-semibold text-mint-ink hover:bg-mint-strong">
      <Monitor className="size-4" aria-hidden />Get the Windows app</a>
    <p className="text-xs text-faint">Version {app.version} · {Math.max(1, Math.round(app.bytes / 1e6))} MB</p>
    <p className="text-muted">Open the download, then sign in with this address: <strong className="select-all break-all text-fg">{origin}</strong></p>
    <p className="text-xs text-faint">Windows may say it doesn’t know this app. Choose More info, then Run anyway.</p>
  </div>;
}

export function InstallOffer({ app, origin }: { app: PhoneApp["android"]; origin: string }) {
  if (!app) return <p className="text-sm text-muted">Open Mint in your phone’s browser, then choose <strong className="text-fg">Add to Home screen</strong> in its menu.</p>;
  return <div className="flex items-center gap-5 text-sm">
    <JamQr text={origin + ANDROID_APP} label="QR code that downloads the Android app" className="size-32 shrink-0 rounded-lg max-sm:hidden" />
    <div className="min-w-0 space-y-3">
      <a href={ANDROID_APP} download className="inline-flex min-h-11 items-center gap-2 rounded-full bg-mint px-4 py-2 font-semibold text-mint-ink hover:bg-mint-strong">
        <Download className="size-4" aria-hidden />Get the Android app</a>
      <p className="text-xs text-faint">Version {app.version} · {Math.max(1, Math.round(app.bytes / 1e6))} MB</p>
      <p className="text-muted">{origin.startsWith("https:")
        ? <>Open the download to install it, then sign in with this address: <strong className="select-all break-all text-fg">{origin}</strong></>
        : "Open the download to install it, then sign in with your Mint’s https:// address. The app needs one."}</p>
      <p className="text-xs text-faint">On iPhone, open Mint in Safari and choose Add to Home Screen.</p>
    </div>
  </div>;
}
