package expo.modules.audio

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.support.v4.media.MediaMetadataCompat
import android.support.v4.media.session.MediaSessionCompat
import android.support.v4.media.session.PlaybackStateCompat
import android.util.Log
import androidx.core.app.NotificationCompat
import androidx.core.content.ContextCompat
import androidx.media.app.NotificationCompat.MediaStyle
import androidx.mediarouter.media.MediaRouter
import com.google.android.gms.cast.Cast
import com.google.android.gms.cast.CastMediaControlIntent
import com.google.android.gms.cast.MediaInfo
import com.google.android.gms.cast.MediaLoadRequestData
import com.google.android.gms.cast.MediaMetadata
import com.google.android.gms.cast.MediaSeekOptions
import com.google.android.gms.cast.MediaStatus
import com.google.android.gms.cast.framework.CastContext
import com.google.android.gms.cast.framework.CastOptions
import com.google.android.gms.cast.framework.CastSession
import com.google.android.gms.cast.framework.OptionsProvider
import com.google.android.gms.cast.framework.SessionManagerListener
import com.google.android.gms.cast.framework.SessionProvider
import com.google.android.gms.cast.framework.media.CastMediaOptions
import com.google.android.gms.cast.framework.media.RemoteMediaClient
import com.google.android.gms.common.images.WebImage
import org.json.JSONObject

/** Google's library creates this by the name in the manifest. The plain receiver plays any link. */
class MintCastOptions : OptionsProvider {
  override fun getCastOptions(context: Context): CastOptions = CastOptions.Builder()
    .setReceiverApplicationId(CastMediaControlIntent.DEFAULT_MEDIA_RECEIVER_APPLICATION_ID)
    // Mint shows its own notification, whose next and previous go to Mint's queue.
    .setCastMediaOptions(CastMediaOptions.Builder().setNotificationOptions(null).setMediaSessionEnabled(false).build())
    // The queue lives in the app, so a speaker can't be picked up again after the app was closed.
    .setResumeSavedSession(false)
    .setEnableReconnectionService(false)
    .setStopReceiverApplicationWhenEndingSession(true)
    .build()

  override fun getAdditionalSessionProviders(context: Context): List<SessionProvider>? = null
}

/**
 * Google Cast speakers and TVs for src/features/devices/cast.ts. JS keeps the queue and sends one song at a time;
 * this finds speakers, passes the buttons on and tells JS what the speaker does. Everything runs on the main thread.
 */
object MintCast : SessionManagerListener<CastSession> {
  private val main = Handler(Looper.getMainLooper())
  private var emit: ((Map<String, Any?>) -> Unit)? = null
  private var app: Context? = null
  private var cast: CastContext? = null
  private var router: MediaRouter? = null
  private var searching = false
  private var session: CastSession? = null
  private var client: RemoteMediaClient? = null
  /** The song JS sent last, and the one the speaker has taken. Reports about an older one are dropped. */
  private var sent = 0
  private var taken = -1

  private val found = object : MediaRouter.Callback() {
    override fun onRouteAdded(router: MediaRouter, route: MediaRouter.RouteInfo) = speakers()
    override fun onRouteRemoved(router: MediaRouter, route: MediaRouter.RouteInfo) = speakers()
    override fun onRouteChanged(router: MediaRouter, route: MediaRouter.RouteInfo) = speakers()
  }
  private val progress = RemoteMediaClient.ProgressListener { _, _ -> status() }
  private val changes = object : RemoteMediaClient.Callback() {
    override fun onStatusUpdated() = status()
  }
  private val volumes = object : Cast.Listener() {
    override fun onVolumeChanged() {
      session?.let { send("volume", "volume" to it.volume) }
    }
  }

  private fun send(kind: String, vararg fields: Pair<String, Any?>) {
    emit?.invoke(mapOf("kind" to kind, *fields))
  }

  private fun onMain(work: () -> Unit) = main.post {
    try { work() } catch (e: Exception) { Log.w("MintCast", "Speaker: ${e.message}") }
  }

  /** Looks for speakers while the Devices list is open. Phones without Google Play find none. */
  fun search(context: Context, on: Boolean, events: (Map<String, Any?>) -> Unit) = onMain {
    emit = events
    searching = on
    if (!on) { router?.removeCallback(found); return@onMain }
    app = context.applicationContext
    if (cast != null) return@onMain look()
    CastContext.getSharedInstance(context.applicationContext, ContextCompat.getMainExecutor(context)).addOnSuccessListener {
      if (cast == null) {
        cast = it
        it.sessionManager.addSessionManagerListener(this, CastSession::class.java)
        router = MediaRouter.getInstance(context.applicationContext)
      }
      if (searching) look()
    }
  }

  private fun look() {
    val selector = cast?.mergedSelector ?: return
    router?.addCallback(selector, found, MediaRouter.CALLBACK_FLAG_REQUEST_DISCOVERY)
    speakers()
  }

