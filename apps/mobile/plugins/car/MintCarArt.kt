package expo.modules.audio.service

import android.content.ContentProvider
import android.content.ContentValues
import android.content.Context
import android.net.Uri
import android.os.ParcelFileDescriptor
import java.io.File
import java.io.FileNotFoundException
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL
import java.security.MessageDigest
import java.util.Collections

/**
 * Covers for the car, which only opens content:// addresses. Only covers Mint has listed can be
 * opened, by a hash of their address. src/services/client.ts deletes the folder on sign-out.
 */
class MintCarArt : ContentProvider() {
  override fun onCreate() = true

  override fun openFile(uri: Uri, mode: String): ParcelFileDescriptor {
    val name = uri.lastPathSegment.orEmpty()
    if (mode != "r" || !NAME.matches(name)) throw FileNotFoundException()
    val folder = File(context!!.cacheDir, FOLDER)
    val file = File(folder, name)
    if (!file.exists()) {
      val address = covers[name] ?: throw FileNotFoundException()
      folder.mkdirs()
      val part = File.createTempFile(name, ".part", folder)
      try {
        fetch(address, part)
        if (!part.renameTo(file)) throw FileNotFoundException()
      } catch (e: IOException) {
        throw FileNotFoundException()
      } finally {
        part.delete()
      }
      folder.listFiles()?.sortedByDescending(File::lastModified)?.drop(MAX_FILES)?.forEach(File::delete)
    }
    return ParcelFileDescriptor.open(file, ParcelFileDescriptor.MODE_READ_ONLY)
  }

  private fun fetch(address: String, to: File) {
    // A downloaded song's cover, saved by src/services/client.ts.
    if (address.startsWith("file://")) {
      File(Uri.parse(address).path!!).copyTo(to, overwrite = true)
      return
    }
    val connection = URL(address).openConnection() as HttpURLConnection
    connection.connectTimeout = 10_000
    connection.readTimeout = 10_000
    try {
      if (connection.responseCode != 200 || connection.contentType?.startsWith("image/") != true) throw IOException("No cover")
      connection.inputStream.use { input ->
        to.outputStream().use { output ->
          val buffer = ByteArray(16 * 1024)
          var total = 0
          while (true) {
            val read = input.read(buffer)
            if (read < 0) break
            total += read
            if (total > MAX_BYTES) throw IOException("Cover too large")
            output.write(buffer, 0, read)
          }
        }
      }
    } finally {
      connection.disconnect()
    }
  }

  override fun getType(uri: Uri) = "image/*"
  override fun query(uri: Uri, projection: Array<String>?, selection: String?, args: Array<String>?, sort: String?) = null
  override fun insert(uri: Uri, values: ContentValues?) = null
  override fun delete(uri: Uri, selection: String?, args: Array<String>?) = 0
  override fun update(uri: Uri, values: ContentValues?, selection: String?, args: Array<String>?) = 0

  companion object {
    private const val FOLDER = "car-art"
    private const val MAX_BYTES = 8 * 1024 * 1024
    private const val MAX_FILES = 300
    private val NAME = Regex("[0-9a-f]{64}")
    private val covers: MutableMap<String, String> = Collections.synchronizedMap(
      object : LinkedHashMap<String, String>() {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<String, String>) = size > 2000
      })

    fun uri(context: Context, address: String): Uri? {
      if (!address.startsWith("https://") && !address.startsWith("http://") &&
        !address.startsWith("file://")) return null
      val name = MessageDigest.getInstance("SHA-256").digest(address.toByteArray()).joinToString("") { "%02x".format(it) }
      covers[name] = address
      return Uri.parse("content://${context.packageName}.carart/$name")
    }
  }
}
