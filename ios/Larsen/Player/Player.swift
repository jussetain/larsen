// Lecteur : AVQueuePlayer (repris de plugins/native-audio/ios), file d'attente, aléatoire /
// répétition, écran verrouillé et Centre de contrôle, interruptions et sortie audio,
// rapports au serveur (timeline / scrobble Plex, scrobble Subsonic), écoutes gregoarr et
// reprise de la dernière file au lancement.
//
// AVQueuePlayer ne contient que le titre en cours et, au plus, le titre suivant préchargé
// (enchaînement sans blanc). La file complète vit ici (`queue`), l'URL de chaque flux est
// construite par le cœur Rust au moment de la charger.

import AVFoundation
import Network
import MediaPlayer
import Observation
import SwiftUI
import UIKit

/// Élément du lecteur, marqué de l'uid de son titre.
final class TrackItem: AVPlayerItem {
    var uid = ""
    /// Lu depuis un fichier préchargé (pas de réseau).
    var local = false
    /// Conversion Plex en cours pour ce flux (à fermer quand le lecteur l'abandonne).
    var sourceId = ""
    var session: String?
    var statusObservation: NSKeyValueObservation?
    /// L'égaliseur peut-il s'appliquer ? (nil : pas encore su, false : flux HLS)
    var equalizable: Bool?
    /// Amplification du titre s'il est trop calme (sans effet sur un flux HLS).
    let boost = ItemBoost()
}

private func seconds(_ t: CMTime) -> Double {
    guard t.isNumeric else { return 0 }
    let s = t.seconds
    return s.isFinite ? s : 0
}

@MainActor
@Observable
final class Player {
    /// Ordre de lecture effectif (mélangé si l'aléatoire est actif).
    private(set) var queue: [Track] = [] { didSet { schedulePrefetch() } }
    private(set) var index = 0 { didSet { schedulePrefetch() } }
    private(set) var isPlaying = false
    private(set) var isBuffering = false
    /// Position exacte (à un tick près). Les écrans lisent `shown`.
    @ObservationIgnored private(set) var position: Double = 0 { didSet { publish() } }
    /// Position affichée : ne change que si l'écran en serait différent, jamais en arrière-plan.
    private(set) var shown: Double = 0
    private(set) var duration: Double = 0
    private(set) var shuffle = false
    private(set) var repeatMode: RepeatMode = .off { didSet { schedulePrefetch() } }
    /// Pochette du titre en cours (lecteur, écran verrouillé) et couleur d'ambiance.
    private(set) var artwork: UIImage?
    /// Palette « Aura » du titre en cours (repos : palette du bureau).
    private(set) var palette: AuraPalette = .rest
    /// Forme sonore du titre en cours (hauteurs 0,1…1), vide sans analyse Plex.
    private(set) var waveform: [Float] = []
    /// Minuteur de sommeil en cours (nil : aucun).
    private(set) var sleep: SleepTimer?
    /// S'arrêter à la fin du titre en cours (au lieu d'enchaîner).
    private(set) var stopAfterTrack = false
    /// Fondu enchaîné entre deux titres, en secondes (0 : aucun). Réglages › Lecture.
    var fadeSeconds: Double = UserDefaults.standard.double(forKey: "larsen.fade") {
        didSet {
            UserDefaults.standard.set(fadeSeconds, forKey: "larsen.fade")
            setPace()
            preloadNext()
        }
    }
    /// Égaliseur : actif, et gain de chaque bande en dB. Réglages › Égaliseur.
    var equalizerOn = UserDefaults.standard.bool(forKey: "larsen.eq.on") {
        didSet {
            UserDefaults.standard.set(equalizerOn, forKey: "larsen.eq.on")
            applyEqualizer()
        }
    }
    var equalizerGains: [Float] = (UserDefaults.standard.array(forKey: "larsen.eq.gains") as? [Double])
        .flatMap { $0.count == 10 ? $0.map { Float($0) } : nil } ?? EqualizerPreset.flat.gains {
        didSet {
            UserDefaults.standard.set(equalizerGains.map { Double($0) }, forKey: "larsen.eq.gains")
            applyEqualizer()
        }
    }
    /// L'égaliseur agit-il sur le titre en cours ? (nil : rien en lecture, ou pas encore su)
    private(set) var equalizable: Bool?
    @ObservationIgnored private let equalizer = EqualizerSettings()
    /// Volume de normalisation du titre en cours, 0…1 (au-dessus, voir `ItemBoost`).
    @ObservationIgnored private var gainFactor: Float = 1
    /// Fondu prévu avec le titre suivant, en secondes (0 dans un même album, ou sans suivant).
    @ObservationIgnored private var fadeOut: Double = 0
    /// Fondu enchaîné en cours : avancement (0…1) et volume de départ du titre qui s'efface.
    @ObservationIgnored private var fadeProgress: Double?
    @ObservationIgnored private var fadeFrom: Float = 1
    @ObservationIgnored private var fadeTask: Task<Void, Never>?
    @ObservationIgnored private var triedAlternates: Set<String> = []
    @ObservationIgnored private var restored = false
    @ObservationIgnored private var savedMark = ""
    @ObservationIgnored private var savedPosition: Double = -100
    @ObservationIgnored private var lastfmDone = false

    var current: Track? { queue.indices.contains(index) ? queue[index] : nil }
    var upcoming: [Track] { index + 1 < queue.count ? Array(queue[(index + 1)...]) : [] }

    private unowned let model: AppModel
    private var core: LarsenCore { model.core }
    /// Deux platines : `engine` joue le titre en cours ; `deck` prépare le suivant quand un fondu
    /// enchaîné est prévu, puis les rôles s'échangent et l'ancienne s'éteint en douceur.
    @ObservationIgnored private var engine = AVQueuePlayer()
    @ObservationIgnored private var deck = AVQueuePlayer()
    /// Préchargement des titres à suivre (Réglages › Lecture).
    let prefetch: Prefetcher
    @ObservationIgnored private var prefetchPending = false
    /// Radio en cours : de quoi la prolonger.
    @ObservationIgnored private var radio: (() async throws -> [Track])?
    @ObservationIgnored private var extending = false
    /// Ordre d'origine (pour couper l'aléatoire).
    @ObservationIgnored private var original: [Track] = []
    @ObservationIgnored private var preloaded: TrackItem?
    @ObservationIgnored private var preloadedIndex = 0
    /// Le titre préchargé attend sur l'autre platine (fondu enchaîné) et non derrière le titre en cours.
    @ObservationIgnored private var preloadedOnDeck = false
    @ObservationIgnored private var loadToken = 0
    @ObservationIgnored private var preloadToken = 0
    @ObservationIgnored private var pendingSeek: Double = 0
    @ObservationIgnored private var errors = 0
    @ObservationIgnored private var timeObservers: [Any] = []
    @ObservationIgnored private var tickers: [AVQueuePlayer] = []
    @ObservationIgnored private var observations: [NSKeyValueObservation] = []
    @ObservationIgnored private var notes: [NSObjectProtocol] = []
    /// Journal de lecture (Réglages › Journal de lecture) : derniers événements du lecteur, pour
    /// comprendre un blocage sur l'appareil. Jamais d'URL complète (le jeton Plex y figure).
    private(set) var events: [String] = []

    /// Vidéo en cours (lecteur vidéo ouvert) : l'écran verrouillé et ses commandes sont à elle.
    weak var video: VideoRemote?
    /// Vues affichées qui suivent la lecture de près (barre du lecteur, paroles).
    enum Detail { case bar, lyrics }
    @ObservationIgnored private var followers: [Detail: Int] = [:]
    @ObservationIgnored private var background = false
    /// Observateurs de position, et leur cadence.
    @ObservationIgnored private var pace: Double = 0
    @ObservationIgnored private var watchdog: Task<Void, Never>?
    @ObservationIgnored private var watchPos: Double = -1
    @ObservationIgnored private var stuckSince: Date?
    // Écoute en cours (gregoarr) et rapports au serveur.
    @ObservationIgnored private var listenTrack: Track?
    @ObservationIgnored private var listenStart = Date()
    @ObservationIgnored private var listened: Double = 0
    @ObservationIgnored private var lastTick: Double?
    @ObservationIgnored private var scrobbled = false
    @ObservationIgnored private var lastReport = Date.distantPast
    /// Titres déjà rechargés après une erreur (une seule nouvelle tentative chacun).
    @ObservationIgnored private var retried: Set<String> = []
    /// Changements de réseau (Wi-Fi ↔ données mobiles) : adresses Plex à revérifier.
    @ObservationIgnored private let pathMonitor = NWPathMonitor()
    /// Éléments dont la conversion Plex est ouverte (voir closeAbandoned).
    @ObservationIgnored private var converting: [TrackItem] = []
    /// Type de réseau actuel (Wi-Fi, données mobiles…), pour ignorer les signaux sans changement.
    @ObservationIgnored private var networkKind: String?
    @ObservationIgnored private var lastSave = Date.distantPast
    @ObservationIgnored private var lastState: PlaybackState = .stopped

