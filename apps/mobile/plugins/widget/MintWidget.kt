package expo.modules.audio

import android.app.Activity
import android.app.PendingIntent
import android.appwidget.AppWidgetManager
import android.appwidget.AppWidgetProvider
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.BitmapShader
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Matrix
import android.graphics.Paint
import android.graphics.Shader
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.view.View
import android.widget.RemoteViews
import androidx.media3.session.R as Media

/**
 * The home screen widget: the song on the lock screen, with play, next and like. It is told what to show
 * by AudioControlsService. Nothing is stored; Android itself keeps the last picture while Mint is closed.
 * Everything here runs on the main thread, except takeResume.
 */
class MintWidget : AppWidgetProvider() {
  override fun onUpdate(context: Context, manager: AppWidgetManager, ids: IntArray) {
    manager.updateAppWidget(ids, draw(context))
  }

  private data class Song(val title: String?, val artist: String?, val playing: Boolean, val liked: Boolean?)

  companion object {
    private const val COVER = 240
    private const val RESUME_MS = 30_000L
    private val MINT = Color.rgb(0x1F, 0x3A, 0x30)
    private val main = Handler(Looper.getMainLooper())
    /** Null while no song is loaded: the buttons then open Mint. */
    private var song: Song? = null
    private var artwork: Bitmap? = null
    private var look: Look? = null
    @Volatile private var resumeAt = 0L

    fun show(context: Context, title: String?, artist: String?, art: Bitmap?, playing: Boolean) {
      val next = Song(title, artist, playing, MintRemote.liked)
      if (next == song && art === artwork) return
      song = next
      artwork = art
      update(context) { manager, ids -> manager.updateAppWidget(ids, draw(context)) }
    }

    /** Playback ended. The song stays on the widget, ready to open. */
    fun stop(context: Context) {
      song = null
      artwork = null
      look = null
      update(context) { manager, ids ->
        manager.partiallyUpdateAppWidget(ids, views(context).apply { buttons(this, null) })
      }
    }

    /** Signed out: the last song is nobody else's business. */
    fun clear(context: Context) = main.post {
      song = null
      artwork = null
      look = null
      update(context) { manager, ids -> manager.updateAppWidget(ids, draw(context)) }
    }

    /** True once after Play opened Mint, so it carries on by itself. Old taps don't count. */
    fun takeResume(): Boolean {
      val asked = resumeAt
      resumeAt = 0
      return asked > 0 && SystemClock.elapsedRealtime() - asked < RESUME_MS
    }

    /** False when only opening Mint can help. */
    internal fun press(context: Context, command: String): Boolean {
      if (song != null) {
        MintRemote.send(command)
        return true
      }
      if (command == "toggle") resumeAt = SystemClock.elapsedRealtime()
      // Android may have closed Mint in the middle of a song.
      stop(context)
      return false
    }

    private fun update(context: Context, change: (AppWidgetManager, IntArray) -> Unit) {
      val manager = AppWidgetManager.getInstance(context) ?: return
      val ids = manager.getAppWidgetIds(ComponentName(context, MintWidget::class.java))
      if (ids.isNotEmpty()) change(manager, ids)
    }

    private fun views(context: Context) = RemoteViews(context.packageName, R.layout.mint_widget)

    private fun draw(context: Context) = views(context).apply {
      val song = song
      val look = look?.takeIf { it.art === artwork } ?: Look(artwork).also { look = it }
      setTextViewText(R.id.mint_widget_title, song?.title ?: "Mint")
      setTextViewText(R.id.mint_widget_artist, if (song == null) "Play your music" else song.artist.orEmpty())
      if (look.cover != null) setImageViewBitmap(R.id.mint_widget_cover, look.cover)
      else setImageViewResource(R.id.mint_widget_cover, context.applicationInfo.icon)
      setInt(R.id.mint_widget_background, "setColorFilter", look.tint)
      buttons(this, song)
      context.packageManager.getLaunchIntentForPackage(context.packageName)?.let {
        setOnClickPendingIntent(R.id.mint_widget_open, PendingIntent.getActivity(context, 0, it, FLAGS))
      }
      for ((view, command) in listOf(R.id.mint_widget_play to "toggle", R.id.mint_widget_next to "next", R.id.mint_widget_like to "like")) {
        val press = Intent(context, MintWidgetButton::class.java).setAction(command)
          .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_NO_ANIMATION)
        setOnClickPendingIntent(view, PendingIntent.getActivity(context, 0, press, FLAGS))
      }
    }

