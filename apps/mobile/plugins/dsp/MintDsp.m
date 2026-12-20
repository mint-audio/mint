#import "MintDsp.h"
#import <math.h>
#import <stdlib.h>
#import <string.h>

#define CHANNELS 8
#define BLEND 1024

static const double PI = 3.14159265358979323846;

static double linear(double db) { return pow(10, db / 20); }
static double clamp(double x) { return fmax(0, fmin(1, x)); }
static double smooth(double from, double to, double x) {
  double t = clamp((x - from) / (to - from));
  return t * t * (3 - 2 * t);
}

// MARK: Equalizer

// Audio EQ Cookbook peaking and unit-slope shelves, transposed direct form II.
typedef struct { double b0, b1, b2, a1, a2, z1[CHANNELS], z2[CHANNELS]; } Biquad;
typedef struct { double threshold, slope, knee, attack, release, onset, gain; } Dynamics;

typedef struct {
  MintSound sound;
  double gain, ceiling, bend;
  int tones, stages;
  Biquad eq[10], stage[2];
  Dynamics compressor, limiter;
} Stages;

static double gainOf(const MintSound *s) {
  double boost = 0;
  for (int i = 0; i < 10 && s->enabled; i++) boost = fmax(boost, s->bands[i]);
  return linear((s->enabled ? s->preamp - boost : 0) - (s->fading ? 3.1 : 0) - (s->contour ? 2.5 : 0));
}

bool MintSoundChanges(const MintSound *s) {
  // On its own the limiter only touches what is already at full volume.
  if (s->compressor || s->contour || s->mono || gainOf(s) != 1) return true;
  for (int i = 0; i < 10 && s->enabled; i++) if (s->bands[i] != 0) return true;
  return false;
}

static Biquad biquad(double rate, double hz, double db, int shelf, double q) {
  Biquad f = {0};
  double w = 2 * PI * fmin(.45, hz / rate);
  double a = linear(db / 2), c = cos(w), alpha = sin(w) / (2 * q);
  if (!shelf) {
    double d = 1 + alpha / a;
    f.b0 = (1 + alpha * a) / d;
    f.b1 = f.a1 = -2 * c / d;
    f.b2 = (1 - alpha * a) / d;
    f.a2 = (1 - alpha / a) / d;
  } else {
    double p = a + 1, m = a - 1, t = 2 * sqrt(a) * alpha;
    double d = p - shelf * m * c + t;
    f.b0 = a * (p + shelf * m * c + t) / d;
    f.b1 = -2 * a * (shelf * m + p * c) / d;
    f.b2 = a * (p + shelf * m * c - t) / d;
    f.a1 = 2 * (shelf * m - p * c) / d;
    f.a2 = (p - shelf * m * c - t) / d;
  }
  return f;
}

static void filter(Biquad *f, double *frame, int channels) {
  for (int i = 0; i < channels; i++) {
    double x = frame[i], y = f->b0 * x + f->z1[i];
    f->z1[i] = f->b1 * x - f->a1 * y + f->z2[i];
    f->z2[i] = f->b2 * x - f->a2 * y;
    frame[i] = y;
  }
}

static Dynamics dynamics(double rate, double threshold, double ratio, double knee, double attack, double release) {
  return (Dynamics){ threshold, 1 / ratio - 1, knee, exp(-1 / (rate * attack)), exp(-1 / (rate * release)), linear(threshold - knee / 2), 1 };
}

static void squeeze(Dynamics *d, double *frame, int channels) {
  double peak = 0, target = 1;
  for (int i = 0; i < channels; i++) peak = fmax(peak, fabs(frame[i]));
  if (peak > d->onset) {
    double over = 20 * log10(peak) - d->threshold, delta = over + d->knee / 2;
    target = linear(d->slope * (over >= d->knee / 2 ? over : delta * delta / (2 * d->knee)));
  }
  d->gain = target + (d->gain - target) * (target < d->gain ? d->attack : d->release);
  for (int i = 0; i < channels; i++) frame[i] *= d->gain;
}

static void build(Stages *s, const MintSound *sound, double rate) {
  memset(s, 0, sizeof *s);
  s->sound = *sound;
  s->gain = gainOf(sound);
  s->ceiling = linear(-.3);
  s->bend = s->ceiling * .85;
  for (int i = 0; i < 10 && sound->enabled; i++) {
    if (sound->bands[i] != 0) s->eq[s->tones++] = biquad(rate, 31.25 * (1 << i), sound->bands[i], i == 0 ? -1 : i == 9, sqrt(.5));
  }
  if (sound->contour) {
    s->stage[s->stages++] = biquad(rate, 90, 4.5, -1, sqrt(.5));
    s->stage[s->stages++] = biquad(rate, 10000, 3, 1, sqrt(.5));
  }
  s->compressor = dynamics(rate, -18, 4, 18, .003, .25);
  s->limiter = dynamics(rate, -.3, 20, 0, .001, .08);
}

