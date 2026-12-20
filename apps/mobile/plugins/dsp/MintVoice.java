package expo.modules.audio;

/**
 * Lowers the singer for Sing mode: turns down what sits in the centre of the vocal range, and keeps bass and drum
 * hits. The browser runs the same steps in apps/web/src/lib/voice-reducer.ts and iPhones MintDsp.m: change all three together.
 */
final class MintVoice {
  final int delay;
  private final int hop;
  private final double[] window, cos, sin, band, inL, inR, outL, outR, re, im, level, centre;
  private int at, seen;
  private double hit, width = -1;

  /** `blend` starts with the untouched song, for switching on while it plays; otherwise it starts silent. */
  MintVoice(int rate, boolean blend) {
    int n = delay = rate > 64000 ? 8192 : 4096;
    hop = n / 4;
    seen = blend ? 0 : n + 1024;
    window = new double[n];
    cos = new double[n];
    sin = new double[n];
    inL = new double[n];
    inR = new double[n];
    outL = new double[n];
    outR = new double[n];
    re = new double[n];
    im = new double[n];
    band = new double[n / 2];
    level = new double[n / 2];
    centre = new double[n / 2];
    for (int i = 0; i < n; i++) {
      double angle = 2 * Math.PI * i / n;
      cos[i] = Math.cos(angle);
      sin[i] = Math.sin(angle);
      window[i] = .5 - .5 * cos[i];
    }
    for (int k = 0; k < n / 2; k++) {
      double hz = (double) k * rate / n;
      band[k] = smooth(110, 190, hz) * (1 - smooth(9000, 13000, hz));
    }
  }

  private static double clamp(double x) { return Math.max(0, Math.min(1, x)); }

  private static double smooth(double from, double to, double x) {
    double t = clamp((x - from) / (to - from));
    return t * t * (3 - 2 * t);
  }

  /** Replaces one mono or stereo sample. `voice` is the loudness kept, 0 to 1. */
  void apply(double[] frame, double voice) {
    boolean stereo = frame.length > 1;
    double left = frame[0], right = stereo ? frame[1] : left;
    double wetL = outL[at], wetR = outR[at];
    outL[at] = outR[at] = 0;
    if (seen < delay + 1024) {
      double wet = clamp((seen++ - delay) / 1024.0);
      wetL = left + (wetL - left) * wet;
      wetR = right + (wetR - right) * wet;
    }
    frame[0] = wetL;
    if (stereo) frame[1] = wetR;
    inL[at] = left;
    inR[at] = right;
    at = (at + 1) % delay;
    if (at % hop == 0) slice(clamp(voice));
  }

  private void slice(double voice) {
    int n = delay;
    for (int i = 0; i < n; i++) {
      int from = (at + i) % n;
      re[i] = inL[from] * window[i];
      im[i] = inR[from] * window[i];
    }
    // Squared Hann windows a quarter apart add up to 1.5.
    double scale = 1 / 1.5;
    if (voice < 1) {
      transform(re, im);
      lower(1 - voice * voice);
      transform(im, re);
      scale /= n;
    }
    for (int i = 0; i < n; i++) {
      int to = (at + i) % n;
      double w = window[i] * scale;
      outL[to] += re[i] * w;
      outR[to] += im[i] * w;
    }
  }

  private void lower(double amount) {
    int n = delay, rising = 0, bins = 0;
    double mid = 0, side = 0;
    // Both channels share one transform: bin k and its mirror hold left + i·right.
    for (int k = 1; k < n / 2; k++) {
      if (band[k] == 0) continue;
      double a = re[k], b = im[k], c = re[n - k], d = im[n - k];
      double m = length(a + c + b + d, b - d - a + c) / 4, s = length(a + c - b - d, b - d + a - c) / 4;
      mid += m * m;
      side += s * s;
      bins++;
      if (m > 2 * level[k] + 1e-7 * n) rising++;
      double target = 1 - smooth(.2, .8, s / (m + 1e-12));
      centre[k] += (target - centre[k]) * .7;
    }
    // A drum hit lifts most frequencies at once; a sung note lifts only its own.
    hit = Math.max(smooth(.45, .7, (double) rising / bins), hit * .65);
    if (mid > 1e-9 * n) {
      double now = side / mid;
      width = width < 0 ? now : width + (now - width) * .02;
    }
    // With no stereo to go by, taking out the whole centre would leave almost nothing.
    double depth = amount * (.7 + .3 * smooth(2e-4, 4e-3, Math.max(0, width)));
    for (int k = 1; k < n / 2; k++) {
      if (band[k] == 0) continue;
      double a = re[k], b = im[k], c = re[n - k], d = im[n - k];
      double mr = (a + c + b + d) / 4, mi = (b - d - a + c) / 4;
      double m = length(mr, mi), old = level[k];
      double held = m > old ? old / m : 1;
      double cut = depth * band[k] * centre[k] * (1 - hit * (1 - held));
      level[k] = old + (m - old) * (m > old ? .3 : .6);
      mr *= cut;
      mi *= cut;
      re[k] = a - mr + mi;
      im[k] = b - mi - mr;
      re[n - k] = c - mr - mi;
      im[n - k] = d + mi - mr;
    }
  }

  // Math.hypot is many times slower, and this runs on the audio thread.
  private static double length(double x, double y) { return Math.sqrt(x * x + y * y); }

  /** In-place complex FFT. Swapping the two arrays runs it backwards (unscaled). */
  private void transform(double[] re, double[] im) {
    int n = delay;
    for (int i = 1, j = 0; i < n; i++) {
      int bit = n >> 1;
      for (; (j & bit) != 0; bit >>= 1) j ^= bit;
      j ^= bit;
      if (i < j) {
        double a = re[i], b = im[i];
        re[i] = re[j];
        im[i] = im[j];
        re[j] = a;
        im[j] = b;
      }
    }
    for (int size = 2; size <= n; size *= 2) {
      int half = size / 2, step = n / size;
      for (int start = 0; start < n; start += size) {
        for (int k = 0; k < half; k++) {
          int i = start + k, j = i + half;
          double c = cos[k * step], s = sin[k * step];
          double a = re[j] * c + im[j] * s, b = im[j] * c - re[j] * s;
          re[j] = re[i] - a;
          im[j] = im[i] - b;
          re[i] += a;
          im[i] += b;
        }
      }
    }
  }
}
