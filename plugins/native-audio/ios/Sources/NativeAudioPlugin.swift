// Larsen — lecteur audio natif iOS (plugin Tauri 2).
//
// AVQueuePlayer : le titre en cours + au plus un titre préchargé (enchaînement sans blanc).
// Les URL arrivent complètes depuis le Rust de l'application (open / enqueue) : la page
// ne voit jamais les identifiants du serveur. La page pilote le reste (pause, reprise,
// déplacement, volume…) et reçoit les événements :
//   time     { id, position, duration }          ~4 fois par seconde pendant la lecture
//   state    { id, status }                       "playing" | "paused" | "waiting"
//   ready    { id, duration }                     élément prêt (métadonnées connues)
//   advance  { id }                               passage automatique au titre préchargé
//   ended    { id }                               fin du dernier titre de la file
//   seeked   { id, position }
//   error    { id, message }
//   remote   { command, position? }               écran verrouillé / centre de contrôle /
//                                                 écouteurs : play, pause, toggle, next,
//                                                 previous, seek
// L'identifiant `id` est choisi par la page pour chaque titre chargé.

import AVFoundation
import MediaPlayer
import SwiftRs
import Tauri
import UIKit
import WebKit

class OpenArgs: Decodable {
  let id: String
  let url: String
  let headers: [String: String]?
  let play: Bool?
  let position: Double?
}

class EnqueueArgs: Decodable {
  let id: String?
  let url: String?
  let headers: [String: String]?
}

class SeekArgs: Decodable {
  let position: Double
}

class VolumeArgs: Decodable {
  let volume: Float
}

class NowPlayingArgs: Decodable {
  let title: String?
  let artist: String?
  let album: String?
  let duration: Double?
  /// Pochette encodée en base64 (téléchargée par le Rust : pas d'appel réseau ici).
  let artwork: String?
}

/// Élément de la file, marqué de l'identifiant choisi par la page.
final class TrackItem: AVPlayerItem {
  var tid = ""
  var statusObservation: NSKeyValueObservation?
}

/// Nombre fini pour le JSON (NaN / infini → 0 : « inconnu »).
private func fin(_ x: Double) -> Double { x.isFinite ? x : 0 }

private func seconds(_ t: CMTime) -> Double { t.isNumeric ? fin(t.seconds) : 0 }

class NativeAudioPlugin: Plugin {
  private let player = AVQueuePlayer()
  /// Titre préchargé (toujours placé juste après le titre en cours).
  private var queued: TrackItem?
  /// Dernier élément joué : de quoi relancer après la fin de la file (répéter, déplacement).
  private var lastUrl: AVURLAsset?
  private var lastId = ""
  private var timeObserver: Any?
  private var observations = [NSKeyValueObservation]()
  private var ready = false
  private var info = [String: Any]()
  private var artworkKey = ""

  @objc public override func load(webview: WKWebView) {
    DispatchQueue.main.async { self.setup() }
  }

  // MARK: - Mise en place