    init(model: AppModel) {
        self.model = model
        prefetch = Prefetcher(core: model.core)
        prefetch.kept = { [offline = model.offline] t in offline.file(t) }
        configureSession()
        for p in [engine, deck] {
            p.actionAtItemEnd = .advance
            p.automaticallyWaitsToMinimizeStalling = true
            // Seule la platine active compte ; l'autre se prépare ou s'éteint.
            observations.append(p.observe(\.timeControlStatus, options: [.new]) { [weak self] p, _ in
                Task { @MainActor in
                    if let self, self.engine === p { self.statusChanged() }
                }
            })
            observations.append(p.observe(\.currentItem, options: [.new]) { [weak self] p, _ in
                Task { @MainActor in
                    if let self, self.engine === p { self.itemChanged() }
                }
            })
        }
        setPace()
        applyEqualizer()
        let nc = NotificationCenter.default
        notes.append(nc.addObserver(forName: AVPlayerItem.didPlayToEndTimeNotification, object: nil, queue: .main) { [weak self] n in
            let item = n.object as? TrackItem
            MainActor.assumeIsolated { self?.didFinish(item) }
        })
        for (name, away) in [(UIApplication.didEnterBackgroundNotification, true), (UIApplication.willEnterForegroundNotification, false)] {
            notes.append(nc.addObserver(forName: name, object: nil, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated {
                    guard let self else { return }
                    self.background = away
                    self.setPace()
                    if !away, self.engine.currentItem != nil { self.position = self.exactPosition }
                }
            })
        }
        // Lecture interrompue avant la fin (flux coupé, fichier illisible) : sans cela, le lecteur
        // restait figé sur un titre mort.
        notes.append(nc.addObserver(forName: AVPlayerItem.failedToPlayToEndTimeNotification, object: nil, queue: .main) { [weak self] n in
            let item = n.object as? TrackItem
            let message = (n.userInfo?[AVPlayerItemFailedToPlayToEndTimeErrorKey] as? Error)?.localizedDescription
            MainActor.assumeIsolated { self?.failedToEnd(item, message) }
        })
        notes.append(nc.addObserver(forName: AVAudioSession.interruptionNotification, object: nil, queue: .main) { [weak self] n in
            let type = n.userInfo?[AVAudioSessionInterruptionTypeKey] as? UInt
            let options = n.userInfo?[AVAudioSessionInterruptionOptionKey] as? UInt
            MainActor.assumeIsolated { self?.interrupted(type: type, options: options) }
        })
        notes.append(nc.addObserver(forName: AVAudioSession.routeChangeNotification, object: nil, queue: .main) { [weak self] n in
            let reason = n.userInfo?[AVAudioSessionRouteChangeReasonKey] as? UInt
            MainActor.assumeIsolated { self?.routeChanged(reason: reason) }
        })
        notes.append(nc.addObserver(forName: AVAudioSession.mediaServicesWereResetNotification, object: nil, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated { self?.configureSession() }
        })
        // iOS signale aussi des mises à jour sans vrai changement (des dizaines en Wi-Fi) : on ne
        // réagit qu'au passage Wi-Fi ↔ données mobiles ↔ filaire, ou à un réseau perdu ou retrouvé.
        // Sinon chaque signal faisait revérifier l'adresse Plex, parfois au mauvais moment.
        pathMonitor.pathUpdateHandler = { [weak self] path in
            let kind = path.status != .satisfied ? "aucun"
                : path.usesInterfaceType(.wifi) ? "Wi-Fi"
                : path.usesInterfaceType(.cellular) ? "données mobiles"
                : path.usesInterfaceType(.wiredEthernet) ? "filaire" : "autre"
            Task { @MainActor in
                guard let self, kind != self.networkKind else { return }
                let first = self.networkKind == nil
                self.networkKind = kind
                self.core.setCellular(on: kind == "données mobiles")
                if first { return }
                self.core.networkChanged()
                self.log("Réseau changé : \(kind)")
            }
        }
        pathMonitor.start(queue: .global(qos: .utility))
        setupRemoteCommands()
        watchdog = Task { @MainActor [weak self] in
            while !Task.isCancelled {
                // Seule la fin d'un titre se bloque : inutile de vérifier chaque seconde avant.
                let s = self?.untilWatch ?? 5
                try? await Task.sleep(for: .seconds(s), tolerance: .seconds(s / 5))
                self?.watch()
            }
        }
        prefetch.onReady = { [weak self] uid in self?.prefetched(uid) }
        // La file enregistrée est relue après le premier affichage (RootView → restoreQueue).
    }

    // MARK: - Position affichée et cadence

    func follow(_ d: Detail, _ on: Bool) {
        followers[d, default: 0] += on ? 1 : -1
        if on { publish(force: true) }
    }

    private func publish(force: Bool = false) {
        guard !background else { return }
        let gap = position - shown
        // Retour en arrière, saut, début : tout de suite.
        if !force, gap >= 0, gap < 2, position > 0, duration > 0 {
            if followers[.lyrics, default: 0] > 0 {
                // Paroles : à chaque tick.
            } else if followers[.bar, default: 0] > 0 {
                // Barre large : un changement de seconde, ou un demi-point.
                guard Int(position) != Int(shown) || gap / duration >= 0.0014 else { return }
            } else {
                // Anneau du mini-lecteur : un demi-point.
                guard gap / duration >= 0.0045 else { return }
            }
        }
        if shown != position { shown = position }
    }

    /// Quatre ticks par seconde à l'écran, ou si un volume ou un fondu en dépend ; un seul sinon.
    private func setPace() {
        let p = background && fadeSeconds == 0 && sleep == nil && shared == nil ? 1 : 0.25
        guard p != pace else { return }
        pace = p
        for (o, player) in zip(timeObservers, tickers) { player.removeTimeObserver(o) }
        tickers = [engine, deck]
        timeObservers = tickers.map { p in
            p.addPeriodicTimeObserver(forInterval: CMTime(seconds: pace, preferredTimescale: 600), queue: .main) { [weak self, weak p] time in
                MainActor.assumeIsolated {
                    if let self, self.engine === p { self.tick(time) }
                }
            }
        }
    }

    /// Délai avant la prochaine vérification du chien de garde.
    private var untilWatch: Double {
        guard isPlaying else { return 5 }
        return min(5, max(1, duration - position - 10))
    }

    // MARK: - Commandes

    /// Lance une liste de titres à partir de `startAt` (mélangée si `shuffled`).
    func play(_ tracks: [Track], startAt: Int = 0, shuffled: Bool = false) {
        guard !tracks.isEmpty else { return }
        if let jam = shared { return jam.propose(Array(tracks[min(max(startAt, 0), tracks.count - 1)...]), mode: "now") }
        let start = min(max(startAt, 0), tracks.count - 1)
        original = tracks
        shuffle = shuffled
        radio = nil
        if shuffled {
            var rest = tracks
            let first = rest.remove(at: shuffled && startAt == 0 ? Int.random(in: 0..<tracks.count) : start)
            rest.shuffle()
            queue = [first] + rest
            load(0, autoplay: true)
        } else {
            queue = tracks
            load(start, autoplay: true)
        }
    }

    func togglePlayPause() {
        if guest != nil, jamHeld { return resume() }
        if let jam = guest { return jam.control(isPlaying ? "pause" : "play") }
        isPlaying ? pause() : resume()
    }

    /// Arrête tout et vide la file (déconnexion des serveurs).
    func stopAndClear() {
        jam?.leave()
        loadToken += 1
        preloadToken += 1
        clearDeck()
        engine.pause()
        engine.removeAllItems()
        closeAbandoned()
        queue = []
        radio = nil
        original = []
        index = 0
        preloaded = nil
        artwork = nil
        waveform = []
        palette = .rest
        savedMark = ""
        MPNowPlayingInfoCenter.default().nowPlayingInfo = nil
        prefetch.purge()
        let core = self.core
        Task { await core.saveQueue(queue: SavedQueue(tracks: [], index: 0, position: 0, shuffle: false, repeatMode: repeatMode)) }
    }

