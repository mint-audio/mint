import { defaultDsp, dspSchema, type DspSettings } from "./player-protocol";

declare const __VOICE_WORKLET_URL__: string;

const frequencies = [31.25, 62.5, 125, 250, 500, 1000, 2000, 4000, 8000, 16000];
const LIMITER_CEILING_LINEAR = 10 ** (-0.3 / 20); // -0.3 dBFS true-peak safe ceiling

function createSoftClipCurve(ceiling = LIMITER_CEILING_LINEAR, samples = 2048): Float32Array<ArrayBuffer> {
  const curve = new Float32Array(new ArrayBuffer(samples * 4));
  const knee = ceiling * 0.85;
  for (let i = 0; i < samples; i++) {
    const x = (i * 2) / (samples - 1) - 1;
    const abs = Math.abs(x);
    if (abs <= knee) {
      curve[i] = x;
    } else {
      const sign = x < 0 ? -1 : 1;
      const excess = (abs - knee) / Math.max(1e-6, ceiling - knee);
      curve[i] = sign * (knee + (ceiling - knee) * Math.tanh(excess));
    }
  }
  return curve;
}

export class BrowserDSP {
  settings: DspSettings = { ...defaultDsp, bands: [...defaultDsp.bands] };
  private context?: AudioContext;
  private filters: BiquadFilterNode[] = [];
  private preamp?: GainNode;
  private compressor?: DynamicsCompressorNode;
  private contourLow?: BiquadFilterNode;
  private contourHigh?: BiquadFilterNode;
  private limiterCompressor?: DynamicsCompressorNode;
  private softClipper?: WaveShaperNode;
  private decks = new Map<HTMLAudioElement, GainNode>();
  private normalization = new Map<HTMLAudioElement, GainNode>();
  private normalizationDb = new Map<HTMLAudioElement, number>();
  private active?: HTMLAudioElement;
  private input?: GainNode;
  private voice?: AudioWorkletNode;
  private singing = false;
  private level = 1;
  /** Every element is heard, as `attach` says. */
  private separateDecks = false;
  /** Songs whose singer is on channels 3 and 4. */
  private split = new Set<HTMLAudioElement>();
  private sources = new Map<HTMLAudioElement, { source: AudioNode; splitter?: AudioNode; voice?: GainNode }>();

  constructor(private elements: HTMLAudioElement[]) { this.active = elements[0]; }

  /** For players that make an element for each song and set its loudness themselves: it is heard as it is. */
  attach(element: HTMLAudioElement) {
    if (this.elements.includes(element)) return;
    this.separateDecks = true;
    this.elements.push(element);
    this.active = element;
    if (this.context) { this.deck(element, 1); this.route(element); this.follow(); }
  }
  detach(element: HTMLAudioElement) {
    this.elements = this.elements.filter((other) => other !== element);
    for (const node of [this.sources.get(element)?.source, this.sources.get(element)?.voice, this.normalization.get(element), this.decks.get(element)]) node?.disconnect();
    for (const kept of [this.sources, this.decks, this.normalization, this.normalizationDb, this.split]) kept.delete(element);
    if (this.active === element) this.active = this.elements.at(-1);
  }

  private deck(element: HTMLAudioElement, level: number) {
    const context = this.context!, source = context.createMediaElementSource(element), gain = context.createGain(), normalization = context.createGain();
    gain.gain.value = level;
    normalization.gain.value = this.settings.normalize ? 10 ** ((this.normalizationDb.get(element) ?? 0) / 20) : 1;
    source.connect(normalization); normalization.connect(gain); gain.connect(this.input!);
    this.sources.set(element, { source });
    this.decks.set(element, gain); this.normalization.set(element, normalization);
  }

  /** Seconds between the player's position and what is heard. */
  get delay() { return this.context?.state === "running" ? this.context.outputLatency || 0 : 0; }

