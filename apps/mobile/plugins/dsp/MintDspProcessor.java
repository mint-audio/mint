package expo.modules.audio;

import android.content.Context;
import androidx.media3.common.C;
import androidx.media3.common.audio.AudioProcessor;
import androidx.media3.common.audio.BaseAudioProcessor;
import androidx.media3.common.util.UnstableApi;
import androidx.media3.exoplayer.DefaultRenderersFactory;
import androidx.media3.exoplayer.audio.AudioSink;
import androidx.media3.exoplayer.audio.DefaultAudioSink;
import androidx.media3.exoplayer.audio.DefaultAudioTrackBufferSizeProvider;
import java.nio.ByteBuffer;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

@UnstableApi
public final class MintDspProcessor extends BaseAudioProcessor {
  public static final class Renderers extends DefaultRenderersFactory {
    private final MintDspProcessor processor;

    public Renderers(Context context, MintDspProcessor processor) {
      super(context);
      this.processor = processor;
    }

    @Override
    protected AudioSink buildAudioSink(Context context, boolean floatOutput, boolean playbackParams) {
      // Float output skips custom processors. Let Media3 convert decoder PCM to 16-bit.
      return new DefaultAudioSink.Builder(context)
          .setEnableFloatOutput(false)
          .setEnableAudioTrackPlaybackParams(playbackParams)
          .setAudioProcessors(new AudioProcessor[]{processor})
          // Up to 0.75 s could be waiting to be heard, so a moved slider seemed slow.
          .setAudioTrackBufferSizeProvider(new DefaultAudioTrackBufferSizeProvider.Builder()
              .setMaxPcmBufferDurationUs(250_000).build())
          .build();
    }
  }

  private volatile MintDsp.Settings requested;
  private MintDsp active;
  private MintDsp previous;
  private int remaining;
  private volatile double voice = 1;
  private MintVoice singing;
  private boolean started, ended;
  private int rate, channels;
  /** A song made for Sing has the singer on channels 3 and 4; they are mixed back in here. */
  private boolean split;
  private double kept;

  /** How much of the singer to keep, 0 to 1. Works live. */
  public void configureVoice(double level) { voice = level; }

  public void configureDsp(String json) throws JSONException {
    JSONObject s = new JSONObject(json);
    JSONArray values = s.getJSONArray("bands");
    double[] bands = new double[10];
    for (int i = 0; i < bands.length; i++) bands[i] = values.getDouble(i);
    requested = new MintDsp.Settings(s.getBoolean("enabled"), bands, s.getDouble("preamp"),
        s.getBoolean("compressor"), s.getBoolean("loudnessContour"),
        s.getBoolean("mono"), s.getBoolean("limiter"), s.getBoolean("fading"));
  }

  @Override
  protected AudioFormat onConfigure(AudioFormat format) {
    if (format.encoding != C.ENCODING_PCM_16BIT) return AudioFormat.NOT_SET;
    return format.channelCount == 4 ? new AudioFormat(format.sampleRate, 2, format.encoding) : format;
  }

  @Override
  protected void onQueueEndOfStream() { ended = true; }

  @Override
  protected void onFlush() {
    int oldRate = rate, oldChannels = channels;
    rate = inputAudioFormat.sampleRate;
    split = inputAudioFormat.channelCount == 4;
    channels = split ? 2 : inputAudioFormat.channelCount;
    kept = voice;
    // A song that flows into the next one, or a new speed: carrying on keeps the voice's short delay from being a gap.
    boolean flows = ended && rate == oldRate && channels == oldChannels;
    ended = false;
    if (flows) return;
    previous = active = null;
    remaining = 0;
    singing = null;
    started = false;
  }

  @Override
  public void queueInput(ByteBuffer input) {
    // With nothing to read, the output can be this same empty buffer, which can't be written into itself.
    if (!input.hasRemaining()) return;
    ByteBuffer output = replaceOutputBuffer(split ? input.remaining() / 2 : input.remaining());
    MintDsp.Settings settings = requested;
    double keep = voice;
    // Once on it stays until the next seek or song: dropping its short delay mid-song would be heard as a skip.
    if (singing == null && keep < 1 && channels <= 2 && !split) {
      singing = new MintVoice(rate, started);
    }
    started = true;
    if (settings == null && !split) {
      output.put(input).flip();
      return;
    }
    int ramp = rate / 50;
    if (settings != null && (active == null || (active.settings != settings && remaining == 0))) {
      previous = active;
      active = new MintDsp(settings, rate, channels);
      remaining = previous == null ? 0 : ramp;
    }
    if (split) {
      // No settings yet: only the mix.
      double[] frame = active == null ? new double[2] : active.frame;
      while (input.hasRemaining()) {
        for (int i = 0; i < 2; i++) frame[i] = input.getShort() / 32768.0;
        // Glides, so a moved slider doesn't click.
        kept += (keep - kept) * .002;
        for (int i = 0; i < 2; i++) frame[i] += input.getShort() / 32768.0 * kept;
        finish(output, frame, ramp);
      }
      output.flip();
      return;
    }
    while (input.hasRemaining()) {
      for (int i = 0; i < channels; i++) active.frame[i] = input.getShort() / 32768.0;
      if (singing != null) singing.apply(active.frame, keep);
      finish(output, active.frame, ramp);
    }
    output.flip();
  }

  private void finish(ByteBuffer output, double[] frame, int ramp) {
    if (previous != null) System.arraycopy(frame, 0, previous.frame, 0, channels);
    if (active != null) active.process();
    if (previous != null) previous.process();
    for (int i = 0; i < channels; i++) {
      double value = frame[i];
      if (previous != null) value += (previous.frame[i] - value) * remaining / ramp;
      output.putShort((short) Math.max(-32768, Math.min(32767, Math.round(value * 32768))));
    }
    if (previous != null && --remaining == 0) previous = null;
  }
}