    func pause() {
        // Casque débranché, appel, vidéo ouverte : on s'arrête chez soi, sans arrêter les autres.
        if guest != nil { jamHeld = true }
        pauseNow()
    }

    private func pauseNow() {
        if fadeProgress != nil {
            // Le titre qui s'efface ne revient pas ; le nouveau reprendra à plein volume.
            endFade()
            applyVolume()
            preloadNext()
        }
        engine.pause()
        persist()
    }

    func resume() {
        if let jam = guest {
            jamHeld = false
            return jam.mirror()
        }
        guard current != nil else { return }
        log("Lecture demandée (position \(Int(position)) s sur \(Int(duration)) s)")
        guard let item = engine.currentItem else {
            // File restaurée au lancement, ou fin de file : on recharge le titre.
            load(index, autoplay: true, at: pendingSeek)
            return
        }
        // Titre en échec ou arrivé au bout : relire le même titre sur l'élément mort ne fait
        // rien, on le recharge (au début s'il était fini).
        let ended = duration > 1 && position >= duration - 0.5
        if item.status == .failed || ended {
            load(index, autoplay: true, at: ended ? 0 : position)
            return
        }
        activateSession()
        engine.play()
    }

    func next() {
        guard !queue.isEmpty else { return }
        if let jam = guest { return jam.control("next") }
        if engine.currentItem != nil, advanceToPreloaded() {
            engine.play()
        } else if let n = nextIndex(auto: false) {
            load(n, autoplay: true)
        } else {
            reachedEnd()
        }
    }

    func previous() {
        guard !queue.isEmpty else { return }
        if let jam = guest { return jam.control("prev") }
        if position > 3 {
            seek(to: 0)
        } else if index > 0 {
            load(index - 1, autoplay: true)
        } else if repeatMode == .all, queue.count > 1 {
            load(queue.count - 1, autoplay: true)
        } else {
            seek(to: 0)
        }
    }

    func seek(to s: Double) {
        if let jam = guest { return jam.control("seek", ["ms": Int(max(0, s) * 1000)]) }
        move(to: s)
    }

    private func move(to s: Double) {
        defer { jam?.host?.syncSoon() }
        let target = max(0, duration > 0 ? min(s, duration - 0.5) : s)
        position = target
        lastTick = nil
        guard engine.currentItem != nil else {
            pendingSeek = target
            updateNowPlaying()
            return
        }
        engine.seek(to: CMTime(seconds: target, preferredTimescale: 1000), toleranceBefore: .zero, toleranceAfter: .zero) { [weak self] _ in
            Task { @MainActor in self?.updateNowPlaying() }
        }
    }

    /// Saute à un titre de la file.
    func jump(to i: Int) {
        guard queue.indices.contains(i) else { return }
        if let jam = guest { return jam.control("jump", ["id": jamIDs[safe: i] ?? ""]) }
        load(i, autoplay: true)
    }

    func playNext(_ tracks: [Track]) {
        guard !tracks.isEmpty else { return }
        if let jam = shared { return jam.propose(tracks, mode: "next") }
        guard current != nil else { return play(tracks) }
        queue.insert(contentsOf: tracks, at: index + 1)
        if let cur = current, let oi = original.firstIndex(where: { $0.uid == cur.uid }) {
            original.insert(contentsOf: tracks, at: oi + 1)
        } else {
            original.append(contentsOf: tracks)
        }
        preloadNext()
        persist()
        model.toast(tracks.count > 1 ? "\(tracks.count) titres à suivre" : "« \(tracks[0].title) » à suivre")
    }

    func enqueue(_ tracks: [Track]) {
        guard !tracks.isEmpty else { return }
        if let jam = shared { return jam.propose(tracks, mode: "end") }
        guard current != nil else { return play(tracks) }
        queue.append(contentsOf: tracks)
        original.append(contentsOf: tracks)
        if preloaded == nil { preloadNext() }
        persist()
        model.toast(tracks.count > 1 ? "\(tracks.count) titres ajoutés à la file" : "« \(tracks[0].title) » ajouté à la file")
    }

    /// Retire des titres « à suivre » (positions relatives à `upcoming`).
    /// Vide la file après le titre en cours.
    func clearUpcoming() {
        guard index + 1 < queue.count else { return }
        removeUpcoming(at: IndexSet(0..<(queue.count - index - 1)))
    }

    func removeUpcoming(at offsets: IndexSet) {
        if let jam = guest {
            var ids = Array(jamIDs.dropFirst(index + 1))
            ids.remove(atOffsets: offsets)
            return jam.edit(ids)
        }
        let absolute = offsets.map { index + 1 + $0 }.filter { queue.indices.contains($0) }.sorted(by: >)
        for i in absolute {
            let t = queue.remove(at: i)
            if let oi = original.firstIndex(where: { $0.uid == t.uid }) { original.remove(at: oi) }
        }
        preloadNext()
        persist()
    }

    /// Réordonne les titres « à suivre ».
    func moveUpcoming(from source: IndexSet, to destination: Int) {
        if let jam = guest {
            var ids = Array(jamIDs.dropFirst(index + 1))
            ids.move(fromOffsets: source, toOffset: destination)
            return jam.edit(ids)
        }
        var up = upcoming
        up.move(fromOffsets: source, toOffset: destination)
        queue = Array(queue[...index]) + up
        if !shuffle { original = queue }
        preloadNext()
        persist()
    }

    func toggleShuffle() {
        if shared != nil { return model.toast("Lecture aléatoire indisponible pendant une écoute à plusieurs") }
        shuffle.toggle()
        if let cur = current {
            if shuffle {
                var rest = queue
                rest.remove(at: index)
                rest.shuffle()
                queue = [cur] + rest
                index = 0
            } else {
                queue = original
                index = original.firstIndex(where: { $0.uid == cur.uid }) ?? 0
            }
            preloadNext()
        }
        persist()
    }

    func cycleRepeat() {
        if shared != nil { return model.toast("Répétition indisponible pendant une écoute à plusieurs") }
        switch repeatMode {
        case .off: repeatMode = .all
        case .all: repeatMode = .one
        case .one: repeatMode = .off
        }
        refreshPreload()
        persist()
    }

    func toggleLike() async {
        guard let t = current else { return }
        await model.toggleLike(t)
        updateNowPlaying()
    }

    func rate(_ halves: Int) async {
        guard let t = current else { return }
        await model.rate(t, halves: halves)
        updateNowPlaying()
    }

    func playAlbum(_ a: Album, shuffled: Bool = false) async {
        do {
            play(try await core.albumTracks(sourceId: a.sourceId, albumId: a.id), shuffled: shuffled)
        } catch {
            model.toast(describe(error))
        }
    }

    func queueAlbum(_ a: Album, next: Bool) async {
        do {
            let tracks = try await core.albumTracks(sourceId: a.sourceId, albumId: a.id)
            next ? playNext(tracks) : enqueue(tracks)
        } catch {
            model.toast(describe(error))
        }
    }

    func playPlaylist(_ p: Playlist, shuffled: Bool = false) async {
        do {
            play(try await core.playlistTracks(sourceId: p.sourceId, playlistId: p.id), shuffled: shuffled)
        } catch {
            model.toast(describe(error))
        }
    }

    /// Radio (titre, album, artiste, bibliothèque, genre, ambiance) : `fetch` est rappelé pour la
    /// prolonger tant qu'on l'écoute.
    func startRadio(_ fetch: @escaping () async throws -> [Track]) async {
        do {
            let t = try await fetch()
            if t.isEmpty { return model.toast("Pas de radio pour cet élément") }
            play(t)
            radio = fetch
        } catch {
            model.toast(describe(error))
        }
    }

    /// Prolonge la radio quand il reste moins de 4 titres (comme l'ordinateur), sans reprendre ceux
    /// déjà dans la file.
    private func extendRadio() {
        guard let fetch = radio, shared == nil, !extending, queue.count - index - 1 < 4 else { return }
        extending = true
        Task {
            defer { extending = false }
            guard let more = try? await fetch(), radio != nil else { return }
            let known = Set(queue.map(\.uid))
            let new = more.filter { !known.contains($0.uid) }
            guard !new.isEmpty else {
                radio = nil // plus rien de neuf : la file se termine normalement
                return
            }
            queue += new
            original += new
            if preloaded == nil { preloadNext() }
            persist()
        }
    }

