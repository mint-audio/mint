// A page inside the page, for the mix studio: Electron's <webview>, with a browser session of its own. The program
// around it (apps/desktop/src/main.mjs) lets only the studio in and adds the sign-in.
import { createElement, forwardRef, useEffect, useImperativeHandle, useRef } from "react";

type Engine = HTMLElement & { executeJavaScript(script: string): Promise<unknown> };
type Props = {
  source: { uri: string }; onMessage?(event: { nativeEvent: { data: string } }): void; onError?(): void; onRenderProcessGone?(): void;
  onHttpError?(event: { nativeEvent: { url: string; statusCode: number } }): void;
};

export const WebView = forwardRef<{ injectJavaScript(script: string): void }, Props>(function WebView(props, ref) {
  const view = useRef<Engine>(null), latest = useRef(props);
  latest.current = props;
  useImperativeHandle(ref, () => ({ injectJavaScript: script => { void view.current?.executeJavaScript(script).catch(() => {}); } }), []);
  useEffect(() => {
    const page = view.current!, told = {
      "ipc-message": (event: Event & { channel?: string; args?: unknown[] }) => { if (event.channel === "told") latest.current.onMessage?.({ nativeEvent: { data: String(event.args?.[0]) } }); },
      "did-fail-load": (event: Event & { isMainFrame?: boolean; errorCode?: number }) => { if (event.isMainFrame && event.errorCode !== -3) latest.current.onError?.(); },
      "did-navigate": (event: Event & { url?: string; httpResponseCode?: number }) => { if ((event.httpResponseCode ?? 200) >= 400) latest.current.onHttpError?.({ nativeEvent: { url: event.url!, statusCode: event.httpResponseCode! } }); },
      "render-process-gone": () => latest.current.onRenderProcessGone?.(),
    };
    for (const [name, listen] of Object.entries(told)) page.addEventListener(name, listen as EventListener);
    return () => { for (const [name, listen] of Object.entries(told)) page.removeEventListener(name, listen as EventListener); };
  }, []);
  return createElement("webview", { ref: view, src: props.source.uri, partition: "mix", style: { flex: 1, width: "100%", height: "100%" } });
});
