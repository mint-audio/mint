// Lowers the singer for Sing mode. Lead vocals are mixed to the centre of nearly every stereo song, so each slice of
// sound is split into frequencies and only what sits in the centre of the vocal range is turned down. Bass, air and
// drum hits are kept. It cannot tell a voice from another centred instrument, and a mono song is all centre.
// The phone runs the same steps in apps/mobile/plugins/dsp/MintVoice.java: change both together.

const clamp = (x: number) => Math.max(0, Math.min(1, x));
const smooth = (from: number, to: number, x: number) => { const t = clamp((x - from) / (to - from)); return t * t * (3 - 2 * t); };

// Math.hypot is many times slower, and this runs on the audio thread.
const length = (x: number, y: number) => Math.sqrt(x * x + y * y);

/** In-place complex FFT. Swapping the two arrays runs it backwards (unscaled). */
function transform(re: Float64Array, im: Float64Array, cos: Float64Array, sin: Float64Array) {
  const n = re.length;
  for (let i = 1, j = 0; i < n; i++) {
    let bit = n >> 1;
    for (; j & bit; bit >>= 1) j ^= bit;
    j ^= bit;
    if (i < j) {
      const a = re[i]!, b = im[i]!;
      re[i] = re[j]!; im[i] = im[j]!; re[j] = a; im[j] = b;
    }
  }
  for (let size = 2; size <= n; size *= 2) {
    const half = size / 2, step = n / size;
    for (let start = 0; start < n; start += size) for (let k = 0; k < half; k++) {
      const i = start + k, j = i + half, c = cos[k * step]!, s = sin[k * step]!;
      const a = re[j]! * c + im[j]! * s, b = im[j]! * c - re[j]! * s;
      re[j] = re[i]! - a; im[j] = im[i]! - b; re[i] = re[i]! + a; im[i] = im[i]! + b;
    }
  }
}

export class VoiceReducer {
  /** How far the output runs behind the input, in samples. */
  readonly delay: number;
  private hop: number;
  private window: Float64Array;
  private cos: Float64Array;
  private sin: Float64Array;
  private band: Float64Array;
  private inL: Float64Array;
  private inR: Float64Array;
  private outL: Float64Array;
  private outR: Float64Array;
  private re: Float64Array;
  private im: Float64Array;
  private level: Float64Array;
  private centre: Float64Array;
  private at = 0;
  private seen = 0;
  private hit = 0;
  private width = -1;
  left = 0;
  right = 0;

  constructor(rate: number) {
    const n = this.delay = rate > 64000 ? 8192 : 4096;
    const array = () => new Float64Array(n);
    this.hop = n / 4;
    this.window = array().map((_, i) => .5 - .5 * Math.cos(2 * Math.PI * i / n));
    this.cos = array().map((_, i) => Math.cos(2 * Math.PI * i / n));
    this.sin = array().map((_, i) => Math.sin(2 * Math.PI * i / n));
    this.band = new Float64Array(n / 2).map((_, k) => {
      const hz = k * rate / n;
      return smooth(110, 190, hz) * (1 - smooth(9000, 13000, hz));
    });
    this.inL = array(); this.inR = array(); this.outL = array(); this.outR = array();
    this.re = array(); this.im = array();
    this.level = new Float64Array(n / 2); this.centre = new Float64Array(n / 2);
  }

  /** Takes one stereo sample and leaves the result in `left` and `right`. `voice` is the loudness kept, 0 to 1. */
  push(left: number, right: number, voice: number) {
    const i = this.at, n = this.delay;
    this.left = this.outL[i]!; this.right = this.outR[i]!;
    this.outL[i] = 0; this.outR[i] = 0;
    // The song plays untouched until the first full slice is ready, then blends over.
    if (this.seen < n + 1024) {
      const wet = clamp((this.seen++ - n) / 1024);
      this.left = left + (this.left - left) * wet;
      this.right = right + (this.right - right) * wet;
    }
    this.inL[i] = left; this.inR[i] = right;
    this.at = (i + 1) % n;
    if (this.at % this.hop === 0) this.slice(clamp(voice));
  }

  private slice(voice: number) {
    const { re, im, window, inL, inR, outL, outR, at } = this, n = this.delay;
    for (let i = 0; i < n; i++) {
      const from = (at + i) % n, w = window[i]!;
      re[i] = inL[from]! * w; im[i] = inR[from]! * w;
    }
    // Squared Hann windows a quarter apart add up to 1.5.
    let scale = 1 / 1.5;
    if (voice < 1) {
      transform(re, im, this.cos, this.sin);
      this.lower(1 - voice * voice);
      transform(im, re, this.cos, this.sin);
      scale /= n;
    }
    for (let i = 0; i < n; i++) {
      const to = (at + i) % n, w = window[i]! * scale;
      outL[to] = outL[to]! + re[i]! * w; outR[to] = outR[to]! + im[i]! * w;
    }
  }

  private lower(amount: number) {
    const { re, im, band, level, centre } = this, n = this.delay;
    let rising = 0, bins = 0, mid = 0, side = 0;
    // Both channels share one transform: bin k and its mirror hold left + i·right.
    for (let k = 1; k < n / 2; k++) {
      if (!band[k]) continue;
      const a = re[k]!, b = im[k]!, c = re[n - k]!, d = im[n - k]!;
      const m = length(a + c + b + d, b - d - a + c) / 4, s = length(a + c - b - d, b - d + a - c) / 4;
      mid += m * m; side += s * s; bins++;
      if (m > 2 * level[k]! + 1e-7 * n) rising++;
      const target = 1 - smooth(.2, .8, s / (m + 1e-12));
      centre[k] = centre[k]! + (target - centre[k]!) * .7;
    }
    // A drum hit lifts most frequencies at once; a sung note lifts only its own.
    this.hit = Math.max(smooth(.45, .7, rising / bins), this.hit * .65);
    if (mid > 1e-9 * n) {
      const width = side / mid;
      this.width = this.width < 0 ? width : this.width + (width - this.width) * .02;
    }
    // With no stereo to go by, taking out the whole centre would leave almost nothing.
    const depth = amount * (.7 + .3 * smooth(2e-4, 4e-3, Math.max(0, this.width)));
    for (let k = 1; k < n / 2; k++) {
      if (!band[k]) continue;
      const a = re[k]!, b = im[k]!, c = re[n - k]!, d = im[n - k]!;
      let mr = (a + c + b + d) / 4, mi = (b - d - a + c) / 4;
      const m = length(mr, mi), old = level[k]!;
      const held = m > old ? old / m : 1;
      const cut = depth * band[k]! * centre[k]! * (1 - this.hit * (1 - held));
      level[k] = old + (m - old) * (m > old ? .3 : .6);
      mr *= cut; mi *= cut;
      re[k] = a - mr + mi; im[k] = b - mi - mr;
      re[n - k] = c - mr - mi; im[n - k] = d + mi - mr;
    }
  }
}
