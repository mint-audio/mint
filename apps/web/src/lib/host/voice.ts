// How whoever hosts the music is heard in a browser: the plugin's own sound when its server speaks, else its voice page in
// this browser, else the voices of this device. And how it hears a wish.
import { featureCallPath, type FeatureHost } from "@mint/client/features";
import type { HostLine, HostPerson } from "@mint/client/host";
import type { VoiceSound } from "@mint/client/voice-kit";
import { VoiceFrame } from "./voice-frame";

const FEMALE = /female|samantha|zira|susan|karen|moira|tessa|aria|jenny|sonia|libby|natasha|neerja|heera|paulina|helena|katja|amelie|google uk english female|victoria|fiona/i;
const MALE = /\bmale\b|daniel|david|alex|guy|mark|fred|aaron|ryan|george|james|raul|jorge|diego|stefan|conrad|killian|connor|liam|google us english|google deutsch/i;

export const speechAvailable = () => typeof window !== "undefined" && "speechSynthesis" in window && typeof SpeechSynthesisUtterance !== "undefined";

export function pickVoice({ voice: wanted }: Pick<HostPerson, "voice">, voices: readonly SpeechSynthesisVoice[]): SpeechSynthesisVoice | undefined {
  const inLanguage = voices.filter((voice) => voice.lang.toLowerCase().replace("_", "-").startsWith(wanted.language.toLowerCase()));
  if (!inLanguage.length) return undefined;
  const score = (voice: SpeechSynthesisVoice) => {
    const lang = voice.lang.replace("_", "-");
    let value = 0;
    const index = wanted.accents.findIndex((code) => code.toLowerCase() === lang.toLowerCase());
    if (index >= 0) value += 6 - index;
    if (wanted.female ? FEMALE.test(voice.name) : MALE.test(voice.name)) value += 4;
    if (wanted.female ? MALE.test(voice.name) && !FEMALE.test(voice.name) : FEMALE.test(voice.name)) value -= 4;
    if (/neural|natural|premium|enhanced/i.test(voice.name)) value += 3;
    if (voice.localService) value += 1;
    return value;
  };
  return inLanguage.map((voice) => ({ voice, value: score(voice) })).sort((a, b) => b.value - a.value || a.voice.name.localeCompare(b.voice.name))[0]?.voice;
}

function loadVoices(): Promise<SpeechSynthesisVoice[]> {
  const synth = window.speechSynthesis, now = synth.getVoices();
  if (now.length) return Promise.resolve(now);
  return new Promise((resolve) => {
    const done = () => { synth.removeEventListener("voiceschanged", done); resolve(synth.getVoices()); };
    synth.addEventListener("voiceschanged", done);
    setTimeout(done, 1500);
  });
}

// One element, unlocked by a tap, so later playback (after a network fetch) is still allowed on iOS.
let element: HTMLAudioElement | null = null;
const SILENCE = "data:audio/wav;base64,UklGRiQAAABXQVZFZm10IBAAAAABAAEAQB8AAEAfAAABAAgAZGF0YQAAAAA=";
/** iOS only allows speech after a user gesture; call from a tap handler to unlock it. */
export function unlockSpeech() {
  if (typeof window === "undefined") return;
  if (!element) { element = new Audio(); element.setAttribute("playsinline", ""); }
  element.src = SILENCE;
  void element.play().catch(() => undefined);
  if (!speechAvailable()) return;
  const utterance = new SpeechSynthesisUtterance(" ");
  utterance.volume = 0;
  window.speechSynthesis.speak(utterance);
}

/** Plays a sound on an audio context of its own; resolves when finished or cancelled. */
function playSound({ samples, rate }: VoiceSound): { cancel: () => void; done: Promise<void> } {
  const context = new AudioContext(), source = context.createBufferSource(), buffer = context.createBuffer(1, samples.length, rate);
  buffer.copyToChannel(samples, 0);
  source.buffer = buffer; source.connect(context.destination); source.start(context.currentTime + .1);
  void context.resume();
  let finish = () => {};
  const done = new Promise<void>((resolve) => { finish = () => { resolve(); void context.close().catch(() => undefined); }; });
  source.onended = () => finish();
  return { cancel: () => { source.onended = null; try { source.stop(); } catch { /* already stopped */ } finish(); }, done };
}

export type Speech = { cancel: () => void; /** False when nothing here could say it. */ done: Promise<boolean> };

/** Everything that can say a line of one host. */
export class HostVoices {
  private readonly frame: VoiceFrame;
  /** Lines made ahead of time, so speaking them later starts instantly. */
  private readonly sounds = new Map<string, Promise<string>>();
  private readonly clips = new Map<string, Promise<VoiceSound>>();
  constructor(private readonly host: FeatureHost) { this.frame = new VoiceFrame(host); }

  /** Starts the one-time download of the voice for this browser. Nobody has one of its own where a server speaks. */
  warm(people: readonly HostPerson[]) { if (people.some(({ voice }) => voice.own)) void this.frame.load(); }