    /// Radio de toute la bibliothèque (ou de la bibliothèque commune).
    func startLibraryRadio(_ lib: Library) async {
        let core = self.core, ids = model.commonLibraryIDs
        await startRadio {
            if let ids { try await core.randomMulti(libraryIds: ids, count: 30) } else { try await core.randomTracks(libraryId: lib.id, count: 30) }
        }
    }

    /// Lecture aléatoire de toute la bibliothèque.

    func shuffleLibrary(_ lib: Library) async {
        do {
            let tracks = if let ids = model.commonLibraryIDs {
                try await core.randomMulti(libraryIds: ids, count: 200)
            } else {
                try await core.randomTracks(libraryId: lib.id, count: 200)
            }
            play(tracks, shuffled: true)
        } catch {
            model.toast(describe(error))
        }
    }

    // MARK: - Écoute à plusieurs

    /// Source factice d'un titre de la session que nous n'avons pas.
    static let absent = "jam-absent"
    weak var jam: Jam?
    /// Session rejointe : les commandes passent par l'hôte.
    private var guest: Jam? { beforeJam == nil ? nil : jam }
    /// Session en cours, rejointe ou lancée ici : les ajouts sont vérifiés auprès de tous.
    private var shared: Jam? { guest ?? (jam?.host == nil ? nil : jam) }
    /// Position lue à l'instant dans le lecteur (`position` a jusqu'à un quart de seconde de retard).
    var exactPosition: Double { engine.currentItem == nil || pendingSeek > 0 ? position : seconds(engine.currentTime()) }

    /// Session lancée ici : la file à partir du titre en cours devient celle de tous.
    func jamHosting() {
        radio = nil
        shuffle = false
        repeatMode = .off
        queue = Array(queue.dropFirst(index).prefix(301))
        original = queue
        index = 0
        preloadNext()
        persist()
    }

    /// Titres acceptés par tous les participants.
    func jamInsert(_ tracks: [Track], mode: String) {
        let idle = current == nil
        let at = idle || mode == "end" ? queue.count : index + 1
        queue.insert(contentsOf: tracks, at: at)
        original = queue
        if idle || mode == "now" { return load(at, autoplay: true) }
        if at == index + 1 { preloadNext() } else { schedulePrefetch() }
        persist()
    }

    func jamReorder(_ next: [Track]) {
        queue = Array(queue.prefix(index + 1)) + next
        original = queue
        preloadNext()
        persist()
    }

    /// File d'avant la session, rendue en la quittant.
    @ObservationIgnored private var beforeJam: SavedQueue?
    /// Identifiant de chaque élément de la file dans la session.
    @ObservationIgnored private var jamIDs: [String] = []
    var jamCurrent: String? { guest == nil ? nil : jamIDs[safe: index] }

    /// Arrêté chez nous seulement (voir pause) : l'hôte ne relance pas le son à notre place.
    @ObservationIgnored private var jamHeld = false

    func jamStarted() {
        pauseNow()
        jamHeld = false
        beforeJam = SavedQueue(tracks: queue, index: UInt32(index), position: position, shuffle: shuffle, repeatMode: repeatMode)
        radio = nil
        shuffle = false
        repeatMode = .off
        stopAfterTrack = false
    }

    func jamEnded() {
        guard let saved = beforeJam else { return }
        clearPlayback()
        beforeJam = nil
        jamIDs = []
        if saved.tracks.isEmpty { updateNowPlaying() } else { restore(saved) }
    }

    /// Reflète la file de l'hôte ; ne recharge que si le titre en cours change.
    func jamMirror(_ tracks: [Track], ids: [String], index i: Int, playing: Bool, at start: Double) {
        guard guest != nil else { return }
        let playing = playing && !jamHeld
        guard tracks.indices.contains(i) else {
            if !queue.isEmpty { clearPlayback() }
            return
        }
        let same = jamCurrent == ids[i] && current?.uid == tracks[i].uid
        let next = tracks[safe: i + 1]?.uid
        let nextChanged = next != queue[safe: index + 1]?.uid
        if queue.map(\.uid) != tracks.map(\.uid) || jamIDs != ids { (queue, original, jamIDs) = (tracks, tracks, ids) }
        guard same else {
            load(i, autoplay: playing, at: start > 1 ? start : 0)
            return
        }
        if index != i { index = i }
        if nextChanged { preloadNext() }
        guard engine.currentItem != nil else { return }
        if playing, engine.timeControlStatus == .paused {
            activateSession()
            engine.play()
        } else if !playing, engine.timeControlStatus != .paused {
            pauseNow()
        }
    }

    func jamSeek(_ s: Double) { move(to: s) }

    /// Vide la lecture sans toucher à la file enregistrée.
    private func clearPlayback() {
        loadToken += 1
        preloadToken += 1
        finishListen()
        clearDeck()
        engine.pause()
        engine.removeAllItems()
        closeAbandoned()
        preloaded = nil
        (queue, original, index, position, duration) = ([], [], 0, 0, 0)
        trackChanged()
    }

    // MARK: - Chargement

    private func load(_ i: Int, autoplay: Bool, at start: Double = 0) {
        guard queue.indices.contains(i) else { return }
        finishListen()
        index = i
        let track = queue[i]
        log("Chargement : \(track.title) (début \(Int(start)) s, lecture \(autoplay ? "auto" : "non"))")
        loadToken += 1
        let token = loadToken
        preloadToken += 1
        clearDeck()
        engine.removeAllItems()
        let closing = closeAbandoned()
        preloaded = nil
        pendingSeek = start
        position = start
        duration = Double(track.durationMs) / 1000
        startListen(track)
        trackChanged()
        // Écoute à plusieurs : titre que nous n'avons pas, ou pas encore trouvé.
        guard track.sourceId != Self.absent else {
            engine.pause()
            return
        }
        Task {
            do {
                // Conversions abandonnées fermées d'abord : Plex refuse une seconde conversion du
                // même titre pour le même client tant que la première reste ouverte (retour sur
                // un titre déjà joué, rechargement après une erreur).
                await closing.value
                guard token == loadToken else { return }
                let item = try await makeItem(track)
                guard token == loadToken else {
                    close(item)
                    return
                }
                setLevel(item, index)
                engine.insert(item, after: nil)
                logLevel(item, index)
                if autoplay {
                    activateSession()
                    engine.play()
                }
                preloadNext()
            } catch {
                guard token == loadToken else { return }
                failed(describe(error))
            }
        }
    }

    private func makeItem(_ t: Track) async throws -> TrackItem {
        if let file = prefetch.localURL(t) {
            log("Fichier sur l'iPhone : \(file.pathExtension)")
            // MP3 converti par Plex : sans en-tête Xing, la durée estimée est fausse (~20 %) et
            // le positionnement aussi ; le mode précis analyse le fichier (local, donc rapide).
            let item = TrackItem(asset: AVURLAsset(url: file, options: [AVURLAssetPreferPreciseDurationAndTimingKey: true]))
            item.uid = t.uid
            item.local = true
            item.statusObservation = item.observe(\.status, options: [.new]) { [weak self] it, _ in
                Task { @MainActor in self?.itemStatus(it) }
            }
            attachEqualizer(item)
            return item
        }
        guard t.sourceId != Self.absent else { throw CoreError.Failure(message: "Titre indisponible.") }
        let s = try await core.stream(track: t)
        guard let url = URL(string: s.url) else { throw CoreError.Failure(message: "Adresse de flux invalide.") }
        log("Flux \(s.transcoded ? "converti" : "direct") : \(url.host ?? "?")\(url.path.hasSuffix(".m3u8") ? " (HLS)" : "")")
        var options: [String: Any] = [:]
        if !s.headers.isEmpty {
            // Clé reconnue par AVFoundation : en-têtes HTTP ajoutés à toutes les requêtes du média.
            options["AVURLAssetHTTPHeaderFieldsKey"] = s.headers
        }
        let item = TrackItem(asset: AVURLAsset(url: url, options: options))
        item.uid = t.uid
        item.sourceId = t.sourceId
        item.session = s.session
        if s.session != nil { converting.append(item) }
        // Réserve large : le titre continue pendant un trou de réseau (0 laisserait le système
        // choisir, souvent bien moins).
        item.preferredForwardBufferDuration = 300
        item.statusObservation = item.observe(\.status, options: [.new]) { [weak self] it, _ in
            Task { @MainActor in self?.itemStatus(it) }
        }
        attachEqualizer(item)
        return item
    }

