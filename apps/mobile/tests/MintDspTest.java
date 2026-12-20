package expo.modules.audio;

// javac -d android/build/dsp-test plugins/dsp/MintDsp.java plugins/dsp/MintVoice.java tests/MintDspTest.java
// java -cp android/build/dsp-test expo.modules.audio.MintDspTest
public final class MintDspTest {
  private static final int RATE = 48000;

  private static void near(double actual, double expected, double tolerance) {
    if (!(Math.abs(actual - expected) <= tolerance)) {
      throw new AssertionError("Expected " + expected + ", got " + actual);
    }
  }

  private static double response(double hz, double[] bands, double preamp, boolean contour) {
    MintDsp dsp = new MintDsp(new MintDsp.Settings(true, bands, preamp, false, contour,
        false, false, false), RATE, 2);
    double power = 0;
    for (int i = 0; i < RATE; i++) {
      dsp.frame[0] = Math.sin(i * 2 * Math.PI * hz / RATE);
      dsp.frame[1] = 0;
      dsp.process();
      near(dsp.frame[1], 0, 0);
      if (i >= RATE / 2) power += dsp.frame[0] * dsp.frame[0];
    }
    return 10 * Math.log10(4 * power / RATE);
  }

  /** Loudness change in dB of one tone in a song with a centred voice and bass and an instrument on each side. */
  private static double sung(double hz, double voice) {
    MintVoice singing = new MintVoice(RATE, false);
    double[] frame = new double[2];
    double a = 0, b = 0;
    for (int i = 0; i < RATE * 3; i++) {
      double t = 2 * Math.PI * i / RATE;
      double middle = .1 * Math.sin(440 * t) + .1 * Math.sin(60 * t);
      frame[0] = middle + .1 * Math.sin(1000 * t);
      frame[1] = middle + .1 * Math.sin(1500 * t);
      singing.apply(frame, voice);
      if (i < RATE) continue;
      a += frame[0] * Math.cos(hz * t);
      b += frame[0] * Math.sin(hz * t);
    }
    return 20 * Math.log10(Math.hypot(a, b) / RATE / .1 + 1e-9);
  }

  public static void main(String[] args) {
    for (double hz : new double[] {60, 440, 1000}) near(sung(hz, 1), 0, .001);
    near(sung(440, .5), -12, .5);
    near(sung(60, 0), 0, .5);
    near(sung(1000, 0), 0, 1.5);
    if (sung(440, 0) > -45) throw new AssertionError("The voice is still there");

    double[] flat = new double[10];
    near(response(1000, flat, -6, false), -6, .001);
    double[] boost = new double[10];
    boost[5] = 6;
    near(response(1000, boost, 0, false), 0, .001);
    near(response(20, boost, 0, false), -6, .01);
    near(response(20, flat, 0, true), 2, .05);
    near(response(22000, flat, 0, true), .5, .05);

    MintDsp mono = new MintDsp(new MintDsp.Settings(false, boost, -12, false, false,
        true, false, true), RATE, 2);
    mono.frame[0] = 1;
    mono.process();
    near(mono.frame[0], .5 * Math.pow(10, -3.1 / 20), .00001);
    near(mono.frame[1], mono.frame[0], 0);

    MintDsp compressed = new MintDsp(new MintDsp.Settings(false, flat, 0, true, false,
        false, false, false), RATE, 2);
    for (int i = 0; i < RATE; i++) {
      compressed.frame[0] = 1;
      compressed.frame[1] = -.5;
      compressed.process();
    }
    near(20 * Math.log10(compressed.frame[0]), -13.5, .001);
    near(compressed.frame[1], -.5 * compressed.frame[0], .00001);

    MintDsp limited = new MintDsp(new MintDsp.Settings(false, flat, 0, false, false,
        false, true, false), 22050, 1);
    limited.frame[0] = .4;
    limited.process();
    near(limited.frame[0], .4, 0);
    for (int i = 0; i < 22050; i++) {
      limited.frame[0] = i % 2 == 0 ? -4 : 4;
      limited.process();
      double peak = Math.abs(limited.frame[0]);
      if (!(peak > .82 && peak <= Math.pow(10, -.3 / 20))) throw new AssertionError(peak);
    }
  }
}