  private fun routes(): List<MediaRouter.RouteInfo> {
    val selector = cast?.mergedSelector ?: return emptyList()
    return router?.routes.orEmpty().filter { !it.isDefault && it.isEnabled && it.matchesSelector(selector) }
  }

  private fun speakers() = send("speakers", "speakers" to routes().map {
    mapOf("id" to it.id, "name" to it.name, "tv" to (it.deviceType == MediaRouter.RouteInfo.DEVICE_TYPE_TV))
  })

  /** Google's library opens the session once its route is chosen. */
  fun connect(id: String) = onMain {
    val route = routes().find { it.id == id }
    if (route == null) send("ended", "failed" to true) else router?.selectRoute(route)
  }

  fun disconnect() = onMain { cast?.sessionManager?.endCurrentSession(true) }

  fun load(json: String) = onMain {
    val song = JSONObject(json)
    val client = client ?: return@onMain send("ended", "failed" to false)
    val token = song.getInt("token")
    sent = token
    val details = MediaMetadata(MediaMetadata.MEDIA_TYPE_MUSIC_TRACK)
    details.putString(MediaMetadata.KEY_TITLE, song.getString("title"))
    details.putString(MediaMetadata.KEY_ARTIST, song.optString("artist"))
    song.optString("album").takeIf { it.isNotEmpty() }?.let { details.putString(MediaMetadata.KEY_ALBUM_TITLE, it) }
    song.optString("art").takeIf { it.startsWith("http") }?.let { details.addImage(WebImage(Uri.parse(it))) }
    val info = MediaInfo.Builder(song.getString("url")).setStreamType(MediaInfo.STREAM_TYPE_BUFFERED)
      .setContentType(song.getString("type")).setMetadata(details).build()
    client.load(MediaLoadRequestData.Builder().setMediaInfo(info).setAutoplay(song.getBoolean("play"))
      .setCurrentTime((song.getDouble("position") * 1000).toLong()).build()).setResultCallback { result ->
      if (token != sent) return@setResultCallback
      if (result.status.isSuccess) { taken = token; status() } else send("status", "token" to token, "state" to "failed")
    }
    app?.let { MintCastService.show(it, song.getString("title"), session?.castDevice?.friendlyName, true) }
  }

  fun play() = onMain { client?.play() }
  fun pause() = onMain { client?.pause() }
  fun seek(seconds: Double) = onMain { client?.seek(MediaSeekOptions.Builder().setPosition((seconds * 1000).toLong()).build()) }
  fun volume(level: Double) = onMain { session?.volume = level.coerceIn(0.0, 1.0) }

  /** A button on Mint's notification. */
  fun press(command: String) = onMain { send("press", "command" to command) }

  private fun status() {
    val client = client ?: return
    val status = client.mediaStatus ?: return
    if (taken != sent) return
    val state = when (status.playerState) {
      MediaStatus.PLAYER_STATE_PLAYING -> "playing"
      MediaStatus.PLAYER_STATE_PAUSED -> "paused"
      MediaStatus.PLAYER_STATE_IDLE -> when (status.idleReason) {
        MediaStatus.IDLE_REASON_FINISHED -> "ended"
        MediaStatus.IDLE_REASON_ERROR -> "failed"
        MediaStatus.IDLE_REASON_NONE -> return
        else -> "taken"
      }
      else -> "buffering"
    }
    val token = taken
    // An ending is told once.
    if (state == "ended" || state == "failed" || state == "taken") taken = -1
    send("status", "token" to token, "state" to state, "position" to client.approximateStreamPosition / 1000.0,
      "duration" to client.streamDuration.coerceAtLeast(0) / 1000.0)
    if (state == "playing" || state == "paused") MintCastService.playing(state == "playing")
  }

  private fun begin(session: CastSession) {
    this.session = session
    taken = -1
    client = session.remoteMediaClient?.also {
      it.registerCallback(changes)
      it.addProgressListener(progress, 500)
    }
    session.addCastListener(volumes)
    app?.let { MintCastService.show(it, "Mint", session.castDevice?.friendlyName, false) }
    send("started", "name" to (session.castDevice?.friendlyName ?: "Speaker"), "volume" to session.volume)
  }

  private fun end(failed: Boolean) {
    client?.unregisterCallback(changes)
    client?.removeProgressListener(progress)
    session?.removeCastListener(volumes)
    client = null
    session = null
    taken = -1
    MintCastService.stop()
    send("ended", "failed" to failed)
  }

  override fun onSessionStarted(session: CastSession, id: String) = begin(session)
  override fun onSessionStartFailed(session: CastSession, error: Int) = end(true)
  override fun onSessionEnded(session: CastSession, error: Int) = end(false)
  override fun onSessionStarting(session: CastSession) {}
  override fun onSessionEnding(session: CastSession) {}
  override fun onSessionResuming(session: CastSession, id: String) {}
  // A short loss of Wi-Fi. The library goes on with the same session by itself.
  override fun onSessionResumed(session: CastSession, wasSuspended: Boolean) {}
  override fun onSessionResumeFailed(session: CastSession, error: Int) = end(false)
  override fun onSessionSuspended(session: CastSession, reason: Int) {}
}

