#import "MintTap.h"
#import "MintDsp.h"
#import <MediaToolbox/MediaToolbox.h>
#import <UIKit/UIKit.h>
#import <os/lock.h>

typedef struct {
  os_unfair_lock lock;
  MintSound sound;
  uint32_t version;
  double voice;
} Wanted;

@interface MintTap ()
- (Wanted *)wanted;
@end

// One per song. `wanted` lives in `owner`, which the tap keeps until it is finished.
typedef struct {
  void *owner;
  Wanted *wanted;
  MintChain *chain;
  bool interleaved;
  int channels;
  MintSound sound;
  uint32_t version;
  double voice;
} Deck;

static void tapInit(MTAudioProcessingTapRef tap, void *owner, void **storage) {
  Deck *deck = calloc(1, sizeof(Deck));
  if (deck) {
    deck->owner = owner;
    deck->wanted = [(__bridge MintTap *)owner wanted];
    os_unfair_lock_lock(&deck->wanted->lock);
    deck->sound = deck->wanted->sound;
    deck->version = deck->wanted->version;
    deck->voice = deck->wanted->voice;
    os_unfair_lock_unlock(&deck->wanted->lock);
  } else {
    CFRelease(owner);
  }
  *storage = deck;
}

static void tapFinalize(MTAudioProcessingTapRef tap) {
  Deck *deck = MTAudioProcessingTapGetStorage(tap);
  if (!deck) return;
  MintChainFree(deck->chain);
  CFRelease(deck->owner);
  free(deck);
}

static void tapPrepare(MTAudioProcessingTapRef tap, CMItemCount maxFrames, const AudioStreamBasicDescription *format) {
  Deck *deck = MTAudioProcessingTapGetStorage(tap);
  if (!deck) return;
  MintChainFree(deck->chain);
  deck->chain = NULL;
  // Anything else plays untouched.
  if (format->mFormatID != kAudioFormatLinearPCM || !(format->mFormatFlags & kAudioFormatFlagIsFloat) || format->mBitsPerChannel != 32) return;
  deck->interleaved = !(format->mFormatFlags & kAudioFormatFlagIsNonInterleaved);
  deck->channels = (int)format->mChannelsPerFrame;
  deck->chain = MintChainCreate(format->mSampleRate, deck->channels);
}

static void tapUnprepare(MTAudioProcessingTapRef tap) {
  Deck *deck = MTAudioProcessingTapGetStorage(tap);
  if (!deck) return;
  MintChainFree(deck->chain);
  deck->chain = NULL;
}

// The audio thread: no waiting and no memory allocation.
static void tapProcess(MTAudioProcessingTapRef tap, CMItemCount frames, MTAudioProcessingTapFlags flags,
                       AudioBufferList *buffers, CMItemCount *framesOut, MTAudioProcessingTapFlags *flagsOut) {
  if (MTAudioProcessingTapGetSourceAudio(tap, frames, buffers, flagsOut, NULL, framesOut) != noErr) {
    *framesOut = 0;
    return;
  }
  Deck *deck = MTAudioProcessingTapGetStorage(tap);
  if (!deck || !deck->chain) return;
  if (os_unfair_lock_trylock(&deck->wanted->lock)) {
    deck->sound = deck->wanted->sound;
    deck->version = deck->wanted->version;
    deck->voice = deck->wanted->voice;
    os_unfair_lock_unlock(&deck->wanted->lock);
  }
  float *samples[8];
  int channels = deck->channels;
  if (deck->interleaved) {
    if (buffers->mNumberBuffers < 1 || !buffers->mBuffers[0].mData) return;
    for (int i = 0; i < channels; i++) samples[i] = (float *)buffers->mBuffers[0].mData + i;
  } else {
    if ((int)buffers->mNumberBuffers < channels) return;
    for (int i = 0; i < channels; i++) {
      samples[i] = buffers->mBuffers[i].mData;
      if (!samples[i]) return;
    }
  }
  if (*flagsOut & kMTAudioProcessingTapFlag_StartOfStream) MintChainReset(deck->chain);
  MintChainProcess(deck->chain, &deck->sound, deck->version, deck->voice, samples, deck->interleaved ? channels : 1, (int)*framesOut);
}

