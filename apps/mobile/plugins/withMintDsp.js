const { withDangerousMod } = require("expo/config-plugins");
const fs = require("node:fs");
const path = require("node:path");
const expoAudio = require("./expoAudio");

// Expo Audio 55.0.18 builds its players internally. Reapplied on every prebuild (including after npm ci),
// and fails loudly if the upstream hooks move.
module.exports = config => withDangerousMod(withDangerousMod(config, ["ios", ios]), ["android", mod => {
  const { src, patch } = expoAudio(mod, "android/src/main/java/expo/modules/audio");
  patch("AudioPlayer.kt", "  bufferDurationMs: Long = 0\n", `  bufferDurationMs: Long = 0,
  val mintDsp: MintDspProcessor = MintDspProcessor()
`);
  patch("AudioPlayer.kt", "ExoPlayer.Builder(context)",
    "ExoPlayer.Builder(context, MintDspProcessor.Renderers(context, mintDsp))");
  const playerClass = "    Class(AudioPlayer::class) {";
  patch("AudioModule.kt", playerClass, `${playerClass}
      Function("setMintDsp") { player: AudioPlayer, json: String ->
        player.mintDsp.configureDsp(json)
      }
`);
  // Added after the block above so that an already patched copy gains it too.
  const dspFunction = "        player.mintDsp.configureDsp(json)\n      }\n";
  patch("AudioModule.kt", dspFunction, `${dspFunction}
      Function("setMintVoice") { player: AudioPlayer, level: Double ->
        player.mintDsp.configureVoice(level)
      }

      Function("setMintScreenOn") { _: AudioPlayer, on: Boolean ->
        appContext.currentActivity?.let { activity ->
          activity.runOnUiThread {
            val flag = android.view.WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON
            if (on) activity.window.addFlags(flag) else activity.window.clearFlags(flag)
          }
        }
      }
`);
  // Gapless: one ExoPlayer plays from song to song without a break if it knows the next one.
  patch("AudioPlayer.kt", `  fun setMediaSource(source: MediaSource) {`, `  fun setMintNext(source: MediaSource?) {
    if (ref.mediaItemCount == 0) return
    ref.removeMediaItems(ref.currentMediaItemIndex + 1, ref.mediaItemCount)
    source?.let { ref.addMediaSource(it) }
  }

  fun setMediaSource(source: MediaSource) {`);
  patch("AudioPlayer.kt", `      override fun onMediaItemTransition(mediaItem: MediaItem?, reason: Int) {
`, `      override fun onMediaItemTransition(mediaItem: MediaItem?, reason: Int) {
        if (reason == Player.MEDIA_ITEM_TRANSITION_REASON_AUTO) {
          ref.removeMediaItems(0, ref.currentMediaItemIndex)
          sendPlayerUpdate(mapOf("mintNext" to true))
          return
        }
`);
  patch("AudioModule.kt", `      Function("play") { player: AudioPlayer ->`, `      Function("setMintNext") { player: AudioPlayer, source: AudioSource? ->
        runOnMain { player.setMintNext(createMediaItem(source)) }
      }

      Function("play") { player: AudioPlayer ->`);
  for (const name of ["MintDsp.java", "MintDspProcessor.java", "MintVoice.java"]) {
    fs.copyFileSync(path.join(__dirname, "dsp", name), path.join(src, name));
  }
  return mod;
}]);

// The iPhone's equalizer, Sing mode and awake screen (dsp/MintTap.m).
function ios(mod) {
  const { src, patch } = expoAudio(mod, "ios");
  for (const name of ["MintDsp.h", "MintDsp.m", "MintTap.h", "MintTap.m"]) {
    fs.copyFileSync(path.join(__dirname, "dsp", name), path.join(src, name));
  }
  patch("AudioPlayer.swift", `  private var audioProcessor: AudioTapProcessor?`, `  let mintTap = MintTap()
  private var audioProcessor: AudioTapProcessor?`);
  patch("AudioPlayer.swift", `  func currentStatus() -> [String: Any] {`, `  func mintAttach() {
    DispatchQueue.main.async { [weak self] in
      guard let self else { return }
      self.mintTap.attach(to: self.ref.currentItem)
    }
  }

  func currentStatus() -> [String: Any] {`);
  patch("AudioPlayer.swift", `        if status == .readyToPlay {
          self.updateStatus(with: [`, `        if status == .readyToPlay {
          self.mintAttach()
          self.updateStatus(with: [`);
  patch("AudioModule.swift", `    Class(AudioPlayer.self) {`, `    Class(AudioPlayer.self) {
      Function("setMintDsp") { (player: AudioPlayer, json: String) in
        try player.mintTap.configure(json)
        player.mintAttach()
      }

      Function("setMintVoice") { (player: AudioPlayer, level: Double) in
        player.mintTap.voice = level
        player.mintAttach()
      }

      Function("setMintScreenOn") { (_: AudioPlayer, on: Bool) in
        MintTap.keepScreen(on: on)
      }
`);
  return mod;
}
