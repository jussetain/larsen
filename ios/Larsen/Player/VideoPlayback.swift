// Lecteur vidéo : AVPlayerViewController présenté en plein écran par UIKit (bouton de fermeture,
// image dans l'image, AirPlay et sous-titres du système). La musique est mise en pause au
// lancement ; l'écran verrouillé et ses commandes passent à la vidéo le temps de la lecture.
// Position : vers la copie lue pendant la lecture, vers toutes les copies à l'arrêt. Épisodes :
// précédent, suivant et enchaînement dans la même fenêtre.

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
        let s = VideoSession(request: request, core: model.core, offline: model.offline, music: music) { [weak self] s, error in
            if self?.current === s { self?.current = nil }
            if let error { self?.model.toast(error) }
        }
        // Position et « vu » envoyés aux serveurs : fiche, Reprendre et grilles sont relues.
        s.onSaved = { [weak self] entry in
            self?.model.offline.reload()
            Task { await self?.catalog.refresh(entry) }
        }
        current = s
        s.start()
    }

    /// Lance une œuvre avec la version conseillée (meilleur serveur) et les langues voulues.
    func play(_ entry: VideoEntry, startMs: UInt64) async {
        if let e = model.offline.ready(entry), let v = e.version {
            return play(VideoRequest(entry: entry, version: v, audio: e.audio, subtitle: e.subtitle, startMs: startMs))
        }
        do {
            let versions = try await model.core.videoVersions(copies: entry.copies)
            guard let first = versions.first else {
                model.toast("Aucune version lisible sur les serveurs joignables.")
                return
            }
            let t = model.core.videoTracks(version: first)
            play(VideoRequest(entry: entry, version: first, audio: t.audio, subtitle: t.subtitle, startMs: startMs, versions: versions))
        } catch {
            model.toast(describe(error))
        }
    }

    /// « Lire » d'une série ou d'une saison : l'épisode à voir.
    func playNext(of show: VideoEntry) async {
        do {
            guard let e = try await Self.next(of: show, core: model.core).0 else {
                model.toast("Aucun épisode.")
                return
            }
            await play(e, startMs: e.resumeMs)
        } catch {
            model.toast(describe(error))
        }
    }

    /// Épisode à voir d'une série ou d'une saison, et les épisodes concernés.
    static func next(of entry: VideoEntry, core: LarsenCore) async throws -> (VideoEntry?, [VideoEntry]) {
        var eps = try await core.videoEpisodes(copies: entry.copies)
        if entry.item.kind == .season { eps = eps.filter { $0.item.season == entry.item.season } }
        return (core.videoNext(episodes: eps).map { eps[Int($0)] }, eps)
    }
}

/// Réglages de lecture des vidéos.
enum VideoOptions {
    static let autoNextKey = "larsen.video.autonext"
    static let autoSkipKey = "larsen.video.autoskip"
    static var autoNext: Bool { UserDefaults.standard.object(forKey: autoNextKey) as? Bool ?? true }
    static var autoSkip: Bool { UserDefaults.standard.bool(forKey: autoSkipKey) }
}

@MainActor
final class VideoSession: NSObject, VideoRemote, AVPlayerViewControllerDelegate {
    private var request: VideoRequest
    /// Version en cours de lecture (change si une autre copie prend le relais).
    private var version: VideoVersion
    private var failed: Set<String> = []
    /// « Vu » déjà envoyé à toutes les copies (à 90 %).
    private var marked = false
    var onSaved: ((VideoEntry) -> Void)?
    private let core: LarsenCore
    private let offline: Offline
    /// Lecture d'un fichier gardé sur l'iPhone.
    private var local = false
    /// Fichiers gardés mais illisibles : lus depuis le serveur.
    private var badFiles: Set<String> = []
    /// Vidéos HEVC que l'iPhone n'a pas su lire : redemandées en H.264.
    private var h264: Set<String> = []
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
    private var lastState: PlaybackState?
    /// Position voulue tant que le flux n'a pas démarré.
    private var resumeAt: UInt64?
    /// Numéro de l'ouverture en cours : la réponse d'une ouverture remplacée est ignorée.
    private var opening = 0
    /// Début réel de la lecture de ce flux.
    private var startedAt = Date.distantFuture
    /// Flux à peine ouvert : un glissement commencé sur l'épisode d'avant peut encore l'envoyer à la
    /// fin, ce n'est pas une lecture terminée.
    private var justOpened: Bool { Date().timeIntervalSince(startedAt) < 3 }