static void apply(Stages *s, double *frame, int channels) {
  for (int i = 0; i < s->tones; i++) filter(&s->eq[i], frame, channels);
  for (int i = 0; i < channels; i++) frame[i] *= s->gain;
  if (s->sound.compressor) squeeze(&s->compressor, frame, channels);
  for (int i = 0; i < s->stages; i++) filter(&s->stage[i], frame, channels);
  if (s->sound.limiter) {
    squeeze(&s->limiter, frame, channels);
    for (int i = 0; i < channels; i++) {
      double x = fabs(frame[i]), room = s->ceiling - s->bend;
      if (x > s->bend) frame[i] = copysign(s->bend + room * tanh((x - s->bend) / room), frame[i]);
    }
  }
  if (s->sound.mono && channels > 1) {
    double sum = 0;
    for (int i = 0; i < channels; i++) sum += frame[i];
    for (int i = 0; i < channels; i++) frame[i] = sum / channels;
  }
}

static void clear(Biquad *f) {
  memset(f->z1, 0, sizeof f->z1);
  memset(f->z2, 0, sizeof f->z2);
}

static void quiet(Stages *s) {
  for (int i = 0; i < s->tones; i++) clear(&s->eq[i]);
  for (int i = 0; i < s->stages; i++) clear(&s->stage[i]);
  s->compressor.gain = s->limiter.gain = 1;
}

// MARK: Voice

// Arrays of `delay` values, all in `memory`; the first three hold tables, the rest the sound so far.
typedef struct {
  int delay, hop, at, seen;
  bool on;
  double hit, width;
  double *memory, *window, *cos, *sin, *inL, *inR, *outL, *outR, *re, *im, *band, *level, *centre;
} Voice;

static bool makeVoice(Voice *v, double rate) {
  int n = v->delay = rate > 64000 ? 8192 : 4096;
  v->hop = n / 4;
  double *at = v->memory = calloc((size_t)n * 12, sizeof(double));
  if (!at) return false;
  double **parts[] = { &v->window, &v->cos, &v->sin, &v->band, &v->inL, &v->inR, &v->outL, &v->outR, &v->re, &v->im, &v->level, &v->centre };
  for (int i = 0; i < 12; i++, at += n) *parts[i] = at;
  for (int i = 0; i < n; i++) {
    double angle = 2 * PI * i / n;
    v->cos[i] = cos(angle);
    v->sin[i] = sin(angle);
    v->window[i] = .5 - .5 * v->cos[i];
  }
  for (int k = 0; k < n / 2; k++) {
    double hz = k * rate / n;
    v->band[k] = smooth(110, 190, hz) * (1 - smooth(9000, 13000, hz));
  }
  return true;
}

/** `blend` starts with the untouched song, for switching on while it plays; otherwise it starts silent. */
static void startVoice(Voice *v, bool blend) {
  memset(v->inL, 0, (size_t)v->delay * 8 * sizeof(double));
  v->at = 0;
  v->seen = blend ? 0 : v->delay + BLEND;
  v->hit = 0;
  v->width = -1;
  v->on = true;
}

static double length(double x, double y) { return sqrt(x * x + y * y); }

/** In-place complex FFT. Swapping the two arrays runs it backwards (unscaled). */
static void transform(const Voice *v, double *re, double *im) {
  int n = v->delay;
  for (int i = 1, j = 0; i < n; i++) {
    int bit = n >> 1;
    for (; j & bit; bit >>= 1) j ^= bit;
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
        double c = v->cos[k * step], s = v->sin[k * step];
        double a = re[j] * c + im[j] * s, b = im[j] * c - re[j] * s;
        re[j] = re[i] - a;
        im[j] = im[i] - b;
        re[i] += a;
        im[i] += b;
      }
    }
  }
}

static void lower(Voice *v, double amount) {
  int n = v->delay, rising = 0, bins = 0;
  double mid = 0, side = 0, *re = v->re, *im = v->im;
  // Both channels share one transform: bin k and its mirror hold left + i·right.
  for (int k = 1; k < n / 2; k++) {
    if (v->band[k] == 0) continue;
    double a = re[k], b = im[k], c = re[n - k], d = im[n - k];
    double m = length(a + c + b + d, b - d - a + c) / 4, s = length(a + c - b - d, b - d + a - c) / 4;
    mid += m * m;
    side += s * s;
    bins++;
    if (m > 2 * v->level[k] + 1e-7 * n) rising++;
    double target = 1 - smooth(.2, .8, s / (m + 1e-12));
    v->centre[k] += (target - v->centre[k]) * .7;
  }
  // A drum hit lifts most frequencies at once; a sung note lifts only its own.
  v->hit = fmax(smooth(.45, .7, (double)rising / bins), v->hit * .65);
  if (mid > 1e-9 * n) {
    double now = side / mid;
    v->width = v->width < 0 ? now : v->width + (now - v->width) * .02;
  }
  // With no stereo to go by, taking out the whole centre would leave almost nothing.
  double depth = amount * (.7 + .3 * smooth(2e-4, 4e-3, fmax(0, v->width)));
  for (int k = 1; k < n / 2; k++) {
    if (v->band[k] == 0) continue;
    double a = re[k], b = im[k], c = re[n - k], d = im[n - k];
    double mr = (a + c + b + d) / 4, mi = (b - d - a + c) / 4;
    double m = length(mr, mi), old = v->level[k];
    double held = m > old ? old / m : 1;
    double cut = depth * v->band[k] * v->centre[k] * (1 - v->hit * (1 - held));
    v->level[k] = old + (m - old) * (m > old ? .3 : .6);
    mr *= cut;
    mi *= cut;
    re[k] = a - mr + mi;
    im[k] = b - mi - mr;
    re[n - k] = c - mr - mi;
    im[n - k] = d + mi - mr;
  }
}

