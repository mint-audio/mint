package audio.mint.mobile

import android.app.ActivityManager
import android.app.Application
import android.app.ApplicationExitInfo
import android.os.Build
import org.json.JSONArray
import org.json.JSONObject
import java.io.File

/**
 * Notes hard crashes in `mint-crashes.json` so the next start can report them: JavaScript can't see a
 * crash that ends the app. Java and Kotlin errors are written as they happen; native crashes, freezes
 * and memory kills come from Android's own record of why the app last stopped (Android 11 and later).
 */
object MintCrash {
  private const val FILE = "mint-crashes.json"
  private const val MAX = 5

  fun install(app: Application) {
    try { if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) readExits(app) } catch (_: Throwable) { }
    val before = Thread.getDefaultUncaughtExceptionHandler()
    Thread.setDefaultUncaughtExceptionHandler { thread, error ->
      try {
        val root = generateSequence(error) { it.cause }.take(10).last()
        add(app, "${root.javaClass.simpleName}: ${root.message ?: "no message"}", "Thread: ${thread.name}\n${error.stackTraceToString()}")
        prefs(app).edit().putInt("pid", android.os.Process.myPid()).commit()
      } catch (_: Throwable) { }
      before?.uncaughtException(thread, error)
    }
  }

  private fun prefs(app: Application) = app.getSharedPreferences("mint-crash", 0)

  @Synchronized private fun add(app: Application, title: String, stack: String) {
    val file = File(app.filesDir, FILE)
    val list = try { JSONArray(file.readText()) } catch (_: Throwable) { JSONArray() }
    if (list.length() >= MAX) return
    list.put(JSONObject().put("title", title.take(300)).put("stack", stack.take(5500)))
    file.writeText(list.toString())
  }

  @androidx.annotation.RequiresApi(Build.VERSION_CODES.R)
  private fun readExits(app: Application) {
    val prefs = prefs(app)
    val last = prefs.getLong("seen", 0)
    val exits = app.getSystemService(ActivityManager::class.java).getHistoricalProcessExitReasons(null, 0, MAX)
      .filter { it.timestamp > last && it.processName == app.packageName }
    if (exits.isEmpty()) return
    prefs.edit().putLong("seen", exits.maxOf { it.timestamp }).commit()
    for (exit in exits.sortedBy { it.timestamp }) when (exit.reason) {
      // Already written by the handler above, with its stack.
      ApplicationExitInfo.REASON_CRASH -> if (prefs.getInt("pid", -1) != exit.pid) add(app, "The app crashed", exit.description.orEmpty())
      ApplicationExitInfo.REASON_CRASH_NATIVE -> {
        val (title, stack) = try { exit.traceInputStream?.use { Tombstone(it.readBytes()).read() } } catch (_: Throwable) { null } ?: ("" to "")
        add(app, title.ifEmpty { "Native crash: ${exit.description ?: "unknown"}" }, stack)
      }
      ApplicationExitInfo.REASON_ANR -> {
        val trace = try { exit.traceInputStream?.use { it.bufferedReader().readText() } } catch (_: Throwable) { null }.orEmpty()
        val start = trace.indexOf("\"main\"")
        add(app, "The app stopped responding", if (start < 0) exit.description.orEmpty() else trace.substring(start).substringBefore("\n\n"))
      }
      // Being closed in the background for memory is normal; losing the screen someone is looking at is not.
      ApplicationExitInfo.REASON_LOW_MEMORY -> if (exit.importance <= ActivityManager.RunningAppProcessInfo.IMPORTANCE_FOREGROUND)
        add(app, "Android closed the app to free memory", "Memory in use: ${exit.pss / 1024} MB")
    }
  }

  /** Reads what a person needs from Android's native crash report (tombstone.proto): why, and where. */
  private class Tombstone(private val data: ByteArray) {
    private fun fields(from: Int, to: Int, each: (field: Int, number: Long, start: Int, end: Int) -> Unit) {
      var at = from
      fun varint(): Long { var out = 0L; var shift = 0; while (true) { val b = data[at++].toInt(); out = out or ((b and 127).toLong() shl shift); if (b and 128 == 0) return out; shift += 7 } }
      while (at < to) {
        val tag = varint().toInt()
        when (tag and 7) {
          0 -> each(tag ushr 3, varint(), 0, 0)
          1 -> at += 8
          2 -> { val size = varint().toInt(); each(tag ushr 3, 0, at, at + size); at += size }
          5 -> at += 4
          else -> return
        }
      }
    }
    private fun text(start: Int, end: Int) = String(data, start, end - start)

    fun read(): Pair<String, String> {
      var crashed = 0L; var signal = ""; var abort = ""
      val stacks = HashMap<Long, List<String>>(); val names = HashMap<Long, String>()
      fields(0, data.size) { field, number, start, end -> when (field) {
        6 -> crashed = number
        10 -> fields(start, end) { f, _, s, e -> if (f == 2) signal = text(s, e) }
        14 -> abort = text(start, end)
        16 -> { // threads: id to thread
          var id = 0L
          fields(start, end) { f, n, s, e -> if (f == 1) id = n else if (f == 2) {
            val frames = ArrayList<String>()
            fields(s, e) { g, _, gs, ge -> if (g == 2) names[id] = text(gs, ge) else if (g == 4 && frames.size < 40) {
              var name = ""; var file = ""; var pc = 0L
              fields(gs, ge) { h, v, hs, he -> when (h) { 1 -> pc = v; 4 -> name = text(hs, he); 6 -> file = text(hs, he) } }
              frames += "  at ${name.ifEmpty { "0x" + pc.toString(16) }} (${file.substringAfterLast('/')})"
            } }
            stacks[id] = frames
          } }
        }
      } }
      val why = abort.lineSequence().firstOrNull { it.isNotBlank() }
      return "Native crash: ${why ?: signal}" to listOf("Thread: ${names[crashed]}  Signal: $signal", abort, stacks[crashed].orEmpty().joinToString("\n")).filter { it.isNotBlank() }.joinToString("\n")
    }
  }
}
