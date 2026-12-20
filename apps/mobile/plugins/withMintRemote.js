const { withDangerousMod } = require("expo/config-plugins");
const fs = require("node:fs");
const path = require("node:path");
const expoAudio = require("./expoAudio");

// Expo Audio 55.0.18 shows only ±10 s seek buttons on the lock screen and removes previous/next.
// Mint turns them into previous/next on its own queue and, on Android, adds a like button. It also pauses when the
// headphones or car disconnect. Reapplied on every prebuild; fails loudly if the upstream code moves.
module.exports = config => withDangerousMod(withDangerousMod(config, ["ios", ios]), ["android", mod => {
  const { src, patch } = expoAudio(mod, "android/src/main/java/expo/modules/audio");
  fs.copyFileSync(path.join(__dirname, "remote", "MintRemote.kt"), path.join(src, "MintRemote.kt"));

  // JS: which player owns the lock screen, and the liked state.
  patch("AudioModule.kt", `      Function("setActiveForLockScreen") { ref: AudioPlayer, active: Boolean, metadata: Metadata?, options: AudioLockScreenOptions? ->
        runOnMain {`, `      Function("setActiveForLockScreen") { ref: AudioPlayer, active: Boolean, metadata: Metadata?, options: AudioLockScreenOptions? ->
        if (active) MintRemote.player = java.lang.ref.WeakReference(ref)
        runOnMain {`);
  // On the module itself: inside Class(AudioPlayer::class) JS would never find it.
  patch("AudioModule.kt", `
    Class(AudioPlayer::class) {`, `
    Function("setMintLiked") { liked: Boolean? -> MintRemote.setLiked(liked) }

    Class(AudioPlayer::class) {`);

  patch("AudioModule.kt", `    OnCreate {`, `    Function("mintOutput") { MintRemote.output(context) }

    OnCreate {`);

  // Headphones or car gone: pause instead of carrying on through the phone's speaker. The app is told too,
  // because between two songs it would otherwise start the next one.
  patch("AudioPlayer.kt", `    .setAudioAttributes(AudioAttributes.DEFAULT, false)`, `    .setAudioAttributes(AudioAttributes.DEFAULT, false)
    .setHandleAudioBecomingNoisy(true)`);
  patch("AudioPlayer.kt", `      override fun onIsLoadingChanged(isLoading: Boolean) {`, `      override fun onPlayWhenReadyChanged(playWhenReady: Boolean, reason: Int) {
        if (!playWhenReady && reason == Player.PLAY_WHEN_READY_CHANGE_REASON_AUDIO_BECOMING_NOISY) MintRemote.send("pause")
      }

      override fun onIsLoadingChanged(isLoading: Boolean) {`);

  // Bluetooth reads the song from the player itself, not from the notification; without this a car says "Not Provided".
  patch("AudioPlayer.kt", `  fun setActiveForLockScreen(active: Boolean, metadata: Metadata? = null, options: AudioLockScreenOptions? = null) {
    if (active) {
      this.metadata = metadata`, `  private fun mintDescribe() {
    val song = metadata ?: return
    val item = ref.currentMediaItem ?: return
    val described = androidx.media3.common.MediaMetadata.Builder()
      .setTitle(song.title).setArtist(song.artist).setAlbumTitle(song.albumTitle)
      .setArtworkUri(song.artworkUrl?.let { expo.modules.audio.service.MintCarArt.uri(context, it.toString()) })
      .build()
    // The same sound under a new name, so it plays on.
    if (item.mediaMetadata != described) {
      ref.replaceMediaItem(ref.currentMediaItemIndex, item.buildUpon().setMediaMetadata(described).build())
    }
  }

  fun setActiveForLockScreen(active: Boolean, metadata: Metadata? = null, options: AudioLockScreenOptions? = null) {
    if (active) {
      this.metadata = metadata
      mintDescribe()`);
  patch("AudioPlayer.kt", `    ref.setMediaSource(source)
    ref.prepare()`, `    ref.setMediaSource(source)
    if (isActiveForLockScreen) mintDescribe()
    ref.prepare()`);
  // Only the player on the lock screen is a player to Android. Each one had a session of its own, without a song,
  // and a car could pick the DJ's voice or the next song's.
  patch("AudioPlayer.kt", `  internal var mediaSession: MediaSession = buildBasicMediaSession(context, ref)`, `  internal var mediaSession: MediaSession? = null`);
  patch("AudioPlayer.kt", `    mediaSession.release()
    mediaSession = buildBasicMediaSession(context, ref)`, `    mediaSession?.release()
    mediaSession = null`);
  patch("AudioPlayer.kt", `      mediaSession.release()
      if (isActiveForLockScreen)`, `      mediaSession?.release()
      if (isActiveForLockScreen)`);
  patch("service/AudioControlsService.kt", `        player.mediaSession.release()`, `        player.mediaSession?.release()`);
  // Nothing plays any more, so no notification stays behind.
  patch("service/AudioControlsService.kt", `    currentPlayer?.assignBasicMediaSession()
`, `    currentPlayer?.assignBasicMediaSession()
    hideNotification()
`);

  // Media session (lock screen, Android 13+ notification, Bluetooth controllers).
  const cb = "service/AudioMediaSessionCallback.kt";
  patch(cb, `            .add(SessionCommand(AudioControlsService.ACTION_SEEK_FORWARD, Bundle.EMPTY))`,
    `            .add(SessionCommand(AudioControlsService.ACTION_SEEK_FORWARD, Bundle.EMPTY))
            .add(SessionCommand(expo.modules.audio.MintRemote.ACTION_LIKE, Bundle.EMPTY))`);
  patch(cb, `        session.player.seekTo(session.player.currentPosition + AudioControlsService.SEEK_INTERVAL_MS)`,
    `        expo.modules.audio.MintRemote.send("next")`);
  patch(cb, `        session.player.seekTo(session.player.currentPosition - AudioControlsService.SEEK_INTERVAL_MS)`,
    `        expo.modules.audio.MintRemote.send("previous")
      }
      expo.modules.audio.MintRemote.ACTION_LIKE -> {
        expo.modules.audio.MintRemote.send("like")`);
  // Next and previous keys on headphones, steering wheels and car stereos. Holding one counts once.
  patch(cb, `  override fun onCustomCommand(`, `  override fun onMediaButtonEvent(
    session: MediaSession,
    controllerInfo: MediaSession.ControllerInfo,
    intent: android.content.Intent
  ): Boolean {
    @Suppress("DEPRECATION")
    val key = intent.getParcelableExtra<android.view.KeyEvent>(android.content.Intent.EXTRA_KEY_EVENT)
    val command = when (key?.keyCode) {
      android.view.KeyEvent.KEYCODE_MEDIA_NEXT -> "next"
      android.view.KeyEvent.KEYCODE_MEDIA_PREVIOUS -> "previous"
      else -> return super.onMediaButtonEvent(session, controllerInfo, intent)
    }
    if (key?.repeatCount == 0) expo.modules.audio.MintRemote.send(command)
    return true
  }

  override fun onCustomCommand(`);
  // Stop, from headphones or a car, would end the song natively, which looks just like a song that broke.
  patch(cb, `  override fun onConnect(`, `  override fun onPlayerCommandRequest(
    session: MediaSession,
    controller: MediaSession.ControllerInfo,
    playerCommand: Int
  ): Int {
    if (playerCommand != Player.COMMAND_STOP) return super.onPlayerCommandRequest(session, controller, playerCommand)
    expo.modules.audio.MintRemote.send("pause")
    return SessionResult.RESULT_ERROR_NOT_SUPPORTED
  }

  override fun onConnect(`);
  // Android hands these keys to whichever player started last, which can be the DJ's voice.
  patch("AudioUtils.kt", `    .setId("ExpoAudioBasicMediaSession_\${player.hashCode()}")`, `    .setId("ExpoAudioBasicMediaSession_\${player.hashCode()}")
    .setCallback(expo.modules.audio.service.AudioMediaSessionCallback())`);

  // Notification service: icons, the like button, older-Android notification actions.
  const svc = "service/AudioControlsService.kt";
  patch(svc, `        ACTION_SEEK_FORWARD -> currentPlayerRef.seekTo(currentPlayerRef.currentPosition + SEEK_INTERVAL_MS)
        ACTION_SEEK_BACKWARD -> currentPlayerRef.seekTo(currentPlayerRef.currentPosition - SEEK_INTERVAL_MS)`,
  `        ACTION_SEEK_FORWARD -> expo.modules.audio.MintRemote.send("next")
        ACTION_SEEK_BACKWARD -> expo.modules.audio.MintRemote.send("previous")
        expo.modules.audio.MintRemote.ACTION_LIKE -> expo.modules.audio.MintRemote.send("like")`);
  patch(svc, `CommandButton.Builder(CommandButton.ICON_SKIP_BACK_10)
          .setDisplayName("Seek Backward")`, `CommandButton.Builder(CommandButton.ICON_PREVIOUS)
          .setDisplayName("Previous")`);
  patch(svc, `CommandButton.Builder(CommandButton.ICON_SKIP_FORWARD_10)
          .setDisplayName("Seek Forward")`, `CommandButton.Builder(CommandButton.ICON_NEXT)
          .setDisplayName("Next")`);
  patch(svc, `    session.setCustomLayout(mediaButtons)`, `    expo.modules.audio.MintRemote.liked?.let { liked ->
      mediaButtons.add(
        CommandButton.Builder(if (liked) CommandButton.ICON_HEART_FILLED else CommandButton.ICON_HEART_UNFILLED)
          .setDisplayName(if (liked) "Remove from Liked Songs" else "Add to Liked Songs")
          .setEnabled(true)
          .setSessionCommand(SessionCommand(expo.modules.audio.MintRemote.ACTION_LIKE, Bundle.EMPTY))
          .setSlots(CommandButton.SLOT_OVERFLOW)
          .build()
      )
    }
    session.setCustomLayout(mediaButtons)`);
  patch(svc, `            androidx.media3.session.R.drawable.media3_icon_skip_back,
            "Seek Backward",`, `            androidx.media3.session.R.drawable.media3_icon_previous,
            "Previous",`);
  patch(svc, `            androidx.media3.session.R.drawable.media3_icon_skip_forward,
            "Seek Forward",`, `            androidx.media3.session.R.drawable.media3_icon_next,
            "Next",`);
  patch(svc, `    builder.setStyle(style)
    return builder.build()`, `    if (Build.VERSION.SDK_INT <= Build.VERSION_CODES.S_V2) {
      expo.modules.audio.MintRemote.liked?.let { liked ->
        builder.addAction(NotificationCompat.Action(
          if (liked) androidx.media3.session.R.drawable.media3_icon_heart_filled else androidx.media3.session.R.drawable.media3_icon_heart_unfilled,
          if (liked) "Remove from Liked Songs" else "Add to Liked Songs",
          buildActionPendingIntent(expo.modules.audio.MintRemote.ACTION_LIKE)))
      }
    }
    builder.setStyle(style)
    return builder.build()`);
  // A crossfade hands the lock screen to the next player: one notification updated in place, and the old
  // session ends only once the new one is showing. Upstream removes it and starts again, which flickers.
  patch(svc, `    get() = currentPlayer?.hashCode() ?: CHANNEL_ID.hashCode()`, `    get() = CHANNEL_ID.hashCode()`);
  patch(svc, `    appContext?.mainQueue?.launch {
      val playbackListener = playbackListener ?: return@launch
      currentPlayer?.ref?.removeListener(playbackListener)
    }

    playbackListener = null
    currentPlayer?.isActiveForLockScreen = false
    hideNotification()
`, `    val previousPlayer = currentPlayer
    val previousListener = playbackListener
    appContext?.mainQueue?.launch {
      previousListener?.let { previousPlayer?.ref?.removeListener(it) }
    }

    playbackListener = null
    currentPlayer?.isActiveForLockScreen = false
    if (player == null) hideNotification()
`);
  patch(svc, `    if (player != null) {
      mediaSession?.release()
`, `    if (player != null) {
      val previousSession = mediaSession
`);
  patch(svc, `          .setCallback(AudioMediaSessionCallback())
          .build()`, `          .setCallback(AudioMediaSessionCallback())
          .setId("Mint_\${player.id}")
          .build()`);
  patch(svc, `        // Initial update now that session exists
        postOrStartForegroundNotification(startInForeground = false)`, `        // Initial update now that session exists
        postOrStartForegroundNotification(startInForeground = false)
        previousSession?.let {
          context.mainExecutor.execute {
            removeSession(it)
            it.release()
          }
        }`);
  // A song without a cover must not keep the last one's.
  patch(svc, `    if (player == currentPlayer) {
      currentMetadata = metadata`, `    if (metadata?.artworkUrl == null) {
      artworkLoadJob?.cancel()
      currentArtwork = null
      currentArtworkUrl = null
    }
    if (player == currentPlayer) {
      currentMetadata = metadata`);
  patch(svc, `  fun unregisterPlayer() {`, `  fun mintRefresh() {
    val player = currentPlayer ?: return
    updateSessionCustomLayout(player.ref.isPlaying)
    postOrStartForegroundNotification(startInForeground = false)
  }

  fun unregisterPlayer() {`);
  patch(svc, `  override fun onCreate() {
    super.onCreate()`, `  override fun onCreate() {
    super.onCreate()
    val self = java.lang.ref.WeakReference(this)
    expo.modules.audio.MintRemote.refresh = { self.get()?.mintRefresh() }`);
  return mod;
}]);

