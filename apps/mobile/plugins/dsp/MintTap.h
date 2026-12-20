#import <AVFoundation/AVFoundation.h>

NS_ASSUME_NONNULL_BEGIN

/** Mint's sound settings for one iPhone player, and the way into what it plays (see MintDsp.h). */
@interface MintTap : NSObject

/** How much of the singer to keep, 0 to 1. Works live. */
@property (nonatomic) double voice;

/** The same JSON as on Android. Works live. */
- (BOOL)configure:(NSString *)json error:(NSError **)error;

/** Joins a song once it is ready. Does nothing until a setting would change the sound. Main thread. */
- (void)attachTo:(nullable AVPlayerItem *)item NS_SWIFT_NAME(attach(to:));

+ (void)keepScreenOn:(BOOL)on NS_SWIFT_NAME(keepScreen(on:));

@end

NS_ASSUME_NONNULL_END
