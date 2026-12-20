package expo.modules.audio;

import java.util.ArrayList;

/** One stateful, channel-linked signal chain per deck. No allocation in the sample loop. */
final class MintDsp {
  static final class Settings {
    final double[] bands;
    final double gain;
    final boolean compressor, contour, mono, limiter;

    Settings(boolean enabled, double[] bands, double preamp, boolean compressor, boolean contour,
             boolean mono, boolean limiter, boolean fading) {
      this.bands = enabled ? bands : new double[10];
      double boost = 0;
      for (double db : this.bands) boost = Math.max(boost, db);
      gain = linear((enabled ? preamp - boost : 0) - (fading ? 3.1 : 0) - (contour ? 2.5 : 0));
      this.compressor = compressor;
      this.contour = contour;
      this.mono = mono;
      this.limiter = limiter;
    }
  }

  private static double linear(double db) { return Math.pow(10, db / 20); }
  private static final double CEILING = linear(-0.3);
  private static final double KNEE = CEILING * .85;
  final Settings settings;
  final double[] frame;
  private final Biquad[] eq, stage;
  private final Dynamics compressor, limiter;

  MintDsp(Settings s, int rate, int channels) {
    settings = s;
    frame = new double[channels];
    ArrayList<Biquad> filters = new ArrayList<>();
    for (int i = 0; i < 10; i++) {
      if (s.bands[i] != 0) filters.add(new Biquad(rate, channels, 31.25 * (1 << i),
          s.bands[i], i == 0 ? -1 : i == 9 ? 1 : 0, Math.sqrt(.5)));
    }
    eq = filters.toArray(new Biquad[0]);
    filters.clear();
    if (s.contour) {
      filters.add(new Biquad(rate, channels, 90, 4.5, -1, Math.sqrt(.5)));
      filters.add(new Biquad(rate, channels, 10000, 3, 1, Math.sqrt(.5)));
    }
    stage = filters.toArray(new Biquad[0]);
    compressor = new Dynamics(rate, -18, 4, 18, .003, .25);
    limiter = new Dynamics(rate, -.3, 20, 0, .001, .08);
  }

  void process() {
    for (Biquad filter : eq) filter.apply(frame);
    for (int i = 0; i < frame.length; i++) frame[i] *= settings.gain;
    if (settings.compressor) compressor.apply(frame);
    for (Biquad filter : stage) filter.apply(frame);
    if (settings.limiter) {
      limiter.apply(frame);
      for (int i = 0; i < frame.length; i++) {
        double x = Math.abs(frame[i]);
        if (x > KNEE) frame[i] = Math.copySign(
            KNEE + (CEILING - KNEE) * Math.tanh((x - KNEE) / (CEILING - KNEE)), frame[i]);
      }
    }
    if (settings.mono && frame.length > 1) {
      double sum = 0;
      for (double x : frame) sum += x;
      for (int i = 0; i < frame.length; i++) frame[i] = sum / frame.length;
    }
  }

  private static final class Dynamics {
    final double threshold, slope, knee, attack, release, onset;
    double gain = 1;

    Dynamics(int rate, double threshold, double ratio, double knee, double attack, double release) {
      this.threshold = threshold;
      this.slope = 1 / ratio - 1;
      this.knee = knee;
      this.attack = Math.exp(-1 / (rate * attack));
      this.release = Math.exp(-1 / (rate * release));
      onset = linear(threshold - knee / 2);
    }

    void apply(double[] frame) {
      double peak = 0;
      for (double x : frame) peak = Math.max(peak, Math.abs(x));
      double target = 1;
      if (peak > onset) {
        double over = 20 * Math.log10(peak) - threshold;
        double delta = over + knee / 2;
        target = linear(slope * (over >= knee / 2 ? over : delta * delta / (2 * knee)));
      }
      gain = target + (gain - target) * (target < gain ? attack : release);
      for (int i = 0; i < frame.length; i++) frame[i] *= gain;
    }
  }

  // Audio EQ Cookbook peaking and unit-slope shelves, transposed direct form II.
  private static final class Biquad {
    final double b0, b1, b2, a1, a2;
    final double[] z1, z2;

    Biquad(int rate, int channels, double hz, double db, int shelf, double q) {
      z1 = new double[channels];
      z2 = new double[channels];
      double w = 2 * Math.PI * Math.min(.45, hz / rate);
      double a = linear(db / 2), c = Math.cos(w), alpha = Math.sin(w) / (2 * q);
      if (shelf == 0) {
        double d = 1 + alpha / a;
        b0 = (1 + alpha * a) / d;
        b1 = a1 = -2 * c / d;
        b2 = (1 - alpha * a) / d;
        a2 = (1 - alpha / a) / d;
      } else {
        double p = a + 1, m = a - 1, t = 2 * Math.sqrt(a) * alpha;
        double d = p - shelf * m * c + t;
        b0 = a * (p + shelf * m * c + t) / d;
        b1 = -2 * a * (shelf * m + p * c) / d;
        b2 = a * (p + shelf * m * c - t) / d;
        a1 = 2 * (shelf * m - p * c) / d;
        a2 = (p - shelf * m * c - t) / d;
      }
    }

    void apply(double[] frame) {
      for (int i = 0; i < frame.length; i++) {
        double x = frame[i], y = b0 * x + z1[i];
        z1[i] = b1 * x - a1 * y + z2[i];
        z2[i] = b2 * x - a2 * y;
        frame[i] = y;
      }
    }
  }
}
