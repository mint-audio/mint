package expo.modules.audio

import android.content.Context
import android.media.AudioAttributes
import android.media.AudioDeviceCallback
import android.media.AudioDeviceInfo
import android.media.AudioManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import java.lang.ref.WeakReference

/**
 * Lock screen and notification buttons for Mint: previous and next go to the app's own queue
 * (not ±10 s seeks) and a heart toggles the like. Buttons reach JS as a "mintRemote" event on the
 * player that owns the lock screen; JS reports the liked state back with setMintLiked. The same event
 * says "output" when headphones, a speaker or a car came or went, for the sound remembered for it.
 */
object MintRemote {
  const val ACTION_LIKE = "audio.mint.action.LIKE"
  private val main = Handler(Looper.getMainLooper())
  @Volatile var player: WeakReference<AudioPlayer>? = null
  @Volatile var refresh: (() -> Unit)? = null
  /** null hides the heart (nothing to like, or signed out). */
  @Volatile var liked: Boolean? = null
    private set

  fun send(command: String) {
    val target = player?.get() ?: return
    main.post { target.emit("mintRemote", mapOf("command" to command)) }
  }

  fun setLiked(value: Boolean?) {
    liked = value
    main.post { refresh?.invoke() }
  }

  private val wireless = setOf(AudioDeviceInfo.TYPE_BLUETOOTH_A2DP, AudioDeviceInfo.TYPE_HEARING_AID, 26, 27, 30) // Bluetooth LE
  private val wired = setOf(AudioDeviceInfo.TYPE_WIRED_HEADSET, AudioDeviceInfo.TYPE_WIRED_HEADPHONES,
    AudioDeviceInfo.TYPE_USB_HEADSET, AudioDeviceInfo.TYPE_USB_DEVICE, AudioDeviceInfo.TYPE_AUX_LINE)
  private val music by lazy {
    AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_MEDIA).setContentType(AudioAttributes.CONTENT_TYPE_MUSIC).build()
  }
  private val changed = Runnable { send("output") }
  private var watched = false

  /** What music comes out of; null for the phone's own speaker. Asking once also starts the "output" reports. */
  @Synchronized fun output(context: Context): Map<String, String>? {
    val audio = context.applicationContext.getSystemService(Context.AUDIO_SERVICE) as AudioManager
    if (!watched) {
      watched = true
      audio.registerAudioDeviceCallback(object : AudioDeviceCallback() {
        override fun onAudioDevicesAdded(devices: Array<out AudioDeviceInfo>?) = later()
        override fun onAudioDevicesRemoved(devices: Array<out AudioDeviceInfo>?) = later()
        // Android needs a moment to move the music over.
        private fun later() {
          main.removeCallbacks(changed)
          main.postDelayed(changed, 500)
        }
      }, main)
    }
    val device = if (Build.VERSION.SDK_INT >= 33) audio.getAudioDevicesForAttributes(music).firstOrNull { it.type in wireless || it.type in wired }
      else audio.getDevices(AudioManager.GET_DEVICES_OUTPUTS).let { all -> all.firstOrNull { it.type in wireless } ?: all.firstOrNull { it.type in wired } }
    device ?: return null
    // Without a name of its own, Android gives the phone's.
    val name = device.productName?.toString()?.trim()?.takeIf { it.isNotEmpty() && it != Build.MODEL } ?: "Headphones"
    return mapOf("id" to (if (device.type in wireless) "wireless:" else "wired:") + name, "name" to name)
  }
}