  async initialize() {
    const needsProcessing =
      this.singing ||
      this.settings.enabled ||
      this.settings.compressor ||
      (this.settings.crossfade > 0 && this.settings.fadeMode !== "off") ||
      this.settings.normalize ||
      this.settings.loudnessContour ||
      this.settings.mono;
    if (!this.context && needsProcessing) {
      if (!window.AudioContext) throw new Error("This browser does not support Web Audio. Standard playback is still available.");
      const context = this.context = new window.AudioContext();
      const input = this.input = context.createGain();
      this.filters = frequencies.map((frequency, index) => {
        const filter = context.createBiquadFilter();
        filter.type = index === 0 ? "lowshelf" : index === 9 ? "highshelf" : "peaking";
        filter.frequency.value = Math.min(frequency, context.sampleRate * .45);
        filter.Q.value = Math.SQRT1_2;
        return filter;
      });
      this.preamp = context.createGain();
      this.compressor = context.createDynamicsCompressor();
      for (const element of this.elements) this.deck(element, this.separateDecks || element === this.active ? 1 : 0);
      // Additional v2 stages are created after the deck nodes so nodes[0..16] indices remain stable.
      this.contourLow = context.createBiquadFilter();
      this.contourLow.type = "lowshelf";
      this.contourLow.frequency.value = 90;
      this.contourHigh = context.createBiquadFilter();
      this.contourHigh.type = "highshelf";
      this.contourHigh.frequency.value = Math.min(10000, context.sampleRate * 0.45);
      this.limiterCompressor = context.createDynamicsCompressor();
      if (typeof context.createWaveShaper === "function") {
        this.softClipper = context.createWaveShaper();
        this.softClipper.curve = createSoftClipCurve();
        this.softClipper.oversample = "2x";
      }
      for (const element of this.split) this.route(element);
      let last: AudioNode = input;
      const chain: AudioNode[] = [
        ...this.filters,
        this.preamp,
        this.compressor,
        this.contourLow,
        this.contourHigh,
        this.limiterCompressor,
        ...(this.softClipper ? [this.softClipper] : []),
      ];
      for (const node of chain) { last.connect(node); last = node; }
      last.connect(context.destination);
      this.apply();
    }
    if (this.context?.state === "suspended") await this.context.resume();
    if (this.context && this.context.state !== "running") throw new Error("Audio processing is suspended. Tap Play to resume it.");
  }

  private apply() {
    if (!this.context || !this.preamp || !this.compressor) return;
    const now = this.context.currentTime, settings = this.settings;
    this.filters.forEach((filter, index) => filter.gain.setTargetAtTime(settings.enabled ? settings.bands[index]! : 0, now, .02));
    const contourHeadroom = settings.loudnessContour ? 2.5 : 0;
    const db = (settings.enabled ? settings.preamp - Math.max(0, ...settings.bands) : 0)
      - (settings.crossfade > 0 && settings.fadeMode !== "off" ? 3.1 : 0)
      - contourHeadroom;
    this.preamp.gain.setTargetAtTime(10 ** (db / 20), now, .02);
    this.compressor.threshold.setTargetAtTime(settings.compressor ? -18 : 0, now, .02);
    this.compressor.ratio.setTargetAtTime(settings.compressor ? 4 : 1, now, .02);
    this.compressor.knee.setTargetAtTime(settings.compressor ? 18 : 0, now, .02);
    this.compressor.attack.setTargetAtTime(.003, now, .02);
    this.compressor.release.setTargetAtTime(.25, now, .02);
    if (this.contourLow && this.contourHigh) {
      // Fletcher-Munson equal-loudness compensation for low-volume listening: warm bass shelf + gentle air shelf.
      this.contourLow.gain.setTargetAtTime(settings.loudnessContour ? 4.5 : 0, now, .03);
      this.contourHigh.gain.setTargetAtTime(settings.loudnessContour ? 3.0 : 0, now, .03);
    }
    // A one-channel destination makes the browser downmix to mono and play the same signal on both speakers.
    this.context.destination.channelCount = settings.mono ? 1 : Math.min(2, this.context.destination.maxChannelCount || 2);
    if (this.limiterCompressor) {
      this.limiterCompressor.threshold.setTargetAtTime(settings.limiter ? -0.3 : 0, now, .01);
      this.limiterCompressor.knee.setTargetAtTime(settings.limiter ? 0 : 0, now, .01);
      this.limiterCompressor.ratio.setTargetAtTime(settings.limiter ? 20 : 1, now, .01);
      this.limiterCompressor.attack.setTargetAtTime(0.001, now, .01);
      this.limiterCompressor.release.setTargetAtTime(0.08, now, .01);
    }
    for (const [element, gain] of this.normalization) gain.gain.setTargetAtTime(settings.normalize ? 10 ** ((this.normalizationDb.get(element) ?? 0) / 20) : 1, now, .05);
  }

  async configure(value: DspSettings) {
    const next = dspSchema.parse(value), previous = this.settings;
    this.settings = next;
    try { await this.initialize(); this.apply(); }
    catch (error) { this.settings = previous; this.apply(); throw error; }
  }

