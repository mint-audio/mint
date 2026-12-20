# iPhone builds

The iOS app builds on Expo's cloud (EAS) as an ad hoc, Release IPA for registered iPhones/iPads, using the existing Mint EAS project and Apple team. It does not submit to TestFlight or the App Store.

## Build in CI

**Actions → iOS EAS Build → Run workflow** (`.github/workflows/ios-eas.yml`). Nothing builds by itself. It typechecks `apps/mobile`, builds the `ios-production` profile with remote signing and refreshes the provisioning profile so newly registered devices are included. Open the install link from the run summary (the EAS build page) in Safari on your iPhone.

Repository configuration (already used by the earlier iOS setup):

| Kind | Name |
| --- | --- |
| Secret | `EXPO_TOKEN`, `IOS_ASC_API_KEY_P8`, `IOS_ASC_KEY_ID`, `IOS_ASC_ISSUER_ID` |
| Variable | `IOS_APPLE_TEAM_ID`, `IOS_APPLE_TEAM_TYPE` (`INDIVIDUAL`, `COMPANY_OR_ORGANIZATION` or `IN_HOUSE`) |

The app keeps the existing identity: bundle id `org.mintmusic.mobile` and EAS project `5a1e1df0-825c-4b34-8f29-21747fb78b97` (slug `mint`), so signing credentials carry over.

## New devices

Register with `npx eas-cli@27.5.0 device:create` (open the link in Safari on the phone), then rerun the workflow.

## Notes

iOS plays MP3 only, so the Mint server needs its MP3 compatibility service and a trusted HTTPS origin. Over-the-air updates are not configured for the rewritten app. People without a registered device can add the Mint website to their Home Screen.

## Try on a phone first

The lock screen buttons, equalizer and Sing mode for iPhone were written without a Mac: the sound code is tested on Linux, but the Swift and Objective-C have **not been compiled or run**. If the build stops, look at `apps/mobile/plugins/remote/MediaController.swift` and `apps/mobile/plugins/dsp/MintTap.m` first. Then check on a phone:

1. Next, previous, pause and the progress bar on the lock screen and on headphones, for at least three songs in a row with the screen off. One press must count once.
2. An equalizer preset and Sing, switched on while a song plays, then after a seek, a skip and a crossfade, and at another speed. Try both a download and a stream.
3. Headphones pulled out during a song and between two songs: the music pauses. Each pair, and the phone itself, keeps its own equalizer.
4. A song that can't load, and a lost connection halfway: Mint tries again or moves on.
5. Save Image from a shared lyric.