static void slice(Voice *v, double voice) {
  int n = v->delay;
  for (int i = 0; i < n; i++) {
    int from = (v->at + i) % n;
    v->re[i] = v->inL[from] * v->window[i];
    v->im[i] = v->inR[from] * v->window[i];
  }
  // Squared Hann windows a quarter apart add up to 1.5.
  double scale = 1 / 1.5;
  if (voice < 1) {
    transform(v, v->re, v->im);
    lower(v, 1 - voice * voice);
    transform(v, v->im, v->re);
    scale /= n;
  }
  for (int i = 0; i < n; i++) {
    int to = (v->at + i) % n;
    double w = v->window[i] * scale;
    v->outL[to] += v->re[i] * w;
    v->outR[to] += v->im[i] * w;
  }
}

static void sing(Voice *v, double *frame, int channels, double voice) {
  double left = frame[0], right = channels > 1 ? frame[1] : left;
  double wetL = v->outL[v->at], wetR = v->outR[v->at];
  v->outL[v->at] = v->outR[v->at] = 0;
  if (v->seen < v->delay + BLEND) {
    double wet = clamp((v->seen++ - v->delay) / (double)BLEND);
    wetL = left + (wetL - left) * wet;
    wetR = right + (wetR - right) * wet;
  }
  frame[0] = wetL;
  if (channels > 1) frame[1] = wetR;
  v->inL[v->at] = left;
  v->inR[v->at] = right;
  v->at = (v->at + 1) % v->delay;
  if (v->at % v->hop == 0) slice(v, clamp(voice));
}

// MARK: Chain

struct MintChain {
  double rate;
  int channels, remaining;
  uint32_t version;
  bool started, built;
  Stages active, previous;
  Voice voice;
};

MintChain *MintChainCreate(double rate, int channels) {
  if (!(rate > 0) || channels < 1 || channels > CHANNELS) return NULL;
  MintChain *chain = calloc(1, sizeof *chain);
  if (!chain) return NULL;
  chain->rate = rate;
  chain->channels = channels;
  if (channels <= 2 && !makeVoice(&chain->voice, rate)) {
    free(chain);
    return NULL;
  }
  return chain;
}

void MintChainFree(MintChain *chain) {
  if (chain) free(chain->voice.memory);
  free(chain);
}

void MintChainReset(MintChain *chain) {
  quiet(&chain->active);
  chain->remaining = 0;
  chain->voice.on = chain->started = false;
}

void MintChainProcess(MintChain *chain, const MintSound *sound, uint32_t version, double voice, float *const *samples, int stride, int frames) {
  int channels = chain->channels, ramp = (int)(chain->rate / 50);
  // Once on it stays until the next seek or song: dropping its short delay mid-song would be heard as a skip.
  if (voice < 1 && !chain->voice.on && chain->voice.memory) startVoice(&chain->voice, chain->started);
  if (!chain->built || (chain->version != version && !chain->remaining)) {
    if (chain->built && chain->started) {
      chain->previous = chain->active;
      chain->remaining = ramp;
    }
    build(&chain->active, sound, chain->rate);
    chain->version = version;
    chain->built = true;
  }
  chain->started = true;
  double frame[CHANNELS], old[CHANNELS];
  for (int at = 0; at < frames * stride; at += stride) {
    for (int i = 0; i < channels; i++) frame[i] = samples[i][at];
    if (chain->voice.on) sing(&chain->voice, frame, channels, voice);
    if (chain->remaining) memcpy(old, frame, sizeof old);
    apply(&chain->active, frame, channels);
    if (chain->remaining) {
      apply(&chain->previous, old, channels);
      for (int i = 0; i < channels; i++) frame[i] += (old[i] - frame[i]) * chain->remaining / ramp;
      chain->remaining--;
    }
    for (int i = 0; i < channels; i++) samples[i][at] = (float)frame[i];
  }
}
