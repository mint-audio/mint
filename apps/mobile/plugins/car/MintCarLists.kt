package expo.modules.audio

import android.content.Context
import org.json.JSONArray
import java.io.File
import java.io.IOException
import java.security.MessageDigest

/**
 * The last rows of each list, kept on the phone. Over Bluetooth a car waits three seconds for a list, which is
 * less than Mint may need to start and ask the server. src/services/client.ts deletes the folder on sign-out.
 */
object MintCarLists {
  private const val FOLDER = "car-lists"
  private const val BROWSED = "browsed"
  private const val MAX_FILES = 200

  private fun folder(context: Context) = File(context.cacheDir, FOLDER)

  private fun file(context: Context, list: String) = File(folder(context),
    MessageDigest.getInstance("SHA-256").digest(list.toByteArray()).joinToString("") { "%02x".format(it) })

  @Synchronized fun read(context: Context, list: String): JSONArray? = try {
    JSONArray(file(context, list).readText())
  } catch (e: Exception) {
    null
  }

  @Synchronized fun save(context: Context, list: String, rows: String) {
    try {
      val file = file(context, list)
      folder(context).mkdirs()
      val part = File(folder(context), "${file.name}.part")
      part.writeText(rows)
      part.renameTo(file)
      folder(context).listFiles()?.filter { it.name != BROWSED }
        ?.sortedByDescending(File::lastModified)?.drop(MAX_FILES)?.forEach(File::delete)
    } catch (e: IOException) {
      // A full phone: the car asks Mint itself.
    }
  }

  /** Somebody looked inside Mint from a car, so the songs in the playlists are worth keeping too. */
  @Synchronized fun markBrowsed(context: Context) {
    folder(context).mkdirs()
    try { File(folder(context), BROWSED).createNewFile() } catch (e: IOException) { /* Only the first songs stay slow. */ }
  }

  fun browsed(context: Context) = File(folder(context), BROWSED).exists()

  @Synchronized fun clear(context: Context) {
    folder(context).deleteRecursively()
  }
}
