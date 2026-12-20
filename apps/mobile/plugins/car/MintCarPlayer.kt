package expo.modules.audio.service

import android.content.Context
import android.os.Looper
import androidx.annotation.OptIn
import androidx.media3.common.C
import androidx.media3.common.DeviceInfo
import androidx.media3.common.MediaItem
import androidx.media3.common.MediaMetadata
import androidx.media3.common.PlaybackParameters
import androidx.media3.common.Player
import androidx.media3.common.SimpleBasePlayer
import androidx.media3.common.util.UnstableApi
import com.google.common.util.concurrent.Futures
import com.google.common.util.concurrent.ListenableFuture
import org.json.JSONObject
import kotlin.math.roundToInt

/**
 * What the car shows as playing, or the lock screen while another device plays. It makes no sound: it
 * mirrors the queue JS reports and passes every button on, so a crossfade between two real players
 * looks like one to the car.
 */
@OptIn(UnstableApi::class)
class MintCarPlayer(private val context: Context, private val tell: (op: String, arg: String) -> Unit) : SimpleBasePlayer(Looper.getMainLooper()) {
  private var queue = emptyList<MediaItemData>()
  private var index = 0
  private var playing = false
  private var loading = false
  private var speed = 1f
  /** Another device's volume, for the volume keys. null leaves them to the phone or car itself. */
  private var volume: Int? = null
  private var position = PositionSupplier.getConstant(0)
  /** Chosen in the car, and started by the play command that follows it. */
  private var chosen: MediaItem? = null

  fun show(state: JSONObject) {
    val songs = state.getJSONArray("queue")
    queue = List(songs.length()) { i ->
      val song = songs.getJSONObject(i)
      val metadata = MediaMetadata.Builder()
        .setTitle(song.optString("title"))
        .setArtist(song.optString("artist"))
        .setAlbumTitle(song.optString("album"))
        .setArtworkUri(MintCarArt.uri(context, song.optString("art")))
        .setIsPlayable(true).setIsBrowsable(false)
        .build()
      val seconds = song.optDouble("duration", 0.0)
      MediaItemData.Builder(song.getString("uid"))
        .setMediaItem(MediaItem.Builder().setMediaId(song.getString("uid")).setMediaMetadata(metadata).build())
        .setMediaMetadata(metadata)
        .setIsSeekable(true)
        .setDurationUs(if (seconds > 0) (seconds * C.MICROS_PER_SECOND).toLong() else C.TIME_UNSET)
        .build()
    }
    index = state.optInt("index").coerceIn(0, maxOf(0, queue.size - 1))
    playing = state.optBoolean("playing")
    loading = state.optBoolean("loading")
    speed = state.optDouble("speed", 1.0).toFloat().coerceAtLeast(.1f)
    volume = if (state.has("volume")) (state.optDouble("volume", 0.0) / VOLUME_STEP).roundToInt().coerceIn(0, MAX_VOLUME) else null
    moveTo((state.optDouble("position", 0.0) * 1000).toLong())
    invalidateState()
  }

  private fun moveTo(ms: Long) {
    position = if (playing && !loading) PositionSupplier.getExtrapolating(ms, speed) else PositionSupplier.getConstant(ms)
  }

  override fun getState(): State {
    val state = State.Builder().setAvailableCommands(COMMANDS)
    volume?.let { state.setAvailableCommands(VOLUME_COMMANDS).setDeviceInfo(REMOTE).setDeviceVolume(it) }
    if (queue.isEmpty()) return state.setPlaybackState(Player.STATE_IDLE).build()
    return state.setPlaylist(queue).setCurrentMediaItemIndex(index)
      .setPlaybackState(if (loading) Player.STATE_BUFFERING else Player.STATE_READY)
      .setPlayWhenReady(playing, Player.PLAY_WHEN_READY_CHANGE_REASON_USER_REQUEST)
      .setPlaybackParameters(PlaybackParameters(speed))
      .setContentPositionMs(position)
      .build()
  }

