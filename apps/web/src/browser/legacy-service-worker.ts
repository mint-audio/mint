export async function updateLegacyOfflineWorker(
  container: Pick<ServiceWorkerContainer, "getRegistrations">,
  origin: string,
) {
  const registrations = await container.getRegistrations();
  for (const registration of registrations) {
    const scope = new URL(registration.scope);
    if (scope.origin !== origin || scope.pathname !== "/") continue;
    const workers = [registration.active, registration.waiting, registration.installing];
    if (workers.some((worker) => {
      if (!worker) return false;
      const script = new URL(worker.scriptURL);
      return script.origin === origin && script.pathname === "/sw.js";
    })) await registration.update();
  }
}

/** Clears what the old browser downloads left behind: their saved songs and their service worker. */
export async function retireLegacyOffline() {
  for (const key of Object.keys(localStorage)) if (key.startsWith("mint:offline:")) localStorage.removeItem(key);
  if ("serviceWorker" in navigator && window.isSecureContext) {
    await updateLegacyOfflineWorker(navigator.serviceWorker, window.location.origin);
  }
  if ("indexedDB" in window) indexedDB.deleteDatabase("mint-offline-v1");
}
