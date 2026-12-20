package expo.modules.audio

import android.content.Context
import android.content.Intent
import android.os.Handler
import android.os.Looper
import com.facebook.react.ReactApplication
import com.facebook.react.bridge.Arguments
import com.facebook.react.jstasks.HeadlessJsTaskConfig
import com.facebook.react.jstasks.HeadlessJsTaskContext
import expo.modules.audio.service.MintDeviceService
import org.json.JSONObject

/**
 * The lock screen while another device plays the music (service/MintDeviceService.kt). JS says what to
 * show and carries out the buttons, see src/features/devices/lockScreen.ts. Runs on the main thread.
 */
object MintDevice {
  private const val TASK = "MintDevice"
  private val main = Handler(Looper.getMainLooper())
  private var state: JSONObject? = null
  private var service: MintDeviceService? = null
  private var emit: ((Map<String, Any?>) -> Unit)? = null

  /** null when no other device is playing. */
  fun show(context: Context, json: String?, send: (Map<String, Any?>) -> Unit) = main.post {
    emit = send
    state = json?.let(::JSONObject)
    val current = service
    val next = state
    when {
      next == null -> current?.finish()
      current != null -> current.show(next)
      else -> try {
        context.startService(Intent(context, MintDeviceService::class.java))
      } catch (e: IllegalStateException) {
        // Android starts nothing from the background; the app shows it when it is open again.
        tell("end", "")
      }
    }
  }

  fun tell(op: String, arg: String) {
    emit?.invoke(mapOf("op" to op, "arg" to arg))
  }

  fun connect(target: MintDeviceService) {
    service = target
    // Keeps JS timers running behind the lock screen, for the live connection. JS ends it on "end".
    val react = (target.applicationContext as? ReactApplication)?.reactHost?.currentReactContext
    react?.let { HeadlessJsTaskContext.getInstance(it).startTask(HeadlessJsTaskConfig(TASK, Arguments.createMap(), 0, true)) }
    state?.let(target::show) ?: target.finish()
  }

  fun disconnect(target: MintDeviceService) {
    if (service !== target) return
    service = null
    tell("end", "")
  }
}