/**
 * Keeps Mint awake while a speaker plays, so it can send the next song with the phone locked. Its notification has the
 * buttons, and belongs to a media session because Android 13 hides other notifications until someone allows them.
 */
class MintCastService : Service() {
  private lateinit var session: MediaSessionCompat

  override fun onBind(intent: Intent?): IBinder? = null

  override fun onCreate() {
    super.onCreate()
    here = this
    session = MediaSessionCompat(this, "MintCast")
    session.setCallback(object : MediaSessionCompat.Callback() {
      override fun onPlay() { if (!playing) MintCast.press("toggle") }
      override fun onPause() { if (playing) MintCast.press("toggle") }
      override fun onSkipToNext() { MintCast.press("next") }
      override fun onSkipToPrevious() { MintCast.press("previous") }
    })
    session.isActive = true
    foreground()
  }

  override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
    intent?.getStringExtra("press")?.let { MintCast.press(it) }
    foreground()
    if (!wanted) stopSelf()
    return START_NOT_STICKY
  }

  private fun foreground() {
    try { startForeground(ID, build()) }
    catch (e: IllegalStateException) { Log.w("MintCast", "Speaker service: ${e.message}") }
  }

  /** The queue goes with the app. */
  override fun onTaskRemoved(rootIntent: Intent?) {
    MintCast.disconnect()
    super.onTaskRemoved(rootIntent)
  }

  override fun onDestroy() {
    if (here === this) here = null
    session.release()
    super.onDestroy()
  }

  private fun build(): Notification {
    session.setMetadata(MediaMetadataCompat.Builder()
      .putString(MediaMetadataCompat.METADATA_KEY_TITLE, title)
      .putString(MediaMetadataCompat.METADATA_KEY_ARTIST, "On $speaker").build())
    session.setPlaybackState(PlaybackStateCompat.Builder()
      .setActions(PlaybackStateCompat.ACTION_PLAY or PlaybackStateCompat.ACTION_PAUSE or PlaybackStateCompat.ACTION_PLAY_PAUSE or
        PlaybackStateCompat.ACTION_SKIP_TO_NEXT or PlaybackStateCompat.ACTION_SKIP_TO_PREVIOUS)
      .setState(if (playing) PlaybackStateCompat.STATE_PLAYING else PlaybackStateCompat.STATE_PAUSED, PlaybackStateCompat.PLAYBACK_POSITION_UNKNOWN, 1f)
      .build())
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
      (getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager)
        .createNotificationChannel(NotificationChannel(CHANNEL, "Playing on a speaker", NotificationManager.IMPORTANCE_LOW))
    }
    fun press(command: String) = PendingIntent.getService(this, command.hashCode(),
      Intent(this, MintCastService::class.java).putExtra("press", command).setAction(command),
      PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
    val builder = NotificationCompat.Builder(this, CHANNEL)
      .setSmallIcon(android.R.drawable.ic_media_play)
      .setContentTitle(title)
      .setContentText("On $speaker")
      .setOngoing(true)
      .setSilent(true)
      .setVisibility(NotificationCompat.VISIBILITY_PUBLIC)
      .setStyle(MediaStyle().setMediaSession(session.sessionToken).setShowActionsInCompactView(0, 1, 2))
      .addAction(android.R.drawable.ic_media_previous, "Previous", press("previous"))
      .addAction(if (playing) android.R.drawable.ic_media_pause else android.R.drawable.ic_media_play, if (playing) "Pause" else "Play", press("toggle"))
      .addAction(android.R.drawable.ic_media_next, "Next", press("next"))
    packageManager.getLaunchIntentForPackage(packageName)?.let {
      builder.setContentIntent(PendingIntent.getActivity(this, 0, it, PendingIntent.FLAG_IMMUTABLE))
    }
    return builder.build()
  }

  companion object {
    private const val ID = 7301
    private const val CHANNEL = "mint-speaker"
    private var title = "Mint"
    private var speaker = ""
    private var playing = false
    /** The service now showing. Null from the moment it is told to stop. */
    private var here: MintCastService? = null
    private var wanted = false

    fun show(context: Context, song: String, name: String?, on: Boolean) {
      title = song
      speaker = name ?: "your speaker"
      playing = on
      wanted = true
      here?.let { return it.foreground() }
      // Refused when the app isn't on screen.
      try { ContextCompat.startForegroundService(context, Intent(context, MintCastService::class.java)) }
      catch (e: IllegalStateException) { Log.w("MintCast", "Speaker service: ${e.message}") }
    }

    fun playing(on: Boolean) {
      if (playing == on) return
      playing = on
      here?.foreground()
    }

    /** Android ends the app if a service is stopped before it could show itself, so one still starting stops itself. */
    fun stop() {
      wanted = false
      here?.stopSelf()
      here = null
    }
  }
}
