// Lecteur vidéo : AVPlayerViewController présenté en plein écran par UIKit (bouton de fermeture,
// image dans l'image, AirPlay et sous-titres du système). La musique est mise en pause au
// lancement ; l'écran verrouillé et ses commandes passent à la vidéo le temps de la lecture.
// Position : vers la copie lue pendant la lecture, vers toutes les copies à l'arrêt.

import AVFoundation
import AVKit
import MediaPlayer
import SwiftUI
import UIKit

/// Ce qu'il faut pour lancer une vidéo : l'œuvre (toutes ses copies), la version choisie, les
/// pistes choisies et la position de départ.
struct VideoRequest {
    let entry: VideoEntry
    let version: VideoVersion
    var audio: Int64?
    var subtitle: Int64?
    var startMs: UInt64
    /// Toutes les versions connues : une autre copie prend le relais si celle-ci ne se lit pas.
    var versions: [VideoVersion] = []
}

@MainActor
@Observable
final class VideoPlayback: NSObject {
    private let model: AppModel
    private let music: Player
    private let catalog: VideoCatalog
    /// Session en cours (une seule vidéo à la fois).
    private(set) var current: VideoSession?

    init(model: AppModel, music: Player, catalog: VideoCatalog) {
        self.model = model
        self.catalog = catalog
        self.music = music
    }

    func play(_ request: VideoRequest) {
        current?.stop()
        let s = VideoSession(request: request, core: model.core, music: music) { [weak self] s, error in
            if self?.current === s { self?.current = nil }
            if let error { self?.model.toast(error) }
        }
        // Position et « vu » envoyés aux serveurs : fiche, Reprendre et grilles sont relues.
        s.onSaved = { [weak self] entry in
            Task { await self?.catalog.refresh(entry) }
        }
        current = s
        s.start()
    }
}

@MainActor
final class VideoSession: NSObject, VideoRemote, AVPlayerViewControllerDelegate {
    private let request: VideoRequest
    /// Version en cours de lecture (change si une autre copie prend le relais).
    private var version: VideoVersion
    private var failed: Set<String> = []
    /// « Vu » déjà envoyé à toutes les copies (à 90 %).
    private var marked = false
    var onSaved: ((VideoEntry) -> Void)?
    private let core: LarsenCore
    private let music: Player
    private let onEnd: (VideoSession, String?) -> Void
    private let engine = AVPlayer()
    private var controller: LarsenPlayerController?
    private var session: String?
    private var timeObserver: Any?
    private var rateObservation: NSKeyValueObservation?
    private var statusObservation: NSKeyValueObservation?
    private var endObserver: NSObjectProtocol?
    private var pip = false
    private var stopped = false
    private var poster: UIImage?
    private var lastReport = Date.distantPast
    /// Position voulue tant que le flux n'a pas démarré.
    private var resumeAt: UInt64?

    init(request: VideoRequest, core: LarsenCore, music: Player, onEnd: @escaping (VideoSession, String?) -> Void) {
        self.request = request
        self.version = request.version
        self.core = core
        self.music = music
        self.onEnd = onEnd
    }

    private var copy: VideoItem { version.copy }
    private var position: Double {
        let t = engine.currentTime().seconds
        return t.isFinite ? max(0, t) : 0
    }
    private var positionMs: UInt64 { UInt64(position * 1000) }

    func start() {
        music.pause()
        music.video = self
        let s = AVAudioSession.sharedInstance()
        try? s.setCategory(.playback, mode: .moviePlayback, options: [])
        try? s.setActive(true)

        let vc = LarsenPlayerController()
        vc.player = engine
        vc.delegate = self
        vc.allowsPictureInPicturePlayback = true
        vc.canStartPictureInPictureAutomaticallyFromInline = true
        // L'écran verrouillé est rempli ici (titre, affiche), pas par AVKit.
        vc.updatesNowPlayingInfoCenter = false
        vc.modalPresentationStyle = .fullScreen
        vc.onGone = { [weak self] in
            guard let self, !self.pip else { return }
            self.stop()
        }
        controller = vc
        Self.topController()?.present(vc, animated: true)

        let req = request
        Task {
            if let key = req.entry.item.poster ?? req.entry.item.backdrop {
                poster = await ArtworkLoader.shared.image(key, size: 600)
                updateNowPlaying()
            }
        }
        open(version, audio: req.audio, subtitle: req.subtitle, at: req.startMs)
    }