    /// Pose l'égaliseur sur un élément, s'il est actif et si le média le permet.
    private func attachEqualizer(_ item: TrackItem) {
        if (item.asset as? AVURLAsset)?.url.path.hasSuffix(".m3u8") == true {
            item.equalizable = false
            return
        }
        item.equalizable = true
        guard equalizerOn || item.boost.current > 1, item.audioMix == nil else { return }
        let settings = equalizer, boost = item.boost
        Task {
            guard let mix = await EqualizerMix.make(for: item.asset, settings: settings, boost: boost) else {
                item.equalizable = false
                updateEqualizable()
                return
            }
            if item.audioMix == nil { item.audioMix = mix }
        }
    }

    private func applyEqualizer() {
        equalizer.set(equalizerOn ? equalizerGains : EqualizerPreset.flat.gains)
        guard equalizerOn else { return }
        for case let item as TrackItem in engine.items() + deck.items() { attachEqualizer(item) }
    }

    private func updateEqualizable() {
        let e = (engine.currentItem as? TrackItem)?.equalizable
        if e != equalizable { equalizable = e }
    }

    /// Titre suivant : `auto` = fin naturelle du titre (répéter un titre : pas de suivant).
    private func nextIndex(auto: Bool) -> Int? {
        guard !queue.isEmpty else { return nil }
        if auto && repeatMode == .one { return index }
        if index + 1 < queue.count { return index + 1 }
        return repeatMode == .all ? 0 : nil
    }

    /// Précharge le titre suivant juste après le titre en cours (enchaînement sans blanc).
    /// Le suivant prévu a-t-il changé (répétition, arrêt après le titre) ? Sinon on garde le
    /// préchargement : chaque nouveau flux peut lancer une conversion côté Plex.
    private func refreshPreload() {
        updateEndAction()
        let wanted = preloadTarget
        let have = preloaded == nil ? nil : preloadedIndex
        if wanted != have { preloadNext() }
    }

    private func preloadNext() {
        preloadToken += 1
        let token = preloadToken
        if let p = preloaded, p !== engine.currentItem { dropPreloaded(p) }
        preloaded = nil
        updateNeighbours()
        updateEndAction()
        extendRadio()
        // Fondu en cours : l'autre platine finit de s'éteindre, on précharge juste après.
        guard fadeProgress == nil else { return }
        guard engine.currentItem != nil, let ni = preloadTarget else { return }
        let track = queue[ni]
        Task {
            guard let item = try? await makeItem(track) else { return }
            guard token == preloadToken, let cur = engine.currentItem, engine.canInsert(item, after: cur) else {
                close(item)
                return
            }
            setLevel(item, ni)
            learnLevel(track)
            if fadeOut > 0 {
                deck.removeAllItems()
                deck.volume = 0
                deck.insert(item, after: nil)
                preloadedOnDeck = true
            } else {
                engine.insert(item, after: cur)
                preloadedOnDeck = false
            }
            preloaded = item
            preloadedIndex = ni
        }
    }

    private func dropPreloaded(_ p: TrackItem) {
        engine.remove(p)
        deck.remove(p)
        close(p)
        preloadedOnDeck = false
    }

    // MARK: - Fondu enchaîné

    /// Passe tout de suite au titre préchargé, où qu'il attende. Faux s'il n'y en a pas.
    private func advanceToPreloaded() -> Bool {
        guard let p = preloaded else { return false }
        if preloadedOnDeck {
            swapDecks(fade: 0)
            return true
        }
        guard engine.items().contains(where: { $0 === p }) else { return false }
        engine.advanceToNextItem()
        return true
    }

    /// Fin du titre proche et suivant prêt : le fondu enchaîné commence.
    private func crossfadeIfDue() {
        let left = duration - position
        guard fadeOut > 0, fadeProgress == nil, isPlaying, preloadedOnDeck, preloaded?.status == .readyToPlay,
              duration > fadeOut * 3, left <= fadeOut, left > 0.5 else { return }
        log("Fondu enchaîné (\(Int(left.rounded())) s)")
        // La fin du titre s'entend pendant le fondu : l'écoute est complète.
        listened += left
        if !scrobbled, let t = current {
            scrobbled = true
            let core = self.core
            Task { try? await core.scrobble(track: t) }
        }
        swapDecks(fade: left)
    }

    /// Échange les platines : le titre préchargé devient le titre en cours. `fade` : durée pendant
    /// laquelle l'ancien s'efface (0 : il s'arrête net).
    private func swapDecks(fade: Double) {
        endFade()
        preloadedOnDeck = false
        fadeFrom = engine.volume
        (engine, deck) = (deck, engine)
        if fade > 0 {
            deck.actionAtItemEnd = .advance
            fadeProgress = 0
        } else {
            deck.pause()
            deck.removeAllItems()
        }
        movedToPreloaded()
        applyVolume()
        engine.play()
        statusChanged()
        guard fade > 0 else { return }
        fadeTask = Task { [weak self] in
            var last = Date()
            while !Task.isCancelled {
                try? await Task.sleep(for: .milliseconds(40))
                guard let self, !Task.isCancelled, let p = self.fadeProgress else { return }
                let now = Date(), step = now.timeIntervalSince(last)
                last = now
                // Le suivant n'a pas encore de son (réseau) : l'ancien ne baisse pas dans le vide.
                guard self.engine.timeControlStatus == .playing || self.deck.currentItem == nil else { continue }
                let next = p + step / fade
                if next >= 1 {
                    self.endFade()
                    self.applyVolume()
                    self.preloadNext()
                    return
                }
                self.fadeProgress = next
                self.applyVolume()
            }
        }
    }

    /// Termine le fondu : l'ancienne platine se tait et rend sa conversion.
    private func endFade() {
        fadeTask?.cancel()
        fadeTask = nil
        guard fadeProgress != nil else { return }
        fadeProgress = nil
        deck.pause()
        deck.removeAllItems()
        closeAbandoned()
    }

    /// Vide la seconde platine (nouvelle file, arrêt).
    private func clearDeck() {
        endFade()
        preloadedOnDeck = false
        deck.pause()
        deck.removeAllItems()
    }

    /// Titre à précharger derrière le titre en cours. Rien quand on répète un titre : on revient
    /// au début du même élément (voir restartInPlace). Un second flux du même titre ferait
    /// demander à Plex une deuxième conversion du même morceau pendant la première, et
    /// « Lecture impossible : ressource indisponible » (Opus converti en HLS, 21.5).
    private var preloadTarget: Int? {
        stopAfterTrack || repeatMode == .one ? nil : nextIndex(auto: true)
    }

    /// Répéter un titre : le lecteur garde l'élément fini (en pause) pour le relire du début ;
    /// sinon il passe au suivant préchargé, ou se vide en fin de file.
    private func updateEndAction() {
        let action: AVPlayer.ActionAtItemEnd = repeatMode == .one && !stopAfterTrack ? .pause : .advance
        if engine.actionAtItemEnd != action { engine.actionAtItemEnd = action }
    }

    /// Fenêtre de préchargement : titres à suivre dans l'ordre de lecture (avec la répétition
    /// de la file, on reboucle au début). Regroupé : plusieurs changements d'affilée = un seul calcul.
    private func schedulePrefetch() {
        guard !prefetchPending else { return }
        prefetchPending = true
        Task { @MainActor [weak self] in
            guard let self else { return }
            self.prefetchPending = false
            self.updateNeighbours()
            var next = self.upcoming
            if self.repeatMode == .all, self.index > 0 { next += self.queue[..<self.index] }
            self.prefetch.update(current: self.current, upcoming: self.repeatMode == .one ? [] : next)
        }
    }

    /// Un titre vient d'être préchargé : s'il est le suivant prévu et lu en flux, on le remplace
    /// par le fichier (l'enchaînement ne dépendra plus du réseau).
    private func prefetched(_ uid: String) {
        if let p = preloaded, p.uid == uid, !p.local {
            preloadNext()
        }
    }