    private const val FLAGS = PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE

    private fun buttons(views: RemoteViews, song: Song?) = views.apply {
      val playing = song?.playing == true
      val liked = song?.liked
      setImageViewResource(R.id.mint_widget_play, if (playing) Media.drawable.media3_icon_pause else Media.drawable.media3_icon_play)
      setContentDescription(R.id.mint_widget_play, if (playing) "Pause" else "Play")
      setViewVisibility(R.id.mint_widget_next, if (song == null) View.GONE else View.VISIBLE)
      setViewVisibility(R.id.mint_widget_like, if (liked == null) View.GONE else View.VISIBLE)
      setImageViewResource(R.id.mint_widget_like, if (liked == true) Media.drawable.media3_icon_heart_filled else Media.drawable.media3_icon_heart_unfilled)
      setContentDescription(R.id.mint_widget_like, if (liked == true) "Remove from Liked Songs" else "Add to Liked Songs")
    }

    /** The cover, square with round corners, and a deep shade of its main colour that white text reads on. */
    private class Look(val art: Bitmap?) {
      val cover = art?.let(::rounded)
      val tint = art?.let(::shade) ?: MINT

      private fun rounded(art: Bitmap): Bitmap {
        val scale = COVER.toFloat() / minOf(art.width, art.height)
        val shader = BitmapShader(art, Shader.TileMode.CLAMP, Shader.TileMode.CLAMP)
        shader.setLocalMatrix(Matrix().apply {
          setScale(scale, scale)
          postTranslate((COVER - art.width * scale) / 2, (COVER - art.height * scale) / 2)
        })
        val paint = Paint(Paint.ANTI_ALIAS_FLAG or Paint.FILTER_BITMAP_FLAG).apply { this.shader = shader }
        val result = Bitmap.createBitmap(COVER, COVER, Bitmap.Config.ARGB_8888)
        Canvas(result).drawRoundRect(0f, 0f, COVER.toFloat(), COVER.toFloat(), COVER * .14f, COVER * .14f, paint)
        return result
      }

      private fun shade(art: Bitmap): Int {
        val size = 16
        val pixels = IntArray(size * size)
        Bitmap.createScaledBitmap(art, size, size, true).getPixels(pixels, 0, size, 0, 0, size, size)
        val hues = FloatArray(12)
        val hsv = FloatArray(3)
        for (pixel in pixels) {
          Color.colorToHSV(pixel, hsv)
          hues[(hsv[0] / 30).toInt().coerceIn(0, 11)] += hsv[1] * hsv[2]
        }
        val best = hues.indices.maxByOrNull { hues[it] } ?: 0
        // A grey cover gets a grey widget.
        val strength = (hues[best] / pixels.size * 4).coerceAtMost(.65f)
        return Color.HSVToColor(floatArrayOf(best * 30f + 15, strength, .36f))
      }
    }
  }
}

/** Passes a press on, or opens Mint. Android lets only an activity do both, so this one shows nothing. */
class MintWidgetButton : Activity() {
  override fun onCreate(savedInstanceState: Bundle?) {
    super.onCreate(savedInstanceState)
    if (!MintWidget.press(this, intent.action.orEmpty())) {
      packageManager.getLaunchIntentForPackage(packageName)?.let(::startActivity)
    }
    finish()
  }
}