@implementation MintTap {
  Wanted _wanted;
}

- (instancetype)init {
  if (self = [super init]) {
    _wanted.lock = OS_UNFAIR_LOCK_INIT;
    _wanted.voice = 1;
  }
  return self;
}

- (Wanted *)wanted { return &_wanted; }

- (double)voice {
  os_unfair_lock_lock(&_wanted.lock);
  double voice = _wanted.voice;
  os_unfair_lock_unlock(&_wanted.lock);
  return voice;
}

- (void)setVoice:(double)voice {
  os_unfair_lock_lock(&_wanted.lock);
  _wanted.voice = voice;
  os_unfair_lock_unlock(&_wanted.lock);
}

- (BOOL)configure:(NSString *)json error:(NSError **)error {
  NSDictionary *s = [NSJSONSerialization JSONObjectWithData:[json dataUsingEncoding:NSUTF8StringEncoding] options:0 error:error];
  if (!s) return NO;
  NSArray *bands = s[@"bands"];
  if (bands.count != 10) {
    if (error) *error = [NSError errorWithDomain:@"Mint" code:1 userInfo:nil];
    return NO;
  }
  MintSound sound = {
    .enabled = [s[@"enabled"] boolValue], .compressor = [s[@"compressor"] boolValue], .contour = [s[@"loudnessContour"] boolValue],
    .mono = [s[@"mono"] boolValue], .limiter = [s[@"limiter"] boolValue], .fading = [s[@"fading"] boolValue],
    .preamp = [s[@"preamp"] doubleValue],
  };
  for (int i = 0; i < 10; i++) sound.bands[i] = [bands[i] doubleValue];
  os_unfair_lock_lock(&_wanted.lock);
  _wanted.sound = sound;
  _wanted.version++;
  os_unfair_lock_unlock(&_wanted.lock);
  return YES;
}

- (void)attachTo:(AVPlayerItem *)item {
  if (item.status != AVPlayerItemStatusReadyToPlay || item.audioMix) return;
  os_unfair_lock_lock(&_wanted.lock);
  BOOL needed = _wanted.voice < 1 || MintSoundChanges(&_wanted.sound);
  os_unfair_lock_unlock(&_wanted.lock);
  if (!needed) return;
  AVAssetTrack *track = nil;
  for (AVPlayerItemTrack *candidate in item.tracks) {
    if ([candidate.assetTrack.mediaType isEqualToString:AVMediaTypeAudio]) track = candidate.assetTrack;
  }
  if (!track) return;

  MTAudioProcessingTapCallbacks callbacks = {
    .version = kMTAudioProcessingTapCallbacksVersion_0, .clientInfo = (void *)CFBridgingRetain(self),
    .init = tapInit, .finalize = tapFinalize, .prepare = tapPrepare, .unprepare = tapUnprepare, .process = tapProcess,
  };
  MTAudioProcessingTapRef tap = NULL;
  if (MTAudioProcessingTapCreate(kCFAllocatorDefault, &callbacks, kMTAudioProcessingTapCreationFlag_PostEffects, &tap) != noErr || !tap) {
    NSLog(@"Mint's sound settings can't reach this song");
    return;
  }
  AVMutableAudioMixInputParameters *input = [AVMutableAudioMixInputParameters audioMixInputParametersWithTrack:track];
  input.audioTapProcessor = tap;
  CFRelease(tap);
  AVMutableAudioMix *mix = [AVMutableAudioMix audioMix];
  mix.inputParameters = @[input];
  item.audioMix = mix;
}

+ (void)keepScreenOn:(BOOL)on {
  dispatch_async(dispatch_get_main_queue(), ^{ UIApplication.sharedApplication.idleTimerDisabled = on; });
}

@end
