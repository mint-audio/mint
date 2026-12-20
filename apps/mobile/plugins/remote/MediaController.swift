import AVFoundation
import ExpoModulesCore
import MediaPlayer

/// The iPhone's lock screen, headphone and car buttons for Mint, in place of Expo Audio's own: previous and next reach
/// JS as "mintRemote" on the player that owns the lock screen. Expo's adds its buttons again for every song, so a
/// headphone press would count several times, and it fetches the cover twice a second.
class MediaController {
  static let shared = MediaController()

  private let commands = MPRemoteCommandCenter.shared()
  private let center = MPNowPlayingInfoCenter.default()
  private let lock = NSLock()
  private var current: AudioPlayer?
  private var listening = false
  private var artworkUrl: URL?
  private var artwork: MPMediaItemArtwork?

  /// Set from JS, read on the main thread.
  private var activePlayer: AudioPlayer? {
    lock.lock()
    defer { lock.unlock() }
    return current
  }

  private init() {
    // Between two songs nothing plays, and the next one must not start on the phone's speaker.
    NotificationCenter.default.addObserver(
      forName: AVAudioSession.routeChangeNotification, object: nil, queue: nil
    ) { [weak self] notice in
      let reason = notice.userInfo?[AVAudioSessionRouteChangeReasonKey] as? UInt
      if reason == AVAudioSession.RouteChangeReason.oldDeviceUnavailable.rawValue {
        _ = self?.send("pause")
      }
      _ = self?.send("output")
    }
  }

  /// What music comes out of, for the sound remembered for it; nil for the phone's own speaker.
  static func output() -> [String: String]? {
    let wireless: [AVAudioSession.Port] = [.bluetoothA2DP, .bluetoothLE, .bluetoothHFP, .carAudio, .airPlay]
    let wired: [AVAudioSession.Port] = [.headphones, .usbAudio, .lineOut]
    for port in AVAudioSession.sharedInstance().currentRoute.outputs {
      if wireless.contains(port.portType) {
        return ["id": "wireless:" + port.portName, "name": port.portName]
      }
      if wired.contains(port.portType) {
        return ["id": "wired:" + port.portName, "name": port.portName]
      }
    }
    return nil
  }

  func setActivePlayer(_ player: AudioPlayer?, options: LockScreenOptions? = nil) {
    lock.lock()
    let previous = current
    current = player
    lock.unlock()
    if let previous, previous !== player {
      previous.isActiveForLockScreen = false
    }
    player?.isActiveForLockScreen = true
    DispatchQueue.main.async {
      self.refresh()
    }
  }

  func updateNowPlayingInfo(for player: AudioPlayer) {
    guard Thread.isMainThread else {
      DispatchQueue.main.async {
        self.updateNowPlayingInfo(for: player)
      }
      return
    }
    guard player === activePlayer else {
      return
    }
    let playing = player.ref.timeControlStatus != .paused
    var info: [String: Any] = [
      MPMediaItemPropertyPlaybackDuration: player.duration,
      MPNowPlayingInfoPropertyElapsedPlaybackTime: player.currentTime,
      MPNowPlayingInfoPropertyPlaybackRate: playing ? Double(player.ref.rate) : 0.0,
      MPNowPlayingInfoPropertyMediaType: MPNowPlayingInfoMediaType.audio.rawValue
    ]
    if let metadata = player.metadata {
      info[MPMediaItemPropertyTitle] = metadata.title
      info[MPMediaItemPropertyArtist] = metadata.artist
      info[MPMediaItemPropertyAlbumTitle] = metadata.albumTitle
      if let url = metadata.artworkUrl {
        if url != artworkUrl {
          loadArtwork(url)
        }
        info[MPMediaItemPropertyArtwork] = artwork
      }
    }
    center.nowPlayingInfo = info
  }

  /// Runs once for every song, and when the lock screen is given up.
  private func refresh() {
    let player = activePlayer
    if !listening {
      listening = true
      listen()
    }
    for command in [
      commands.playCommand, commands.pauseCommand, commands.togglePlayPauseCommand,
      commands.nextTrackCommand, commands.previousTrackCommand, commands.changePlaybackPositionCommand
    ] {
      command.isEnabled = player != nil
    }
    // A cover that failed gets another try with the next song.
    if artwork == nil {
      artworkUrl = nil
    }
    if let player {
      updateNowPlayingInfo(for: player)
    } else {
      center.nowPlayingInfo = nil
    }
  }

  private func listen() {
    commands.playCommand.addTarget { [weak self] _ in
      self?.play() ?? .commandFailed
    }
    commands.pauseCommand.addTarget { [weak self] _ in
      self?.pause() ?? .commandFailed
    }
    commands.togglePlayPauseCommand.addTarget { [weak self] _ in
      guard let self, let player = self.activePlayer else {
        return .commandFailed
      }
      return player.isPaused ? self.play() : self.pause()
    }
    commands.nextTrackCommand.addTarget { [weak self] _ in
      self?.send("next") ?? .commandFailed
    }
    commands.previousTrackCommand.addTarget { [weak self] _ in
      self?.send("previous") ?? .commandFailed
    }
    commands.changePlaybackPositionCommand.addTarget { [weak self] event in
      guard let player = self?.activePlayer, let event = event as? MPChangePlaybackPositionCommandEvent else {
        return .commandFailed
      }
      let position = event.positionTime
      Task {
        await player.seekTo(seconds: position)
      }
      return .success
    }
  }

  private func play() -> MPRemoteCommandHandlerStatus {
    guard let player = activePlayer else {
      return .commandFailed
    }
    try? AVAudioSession.sharedInstance().setActive(true)
    player.play(at: player.currentRate > 0 ? player.currentRate : 1.0)
    return .success
  }

  private func pause() -> MPRemoteCommandHandlerStatus {
    guard let player = activePlayer else {
      return .commandFailed
    }
    player.ref.pause()
    return .success
  }

  private func send(_ command: String) -> MPRemoteCommandHandlerStatus {
    guard let player = activePlayer else {
      return .commandFailed
    }
    let event: [String: Any] = ["command": command]
    player.emit(event: "mintRemote", arguments: event)
    return .success
  }

  private func loadArtwork(_ url: URL) {
    artworkUrl = url
    artwork = nil
    URLSession.shared.dataTask(with: url) { [weak self] data, _, _ in
      guard let data, let image = UIImage(data: data) else {
        return
      }
      let loaded = MPMediaItemArtwork(boundsSize: image.size) { _ in image }
      DispatchQueue.main.async {
        guard let self, self.artworkUrl == url else {
          return
        }
        self.artwork = loaded
        if let player = self.activePlayer {
          self.updateNowPlayingInfo(for: player)
        }
      }
    }
    .resume()
  }
}
