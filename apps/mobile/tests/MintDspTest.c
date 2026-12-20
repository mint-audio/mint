// cc -x c plugins/dsp/MintDsp.m tests/MintDspTest.c -lm (run by plugins.test.mjs). The same checks as MintDspTest.java.
#include "../plugins/dsp/MintDsp.h"
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define RATE 48000
static const double PI = 3.14159265358979323846;
static float left[RATE * 3], right[RATE * 3];

#define near(actual, expected, tolerance) do { \
  double a_ = (actual), e_ = (expected); \
  if (!(fabs(a_ - e_) <= (tolerance))) { printf("line %d: expected %f, got %f\n", __LINE__, e_, a_); exit(1); } } while (0)

static double db(double x) { return 20 * log10(x + 1e-9); }

/** Runs both channels in uneven pieces, as a phone does. */
static void play(MintChain *chain, const MintSound *sound, double voice, int from, int to) {
  for (int at = from; at < to;) {
    int frames = at + 471 < to ? 471 : to - at;
    float *samples[] = { left + at, right + at };
    MintChainProcess(chain, sound, 1, voice, samples, 1, frames);
    at += frames;
  }
}

static double response(double hz, MintSound sound) {
  MintChain *chain = MintChainCreate(RATE, 2);
  for (int i = 0; i < RATE; i++) { left[i] = sin(i * 2 * PI * hz / RATE); right[i] = 0; }
  play(chain, &sound, 1, 0, RATE);
  MintChainFree(chain);
  double power = 0;
  for (int i = 0; i < RATE; i++) {
    near(right[i], 0, 0);
    if (i >= RATE / 2) power += left[i] * left[i];
  }
  return 10 * log10(4 * power / RATE);
}

/** Loudness change in dB of one tone in a song with a centred voice and bass and an instrument on each side. */
static double sung(double hz, double voice) {
  MintSound none = {0};
  MintChain *chain = MintChainCreate(RATE, 2);
  for (int i = 0; i < RATE * 3; i++) {
    double t = 2 * PI * i / RATE, middle = .1 * sin(440 * t) + .1 * sin(60 * t);
    left[i] = middle + .1 * sin(1000 * t);
    right[i] = middle + .1 * sin(1500 * t);
  }
  play(chain, &none, voice, 0, RATE * 3);
  MintChainFree(chain);
  double a = 0, b = 0;
  for (int i = RATE; i < RATE * 3; i++) {
    double t = 2 * PI * i / RATE;
    a += left[i] * cos(hz * t);
    b += left[i] * sin(hz * t);
  }
  return db(hypot(a, b) / RATE / .1);
}

int main(void) {
  MintSound flat = { .enabled = true }, off = { .limiter = true, .preamp = -6 };
  near(MintSoundChanges(&off), 0, 0);
  near(MintSoundChanges(&flat), 0, 0);
  near(MintSoundChanges(&(MintSound){ .enabled = true, .preamp = -6 }), 1, 0);
  near(MintSoundChanges(&(MintSound){ .fading = true }), 1, 0);
  near(MintChainCreate(RATE, 12) == NULL, 1, 0);

  const double tones[] = { 60, 440, 1000 };
  for (int i = 0; i < 3; i++) near(sung(tones[i], .9999), 0, .01);
  near(sung(440, .5), -12, .5);
  near(sung(60, 0), 0, .5);
  near(sung(1000, 0), 0, 1.5);
  if (sung(440, 0) > -45) { puts("The voice is still there"); return 1; }

  MintSound boost = { .enabled = true };
  boost.bands[5] = 6;
  near(response(1000, (MintSound){ .enabled = true, .preamp = -6 }), -6, .001);
  near(response(1000, boost), 0, .001);
  near(response(20, boost), -6, .01);
  near(response(20, (MintSound){ .contour = true }), 2, .05);
  near(response(22000, (MintSound){ .contour = true }), .5, .05);

  // Interleaved, with one press of Mono.
  MintChain *mono = MintChainCreate(RATE, 2);
  float pair[] = { 1, 0 }, *both[] = { pair, pair + 1 };
  MintChainProcess(mono, &(MintSound){ .mono = true, .fading = true }, 1, 1, both, 2, 1);
  near(pair[0], .5 * pow(10, -3.1 / 20), .00001);
  near(pair[1], pair[0], 0);
  MintChainFree(mono);

  MintChain *limited = MintChainCreate(22050, 1);
  MintSound limit = { .limiter = true };
  for (int i = 0; i <= 22050; i++) {
    float x = i ? i % 2 ? -4 : 4 : .4f, *one[] = { &x };
    MintChainProcess(limited, &limit, 1, 1, one, 1, 1);
    if (!i) near(x, .4f, 0);
    else if (!(fabsf(x) > .82 && fabsf(x) <= pow(10, -.3 / 20) + 1e-6)) { printf("limiter let %f through\n", x); return 1; }
  }
  MintChainFree(limited);

  // A new setting blends in without a jump, also together with the voice, and a seek starts clean.
  MintChain *live = MintChainCreate(RATE, 2);
  float last = 1;
  for (int i = 0; i < RATE / 10; i++) {
    float a = 1, b = 1, *samples[] = { &a, &b };
    MintChainProcess(live, i < RATE / 20 ? &flat : &(MintSound){ .enabled = true, .preamp = -20 }, i < RATE / 20 ? 1 : 2, 1, samples, 1, 1);
    near(a, last, .002);
    last = a;
  }
  near(last, .1, .0001);
  MintChainReset(live);
  float a = 0, b = 0, *samples[] = { &a, &b };
  MintChainProcess(live, &boost, 3, .5, samples, 1, 1);
  near(a, 0, 0);
  MintChainFree(live);
  return 0;
}
