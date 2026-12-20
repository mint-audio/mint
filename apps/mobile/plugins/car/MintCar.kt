package expo.modules.audio

import android.content.Context
import android.os.Handler
import android.os.Looper
import com.facebook.react.ReactApplication
import com.facebook.react.ReactInstanceEventListener
import com.facebook.react.bridge.Arguments
import com.facebook.react.bridge.ReactContext
import com.facebook.react.jstasks.HeadlessJsTaskConfig
import com.facebook.react.jstasks.HeadlessJsTaskContext
import com.google.common.util.concurrent.ListenableFuture
import com.google.common.util.concurrent.MoreExecutors
import com.google.common.util.concurrent.SettableFuture
import org.json.JSONArray
import org.json.JSONObject
import java.util.concurrent.CancellationException
import java.util.concurrent.ExecutionException

/**
 * Connects the car screen (service/MintCarService.kt) to Mint's own code in src/features/car.
 * The music, the queue and the sign-in all live in JS, so the car only asks and shows. JS starts
 * on the first request, without opening the app. Everything here runs on the main thread.
 */
object MintCar {
  /** What the service does with news from JS. Null while no car is connected. */
  interface Screen {
    fun show(state: JSONObject)
    fun notice(text: String)
    fun changed()
  }

  class Refused(message: String, val signedOut: Boolean) : Exception(message)

  private const val TASK = "MintCar"
  private const val ANSWER_MS = 30_000L
  /** Over Bluetooth a car comes back for every list and song, so JS waits this long for it. */
  private const val RETURN_MS = 60_000L
  private val main = Handler(Looper.getMainLooper())
  private val waiting = mutableListOf<Map<String, Any?>>()
  private val answers = mutableMapOf<Int, SettableFuture<JSONArray>>()
  private var emit: ((Map<String, Any?>) -> Unit)? = null
  private var started = false
  private var nextId = 1
  /** What JS last reported, for a car that has come back. */
  private var last: JSONObject? = null
  private val leave = Runnable(::end)
  private var leaving = false

  @Volatile var screen: Screen? = null
    private set

  fun connect(target: Screen) {
    main.removeCallbacks(leave)
    leaving = false
    screen = target
    last?.let(target::show)
  }

  fun disconnect(target: Screen, returns: Boolean = false) {
    if (screen !== target) return
    screen = null
    if (!returns || !started) return end()
    leaving = true
    main.postDelayed(leave, RETURN_MS)
  }

  private fun end() {
    leaving = false
    last = null
    waiting.clear()
    answers.values.toList().forEach { it.cancel(false) }
    answers.clear()
    // While JS is still starting, ready() ends it, or serves a car that has come back.
    val send = emit ?: return
    emit = null
    started = false
    send(event("end", "", 0))
  }

  /** A song to play or a button to press. */
  fun tell(context: Context, op: String, arg: String = "") = send(context, event(op, arg, 0))

  /** The rows inside a list. */
  fun children(context: Context, parent: String): ListenableFuture<JSONArray> {
    val id = nextId++
    val app = context.applicationContext
    val answer = SettableFuture.create<JSONArray>()
    answers[id] = answer
    answer.addListener({
      try {
        MintCarLists.save(app, parent, answer.get().toString())
      } catch (e: ExecutionException) {
        // Signed out: the rows it kept are nobody's now.
        if ((e.cause as? Refused)?.signedOut == true) MintCarLists.clear(app)
      } catch (e: CancellationException) {
        // The car left.
      }
    }, MoreExecutors.directExecutor())
    main.postDelayed({ reply(id, null, "Mint isn’t responding.", false) }, ANSWER_MS)
    send(context, event("children", parent, id))
    return answer
  }

  private fun event(op: String, arg: String, id: Int) = mapOf<String, Any?>("op" to op, "arg" to arg, "id" to id)

  private fun send(context: Context, event: Map<String, Any?>) {
    emit?.let { return it(event) }
    waiting.add(event)
    if (!started) start(context)
  }

  private fun start(context: Context) {
    val host = (context.applicationContext as? ReactApplication)?.reactHost ?: return
    started = true
    // No time limit: the task lasts as long as the car is connected, which also keeps JS timers running.
    fun run(react: ReactContext) = main.post {
      HeadlessJsTaskContext.getInstance(react).startTask(HeadlessJsTaskConfig(TASK, Arguments.createMap(), 0, true))
    }
    host.currentReactContext?.let { run(it); return }
    host.addReactInstanceEventListener(object : ReactInstanceEventListener {
      override fun onReactContextInitialized(context: ReactContext) {
        host.removeReactInstanceEventListener(this)
        run(context)
      }
    })
    host.start()
  }

  // From JS.

  fun ready(send: (Map<String, Any?>) -> Unit) = main.post {
    if (screen == null && !leaving) {
      started = false
      return@post send(event("end", "", 0))
    }
    emit = send
    waiting.toList().also { waiting.clear() }.forEach(send)
  }

  fun answer(id: Int, rows: String?, error: String?, signedOut: Boolean) = main.post { reply(id, rows, error, signedOut) }

  fun state(json: String) = main.post {
    if (emit == null) return@post
    last = JSONObject(json).also { screen?.show(it) }
  }

  fun notice(text: String) = main.post { screen?.notice(text) }

  fun changed() = main.post { screen?.changed() }

  private fun reply(id: Int, rows: String?, error: String?, signedOut: Boolean) {
    val answer = answers.remove(id) ?: return
    if (rows != null) answer.set(JSONArray(rows))
    else answer.setException(Refused(error ?: "Couldn’t load this.", signedOut))
  }
}
