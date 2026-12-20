package expo.modules.audio.service

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.util.Log
import android.view.KeyEvent
import androidx.core.content.ContextCompat

/**
 * Play, pressed on a car or headphones while Mint is closed and was the last app to play. Android only asks this
 * receiver when no player is left to take the button; many cars also press play when the volume is turned up.
 */
class MintPlayButton : BroadcastReceiver() {
  override fun onReceive(context: Context, intent: Intent) {
    @Suppress("DEPRECATION")
    val key = intent.getParcelableExtra<KeyEvent>(Intent.EXTRA_KEY_EVENT) ?: return
    if (intent.action != Intent.ACTION_MEDIA_BUTTON || key.action != KeyEvent.ACTION_DOWN || key.repeatCount != 0) return
    if (key.keyCode != KeyEvent.KEYCODE_MEDIA_PLAY && key.keyCode != KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE &&
      key.keyCode != KeyEvent.KEYCODE_HEADSETHOOK) return
    try {
      ContextCompat.startForegroundService(context, Intent(context, MintCarService::class.java).setAction(MintCarService.ACTION_RESUME))
    } catch (e: IllegalStateException) {
      Log.w("MintPlayButton", "Android didn't let Mint start: ${e.message}")
    }
  }
}