  /** Says whether the song about to load in `element` has the singer on channels 3 and 4. */
  separate(element: HTMLAudioElement, on: boolean) {
    if (this.split.has(element) === on) return;
    if (on) this.split.add(element); else this.split.delete(element);
    this.route(element);
  }

  private route(element: HTMLAudioElement) {
    const nodes = this.sources.get(element), context = this.context, out = this.normalization.get(element);
    if (!nodes || !context || !out) return;
    nodes.source.disconnect();
    if (!this.split.has(element)) { nodes.source.connect(out); return; }
    if (!nodes.splitter) {
      const splitter = nodes.splitter = context.createChannelSplitter(4), voice = nodes.voice = context.createGain();
      const music = context.createChannelMerger(2), singer = context.createChannelMerger(2);
      for (const side of [0, 1]) { splitter.connect(music, side, side); splitter.connect(singer, side + 2, side); }
      voice.gain.value = this.level;
      singer.connect(voice); voice.connect(out); music.connect(out);
    }
    nodes.source.connect(nodes.splitter);
  }

  /** Keeps `voice` (0 to 1) of the singer. */
  async sing(voice: number) {
    this.level = voice;
    for (const { voice: gain } of this.sources.values()) gain?.gain.setTargetAtTime(voice, this.context!.currentTime, .03);
    if (!this.active || !this.split.has(this.active)) return this.reduce(voice);
    this.singing = voice < 1;
    await this.initialize();
    // This song needs no guessing.
    if (this.voice) await this.reduce(1);
  }

  /** Finds the singer in an ordinary song. The stage is added the first time and then stays, so switching is silent. */
  private async reduce(voice: number) {
    if (!this.voice) {
      if (voice >= 1) { this.singing = false; return; }
      this.singing = true;
      try {
        await this.initialize();
        const context = this.context!;
        await context.audioWorklet.addModule(__VOICE_WORKLET_URL__);
        if (!this.singing) return;
        if (!this.voice) {
          const node = this.voice = new AudioWorkletNode(context, "mint-voice", { channelCount: 2, channelCountMode: "explicit", outputChannelCount: [2] });
          this.input!.disconnect(); this.input!.connect(node); node.connect(this.filters[0]!);
        }
      } catch (error) {
        this.singing = false;
        throw new Error("Sing couldn’t start. Try again in a moment.", { cause: error });
      }
    }
    this.voice.parameters.get("voice")!.setTargetAtTime(voice, this.context!.currentTime, .03);
  }

  select(element: HTMLAudioElement) {
    this.active = element;
    const now = this.context?.currentTime ?? 0;
    for (const [deck, gain] of this.decks) {
      gain.gain.cancelScheduledValues(now);
      gain.gain.setValueAtTime(deck === element ? 1 : 0, now);
    }
    this.follow();
  }

  /** The song that is heard now may have its singer apart, or not. */
  private follow() {
    if (this.context && this.singing && typeof AudioWorkletNode !== "undefined") void this.sing(this.level).catch((error: unknown) => console.warn("Sing could not follow the song", error));
  }

  /** Opens the next song's deck beside the current one, for songs that follow without a fade. */
  join(element: HTMLAudioElement) {
    this.decks.get(element)?.gain.setValueAtTime(1, this.context?.currentTime ?? 0);
  }

  normalize(element: HTMLAudioElement, db: number) {
    this.normalizationDb.set(element, db);
    if (this.context) this.normalization.get(element)?.gain.setTargetAtTime(this.settings.normalize ? 10 ** (db / 20) : 1, this.context.currentTime, .05);
  }

  fade(from: HTMLAudioElement, to: HTMLAudioElement, seconds: number) {
    if (!this.context || !this.decks.has(from) || !this.decks.has(to) || !Number.isFinite(seconds) || seconds <= 0) throw new Error("The audio transition graph is not ready.");
    const now = this.context.currentTime;
    const out = new Float32Array(64), incoming = new Float32Array(64);
    for (let i = 0; i < 64; i++) { out[i] = Math.cos(i / 63 * Math.PI / 2); incoming[i] = Math.sin(i / 63 * Math.PI / 2); }
    for (const [element, curve] of [[from, out], [to, incoming]] as const) {
      const gain = this.decks.get(element)!.gain;
      gain.cancelScheduledValues(now); gain.setValueCurveAtTime(curve, now, seconds);
    }
    this.active = to; this.follow();
  }

  dispose() {
    if (this.context) void this.context.close().catch((error: unknown) => console.error("Audio context cleanup failed", error));
  }
}