  override fun handleSetMediaItems(mediaItems: List<MediaItem>, startIndex: Int, startPositionMs: Long): ListenableFuture<*> {
    chosen = mediaItems.firstOrNull()
    return Futures.immediateVoidFuture()
  }

  override fun handleSetPlayWhenReady(playWhenReady: Boolean): ListenableFuture<*> {
    val item = chosen
    chosen = null
    when {
      !playWhenReady -> tell("pause", "")
      item == null -> tell("resume", "")
      item.mediaId.isNotEmpty() -> tell("open", item.mediaId)
      else -> tell("search", item.requestMetadata.searchQuery.orEmpty())
    }
    // The button changes at once; JS confirms it a moment later.
    if (item == null && queue.isNotEmpty()) {
      val ms = position.get()
      playing = playWhenReady
      moveTo(ms)
    }
    return Futures.immediateVoidFuture()
  }

  override fun handleStop(): ListenableFuture<*> = handleSetPlayWhenReady(false)

  override fun handleSeek(mediaItemIndex: Int, positionMs: Long, seekCommand: Int): ListenableFuture<*> {
    when (seekCommand) {
      Player.COMMAND_SEEK_TO_NEXT, Player.COMMAND_SEEK_TO_NEXT_MEDIA_ITEM -> tell("next", "")
      Player.COMMAND_SEEK_TO_PREVIOUS, Player.COMMAND_SEEK_TO_PREVIOUS_MEDIA_ITEM -> tell("previous", "")
      Player.COMMAND_SEEK_TO_MEDIA_ITEM -> queue.getOrNull(mediaItemIndex)?.let { tell("skip", it.uid.toString()) }
      else -> {
        val ms = if (positionMs == C.TIME_UNSET) 0 else positionMs
        tell("seek", (ms / 1000.0).toString())
        moveTo(ms)
      }
    }
    return Futures.immediateVoidFuture()
  }

  private fun turn(to: Int): ListenableFuture<*> {
    val next = to.coerceIn(0, MAX_VOLUME)
    if (next != volume) {
      volume = next
      tell("volume", (next * VOLUME_STEP).toString())
    }
    return Futures.immediateVoidFuture()
  }

  override fun handleSetDeviceVolume(deviceVolume: Int, flags: Int) = turn(deviceVolume)
  override fun handleIncreaseDeviceVolume(flags: Int) = turn((volume ?: 0) + 1)
  override fun handleDecreaseDeviceVolume(flags: Int) = turn((volume ?: 0) - 1)

  companion object {
    private const val MAX_VOLUME = 20
    private const val VOLUME_STEP = 5
    private val REMOTE = DeviceInfo.Builder(DeviceInfo.PLAYBACK_TYPE_REMOTE).setMaxVolume(MAX_VOLUME).build()
    private val COMMANDS = Player.Commands.Builder().addAll(
      Player.COMMAND_PLAY_PAUSE, Player.COMMAND_STOP, Player.COMMAND_SET_MEDIA_ITEM,
      Player.COMMAND_SEEK_IN_CURRENT_MEDIA_ITEM, Player.COMMAND_SEEK_TO_MEDIA_ITEM,
      Player.COMMAND_SEEK_TO_NEXT, Player.COMMAND_SEEK_TO_NEXT_MEDIA_ITEM,
      Player.COMMAND_SEEK_TO_PREVIOUS, Player.COMMAND_SEEK_TO_PREVIOUS_MEDIA_ITEM,
      Player.COMMAND_GET_CURRENT_MEDIA_ITEM, Player.COMMAND_GET_TIMELINE, Player.COMMAND_GET_METADATA,
    ).build()
    private val VOLUME_COMMANDS = COMMANDS.buildUpon().addAll(
      Player.COMMAND_GET_DEVICE_VOLUME, Player.COMMAND_SET_DEVICE_VOLUME_WITH_FLAGS, Player.COMMAND_ADJUST_DEVICE_VOLUME_WITH_FLAGS,
    ).build()
  }
}
