package expo.modules.audio.service

import android.app.PendingIntent
import android.content.Intent
import androidx.annotation.OptIn
import androidx.media3.common.util.UnstableApi
import androidx.media3.session.MediaSession
import androidx.media3.session.MediaSessionService
import expo.modules.audio.MintDevice
import org.json.JSONObject

/** Shows another device's song on the lock screen, with its buttons and volume keys. Media3 draws the notification. */
@OptIn(UnstableApi::class)
class MintDeviceService : MediaSessionService() {
  private lateinit var player: MintCarPlayer
  private var session: MediaSession? = null

  override fun onCreate() {
    super.onCreate()
    player = MintCarPlayer(this, MintDevice::tell)
    val builder = MediaSession.Builder(this, player).setId("MintDevice")
    packageManager.getLaunchIntentForPackage(packageName)?.let {
      builder.setSessionActivity(PendingIntent.getActivity(this, 0, it, PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE))
    }
    session = builder.build().also(::addSession)
    MintDevice.connect(this)
  }

  override fun onGetSession(controllerInfo: MediaSession.ControllerInfo) = session

  fun show(state: JSONObject) = player.show(state)

  /** Takes the song off the lock screen. The other device plays on. */
  fun finish() {
    session?.let(::removeSession)
    stopSelf()
  }

  override fun onTaskRemoved(rootIntent: Intent?) = finish()

  override fun onDestroy() {
    MintDevice.disconnect(this)
    session?.release()
    session = null
    player.release()
    super.onDestroy()
  }
}