    /// Ouvre une version à une position : au lancement, puis si une autre copie prend le relais.
    private func open(_ version: VideoVersion, audio: Int64?, subtitle: Int64?, at ms: UInt64) {
        self.version = version
        resumeAt = ms
        Task {
            do {
                let info = try await core.videoStream(version: version, audio: audio, subtitle: subtitle, offsetMs: 0)
                guard !stopped else {
                    if let id = info.session { await core.videoStop(sourceId: version.copy.sourceId, session: id) }
                    return
                }
                session = info.session
                guard let url = URL(string: info.url) else { throw CoreError.Failure(message: "Adresse de flux invalide.") }
                let asset = AVURLAsset(url: url, options: ["AVURLAssetHTTPHeaderFieldsKey": info.headers])
                let item = AVPlayerItem(asset: asset)
                item.externalMetadata = metadata()
                observe(item)
                engine.replaceCurrentItem(with: item)
                if ms > 0 {
                    await engine.seek(to: CMTime(value: CMTimeValue(ms), timescale: 1000), toleranceBefore: .zero, toleranceAfter: .zero)
                }
                resumeAt = nil
                engine.play()
            } catch {
                fail(describe(error))
            }
        }
    }

    private func observe(_ item: AVPlayerItem) {
        unobserve()
        statusObservation = item.observe(\.status) { [weak self] item, _ in
            Task { @MainActor in
                if item.status == .failed { self?.fail(item.error?.localizedDescription ?? "Lecture impossible.") }
            }
        }
        rateObservation = engine.observe(\.timeControlStatus) { [weak self] _, _ in
            Task { @MainActor in self?.stateChanged() }
        }
        timeObserver = engine.addPeriodicTimeObserver(forInterval: CMTime(seconds: 10, preferredTimescale: 1), queue: .main) { [weak self] _ in
            MainActor.assumeIsolated { self?.tick() }
        }
        endObserver = NotificationCenter.default.addObserver(forName: AVPlayerItem.didPlayToEndTimeNotification, object: item, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated {
                self?.controller?.dismiss(animated: true)
                self?.stop()
            }
        }
    }

    private func unobserve() {
        if let t = timeObserver { engine.removeTimeObserver(t) }
        timeObserver = nil
        rateObservation = nil
        statusObservation = nil
        if let o = endObserver { NotificationCenter.default.removeObserver(o) }
        endObserver = nil
    }

    private func tick() {
        markIfDone()
        guard engine.timeControlStatus == .playing, Date().timeIntervalSince(lastReport) >= 9 else { return }
        report(.playing)
    }

    /// À 90 % : vue sur toutes les copies, sans attendre l'arrêt.
    private func markIfDone() {
        guard !marked, playbackDone(positionMs: positionMs, durationMs: copy.durationMs) else { return }
        marked = true
        let (core, copies) = (core, request.entry.copies)
        Task { try? await core.videoSetWatched(copies: copies, watched: true) }
    }

    private func stateChanged() {
        updateNowPlaying()
        switch engine.timeControlStatus {
        case .playing: report(.playing)
        case .paused: report(.paused)
        default: break
        }
    }

    private func report(_ state: PlaybackState) {
        lastReport = Date()
        let (core, copy, ms) = (core, copy, positionMs)
        Task { try? await core.videoReport(copy: copy, state: state, positionMs: ms) }
    }

    /// Arrêt (fermeture, fin, erreur) : position vers toutes les copies, conversion fermée.
    func stop() {
        guard !stopped else { return }
        stopped = true
        let ms = positionMs
        let started = engine.currentItem != nil && ms > 0 && resumeAt == nil
        markIfDone()
        let marked = marked && playbackDone(positionMs: ms, durationMs: copy.durationMs)
        engine.pause()
        unobserve()
        engine.replaceCurrentItem(with: nil)
        let (core, copy, entry, session, onSaved) = (core, copy, request.entry, session, onSaved)
        Task {
            if started {
                try? await core.videoReport(copy: copy, state: .stopped, positionMs: ms)
                if !marked { try? await core.videoStopped(copies: entry.copies, played: copy, positionMs: ms) }
                onSaved?(entry)
            }
            if let session { await core.videoStop(sourceId: copy.sourceId, session: session) }
        }
        MPNowPlayingInfoCenter.default().nowPlayingInfo = nil
        try? AVAudioSession.sharedInstance().setCategory(.playback, mode: .default, policy: .longFormAudio, options: [])
        music.videoEnded()
        onEnd(self, nil)
    }

    private func fail(_ message: String) {
        guard !stopped else { return }
        // Une autre copie prend le relais, à la même position (pistes par défaut de cette copie :
        // les numéros de pistes ne valent que pour un fichier).
        let at = resumeAt ?? positionMs
        failed.insert(copy.uid)
        if let next = request.versions.first(where: { !failed.contains($0.copy.uid) }) {
            closeStream()
            open(next, audio: nil, subtitle: nil, at: at)
            return
        }
        controller?.dismiss(animated: true)
        stop()
        onEnd(self, "Lecture impossible : \(message)")
    }

