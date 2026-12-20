package expo.modules.audio.service

import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Intent
import android.content.pm.ApplicationInfo
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.Process
import android.util.Log
import androidx.annotation.OptIn
import androidx.core.app.NotificationCompat
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat
import androidx.media3.common.MediaItem
import androidx.media3.common.MediaMetadata
import androidx.media3.common.util.UnstableApi
import androidx.media3.session.LibraryResult
import androidx.media3.session.MediaConstants
import androidx.media3.session.MediaLibraryService
import androidx.media3.session.MediaSession
import androidx.media3.session.MediaSession.MediaItemsWithStartPosition
import androidx.media3.session.SessionCommand
import androidx.media3.session.SessionError
import com.google.common.collect.ImmutableList
import com.google.common.util.concurrent.Futures
import com.google.common.util.concurrent.ListenableFuture
import com.google.common.util.concurrent.MoreExecutors
import com.google.common.util.concurrent.SettableFuture
import expo.modules.audio.MintCar
import expo.modules.audio.MintCarLists
import expo.modules.audio.MintRemote
import org.json.JSONArray
import org.json.JSONObject
import java.util.concurrent.ExecutionException

/**
 * Mint on the car screen: four tabs of music and the playing song. Android Auto stays connected for the whole
 * drive. A car on plain Bluetooth has its "Browse" button: Android's Bluetooth connects for one list or one song
 * and lets go at once, so a song it starts keeps this service going by itself (hold). So does the play button
 * with Mint closed (MintPlayButton). The lock screen keeps its own session in AudioControlsService.
 */
@OptIn(UnstableApi::class)
class MintCarService : MediaLibraryService(), MintCar.Screen {
  private lateinit var player: MintCarPlayer
  private var session: MediaLibrarySession? = null
  private val main = Handler(Looper.getMainLooper())
  private val release = Runnable(::letGo)
  private var bluetooth = false
  private var held = false
  private var playing = false

  override fun onCreate() {
    super.onCreate()
    player = MintCarPlayer(this) { op, arg ->
      if (bluetooth && (op == "open" || op == "search" || op == "resume")) hold()
      MintCar.tell(this, op, arg)
    }
    session = MediaLibrarySession.Builder(this, player, Library()).setId("MintCar").build()
    MintCar.connect(this)
  }

  override fun onGetSession(controllerInfo: MediaSession.ControllerInfo) = session

  // AudioControlsService shows the notification, and closing the app must not stop the car.
  override fun onUpdateNotification(session: MediaSession, startInForegroundRequired: Boolean) = Unit
  override fun onTaskRemoved(rootIntent: Intent?) {
    // Started over Bluetooth, but no longer playing there.
    if (held && MintRemote.output(this)?.get("id")?.startsWith("wireless:") != true) MintCar.tell(this, "pause")
  }

