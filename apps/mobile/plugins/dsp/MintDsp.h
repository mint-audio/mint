#import <stdbool.h>
#import <stdint.h>

// The iPhone's equalizer and Sing mode, in plain C so it can run on the audio thread and be tested anywhere
// (tests/MintDspTest.c). The same steps as MintDsp.java and MintVoice.java: change them together.

typedef struct {
  bool enabled, compressor, contour, mono, limiter, fading;
  double bands[10], preamp;
} MintSound;

typedef struct MintChain MintChain;

/** False when these settings would leave a song as it is. */
bool MintSoundChanges(const MintSound *sound);

/** NULL when it can't handle the format. */
MintChain *MintChainCreate(double rate, int channels);
void MintChainFree(MintChain *chain);

/** After a seek: forget the sound so far, keep the settings. */
void MintChainReset(MintChain *chain);

/**
 * Changes the samples in place. One pointer per channel; `stride` is the step from one sample to the next.
 * A new `version` means `sound` changed, which blends in over 20 ms. `voice` is how much of the singer to keep, 0 to 1.
 */
void MintChainProcess(MintChain *chain, const MintSound *sound, uint32_t version, double voice, float *const *samples, int stride, int frames);