    /// Abandonne le flux en cours sans fermer le lecteur.
    private func closeStream() {
        unobserve()
        engine.replaceCurrentItem(with: nil)
        guard let id = session else { return }
        session = nil
        let (core, source) = (core, copy.sourceId)
        Task { await core.videoStop(sourceId: source, session: id) }
    }

    // MARK: - Écran verrouillé

    private var title: String { request.entry.item.title }

    private var subtitle: String {
        let v = request.entry.item
        switch v.kind {
        case .episode: return "\(v.showTitle) · S\(v.season) É\(v.episode)"
        default: return v.year > 0 ? String(v.year) : ""
        }
    }

    private func metadata() -> [AVMetadataItem] {
        func item(_ id: AVMetadataIdentifier, _ value: String) -> AVMetadataItem {
            let m = AVMutableMetadataItem()
            m.identifier = id
            m.value = value as NSString
            m.extendedLanguageTag = "und"
            return m
        }
        var out = [item(.commonIdentifierTitle, title)]
        if !subtitle.isEmpty { out.append(item(.iTunesMetadataTrackSubTitle, subtitle)) }
        if !request.entry.item.summary.isEmpty { out.append(item(.commonIdentifierDescription, request.entry.item.summary)) }
        return out
    }

    private func updateNowPlaying() {
        guard !stopped else { return }
        var info: [String: Any] = [
            MPMediaItemPropertyTitle: title,
            MPMediaItemPropertyArtist: subtitle,
            MPNowPlayingInfoPropertyElapsedPlaybackTime: position,
            MPNowPlayingInfoPropertyPlaybackRate: engine.timeControlStatus == .playing ? 1.0 : 0.0,
            MPNowPlayingInfoPropertyDefaultPlaybackRate: 1.0,
            MPNowPlayingInfoPropertyMediaType: MPNowPlayingInfoMediaType.video.rawValue,
        ]
        let d = engine.currentItem?.duration.seconds ?? .nan
        info[MPMediaItemPropertyPlaybackDuration] = d.isFinite && d > 0 ? d : Double(copy.durationMs) / 1000
        if let poster {
            info[MPMediaItemPropertyArtwork] = MPMediaItemArtwork(boundsSize: poster.size) { _ in poster }
        }
        MPNowPlayingInfoCenter.default().nowPlayingInfo = info
    }

    func remotePlay() { engine.play() }
    func remotePause() { engine.pause() }
    func remoteToggle() { engine.timeControlStatus == .paused ? engine.play() : engine.pause() }
    func remoteSeek(to seconds: Double) {
        engine.seek(to: CMTime(seconds: seconds, preferredTimescale: 1000)) { [weak self] _ in
            Task { @MainActor in self?.updateNowPlaying() }
        }
    }

    // MARK: - Image dans l'image

    nonisolated func playerViewControllerWillStartPictureInPicture(_ playerViewController: AVPlayerViewController) {
        MainActor.assumeIsolated { pip = true }
    }

    nonisolated func playerViewControllerDidStopPictureInPicture(_ playerViewController: AVPlayerViewController) {
        MainActor.assumeIsolated {
            pip = false
            // Image dans l'image fermée sans revenir au plein écran : fin de la lecture.
            if controller?.presentingViewController == nil { stop() }
        }
    }

    nonisolated func playerViewControllerShouldAutomaticallyDismissAtPictureInPictureStart(_ playerViewController: AVPlayerViewController) -> Bool {
        true
    }

    nonisolated func playerViewController(_ playerViewController: AVPlayerViewController,
                                          restoreUserInterfaceForPictureInPictureStopWithCompletionHandler completionHandler: @escaping (Bool) -> Void) {
        MainActor.assumeIsolated {
            guard let vc = controller, vc.presentingViewController == nil, let top = Self.topController() else {
                completionHandler(true)
                return
            }
            top.present(vc, animated: true) { completionHandler(true) }
        }
    }

    /// Écran du dessus (feuilles comprises), d'où présenter le lecteur.
    static func topController() -> UIViewController? {
        let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        let window = scenes.flatMap(\.windows).first { $0.isKeyWindow } ?? scenes.first?.windows.first
        var top = window?.rootViewController
        while let next = top?.presentedViewController { top = next }
        return top
    }
}

/// Lecteur système qui signale sa fermeture (bouton « Fermer » ou glissement vers le bas).
final class LarsenPlayerController: AVPlayerViewController {
    var onGone: (() -> Void)?

    override func viewDidDisappear(_ animated: Bool) {
        super.viewDidDisappear(animated)
        if presentingViewController == nil || isBeingDismissed { onGone?() }
    }
}
