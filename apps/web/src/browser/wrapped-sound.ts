/** One audio element that crossfades between the songs behind each Wrapped slide. */

const FADE_MS = 900;

export class WrappedSound {
  private current: { id: string; element: HTMLAudioElement } | null = null;
  private level = 1;
  private paused = false;
  private readonly fades = new WeakMap<HTMLAudioElement, number>();
  onBlocked: (() => void) | null = null;

  /** As loud as the listener has the player, from 0 to 1. */
  setLevel(level: number) {
    this.level = Math.max(0, Math.min(1, level));
    if (!this.current) return;
    window.clearInterval(this.fades.get(this.current.element));
    this.current.element.volume = this.level;
  }

  /** Starts `id` ~35% in, where most songs are at their strongest; a no-op when it's already playing. */
  play(id: string | undefined) {
    if (!id) { this.fadeOut(); return; }
    if (this.current?.id === id) return;
    this.fadeOut();
    const element = new Audio();
    element.preload = "auto";
    element.volume = 0;
    let retried = false;
    const url = (mp3: boolean) => `/api/player/audio/${id}${mp3 ? "?format=mp3" : ""}`;
    element.src = url(false);
    element.addEventListener("error", () => {
      if (retried) return;
      retried = true;
      element.src = url(true);
      if (!this.paused) void element.play().then(() => this.rise(element), () => undefined);
    });
    element.addEventListener("loadedmetadata", () => {
      if (Number.isFinite(element.duration) && element.duration > 60) element.currentTime = Math.min(element.duration * 0.35, element.duration - 45);
    }, { once: true });
    this.current = { id, element };
    if (this.paused) return;
    // Turning the slide or pausing also ends a start; only the browser's own refusal needs a tap.
    element.play().then(() => this.rise(element),
      (failure: unknown) => { if (failure instanceof DOMException && failure.name === "NotAllowedError") this.onBlocked?.(); });
  }

  /** Retry after a user gesture when the browser refused to autoplay. */
  resume() {
    const active = this.current;
    if (active) void active.element.play().then(() => this.rise(active.element), () => undefined);
  }

  pause(paused: boolean) {
    if (paused === this.paused) return;
    this.paused = paused;
    if (paused) this.current?.element.pause();
    else this.resume();
  }

  stop() { this.fadeOut(); }

  /** A song can start after its slide was left; by then it is already fading away. */
  private rise(element: HTMLAudioElement) {
    if (this.current?.element === element) this.ramp(element, this.level);
  }

  private fadeOut() {
    const old = this.current;
    this.current = null;
    if (old) this.ramp(old.element, 0, () => { old.element.pause(); old.element.removeAttribute("src"); old.element.load(); });
  }

  private ramp(element: HTMLAudioElement, target: number, done?: () => void) {
    window.clearInterval(this.fades.get(element));
    const start = element.volume;
    const began = performance.now();
    const timer = window.setInterval(() => {
      const progress = Math.min(1, (performance.now() - began) / FADE_MS);
      element.volume = Math.max(0, Math.min(1, start + (target - start) * progress));
      if (progress >= 1) { window.clearInterval(timer); done?.(); }
    }, 40);
    this.fades.set(element, timer);
  }
}