    // Commandes ajoutées au lecteur du système.
    private let controls = VideoControlsView()
    private var audio: Int64?
    private var subtitleTrack: Int64?
    /// Plafond choisi pendant la lecture ; sinon le réglage du réseau en cours.
    private var chosenKbps: UInt32?
    private var kbps: UInt32 = 0
    /// Épisodes de la série, dans l'ordre (vide pour un film).
    private var episodes: [VideoEntry] = []
    private var changing = false
    /// Épisodes enchaînés sans action de la personne.
    private var chained: UInt32 = 0
    private var nextCancelled = false
    /// Passage déjà sauté tout seul (réglage), pour ne pas gêner un retour en arrière.
    private var skipped: Set<UInt64> = []

    init(request: VideoRequest, core: LarsenCore, offline: Offline, music: Player, onEnd: @escaping (VideoSession, String?) -> Void) {
        self.request = request
        self.version = request.version
        self.core = core
        self.offline = offline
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
        setUpControls()
        Self.topController()?.present(vc, animated: true) { [weak self, weak vc] in
            guard let self, let vc else { return }
            self.controls.install(in: vc.view)
        }

        loadPoster()
        open(version, audio: request.audio, subtitle: request.subtitle, at: request.startMs)
        guard request.entry.item.kind == .episode else { return }
        let copies = request.entry.copies
        Task {
            // Sans réseau : les épisodes gardés sur l'iPhone.
            episodes = core.offlineEpisodes(copies: copies)
            updateControls()
            if let all = try? await core.videoEpisodes(copies: copies), !all.isEmpty { episodes = all }
            updateControls()
        }
    }

    private func loadPoster() {
        let entry = request.entry
        Task {
            guard let key = entry.item.poster ?? entry.item.backdrop else { return }
            let image = await ArtworkLoader.shared.image(key, size: 600)
            guard request.entry.item.uid == entry.item.uid else { return }
            poster = image
            updateNowPlaying()
        }
    }

    /// Ouvre une version à une position : au lancement, puis si une autre copie prend le relais.
    private func open(_ version: VideoVersion, audio: Int64?, subtitle: Int64?, at ms: UInt64) {
        self.version = version
        self.audio = audio
        subtitleTrack = subtitle
        resumeAt = ms
        opening += 1
        let turn = opening
        kbps = chosenKbps ?? VideoQuality.current
        updateControls()
        Task {
            do {
                let file = chosenKbps == nil && !badFiles.contains(version.copy.uid) ? await offline.url(version, audio: audio, subtitle: subtitle) : nil
                guard !stopped, turn == opening else { return }
                local = file != nil
                // AirPlay ferait chercher la vidéo à la télévision, qui n'a pas accès au serveur interne.
                engine.allowsExternalPlayback = file?.scheme != "http"
                updateControls()
                if let file {
                    try await begin(AVURLAsset(url: file), at: ms, turn: turn)
                    return
                }
                let info = try await core.videoStream(version: version, audio: audio, subtitle: subtitle, offsetMs: 0, maxKbps: kbps, h264: h264.contains(version.copy.uid))
                guard !stopped, turn == opening else {
                    if let id = info.session { await core.videoStop(sourceId: version.copy.sourceId, session: id) }
                    return
                }
                session = info.session
                if info.h264Instead { controls.notice("Ce serveur n'envoie pas le HEVC dans un format lisible sur iPhone : image convertie en H.264.") }
                guard let url = URL(string: info.url) else { throw CoreError.Failure(message: "Adresse de flux invalide.") }
                let asset = AVURLAsset(url: url, options: ["AVURLAssetHTTPHeaderFieldsKey": info.headers])
                try await begin(asset, at: ms, turn: turn)
            } catch {
                guard turn == opening else { return }
                fail(describe(error))
            }
        }
    }