    private func failed(_ message: String) {
        log("Erreur : \(message)")
        // Réseau perdu mais titre préchargé entre-temps : on reprend depuis l'iPhone, au même endroit.
        if let t = current, prefetch.localURL(t) != nil, (engine.currentItem as? TrackItem)?.local != true {
            load(index, autoplay: true, at: position)
            return
        }
        // Première erreur sur ce titre : l'adresse du serveur a pu changer (Wi-Fi → 4G) ; on la
        // fait revérifier et on recharge au même endroit, une fois.
        if let t = current, !retried.contains(t.uid) {
            retried.insert(t.uid)
            core.networkChanged()
            log("Nouvelle tentative (adresse du serveur revérifiée)")
            load(index, autoplay: true, at: position)
            return
        }
        // Serveur injoignable : une autre copie du même titre prend le relais, au même endroit.
        if let t = current, !triedAlternates.contains(t.uid) {
            triedAlternates.insert(t.uid)
            let token = loadToken, at = position
            Task {
                let copies = await core.trackCopies(track: t)
                guard token == loadToken, current?.uid == t.uid else { return }
                if let alt = copies.first(where: { !triedAlternates.contains($0.uid) }) {
                    log("Autre copie du titre")
                    queue[index] = alt
                    load(index, autoplay: true, at: at)
                } else {
                    giveUp(message)
                }
            }
            return
        }
        giveUp(message)
    }

    /// Aucune copie lisible : on le dit et on passe au titre suivant.
    private func giveUp(_ message: String) {
        triedAlternates = []
        errors += 1
        model.toast("Lecture impossible : \(message)")
        if errors < 3, let n = nextIndex(auto: false), n != index {
            load(n, autoplay: true)
        } else {
            errors = 0
            engine.pause()
            isPlaying = false
        }
    }

    // MARK: - Minuteur, arrêt après le titre, volume

    /// Lance (ou coupe, avec nil) le minuteur de sommeil.
    func setSleep(_ timer: SleepTimer?) {
        sleep = timer
        setPace()
        stopAfterTrack = timer == .endOfTrack || (timer == .endOfAlbum && isLastOfAlbum)
        refreshPreload()
        applyVolume()
    }

    /// « Arrêter après ce titre ».
    func toggleStopAfterTrack() {
        stopAfterTrack.toggle()
        if !stopAfterTrack, sleep == .endOfTrack || sleep == .endOfAlbum { sleep = nil }
        refreshPreload()
    }

    /// Le titre en cours est-il le dernier de son album dans la file ?
    private var isLastOfAlbum: Bool {
        guard let t = current else { return true }
        guard let n = nextIndex(auto: true) else { return true }
        return queue[n].albumId != t.albumId || queue[n].albumId == nil
    }

    /// Volume = normalisation × fondu enchaîné (à puissance égale, comme l'ordinateur) × fondu du
    /// minuteur (30 s).
    private func applyVolume() {
        var v = gainFactor
        var timer: Float = 1
        if case .at(let end) = sleep { timer = Float(min(1, max(0, end.timeIntervalSinceNow / 30))) }
        if let p = fadeProgress {
            v *= Float(sin(p * .pi / 2))
            deck.volume = fadeFrom * Float(cos(p * .pi / 2)) * timer
        }
        v *= timer
        if abs(engine.volume - v) > 0.005 { engine.volume = v }
    }

    private func reachedEnd() {
        log("Fin de la file")
        clearDeck()
        engine.pause()
        // Plus d'élément fini dans le lecteur : « lecture » rechargera le titre au début.
        engine.removeAllItems()
        closeAbandoned()
        preloaded = nil
        isPlaying = false
        deactivateSession()
        finishListen()
        report(.stopped)
        pendingSeek = 0
        position = 0
        persist()
        updateNowPlaying()
    }

    // MARK: - Événements du lecteur

    private func tick(_ time: CMTime) {
        guard engine.currentItem != nil else { return }
        let now = seconds(time)
        if isPlaying, let last = lastTick {
            let d = now - last
            if d > 0 && d < 2 { listened += d } // un saut n'est pas de l'écoute
        }
        lastTick = now
        position = now
        if let item = engine.currentItem {
            let d = seconds(item.duration)
            // Fichier préchargé : la durée du serveur fait foi (voir makeItem).
            if d > 0, !((item as? TrackItem)?.local == true && (current?.durationMs ?? 0) > 0) { if duration != d { duration = d } }
        }
        if case .at(let end) = sleep, isPlaying, end.timeIntervalSinceNow <= 0 {
            // Minuteur écoulé : pause (le volume est déjà descendu à zéro).
            sleep = nil
            pause()
            deactivateSession()
        }
        applyVolume()
        crossfadeIfDue()
        guard let t = current, isPlaying else { return }
        // Compteur de lectures du serveur : à 90 % du titre.
        if !scrobbled, playbackDone(positionMs: UInt64(max(0, position) * 1000), durationMs: UInt64(max(0, duration) * 1000)) {
            scrobbled = true
            let core = self.core
            Task { try? await core.scrobble(track: t) }
        }
        // Last.fm : après la moitié du titre ou 4 minutes d'écoute réelle (règle Last.fm).
        if !lastfmDone, model.lastfmUser != nil, lastfmDue(listenedSecs: listened, durationSecs: duration) {
            lastfmDone = true
            let core = self.core, started = Int64(listenStart.timeIntervalSince1970)
            Task { await core.lastfmScrobble(track: t, startedAtUnix: started) }
        }
        if Date().timeIntervalSince(lastReport) >= 10 { report(.playing) }
        if Date().timeIntervalSince(lastSave) >= 15 { persist() }
    }

    private func statusChanged() {
        let st = engine.timeControlStatus
        log("État : \(statusName)")
        isPlaying = st != .paused
        isBuffering = st == .waitingToPlayAtSpecifiedRate
        if st == .playing { errors = 0 }
        let state: PlaybackState = st == .paused ? .paused : .playing
        if state != lastState { report(state) }
        if state == .paused { persist() }
        updateNowPlaying()
    }

    private func itemChanged() {
        // Titre fini et retiré par le lecteur : sa conversion Plex est fermée.
        closeAbandoned()
        updateEqualizable()
        guard let item = engine.currentItem as? TrackItem, let p = preloaded, item === p else { return }
        movedToPreloaded()
        report(.playing)
    }

    /// Le titre préchargé est devenu le titre en cours (enchaînement, fondu ou « Suivant »).
    private func movedToPreloaded() {
        triedAlternates = []
        finishListen()
        preloaded = nil
        index = preloadedIndex
        pendingSeek = 0
        position = 0
        if let t = current {
            duration = Double(t.durationMs) / 1000
            startListen(t)
        }
        trackChanged()
        updateEqualizable()
        preloadNext()
        persist()
    }

    private func itemStatus(_ item: TrackItem) {
        if item.status == .failed { log("Élément en échec : \(item.error?.localizedDescription ?? "?")") }
        switch item.status {
        case .readyToPlay:
            guard item === engine.currentItem else { return }
            retried.remove(item.uid)
            let d = seconds(item.duration)
            // Fichier préchargé : la durée du serveur fait foi (voir makeItem).
            if d > 0, !((item as? TrackItem)?.local == true && (current?.durationMs ?? 0) > 0) { duration = d }
            if pendingSeek > 0 {
                let s = pendingSeek
                pendingSeek = 0
                engine.seek(to: CMTime(seconds: s, preferredTimescale: 1000), toleranceBefore: .zero, toleranceAfter: .zero)
            }
            updateNowPlaying()
        case .failed:
            if item === preloaded {
                dropPreloaded(item)
                preloaded = nil
            } else if item === engine.currentItem {
                failed(item.error?.localizedDescription ?? "erreur inconnue")
            }
        default:
            break
        }
    }

    private func didFinish(_ item: TrackItem?) {
        log("Fin du titre (répétition : \(repeatMode), suivant prêt : \(preloaded != nil ? "oui" : "non"))")
        // Suivant prêt sur l'autre platine sans que le fondu ait eu lieu (titre court, suivant prêt
        // trop tard) : on y passe directement.
        if let item, preloadedOnDeck, fadeProgress == nil, item.uid == current?.uid, engine.currentItem == nil || engine.currentItem === item {
            _ = advanceToPreloaded()
            return
        }
        // Un titre préchargé prend le relais tout seul (voir itemChanged).
        guard let item, preloaded == nil, item.uid == current?.uid,
              engine.currentItem == nil || engine.currentItem === item else { return }
        if stopAfterTrack {
            // « Arrêter après ce titre » ou minuteur de fin de titre / d'album : on se place sur
            // le suivant, en pause.
            stopAfterTrack = false
            if sleep == .endOfTrack || sleep == .endOfAlbum { sleep = nil }
            if let n = nextIndex(auto: false) { load(n, autoplay: false) } else { reachedEnd() }
            return
        }
        if repeatMode == .one {
            if engine.currentItem === item, item.status == .readyToPlay {
                restartInPlace(item)
            } else {
                load(index, autoplay: true)
            }
        } else if let n = nextIndex(auto: false) {
            load(n, autoplay: true)
        } else {
            reachedEnd()
        }
    }

