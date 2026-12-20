// Shared web modules use AbortSignal.timeout and AbortSignal.any, which Hermes may lack.
type Signals = typeof AbortSignal & { timeout?: (ms: number) => AbortSignal; any?: (signals: AbortSignal[]) => AbortSignal };
const signals = AbortSignal as Signals;
if (!signals.timeout) {
  signals.timeout = (ms: number) => {
    const controller = new AbortController();
    setTimeout(() => controller.abort(new Error("The operation timed out.")), ms);
    return controller.signal;
  };
}
if (!signals.any) {
  signals.any = (list: AbortSignal[]) => {
    const controller = new AbortController();
    for (const signal of list) {
      if (signal.aborted) { controller.abort(signal.reason); break; }
      signal.addEventListener("abort", () => controller.abort(signal.reason), { once: true });
    }
    return controller.signal;
  };
}
if (!("throwIfAborted" in AbortSignal.prototype)) {
  Object.defineProperty(AbortSignal.prototype, "throwIfAborted", {
    value(this: AbortSignal) { if (this.aborted) throw this.reason ?? new Error("Aborted"); },
  });
}
export {};