  override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
    when (intent?.action) {
      ACTION_HOLD -> foreground()
      ACTION_RESUME -> {
        foreground()
        MintCar.tell(this, "resume")
      }
      else -> return super.onStartCommand(intent, flags, startId)
    }
    return START_NOT_STICKY
  }

  /** Android allows this for a few seconds after a car or headphones asked for music. */
  private fun hold() {
    if (held) return
    try {
      ContextCompat.startForegroundService(this, Intent(this, MintCarService::class.java).setAction(ACTION_HOLD))
    } catch (e: IllegalStateException) {
      Log.w(TAG, "Playing only while the car is connected: ${e.message}")
    }
  }

  private fun foreground() {
    // The same notification as AudioControlsService, which fills in the song as soon as it plays.
    val manager = getSystemService(NotificationManager::class.java)
    if (Build.VERSION.SDK_INT >= 26 && manager.getNotificationChannel(CHANNEL) == null) {
      manager.createNotificationChannel(NotificationChannel(CHANNEL, CHANNEL, NotificationManager.IMPORTANCE_LOW))
    }
    if (!held) {
      val open = packageManager.getLaunchIntentForPackage(packageName)?.let {
        PendingIntent.getActivity(this, 0, it, PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE)
      }
      val notification = NotificationCompat.Builder(this, CHANNEL)
        .setSmallIcon(androidx.media3.session.R.drawable.media3_icon_circular_play)
        .setContentTitle("Starting your music").setContentIntent(open).setCategory(NotificationCompat.CATEGORY_TRANSPORT)
        .build()
      ServiceCompat.startForeground(this, CHANNEL.hashCode(), notification,
        if (Build.VERSION.SDK_INT >= 29) ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK else 0)
      held = true
    }
    if (!playing) releaseIn(START_MS)
  }

  private fun releaseIn(ms: Long) {
    main.removeCallbacks(release)
    main.postDelayed(release, ms)
  }

  private fun letGo() {
    main.removeCallbacks(release)
    if (!held) return
    held = false
    ServiceCompat.stopForeground(this, ServiceCompat.STOP_FOREGROUND_REMOVE)
    stopSelf()
    // A song still loaded in the open app keeps its notification.
    MintRemote.refresh?.invoke()
  }

  override fun onDestroy() {
    main.removeCallbacks(release)
    MintCar.disconnect(this, returns = bluetooth)
    session?.release()
    session = null
    player.release()
    super.onDestroy()
  }

  override fun show(state: JSONObject) {
    player.show(state)
    val now = state.optBoolean("playing")
    if (held && now != playing) if (now) main.removeCallbacks(release) else releaseIn(PAUSED_MS)
    playing = now
  }

  override fun notice(text: String) {
    session?.sendError(SessionError(SessionError.ERROR_UNKNOWN, text))
    // Nothing to play, or signed out.
    if (held && !playing) letGo()
  }

  override fun changed() {
    TABS.forEach { session?.notifyChildrenChanged(it.id, Int.MAX_VALUE, null) }
  }

  /** Android itself, a car or Mint. Other apps can't read someone's library. */
  private fun allowed(controller: MediaSession.ControllerInfo): Boolean {
    if (controller.uid == Process.myUid() || controller.isTrusted) return true
    return try {
      val app = packageManager.getApplicationInfo(controller.packageName, 0)
      app.uid == controller.uid &&
        (app.packageName == ANDROID_AUTO || app.flags and (ApplicationInfo.FLAG_SYSTEM or ApplicationInfo.FLAG_UPDATED_SYSTEM_APP) != 0)
    } catch (e: PackageManager.NameNotFoundException) {
      false
    }
  }

  private fun folder(id: String, title: String, icon: Uri? = null, extras: Bundle = Bundle.EMPTY) = MediaItem.Builder()
    .setMediaId(id)
    .setMediaMetadata(MediaMetadata.Builder().setTitle(title).setArtworkUri(icon).setExtras(extras)
      .setIsBrowsable(true).setIsPlayable(false).build())
    .build()

  private fun tab(tab: Tab) = folder(tab.id, tab.title,
    Uri.parse("android.resource://$packageName/drawable/${tab.icon}"),
    Bundle().apply {
      if (!tab.covers) return@apply
      putInt(MediaConstants.EXTRAS_KEY_CONTENT_STYLE_BROWSABLE, MediaConstants.EXTRAS_VALUE_CONTENT_STYLE_GRID_ITEM)
      putInt(MediaConstants.EXTRAS_KEY_CONTENT_STYLE_PLAYABLE, MediaConstants.EXTRAS_VALUE_CONTENT_STYLE_GRID_ITEM)
    })

  private fun item(row: JSONObject): MediaItem {
    val open = row.optBoolean("folder")
    return MediaItem.Builder()
      .setMediaId(row.getString("id"))
      .setMediaMetadata(MediaMetadata.Builder()
        .setTitle(row.getString("title"))
        .setSubtitle(row.optString("subtitle"))
        .setArtist(row.optString("subtitle"))
        .setArtworkUri(MintCarArt.uri(this, row.optString("art")))
        .setIsBrowsable(open).setIsPlayable(!open).build())
      .build()
  }

  private inner class Library : MediaLibrarySession.Callback {
    override fun onConnect(session: MediaSession, controller: MediaSession.ControllerInfo): MediaSession.ConnectionResult {
      // After a restart Android asks every music app for its last song. That would start Mint for nothing.
      val restart = controller.connectionHints.getBoolean("android.service.media.extra.RECENT")
      if (restart || !allowed(controller)) return MediaSession.ConnectionResult.reject()
      if (controller.uid == BLUETOOTH_UID) bluetooth = true
      return MediaSession.ConnectionResult.AcceptedResultBuilder(session)
        .setAvailableSessionCommands(MediaSession.ConnectionResult.DEFAULT_SESSION_AND_LIBRARY_COMMANDS.buildUpon()
          .remove(SessionCommand.COMMAND_CODE_LIBRARY_SEARCH)
          .remove(SessionCommand.COMMAND_CODE_LIBRARY_GET_SEARCH_RESULT)
          .build())
        .build()
    }

    override fun onGetLibraryRoot(session: MediaLibrarySession, browser: MediaSession.ControllerInfo, params: LibraryParams?):
      ListenableFuture<LibraryResult<MediaItem>> =
      Futures.immediateFuture(LibraryResult.ofItem(folder(ROOT, "Mint"), null))

    override fun onGetItem(session: MediaLibrarySession, browser: MediaSession.ControllerInfo, mediaId: String):
      ListenableFuture<LibraryResult<MediaItem>> = Futures.immediateFuture(when {
        mediaId == ROOT || mediaId.startsWith(PLAYLIST) -> LibraryResult.ofItem(folder(mediaId, "Mint"), null)
        else -> TABS.find { it.id == mediaId }?.let { LibraryResult.ofItem(tab(it), null) }
          ?: LibraryResult.ofError(SessionError.ERROR_BAD_VALUE)
      })

    override fun onGetChildren(session: MediaLibrarySession, browser: MediaSession.ControllerInfo, parentId: String,
      page: Int, pageSize: Int, params: LibraryParams?): ListenableFuture<LibraryResult<ImmutableList<MediaItem>>> {
      if (parentId == ROOT) {
        return Futures.immediateFuture(LibraryResult.ofItemList(slice(TABS, page, pageSize).map(::tab), params))
      }
      if (TABS.none { it.id == parentId } && !parentId.startsWith(PLAYLIST)) {
        return Futures.immediateFuture(LibraryResult.ofError(SessionError.ERROR_BAD_VALUE))
      }
      val result = SettableFuture.create<LibraryResult<ImmutableList<MediaItem>>>()
      val rows: ListenableFuture<JSONArray> = MintCar.children(this@MintCarService, parentId)
      if (browser.uid == BLUETOOTH_UID) {
        MintCarLists.markBrowsed(this@MintCarService)
        // The answer above is kept for the next time.
        MintCarLists.read(this@MintCarService, parentId)?.let { saved ->
          val all = List(saved.length()) { saved.getJSONObject(it) }
          return Futures.immediateFuture(LibraryResult.ofItemList(slice(all, page, pageSize).map(::item), params))
        }
      }
      rows.addListener({
        result.set(try {
          val found = rows.get()
          val all = List(found.length()) { found.getJSONObject(it) }
          LibraryResult.ofItemList(slice(all, page, pageSize).map(::item), params)
        } catch (e: ExecutionException) {
          val refused = e.cause as? MintCar.Refused
          LibraryResult.ofError(SessionError(
            if (refused?.signedOut == true) SessionError.ERROR_SESSION_AUTHENTICATION_EXPIRED else SessionError.ERROR_IO,
            refused?.message ?: "Couldn’t load this."))
        } catch (e: java.util.concurrent.CancellationException) {
          LibraryResult.ofError(SessionError.ERROR_SESSION_DISCONNECTED)
        })
      }, MoreExecutors.directExecutor())
      return result
    }

    // The ID is all MintCarPlayer needs; JS finds the songs.
    override fun onAddMediaItems(mediaSession: MediaSession, controller: MediaSession.ControllerInfo, mediaItems: MutableList<MediaItem>):
      ListenableFuture<MutableList<MediaItem>> = Futures.immediateFuture(mediaItems)

    // Play with nothing loaded: an empty choice carries on with the last queue.
    override fun onPlaybackResumption(mediaSession: MediaSession, controller: MediaSession.ControllerInfo):
      ListenableFuture<MediaItemsWithStartPosition> =
      Futures.immediateFuture(MediaItemsWithStartPosition(listOf(MediaItem.Builder().build()), 0, 0))
  }

  private class Tab(val id: String, val title: String, val icon: String, val covers: Boolean = false)

  companion object {
    const val ACTION_RESUME = "audio.mint.action.RESUME"
    private const val ACTION_HOLD = "audio.mint.action.HOLD"
    private const val TAG = "MintCarService"
    /** AudioControlsService's, so both show one notification. */
    private const val CHANNEL = "expo_audio_channel"
    /** Process.BLUETOOTH_UID, which older phones have without a name. */
    private const val BLUETOOTH_UID = 1002
    /** Time to start Mint and load a song, and how long a paused one waits for play. */
    private const val START_MS = 45_000L
    private const val PAUSED_MS = 10 * 60_000L
    private const val ROOT = "mint"
    private const val PLAYLIST = "playlist:"
    private const val ANDROID_AUTO = "com.google.android.projection.gearhead"
    /** Four is the most a car shows. The IDs match src/features/car/library.ts. */
    private val TABS = listOf(
      Tab("liked", "Liked Songs", "media3_icon_heart_filled"),
      Tab("playlists", "Playlists", "media3_icon_album", covers = true),
      Tab("stations", "Stations", "media3_icon_radio", covers = true),
      Tab("downloads", "Downloads", "media3_icon_check_circle_filled"),
    )

    private fun <T> slice(all: List<T>, page: Int, size: Int): List<T> {
      val from = page.toLong() * size
      return if (from >= all.size) emptyList() else all.subList(from.toInt(), minOf(all.size.toLong(), from + size).toInt())
    }
  }
}