    /// Répéter un titre : retour au début du même élément, sans nouveau flux. Si le serveur
    /// ne sert plus le début (conversion terminée et effacée), on recharge le titre.
    private func restartInPlace(_ item: TrackItem) {
        log("Répétition : retour au début du même élément")
        finishListen()
        if let t = current { startListen(t) }
        pendingSeek = 0
        position = 0
        let token = loadToken
        engine.seek(to: .zero, toleranceBefore: .zero, toleranceAfter: .zero) { [weak self] done in
            Task { @MainActor in
                guard let self, token == self.loadToken, self.engine.currentItem === item else { return }
                if done {
                    self.activateSession()
                    self.engine.play()
                } else {
                    self.log("Retour au début impossible : rechargement du titre")
                    self.load(self.index, autoplay: true)
                }
            }
        }
        report(.playing)
        updateNowPlaying()
        persist()
    }

    /// Ferme la conversion Plex d'un élément abandonné (une seule fois).
    @discardableResult
    private func close(_ item: TrackItem) -> Task<Void, Never> {
        converting.removeAll { $0 === item }
        guard let session = item.session else { return Task {} }
        item.session = nil
        let core = self.core, source = item.sourceId
        return Task { await core.streamStop(sourceId: source, session: session) }
    }

    /// Ferme les conversions des éléments que le lecteur ne contient plus. La tâche rendue se
    /// termine quand Plex a répondu (ou après quelques secondes).
    @discardableResult
    private func closeAbandoned() -> Task<Void, Never> {
        let kept = engine.items() + deck.items()
        let gone = converting.filter { c in !kept.contains { $0 === c } }
        let tasks = gone.map { close($0) }
        return Task { for t in tasks { await t.value } }
    }

    func log(_ text: String) {
        let f = Date.FormatStyle().hour(.twoDigits(amPM: .omitted)).minute(.twoDigits).second(.twoDigits)
        events.append("\(Date().formatted(f))  \(text)")
        if events.count > 300 { events.removeFirst(events.count - 300) }
    }

    /// Surveillance (chaque seconde) : un flux qui reste bloqué dans les dernières secondes du
    /// titre sans jamais annoncer sa fin (vu avec le HLS de Plex) compte comme terminé.
    private func watch() {
        guard let item = engine.currentItem as? TrackItem, engine.rate > 0 else {
            stuckSince = nil
            return
        }
        let pos = seconds(engine.currentTime())
        defer { watchPos = pos }
        if pos > watchPos + 0.2 {
            stuckSince = nil
            return
        }
        guard duration > 10, pos >= duration - 8 else {
            stuckSince = nil
            return
        }
        guard let since = stuckSince else {
            stuckSince = Date()
            log("Bloqué près de la fin (\(Int(pos)) s sur \(Int(duration)) s), état \(statusName)")
            return
        }
        guard Date().timeIntervalSince(since) >= 3 else { return }
        stuckSince = nil
        log("Fin forcée : le flux n'a pas annoncé sa fin")
        if advanceToPreloaded() {
            engine.play()
        } else {
            didFinish(item)
        }
    }

    private var statusName: String {
        switch engine.timeControlStatus {
        case .playing: "lecture"
        case .paused: "pause"
        default: "attente (\(engine.reasonForWaitingToPlay?.rawValue ?? "?"))"
        }
    }

    private func failedToEnd(_ item: TrackItem?, _ message: String?) {
        log("Lecture interrompue avant la fin : \(message ?? "?")")
        guard let item, item === engine.currentItem else { return }
        failed(message ?? "lecture interrompue")
    }

    private func interrupted(type: UInt?, options: UInt?) {
        guard let raw = type, let kind = AVAudioSession.InterruptionType(rawValue: raw) else { return }
        if kind == .ended, let o = options, AVAudioSession.InterruptionOptions(rawValue: o).contains(.shouldResume) {
            resume()
        }
    }

    private func routeChanged(reason: UInt?) {
        // Écouteurs débranchés / Bluetooth déconnecté : pause (comme l'app Musique).
        if let r = reason, AVAudioSession.RouteChangeReason(rawValue: r) == .oldDeviceUnavailable {
            pause()
        }
    }

    // MARK: - Session audio

    private func configureSession() {
        let s = AVAudioSession.sharedInstance()
        try? s.setCategory(.playback, mode: .default, policy: .longFormAudio, options: [])
    }

    /// Fin de lecture : on rend la main aux autres apps (Podcasts, etc. peuvent reprendre).
    private func deactivateSession() {
        try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
    }

    private func activateSession() {
        try? AVAudioSession.sharedInstance().setActive(true)
    }

    /// Volume et fondu du titre en cours, d'après ses voisins dans la file (règles du cœur).
    func updateNeighbours() {
        guard let t = current else {
            (gainFactor, fadeOut) = (1, 0)
            return
        }
        gainFactor = min(1, level(index))
        if let item = engine.currentItem as? TrackItem, item.uid == t.uid {
            setLevel(item, index)
            logLevel(item, index)
        }
        if let p = preloaded, queue.indices.contains(preloadedIndex) { setLevel(p, preloadedIndex) }
        learnLevel(t)
        // À plusieurs, pas de fondu : chacun change de titre au même moment.
        fadeOut = shared != nil ? 0 : preloadTarget.map { fadeBetween(settingSecs: fadeSeconds, a: t, b: queue[$0]) } ?? 0
    }

    @ObservationIgnored private var loggedLevel: (String, Float)?

    /// Volume d'un titre de la file (règle du cœur) ; au-dessus de 1, à amplifier.
    private func level(_ i: Int) -> Float {
        let after = i == index ? nextIndex(auto: true) : (i + 1 < queue.count ? i + 1 : nil)
        return core.levelFactor(mode: model.volumeMode, track: queue[i], previous: i > 0 ? queue[i - 1] : nil, next: after.map { queue[$0] }, preampDb: model.preampDb)
    }

    private func setLevel(_ item: TrackItem, _ i: Int) {
        let boost = max(1, level(i))
        guard item.boost.current != boost else { return }
        item.boost.current = boost
        attachEqualizer(item)
    }

    /// Une ligne de journal par titre, et une autre si son volume change en route.
    private func logLevel(_ item: TrackItem, _ i: Int) {
        let v = level(i)
        guard loggedLevel?.0 != item.uid || loggedLevel?.1 != v else { return }
        loggedLevel = (item.uid, v)
        log("Volume : \(String(format: "%+.1f dB", 20 * log10(v)))\(v > 1 && item.equalizable == false ? " (flux converti : pas remonté)" : "")")
    }

    /// La liste ne donnait pas le volume mesuré du titre : on le demande au serveur, une fois.
    private func learnLevel(_ t: Track) {
        guard model.volumeMode != .off, t.gainDb == nil, t.albumGainDb == nil, t.sourceId != Self.absent else { return }
        let core = self.core
        Task {
            guard await core.learnLevel(track: t) else { return }
            updateNeighbours()
            applyVolume()
        }
    }

    // MARK: - Titre en cours : pochette, note, écran verrouillé

    private func trackChanged() {
        updateNeighbours()
        if sleep == .endOfAlbum { stopAfterTrack = isLastOfAlbum }
        updateNowPlaying()
        waveform = []
        guard let t = current else {
            artwork = nil
            palette = .rest
            return
        }
        let uid = t.uid
        Task {
            let w = (try? await core.waveform(track: t, bars: 90)) ?? []
            if current?.uid == uid { waveform = w }
        }
        if let key = t.artwork, let img = ArtworkLoader.shared.cached(key, size: 600) {
            artwork = img
        } else {
            artwork = nil
        }
        Task {
            if let key = t.artwork {
                let img = await ArtworkLoader.shared.image(key, size: 600)
                let pal = await ArtworkLoader.shared.palette(key)
                guard current?.uid == uid else { return }
                artwork = img
                palette = pal ?? .rest
            } else {
                palette = .rest
            }
            updateNowPlaying()
            // Note et « J'aime » actuels (un titre venu d'une liste ne les porte pas toujours).
            if let st = try? await core.trackRating(sourceId: t.sourceId, trackId: t.id) {
                model.remember(uid, st)
                if current?.uid == uid { updateNowPlaying() }
            }
        }
    }