function ios(mod) {
  const { src, patch, replace } = expoAudio(mod, "ios");
  replace("MediaController.swift", path.join(__dirname, "remote", "MediaController.swift"), "skipForwardCommand.preferredIntervals = [10.0]");
  patch("AudioModule.swift", `    Name("ExpoAudio")`, `    Name("ExpoAudio")

    Function("mintOutput") { () -> [String: String]? in
      MediaController.output()
    }`);

  // A song that can't be loaded, or breaks off halfway, only shows on the item. Mint then tries it again or moves on.
  patch("AudioPlayer.swift", `      "playbackState": statusToString(status: ref.status),`,
    `      "playbackState": ref.currentItem?.status == .failed ? "failed" : statusToString(status: ref.status),`);
  patch("AudioPlayer.swift", `  private func setupPublisher() {
    ref.publisher(for: \\.currentItem?.status)
      .sink { [weak self] status in
        guard let self, let status else {
          return
        }
`, `  private func setupPublisher() {
    NotificationCenter.default.publisher(for: .AVPlayerItemFailedToPlayToEndTime)
      .sink { [weak self] notice in
        guard let self, let item = notice.object as? AVPlayerItem, item === self.ref.currentItem else {
          return
        }
        self.updateStatus(with: ["playbackState": "failed"])
      }
      .store(in: &cancellables)

    ref.publisher(for: \\.currentItem?.status)
      .sink { [weak self] status in
        guard let self, let status else {
          return
        }
        if status == .failed {
          self.updateStatus(with: [:])
        }
`);
  return mod;
}
