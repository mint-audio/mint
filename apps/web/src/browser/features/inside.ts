export type AppWindow = Window & { ReactNativeWebView?: { postMessage(text: string): void } };
const host = () => (typeof window === "undefined" ? undefined : (window as AppWindow).ReactNativeWebView);
/** True inside the phone app, which shows this page as its own. */
export const inApp = () => !!host();
export const tellApp = (message: object) => host()?.postMessage(JSON.stringify(message));