    private func updateNowPlaying() {
        if video != nil { return }
        let center = MPNowPlayingInfoCenter.default()
        guard let t = current else {
            center.nowPlayingInfo = nil
            return
        }
        var info: [String: Any] = [
            MPMediaItemPropertyTitle: t.title,
            MPMediaItemPropertyArtist: t.artist,
            MPMediaItemPropertyAlbumTitle: t.album,
            MPNowPlayingInfoPropertyElapsedPlaybackTime: position,
            MPNowPlayingInfoPropertyPlaybackRate: engine.timeControlStatus == .playing ? 1.0 : 0.0,
            MPNowPlayingInfoPropertyDefaultPlaybackRate: 1.0,
            MPNowPlayingInfoPropertyMediaType: MPNowPlayingInfoMediaType.audio.rawValue,
            MPNowPlayingInfoPropertyPlaybackQueueIndex: index,
            MPNowPlayingInfoPropertyPlaybackQueueCount: queue.count,
        ]
        if duration > 0 { info[MPMediaItemPropertyPlaybackDuration] = duration }
        let st = model.state(t)
        info[MPMediaItemPropertyRating] = Double(st.rating) / 2
        if let img = artwork { info[MPMediaItemPropertyArtwork] = Player.makeArtwork(img) }
        center.nowPlayingInfo = info
        MPRemoteCommandCenter.shared().likeCommand.isActive = st.liked
    }

    /// Hors de l'acteur principal : le système appelle le bloc de la pochette sur un autre fil.
    nonisolated private static func makeArtwork(_ img: UIImage) -> MPMediaItemArtwork {
        MPMediaItemArtwork(boundsSize: img.size) { _ in img }
    }

    private func setupRemoteCommands() {
        UIApplication.shared.beginReceivingRemoteControlEvents()
        let c = MPRemoteCommandCenter.shared()
        c.playCommand.addTarget { [weak self] _ in
            Task { @MainActor in
                if let v = self?.video { v.remotePlay() } else if self?.guest != nil { if self?.isPlaying == false { self?.togglePlayPause() } } else { self?.resume() }
            }
            return .success
        }
        c.pauseCommand.addTarget { [weak self] _ in
            Task { @MainActor in
                if let v = self?.video { v.remotePause() } else if self?.guest != nil { if self?.isPlaying == true { self?.togglePlayPause() } } else { self?.pause() }
            }
            return .success
        }
        c.togglePlayPauseCommand.addTarget { [weak self] _ in
            Task { @MainActor in
                if let v = self?.video { v.remoteToggle() } else { self?.togglePlayPause() }
            }
            return .success
        }
        c.nextTrackCommand.addTarget { [weak self] _ in
            Task { @MainActor in
                if self?.video == nil { self?.next() }
            }
            return .success
        }
        c.previousTrackCommand.addTarget { [weak self] _ in
            Task { @MainActor in
                if self?.video == nil { self?.previous() }
            }
            return .success
        }
        c.changePlaybackPositionCommand.addTarget { [weak self] event in
            guard let e = event as? MPChangePlaybackPositionCommandEvent else { return .commandFailed }
            let pos = e.positionTime
            Task { @MainActor in
                if let v = self?.video { v.remoteSeek(to: pos) } else { self?.seek(to: pos) }
            }
            return .success
        }
        // « J'aime » et note (affichés là où le système les propose : CarPlay, montre…).
        c.likeCommand.localizedTitle = "J'aime"
        c.likeCommand.localizedShortTitle = "J'aime"
        c.likeCommand.addTarget { [weak self] _ in
            Task { @MainActor in await self?.toggleLike() }
            return .success
        }
        c.ratingCommand.minimumRating = 0
        c.ratingCommand.maximumRating = 5
        c.ratingCommand.addTarget { [weak self] event in
            guard let e = event as? MPRatingCommandEvent else { return .commandFailed }
            let halves = Int((e.rating * 2).rounded())
            Task { @MainActor in await self?.rate(halves) }
            return .success
        }
        // Pas de sauts de ±15 s : ils remplaceraient Suivant / Précédent sur l'écran verrouillé.
        c.skipForwardCommand.isEnabled = false
        c.skipBackwardCommand.isEnabled = false
    }

    /// Fin de la vidéo : l'écran verrouillé revient à la musique (en pause).
    func videoEnded() {
        video = nil
        updateNowPlaying()
    }

    // MARK: - Rapports et écoutes

    private func report(_ state: PlaybackState) {
        lastState = state
        lastReport = Date()
        guard let t = current else { return }
        let ms = UInt64(max(0, position) * 1000)
        let core = self.core
        Task { try? await core.reportPlayback(track: t, state: state, positionMs: ms) }
    }

    private func startListen(_ t: Track) {
        listenTrack = t
        listenStart = Date()
        listened = 0
        lastTick = nil
        scrobbled = false
        lastfmDone = false
        if model.lastfmUser != nil {
            let core = self.core
            Task { await core.lastfmNowPlaying(track: t) }
        }
    }

    /// Écoute terminée (titre fini, passé ou remplacé) : envoyée si au moins 3 s ont été écoutées.
    private func finishListen() {
        guard let t = listenTrack else { return }
        listenTrack = nil
        let secs = UInt32(listened.rounded())
        guard secs >= 3 else { return }
        let listen = Listen(
            at: ISO8601DateFormatter().string(from: listenStart),
            artist: t.artist,
            title: t.title,
            album: t.album.isEmpty ? nil : t.album,
            duration: t.durationMs > 0 ? UInt32(t.durationMs / 1000) : nil,
            listened: secs
        )
        let core = self.core
        Task { try? await core.listenAdd(listen: listen, sourceId: t.sourceId) }
    }

    // MARK: - Reprise de la dernière file

    /// Enregistre la file (titres, position, aléatoire, répétition) pour la reprendre au lancement.
    func persist() {
        lastSave = Date()
        // La file d'une écoute à plusieurs n'est pas la nôtre.
        guard !queue.isEmpty, guest == nil else { return }
        // Rien de neuf (même file, même titre, position à peine bougée) : pas d'écriture.
        let mark = "\(queue.count)|\(queue.first?.uid ?? "")|\(queue.last?.uid ?? "")|\(index)|\(shuffle)|\(repeatMode)"
        if mark == savedMark, abs(position - savedPosition) < 5 { return }
        savedMark = mark
        savedPosition = position
        let snapshot = SavedQueue(tracks: queue, index: UInt32(index), position: position, shuffle: shuffle, repeatMode: repeatMode)
        let core = self.core
        Task { await core.saveQueue(queue: snapshot) }
    }

    /// Reprend la dernière file (une fois, après le premier affichage).
    func restoreQueue() async {
        guard !restored else { return }
        restored = true
        guard Looks.shared.resume, queue.isEmpty, let saved = await core.loadQueue(), !saved.tracks.isEmpty, queue.isEmpty else { return }
        restore(saved)
        if Looks.shared.autoplay { resume() }
    }

    private func restore(_ saved: SavedQueue) {
        queue = saved.tracks
        original = saved.tracks
        index = min(Int(saved.index), saved.tracks.count - 1)
        shuffle = saved.shuffle
        repeatMode = saved.repeatMode
        pendingSeek = max(0, saved.position)
        position = pendingSeek
        duration = Double(queue[index].durationMs) / 1000
        trackChanged()
    }
}

/// Minuteur de sommeil : à une heure donnée (fondu de 30 s), à la fin du titre ou de l'album.
enum SleepTimer: Equatable {
    case at(Date)
    case endOfTrack
    case endOfAlbum

    /// Libellé court pour l'interface.
    var label: String {
        switch self {
        case .at(let d):
            let m = max(0, Int((d.timeIntervalSinceNow / 60).rounded(.up)))
            return "\(m) min"
        case .endOfTrack: return "Fin du titre"
        case .endOfAlbum: return "Fin de l'album"
        }
    }
}

/// Commandes de l'écran verrouillé et du Centre de contrôle, quand une vidéo est ouverte.
@MainActor
protocol VideoRemote: AnyObject {
    func remotePlay()
    func remotePause()
    func remoteToggle()
    func remoteSeek(to seconds: Double)
}