  private func setup() {
    if ready { return }
    ready = true
    activateSession()
    player.actionAtItemEnd = .advance
    player.automaticallyWaitsToMinimizeStalling = true
    timeObserver = player.addPeriodicTimeObserver(
      forInterval: CMTime(seconds: 0.25, preferredTimescale: 600), queue: .main
    ) { [weak self] _ in self?.tick() }
    observations.append(
      player.observe(\.timeControlStatus, options: [.new]) { [weak self] _, _ in
        DispatchQueue.main.async { self?.statusChanged() }
      })
    observations.append(
      player.observe(\.currentItem, options: [.new]) { [weak self] _, _ in
        DispatchQueue.main.async { self?.itemChanged() }
      })
    let nc = NotificationCenter.default
    nc.addObserver(
      self, selector: #selector(didPlayToEnd(_:)), name: .AVPlayerItemDidPlayToEndTime, object: nil)
    nc.addObserver(
      self, selector: #selector(failedToPlayToEnd(_:)),
      name: .AVPlayerItemFailedToPlayToEndTime, object: nil)
    nc.addObserver(
      self, selector: #selector(interrupted(_:)), name: AVAudioSession.interruptionNotification,
      object: nil)
    nc.addObserver(
      self, selector: #selector(routeChanged(_:)), name: AVAudioSession.routeChangeNotification,
      object: nil)
    nc.addObserver(
      self, selector: #selector(mediaServicesReset(_:)),
      name: AVAudioSession.mediaServicesWereResetNotification, object: nil)
    setupRemoteCommands()
  }

  private func activateSession() {
    let s = AVAudioSession.sharedInstance()
    do {
      try s.setCategory(.playback, mode: .default, options: [])
      try s.setActive(true)
    } catch {
      Logger.error("[native-audio] AVAudioSession : \(error.localizedDescription)")
    }
  }

  private func setupRemoteCommands() {
    UIApplication.shared.beginReceivingRemoteControlEvents()
    let c = MPRemoteCommandCenter.shared()
    let send: (String) -> Void = { [weak self] cmd in self?.emit("remote", ["command": cmd]) }
    c.playCommand.isEnabled = true
    c.playCommand.addTarget { _ in send("play"); return .success }
    c.pauseCommand.isEnabled = true
    c.pauseCommand.addTarget { _ in send("pause"); return .success }
    c.togglePlayPauseCommand.isEnabled = true
    c.togglePlayPauseCommand.addTarget { _ in send("toggle"); return .success }
    c.nextTrackCommand.isEnabled = true
    c.nextTrackCommand.addTarget { _ in send("next"); return .success }
    c.previousTrackCommand.isEnabled = true
    c.previousTrackCommand.addTarget { _ in send("previous"); return .success }
    c.changePlaybackPositionCommand.isEnabled = true
    c.changePlaybackPositionCommand.addTarget { [weak self] ev in
      guard let e = ev as? MPChangePlaybackPositionCommandEvent else { return .commandFailed }
      self?.emit("remote", ["command": "seek", "position": fin(e.positionTime)])
      return .success
    }
    // Pas de sauts de ±15 s : ils remplaceraient Suivant / Précédent sur l'écran verrouillé.
    c.skipForwardCommand.isEnabled = false
    c.skipBackwardCommand.isEnabled = false
  }

  // MARK: - Commandes (appelées sur une file d'attente IPC : tout repasse sur le fil principal)

  @objc public func open(_ invoke: Invoke) throws {
    let args = try invoke.parseArgs(OpenArgs.self)
    guard let item = makeItem(id: args.id, url: args.url, headers: args.headers) else {
      invoke.reject("Adresse de flux invalide.")
      return
    }
    invoke.resolve()
    DispatchQueue.main.async {
      self.setup()
      self.activateSession()
      self.queued = nil
      self.player.removeAllItems()
      self.player.insert(item, after: nil)
      self.lastUrl = item.asset as? AVURLAsset
      self.lastId = args.id
      if let p = args.position, p > 0 {
        item.seek(to: CMTime(seconds: p, preferredTimescale: 1000), completionHandler: nil)
      }
      if args.play ?? true { self.player.play() } else { self.player.pause() }
      self.refreshInfo()
    }
  }

  /// Précharge le titre suivant (url absente : retire le titre préchargé).
  @objc public func enqueue(_ invoke: Invoke) throws {
    let args = try invoke.parseArgs(EnqueueArgs.self)
    var item: TrackItem? = nil
    if let url = args.url, let id = args.id {
      item = makeItem(id: id, url: url, headers: args.headers)
      if item == nil {
        invoke.reject("Adresse de flux invalide.")
        return
      }
    }
    invoke.resolve()
    DispatchQueue.main.async {
      if let old = self.queued, old !== self.player.currentItem { self.player.remove(old) }
      self.queued = nil
      guard let item = item, let cur = self.player.currentItem else { return }
      if self.player.canInsert(item, after: cur) {
        self.player.insert(item, after: cur)
        self.queued = item
      }
    }
  }

  @objc public func pause(_ invoke: Invoke) {
    invoke.resolve()
    DispatchQueue.main.async {
      self.player.pause()
      self.refreshInfo()
    }
  }

  @objc public func resume(_ invoke: Invoke) {
    invoke.resolve()
    DispatchQueue.main.async {
      self.activateSession()
      self.restoreIfFinished(at: 0)
      self.player.play()
      self.refreshInfo()
    }
  }

  @objc public func seek(_ invoke: Invoke) throws {
    let args = try invoke.parseArgs(SeekArgs.self)
    invoke.resolve()
    DispatchQueue.main.async {
      let pos = max(0, fin(args.position))
      if self.restoreIfFinished(at: pos) { return }
      guard let item = self.player.currentItem as? TrackItem else { return }
      let id = item.tid
      self.player.seek(
        to: CMTime(seconds: pos, preferredTimescale: 1000), toleranceBefore: .zero,
        toleranceAfter: .zero
      ) { [weak self] _ in
        DispatchQueue.main.async {
          guard let self = self else { return }
          let now = seconds(self.player.currentTime())
          self.emit("seeked", ["id": id, "position": now])
          self.refreshInfo()
        }
      }
    }
  }

  @objc public func volume(_ invoke: Invoke) throws {
    let args = try invoke.parseArgs(VolumeArgs.self)
    invoke.resolve()
    DispatchQueue.main.async { self.player.volume = max(0, min(1, args.volume)) }
  }

  /// Passe tout de suite au titre préchargé (bouton Suivant sur un titre déjà en file).
  @objc public func skip(_ invoke: Invoke) {
    invoke.resolve()
    DispatchQueue.main.async {
      guard self.queued != nil else { return }
      self.player.advanceToNextItem()
      self.player.play()
    }
  }

  @objc public func stop(_ invoke: Invoke) {
    invoke.resolve()
    DispatchQueue.main.async {
      self.player.pause()
      self.player.removeAllItems()
      self.queued = nil
      self.lastUrl = nil
      self.lastId = ""
      self.info = [:]
      self.artworkKey = ""
      MPNowPlayingInfoCenter.default().nowPlayingInfo = nil
    }
  }

  @objc public func nowPlaying(_ invoke: Invoke) throws {
    let args = try invoke.parseArgs(NowPlayingArgs.self)
    invoke.resolve()
    var image: UIImage? = nil
    if let b64 = args.artwork, !b64.isEmpty, let data = Data(base64Encoded: b64) {
      image = UIImage(data: data)
    }
    DispatchQueue.main.async {
      var i = [String: Any]()
      i[MPMediaItemPropertyTitle] = args.title ?? ""
      i[MPMediaItemPropertyArtist] = args.artist ?? ""
      i[MPMediaItemPropertyAlbumTitle] = args.album ?? ""
      if let d = args.duration, d.isFinite, d > 0 { i[MPMediaItemPropertyPlaybackDuration] = d }
      if let img = image {
        i[MPMediaItemPropertyArtwork] = MPMediaItemArtwork(boundsSize: img.size) { _ in img }
      }
      i[MPNowPlayingInfoPropertyMediaType] = MPNowPlayingInfoMediaType.audio.rawValue
      self.info = i
      self.refreshInfo()
    }
  }

  // MARK: - Lecteur

  private func makeItem(id: String, url: String, headers: [String: String]?) -> TrackItem? {
    guard let u = URL(string: url) else { return nil }
    var options = [String: Any]()
    if let h = headers, !h.isEmpty {
      // Clé reconnue par AVFoundation pour ajouter des en-têtes HTTP à toutes les requêtes du média.
      options["AVURLAssetHTTPHeaderFieldsKey"] = h
    }
    let asset = AVURLAsset(url: u, options: options)
    return makeItem(id: id, asset: asset)
  }

  private func makeItem(id: String, asset: AVURLAsset) -> TrackItem {
    let item = TrackItem(asset: asset)
    item.tid = id
    item.preferredForwardBufferDuration = 30
    item.statusObservation = item.observe(\.status, options: [.new]) { [weak self] it, _ in
      DispatchQueue.main.async { self?.itemStatus(it) }
    }
    return item
  }

  /// Après la fin de la file, l'élément a quitté le lecteur : on le recrée (même média, même
  /// identifiant, mêmes en-têtes HTTP puisque l'AVURLAsset est réutilisé).
  @discardableResult
  private func restoreIfFinished(at pos: Double) -> Bool {
    guard player.currentItem == nil, let asset = lastUrl else { return false }
    let item = makeItem(id: lastId, asset: asset)
    player.insert(item, after: nil)
    if pos > 0 {
      item.seek(to: CMTime(seconds: pos, preferredTimescale: 1000), completionHandler: nil)
    }
    emit("seeked", ["id": lastId, "position": pos])
    return true
  }

  private func itemStatus(_ item: TrackItem) {
    switch item.status {
    case .readyToPlay:
      emit("ready", ["id": item.tid, "duration": seconds(item.duration)])
      if item === player.currentItem { refreshInfo() }
    case .failed:
      let msg = item.error?.localizedDescription ?? "Lecture impossible."
      if item === queued {
        player.remove(item)
        queued = nil
      }
      emit("error", ["id": item.tid, "message": msg])
    default:
      break
    }
  }

  /// Envoie un événement à la page (type explicite : évite la surcharge générique Encodable).
  private func emit(_ event: String, _ data: JSObject) {
    trigger(event, data: data)
  }

  private var currentId: String { (player.currentItem as? TrackItem)?.tid ?? "" }

  private func tick() {
    guard let item = player.currentItem as? TrackItem else { return }
    emit(
      "time",
      [
        "id": item.tid, "position": seconds(player.currentTime()), "duration": seconds(item.duration),
      ])
  }

  private func statusChanged() {
    let s: String
    switch player.timeControlStatus {
    case .playing: s = "playing"
    case .waitingToPlayAtSpecifiedRate: s = "waiting"
    default: s = "paused"
    }
    emit("state", ["id": currentId, "status": s])
    refreshInfo()
  }

  private func itemChanged() {
    guard let item = player.currentItem as? TrackItem else { return }
    if item === queued {
      // Le lecteur est passé tout seul au titre préchargé.
      queued = nil
      lastUrl = item.asset as? AVURLAsset
      lastId = item.tid
      emit("advance", ["id": item.tid])
      refreshInfo()
    }
  }

  @objc private func didPlayToEnd(_ n: Notification) {
    guard let item = n.object as? TrackItem else { return }
    DispatchQueue.main.async {
      // Un titre préchargé prend le relais : c'est `advance` qui préviendra la page.
      if self.queued != nil && self.queued !== item { return }
      self.emit("ended", ["id": item.tid])
      self.refreshInfo()
    }
  }

  @objc private func failedToPlayToEnd(_ n: Notification) {
    guard let item = n.object as? TrackItem else { return }
    let err = n.userInfo?[AVPlayerItemFailedToPlayToEndTimeErrorKey] as? Error
    let msg = err?.localizedDescription ?? "Lecture interrompue."
    DispatchQueue.main.async { self.emit("error", ["id": item.tid, "message": msg]) }
  }

  // MARK: - Session audio : appels, Siri, écouteurs

  @objc private func interrupted(_ n: Notification) {
    guard let raw = n.userInfo?[AVAudioSessionInterruptionTypeKey] as? UInt,
      let type = AVAudioSession.InterruptionType(rawValue: raw)
    else { return }
    DispatchQueue.main.async {
      switch type {
      case .began:
        // Le système a déjà coupé le son ; l'état « paused » part par timeControlStatus.
        self.refreshInfo()
      case .ended:
        let opts = (n.userInfo?[AVAudioSessionInterruptionOptionKey] as? UInt).map {
          AVAudioSession.InterruptionOptions(rawValue: $0)
        }
        if opts?.contains(.shouldResume) == true {
          self.activateSession()
          self.player.play()
        }
      @unknown default:
        break
      }
    }
  }

  @objc private func routeChanged(_ n: Notification) {
    guard let raw = n.userInfo?[AVAudioSessionRouteChangeReasonKey] as? UInt,
      let reason = AVAudioSession.RouteChangeReason(rawValue: raw)
    else { return }
    // Écouteurs débranchés / Bluetooth déconnecté : pause (comme l'app Musique).
    if reason == .oldDeviceUnavailable {
      DispatchQueue.main.async { self.player.pause() }
    }
  }

  @objc private func mediaServicesReset(_ n: Notification) {
    DispatchQueue.main.async { self.activateSession() }
  }

  // MARK: - Écran verrouillé

  private func refreshInfo() {
    guard !info.isEmpty else { return }
    var i = info
    if let item = player.currentItem {
      let d = seconds(item.duration)
      if d > 0 { i[MPMediaItemPropertyPlaybackDuration] = d }
    }
    i[MPNowPlayingInfoPropertyElapsedPlaybackTime] = seconds(player.currentTime())
    i[MPNowPlayingInfoPropertyPlaybackRate] = player.timeControlStatus == .playing ? 1.0 : 0.0
    i[MPNowPlayingInfoPropertyDefaultPlaybackRate] = 1.0
    MPNowPlayingInfoCenter.default().nowPlayingInfo = i
  }
}

@_cdecl("init_plugin_native_audio")
func initPlugin() -> Plugin {
  return NativeAudioPlugin()
}
