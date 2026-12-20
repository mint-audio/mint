import { lazy, type ComponentType, type LazyExoticComponent } from "react";

/** A page that only loads when somebody opens it. After an update of the server its file is gone, so the page is loaded anew, once. */
export function later<Name extends string, Props>(load: () => Promise<{ [name in Name]: ComponentType<Props> }>, name: Name): LazyExoticComponent<ComponentType<Props>> {
  return lazy(() => load().then((file) => ({ default: file[name] }), (error: unknown) => {
    const at = Number(sessionStorage.getItem("mint:reloaded") ?? 0);
    if (Date.now() - at < 60_000) throw error;
    sessionStorage.setItem("mint:reloaded", String(Date.now()));
    window.location.reload();
    return new Promise<never>(() => undefined);
  }));
}