  private sound(path: string) {
    const known = this.sounds.get(path);
    if (known) return known;
    const made = fetch(featureCallPath(this.host.feature, path), { credentials: "same-origin", cache: "force-cache" }).then(async (response) => {
      if (!response.ok || !response.headers.get("content-type")?.startsWith("audio/")) throw new Error("No sound.");
      return URL.createObjectURL(await response.blob());
    });
    this.sounds.set(path, made);
    made.catch(() => this.sounds.delete(path));
    if (this.sounds.size > 8) { const [oldest, url] = [...this.sounds][0]!; this.sounds.delete(oldest); void url.then((url) => URL.revokeObjectURL(url), () => undefined); }
    return made;
  }
  private clip(text: string, voice: string) {
    const key = `${voice}|${text}`, known = this.clips.get(key);
    if (known) return known;
    const made = this.frame.say(text, voice);
    this.clips.set(key, made);
    made.catch(() => this.clips.delete(key));
    if (this.clips.size > 6) this.clips.delete(this.clips.keys().next().value!);
    return made;
  }
  /** Makes a line's sound now. The voices of the device have no delay to hide. */
  async prepare({ text, sound }: HostLine, { voice }: HostPerson) {
    if (sound) await this.sound(sound);
    else if (voice.own && this.frame.state === "ready") await this.clip(text, voice.own);
  }

  speak({ text, sound }: HostLine, person: HostPerson): Speech {
    let cancelled = false, stop = () => {}, finish = (_: boolean) => {};
    const done = new Promise<boolean>((resolve) => { finish = resolve; });
    const server = async () => {
      if (!sound) return false;
      try {
        const url = await this.sound(sound);
        if (cancelled) return true;
        const player = element ?? (element = new Audio());
        player.onended = player.onerror = () => finish(true);
        player.src = url;
        stop = () => { player.onended = player.onerror = null; player.pause(); };
        await player.play();
        return true;
      } catch { stop(); return false; }
    };
    const own = async () => {
      const voice = person.voice.own, { frame } = this;
      if (!voice) return false;
      const deadline = Date.now() + 12_000;
      while (frame.state === "loading" && Date.now() < deadline && !cancelled) await new Promise((resolve) => setTimeout(resolve, 250));
      if (cancelled || frame.state !== "ready") return cancelled;
      try {
        const made = await this.clip(text, voice);
        if (cancelled) return true;
        const playing = playSound(made);
        stop = playing.cancel;
        void playing.done.then(() => finish(true));
        return true;
      } catch { return false; }
    };
    const device = async () => {
      if (!speechAvailable()) return false;
      const voices = await loadVoices();
      if (cancelled) return true;
      const utterance = new SpeechSynthesisUtterance(text), voice = pickVoice(person, voices), { rate, pitch, listen } = person.voice;
      if (voice) { utterance.voice = voice; utterance.lang = voice.lang; } else utterance.lang = listen;
      utterance.rate = rate; utterance.pitch = pitch; utterance.volume = 1;
      utterance.onend = utterance.onerror = () => finish(true);
      stop = () => window.speechSynthesis.cancel();
      window.speechSynthesis.cancel();
      window.speechSynthesis.speak(utterance);
      return true;
    };
    void (async () => await server() || !cancelled && (await own() || !cancelled && await device()))().then((said) => { if (!said) finish(false); }, () => finish(false));
    return { cancel: () => { cancelled = true; stop(); finish(true); }, done };
  }
  end() { this.frame.end(); for (const url of this.sounds.values()) void url.then((url) => URL.revokeObjectURL(url), () => undefined); this.sounds.clear(); this.clips.clear(); }
}

type Recognition = {
  lang: string; interimResults: boolean; continuous: boolean; maxAlternatives: number;
  onresult: ((event: { results: ArrayLike<ArrayLike<{ transcript: string }> & { isFinal: boolean }> }) => void) | null;
  onend: (() => void) | null; onerror: ((event: { error: string }) => void) | null;
  start: () => void; stop: () => void; abort: () => void;
};
type RecognitionConstructor = new () => Recognition;

export const recognitionAvailable = () => typeof window !== "undefined" &&
  !!((window as unknown as { SpeechRecognition?: unknown }).SpeechRecognition ?? (window as unknown as { webkitSpeechRecognition?: unknown }).webkitSpeechRecognition);

export type Listener = { stop: () => void; abort: () => void };

/** Streams interim text while listening and reports the final transcript (empty when nothing was heard). */
export function listen(language: string, handlers: { onText: (text: string) => void; onEnd: (final: string, error?: string) => void }): Listener | null {
  if (!recognitionAvailable()) return null;
  const Ctor = ((window as unknown as { SpeechRecognition?: RecognitionConstructor }).SpeechRecognition ??
    (window as unknown as { webkitSpeechRecognition: RecognitionConstructor }).webkitSpeechRecognition);
  const recognition = new Ctor();
  recognition.lang = language; recognition.interimResults = true; recognition.continuous = false; recognition.maxAlternatives = 1;
  let transcript = "", error: string | undefined, ended = false;
  recognition.onresult = (event) => {
    transcript = Array.from(event.results).map((result) => result[0]?.transcript ?? "").join(" ").trim();
    handlers.onText(transcript);
  };
  recognition.onerror = (event) => { error = event.error; };
  recognition.onend = () => { if (!ended) { ended = true; handlers.onEnd(transcript, error); } };
  try { recognition.start(); } catch { return null; }
  return { stop: () => recognition.stop(), abort: () => { ended = true; recognition.abort(); } };
}
