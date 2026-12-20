const message = "Someone asked to join Mint";

/** Android's Chrome has the permission but refuses alerts from a page, so there is nothing to offer there. */
export const alertsAvailable = () => typeof Notification !== "undefined" && window.isSecureContext && !/Android/.test(navigator.userAgent);

/** Tells an admin about a new request: a system alert when Mint is in the background and allowed to, else a message in the page. */
export function alertJoinRequest(showToast: (message: string, tone: "neutral", action: { label: string; onAction: () => void }) => void, open: () => void) {
  if (document.visibilityState === "hidden" && alertsAvailable() && Notification.permission === "granted") {
    try {
      // The shared tag keeps several open tabs from alerting more than once.
      const alert = new Notification(message, { tag: "mint-join-request" });
      alert.onclick = () => { window.focus(); alert.close(); open(); };
      return;
    } catch { /* Fall back to the page. */ }
  }
  showToast(message, "neutral", { label: "Review", onAction: open });
}