    private func begin(_ asset: AVURLAsset, at ms: UInt64, turn: Int) async throws {
        let item = AVPlayerItem(asset: asset)
        item.externalMetadata = metadata()
        observe(item)
        engine.replaceCurrentItem(with: item)
        if ms > 0 {
            await engine.seek(to: CMTime(value: CMTimeValue(ms), timescale: 1000), toleranceBefore: .zero, toleranceAfter: .zero)
        }
        guard !stopped, turn == opening else { return }
        resumeAt = nil
        startedAt = Date()
        lastState = nil
        engine.play()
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
        timeObserver = engine.addPeriodicTimeObserver(forInterval: CMTime(seconds: 0.5, preferredTimescale: 600), queue: .main) { [weak self] _ in
            MainActor.assumeIsolated { self?.tick() }
        }
        endObserver = NotificationCenter.default.addObserver(forName: AVPlayerItem.didPlayToEndTimeNotification, object: item, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated {
                self?.ended()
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
        guard resumeAt == nil else { return }
        if !justOpened { markIfDone() }
        followMarkers()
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
        // Glisser sur la barre fait passer par « en attente » à chaque pas : un seul envoi par état.
        case .playing: if lastState != .playing { report(.playing) }
        case .paused: if lastState != .paused { report(.paused) }
        default: break
        }
    }

    private func report(_ state: PlaybackState) {
        lastReport = Date()
        lastState = state
        let (core, copy, ms) = (core, copy, positionMs)
        Task { try? await core.videoReport(copy: copy, state: state, positionMs: ms) }
    }

    /// Fin de l'œuvre en cours (arrêt ou changement d'épisode) : position vers toutes les copies,
    /// conversion fermée. `done` : vue jusqu'au bout, même si le générique a été passé.
    private func finish(done: Bool = false) {
        let started = engine.currentItem != nil && positionMs > 0 && resumeAt == nil
        let ms = done && copy.durationMs > 0 ? copy.durationMs : positionMs
        if done && !marked {
            marked = true
            let (core, copies) = (core, request.entry.copies)
            Task { try? await core.videoSetWatched(copies: copies, watched: true) }
        } else {
            markIfDone()
        }
        let marked = marked && playbackDone(positionMs: ms, durationMs: copy.durationMs)
        engine.pause()
        unobserve()
        engine.replaceCurrentItem(with: nil)
        let (core, copy, entry, session, onSaved) = (core, copy, request.entry, session, onSaved)
        self.session = nil
        Task {
            if started {
                try? await core.videoReport(copy: copy, state: .stopped, positionMs: ms)
                if !marked { try? await core.videoStopped(copies: entry.copies, played: copy, positionMs: ms) }
                onSaved?(entry)
            }
            if let session { await core.videoStop(sourceId: copy.sourceId, session: session) }
        }
    }

    /// Fermeture, fin ou erreur.
    func stop() {
        guard !stopped else { return }
        finish()
        stopped = true
        MPNowPlayingInfoCenter.default().nowPlayingInfo = nil
        try? AVAudioSession.sharedInstance().setCategory(.playback, mode: .default, policy: .longFormAudio, options: [])
        music.videoEnded()
        onEnd(self, nil)
    }

    // MARK: - Commandes : pistes, qualité, épisodes, repères

    private func setUpControls() {
        controls.isPlaying = { [weak self] in self?.engine.timeControlStatus != .paused }
        controls.onTouch = { [weak self] in self?.chained = 0 }
        controls.onPrevious = { [weak self] in self?.step(-1) }
        controls.onNext = { [weak self] in self?.step(1) }
        controls.onNextNow = { [weak self] in self?.step(1) }
        controls.onCancelNext = { [weak self] in
            self?.nextCancelled = true
            self?.controls.countdown(nil, title: "")
        }
        controls.onSkip = { [weak self] in
            guard let self, let m = self.marker else { return }
            self.skip(m)
        }
        controls.onAudio = { [weak self] t in
            guard let self else { return }
            self.core.videoRemember(item: self.copy, audio: t.language, subtitles: nil)
            self.reopen { self.audio = t.id }
        }
        controls.onSubtitle = { [weak self] t in
            guard let self else { return }
            self.core.videoRemember(item: self.copy, audio: nil, subtitles: t.map { $0.forced ? "forced" : $0.language } ?? "off")
            self.reopen { self.subtitleTrack = t?.id ?? 0 }
        }
        controls.position = { [weak self] in self?.positionMs ?? 0 }
        controls.onChapter = { [weak self] c in self?.remoteSeek(to: Double(c.startMs) / 1000) }
        controls.onQuality = { [weak self] q in self?.reopen { self?.chosenKbps = q } }
    }

    /// Rouvre le flux au même endroit avec d'autres pistes ou un autre plafond.
    private func reopen(_ change: () -> Void) {
        let at = resumeAt ?? positionMs
        change()
        closeStream()
        open(version, audio: audio, subtitle: subtitleTrack, at: at)
    }

    private func updateControls() {
        var s = VideoControlsState()
        // Fichier local sans réseau : pistes et qualité sont celles du téléchargement.
        let fixed = local && !NetworkKind.shared.online
        s.audio = fixed ? [] : version.audio
        s.subtitles = fixed ? [] : version.subtitles
        s.audioID = audio ?? (version.audio.first { $0.selected } ?? version.audio.first)?.id
        s.subtitleID = subtitleTrack ?? version.subtitles.first { $0.selected }?.id ?? 0
        s.kbps = kbps
        s.canCap = !fixed && copy.sourceId.hasPrefix("plex:")
        s.chapters = version.chapters
        s.hasPrevious = neighbour(-1) != nil
        s.hasNext = neighbour(1) != nil
        controls.update(s)
    }

    private func neighbour(_ step: Int) -> VideoEntry? {
        let mine = Set(request.entry.copies.map(\.uid))
        guard let i = episodes.firstIndex(where: { $0.copies.contains { mine.contains($0.uid) } }), episodes.indices.contains(i + step) else { return nil }
        return episodes[i + step]
    }

    /// Passe à l'épisode voisin, dans la même fenêtre. `done` : l'épisode en cours est terminé.
    private func step(_ by: Int, done: Bool = false, automatic: Bool = false) {
        guard !changing, !stopped, let next = neighbour(by) else { return }
        changing = true
        chained = automatic ? chained + 1 : 0
        controls.countdown(nil, title: "")
        controls.offerSkip(nil)
        opening += 1
        finish(done: done)
        Task {
            defer { changing = false }
            do {
                let kept = offline.ready(next)
                let versions = if let v = kept?.version { [v] } else { try await core.videoVersions(copies: next.copies) }
                guard !stopped else { return }
                guard let first = versions.first else { throw CoreError.Failure(message: "Aucune version lisible de l'épisode sur les serveurs joignables.") }
                let t = kept.map { VideoTracks(audio: $0.audio, subtitle: $0.subtitle) } ?? core.videoTracks(version: first)
                // Suivant : du début, sauf épisode déjà commencé.
                request = VideoRequest(entry: next, version: first, audio: t.audio, subtitle: t.subtitle, startMs: next.watched ? 0 : next.resumeMs, versions: versions)
                (marked, nextCancelled, failed, skipped, poster) = (false, false, [], [], nil)
                h264 = []
                loadPoster()
                open(first, audio: t.audio, subtitle: t.subtitle, at: request.startMs)
            } catch {
                guard !stopped else { return }
                controller?.dismiss(animated: true)
                stop()
                onEnd(self, describe(error))
            }
        }
    }

    /// Fin du fichier : épisode suivant (réglage, 3 de suite au plus), sinon fermeture.
    private func ended() {
        if chained > 0, justOpened, lengthMs > 60_000 {
            remoteSeek(to: 0)
            engine.play()
            return
        }
        if !nextCancelled, autoNextAllowed(enabled: VideoOptions.autoNext, chained: chained), neighbour(1) != nil {
            step(1, done: true, automatic: true)
        } else {
            controller?.dismiss(animated: true)
            stop()
        }
    }

    private var lengthMs: UInt64 {
        let d = engine.currentItem?.duration.seconds ?? .nan
        return d.isFinite && d > 0 ? UInt64(d * 1000) : copy.durationMs
    }

    /// Repère à l'endroit lu.
    private var marker: VideoMarker? {
        version.markers.first { positionMs >= $0.startMs && positionMs + 1000 < $0.endMs }
    }

    /// Saute un passage ; le générique de fin d'un épisode mène au suivant.
    private func skip(_ m: VideoMarker) {
        controls.offerSkip(nil)
        if m.kind == .credits, m.endMs + 10_000 >= lengthMs, neighbour(1) != nil {
            step(1, done: true)
        } else {
            remoteSeek(to: Double(min(m.endMs, max(lengthMs, 1000) - 500)) / 1000)
        }
    }

    /// Deux fois par seconde : « Passer… » et compte à rebours des 10 dernières secondes.
    private func followMarkers() {
        let m = marker
        if let m, VideoOptions.autoSkip, engine.timeControlStatus == .playing, !skipped.contains(m.startMs) {
            skipped.insert(m.startMs)
            if m.kind == .intro || autoNextAllowed(enabled: VideoOptions.autoNext, chained: chained) || neighbour(1) == nil {
                skip(m)
                return
            }
        }
        let left = Double(lengthMs) / 1000 - position
        if lengthMs > 60_000, left <= 10, left > 0, !nextCancelled, let next = neighbour(1),
           autoNextAllowed(enabled: VideoOptions.autoNext, chained: chained) {
            controls.countdown(Int(left.rounded(.up)), title: "S\(next.item.season) É\(next.item.episode) · \(next.item.title)")
        } else {
            controls.countdown(nil, title: "")
        }
        controls.offerSkip(m?.kind)
    }

    private func fail(_ message: String) {
        guard !stopped else { return }
        // Une autre copie prend le relais, à la même position (pistes choisies de nouveau : leurs
        // numéros ne valent que pour un fichier).
        let at = resumeAt ?? positionMs
        if local {
            local = false
            badFiles.insert(copy.uid)
            closeStream()
            let (v, a, s, turn) = (version, audio, subtitleTrack, opening)
            Task {
                // Toutes les copies, pour que la bascule entre serveurs marche aussi.
                if let all = try? await core.videoVersions(copies: request.entry.copies), !all.isEmpty { request.versions = all }
                if !stopped, turn == opening { open(v, audio: a, subtitle: s, at: at) }
            }
            return
        }
        if version.hevc, h264.insert(copy.uid).inserted {
            closeStream()
            open(version, audio: audio, subtitle: subtitleTrack, at: at)
            return
        }
        failed.insert(copy.uid)
        if let next = request.versions.first(where: { !failed.contains($0.copy.uid) }) {
            closeStream()
            let t = core.videoTracks(version: next)
            open(next, audio: t.audio, subtitle: t.subtitle, at: at)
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

    func remotePlay() { chained = 0; engine.play() }
    func remotePause() { chained = 0; engine.pause() }
    func remoteToggle() { chained = 0; engine.timeControlStatus == .paused ? engine.play() : engine.pause() }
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
