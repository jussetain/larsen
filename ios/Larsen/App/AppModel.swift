// État global de l'app : cœur Rust, sources, bibliothèques, réglages, notes modifiées et
// messages éphémères (« toasts »).

import Foundation
import Observation
import SwiftUI

@MainActor
@Observable
final class AppModel {
    let core: LarsenCore
    /// Titres et vidéos gardés sur l'iPhone.
    let offline: Offline

    private(set) var sources: [SourceInfo] = []
    private(set) var libraries: [Library] = []
    private(set) var selectedLibraryID: String?
    private(set) var preferences = Preferences(lrclib: false, maxBitrate: 0, maxBitrateCellular: nil)
    private(set) var refreshing = false
    /// Incrémenté au retour dans l'app après une absence : les écrans rechargent leurs données
    /// (équivalent du temps réel du bureau, sans connexion permanente qui viderait la batterie).
    private(set) var revision = 0
    @ObservationIgnored private var backgroundedAt: Date?
    /// Clé de rechargement des écrans : bibliothèque choisie + révision.
    var libraryTaskID: String { "\(selectedLibraryID ?? "")#\(revision)" }

    func didEnterBackground() { backgroundedAt = Date() }

    // MARK: Bibliothèque commune (comme le bureau : recherche et mix sur plusieurs bibliothèques)

    var commonEnabled = UserDefaults.standard.bool(forKey: "larsen.common") {
        didSet { UserDefaults.standard.set(commonEnabled, forKey: "larsen.common") }
    }
    /// Bibliothèques décochées (toutes les autres participent, y compris les nouvelles).
    var commonExcluded = Set(UserDefaults.standard.stringArray(forKey: "larsen.common.excluded") ?? []) {
        didSet { UserDefaults.standard.set(Array(commonExcluded), forKey: "larsen.common.excluded") }
    }
    /// Bibliothèques interrogées ensemble, ou nil si le mode est coupé ou n'en réunit pas deux.
    var commonLibraryIDs: [String]? {
        guard commonEnabled else { return nil }
        let ids = libraries.map(\.id).filter { !commonExcluded.contains($0) }
        return ids.count >= 2 ? ids : nil
    }

    // MARK: Index local (bibliothèque commune)

    /// Index local activé (Réglages › Bibliothèque commune) : « Toutes les bibliothèques ».
    var indexEnabled = UserDefaults.standard.bool(forKey: "larsen.index") {
        didSet {
            UserDefaults.standard.set(indexEnabled, forKey: "larsen.index")
            if indexEnabled && (indexStatus?.lastSync == nil) { startIndexSync() }
        }
    }
    /// Mise à jour de l'index au lancement (si la dernière date de plus de 6 h).
    var indexAuto = UserDefaults.standard.object(forKey: "larsen.index.auto") as? Bool ?? true {
        didSet { UserDefaults.standard.set(indexAuto, forKey: "larsen.index.auto") }
    }
    private(set) var indexStatus: IndexStatus?

    /// Bibliothèques indexées : celles de la bibliothèque commune.
    var indexLibraryIDs: [String] { libraries.map(\.id).filter { !commonExcluded.contains($0) } }
    /// « Toutes les bibliothèques » disponible : mode commun et index activés, index rempli.
    var indexReady: Bool { commonEnabled && indexEnabled && (indexStatus?.albums ?? 0) + (indexStatus?.tracks ?? 0) > 0 }

    func refreshIndexStatus() { indexStatus = core.indexStatus() }

    /// Catalogue de la recherche (titres, artistes, albums, épisodes ; jamais l'audio) : c'est lui
    /// qui répond à chaque lettre et malgré les fautes de frappe, ce que les serveurs ne font pas.
    var searchCatalog = UserDefaults.standard.object(forKey: "larsen.search.catalog") as? Bool ?? true {
        didSet {
            UserDefaults.standard.set(searchCatalog, forKey: "larsen.search.catalog")
            lastAutoSync = nil
            autoSyncIndex()
        }
    }
    @ObservationIgnored private var lastAutoSync: Date?

    /// Bibliothèques musicales où l'on cherche.
    var searchedLibraryIDs: [String] { commonLibraryIDs ?? [selectedLibrary?.id].compactMap { $0 } }
    /// Séries Plex dont les épisodes se cherchent.
    var searchedShowIDs: [String] { core.videoLibraries().filter { $0.kind == .show && $0.id.hasPrefix("plex:") }.map(\.id) }

    /// Ce que l'index peut garder : tant que la recherche s'en sert, changer de bibliothèque
    /// n'efface pas la précédente.
    private var keptInIndex: [String] { searchCatalog ? libraries.map(\.id) + searchedShowIDs : indexLibraryIDs }

    func startIndexSync() {
        do {
            try core.indexSync(libraryIds: indexLibraryIDs + (searchCatalog ? searchedShowIDs : []), keepIds: keptInIndex)
        } catch {
            toast(describe(error))
        }
        refreshIndexStatus()
    }

    /// Au lancement, au retour dans l'app et au changement de bibliothèque : ce qui manque ou date
    /// (6 h pour la bibliothèque commune, un jour pour la recherche seule) est relu, en Wi-Fi.
    func autoSyncIndex() {
        refreshIndexStatus()
        guard indexStatus?.running != true, Energy.shared.strain == nil, NetworkKind.shared.known, !NetworkKind.shared.cellular, NetworkKind.shared.online else { return }
        var due: [String] = []
        if commonEnabled, indexEnabled, indexAuto { due = core.indexDue(libraryIds: indexLibraryIDs, maxAgeSecs: 6 * 3600) }
        if searchCatalog { due += core.indexDue(libraryIds: searchedLibraryIDs + searchedShowIDs, maxAgeSecs: 24 * 3600).filter { !due.contains($0) } }
        // Un serveur éteint reste « à relire » : pas plus d'un essai par quart d'heure pour les mêmes.
        if let t = lastAutoSync, Date().timeIntervalSince(t) < 900, due == lastDue { return }
        guard !due.isEmpty else { return }
        lastAutoSync = Date()
        lastDue = due
        try? core.indexSync(libraryIds: due, keepIds: keptInIndex)
        refreshIndexStatus()
    }
    @ObservationIgnored private var lastDue: [String] = []

    // MARK: Lecture

    /// Normalisation du volume (ReplayGain) : titres trop forts baissés, trop calmes remontés. Auto par défaut ;
    /// qui avait coupé l'ancien interrupteur garde « Désactivé ».
    var volumeMode: VolumeMode = {
        let d = UserDefaults.standard
        if let s = d.string(forKey: "larsen.volume") { return VolumeMode(stored: s) }
        return d.object(forKey: "larsen.normalize") as? Bool == false ? .off : .auto
    }() {
        didSet { UserDefaults.standard.set(volumeMode.stored, forKey: "larsen.volume") }
    }

    /// Pré-amplification, en dB (-12…+12), ajoutée à la normalisation sans dépasser le pic du titre.
    var preampDb = UserDefaults.standard.double(forKey: "larsen.preamp") {
        didSet { UserDefaults.standard.set(preampDb, forKey: "larsen.preamp") }
    }

    /// Compte Last.fm connecté (nom d'utilisateur), lu dans le cœur.
    private(set) var lastfmUser: String?
    func refreshLastfm() { lastfmUser = core.lastfmStatus() }

    // MARK: Feuilles globales

    /// « Ajouter à une playlist » demandé pour ces titres.
    var playlistRequest: PlaylistRequest?
    /// Infos techniques demandées pour ce titre.
    var detailsTrack: Track?

    /// Retour au premier plan : après plus de 2 minutes d'absence, on relit serveurs et écrans.
    func didBecomeActive() {
        Task { await loadDaily() }
        guard let t = backgroundedAt else { return }
        backgroundedAt = nil
        guard Date().timeIntervalSince(t) > 120, hasSources else { return }
        Task {
            await refreshLibraries(quiet: true)
        }
    }
    /// Message éphémère affiché en haut de l'écran.
    private(set) var toastText: String?
    /// Notes et « J'aime » modifiés pendant la session (uid → état), prioritaires sur les listes.
    private(set) var ratings: [String: RatingState] = [:]

    @ObservationIgnored private var toastTask: Task<Void, Never>?

    var hasSources: Bool { !sources.isEmpty }
    /// Compte plex.tv lié (un serveur ajouté à la main ne compte pas).
    var hasPlexAccount: Bool { sources.contains { $0.id == "plex" } }
    var hasPlex: Bool { sources.contains { $0.kind == .plex } }

    var selectedLibrary: Library? {
        libraries.first { $0.id == selectedLibraryID } ?? libraries.first
    }

    init() {
        let fm = FileManager.default
        let base = fm.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
        let dir = base.appendingPathComponent("Larsen", isDirectory: true)
        try? fm.createDirectory(at: dir, withIntermediateDirectories: true)
        let secrets = KeychainStore()
        // Le trousseau survit à la désinstallation, pas les réglages : sur une installation neuve
        // (aucun réglage), on efface les secrets orphelins d'une installation précédente.
        let fresh = !UserDefaults.standard.bool(forKey: "larsen.installed")
            && !fm.fileExists(atPath: dir.appendingPathComponent("config.json").path)
        if fresh { secrets.deleteAll() }
        UserDefaults.standard.set(true, forKey: "larsen.installed")
        core = LarsenCore(dataDir: dir.path, secrets: secrets)
        ArtworkLoader.shared.core = core
        offline = Offline(core: core)
        selectedLibraryID = Looks.shared.library.isEmpty ? UserDefaults.standard.string(forKey: "larsen.library") : Looks.shared.library
        reload()
        if hasSources {
            Task {
                await refreshLibraries(quiet: true)
                await loadDaily(force: true)
            }
        }
    }

    // MARK: Découvertes du jour et de la semaine (service compatible gregoarr, optionnel)

    /// État affiché à l'Accueil et parmi les playlists : jamais de disparition sans explication.
    private(set) var recos: [RecoKind: DailyState] = [:]
    func reco(_ kind: RecoKind) -> DailyState { recos[kind] ?? .loading }
    /// « Garder » est possible (droit donné par le serveur).
    private(set) var canKeep: [RecoKind: Bool] = [:]
    @ObservationIgnored private var dailyLoadedAt: Date?
    /// Numéro du dernier chargement : un plus ancien, fini après lui, est ignoré.
    @ObservationIgnored private var dailyRun = 0

    /// Recharge les deux playlists (au lancement, au retour dans l'app, après un réglage). Sans `force`,
    /// pas plus d'une fois toutes les 5 minutes : chaque chargement interroge tous les serveurs.
    func loadDaily(force: Bool = false) async {
        guard hasSources else {
            recos = [:]
            return
        }
        Task { await loadRecoLists(force: force) }
        let found = core.discoveries()
        canKeep = [.daily: found.keepDaily, .weekly: found.keepWeekly]
        let blocked = DailyState.blocked(found)
        for (k, s) in blocked { recos[k] = s }
        let kinds = RecoKind.allCases.filter { blocked[$0] == nil }
        guard !kinds.isEmpty else {
            dailyRun += 1
            return
        }
        // Service tout juste branché : ne pas attendre les 5 minutes.
        let force = force || recos.isEmpty || kinds.contains { recos[$0]?.isBlocked ?? true }
        if !force, let t = dailyLoadedAt, Date().timeIntervalSince(t) < 300 { return }
        dailyLoadedAt = Date()
        for k in kinds where reco(k).playlist == nil { recos[k] = .loading }
        dailyRun += 1
        let run = dailyRun
        await withTaskGroup(of: Void.self) { g in
            for k in kinds {
                g.addTask { await self.load(k, run) { try await k == .daily ? $0.dailyPlaylist() : $0.weeklyPlaylist() } }
            }
        }
    }

    private func load(_ kind: RecoKind, _ run: Int, _ fetch: (LarsenCore) async throws -> DailyPlaylist?) async {
        do {
            let p = try await fetch(core)
            if run == dailyRun { recos[kind] = .loaded(p) }
        } catch {
            guard run == dailyRun else { return }
            recos[kind] = reco(kind).failing(describe(error))
            dailyLoadedAt = nil // réessai au prochain retour dans l'app ; playlist connue gardée
        }
    }

    /// « Pour vous » : playlists des sources ajoutées à la main, et sources en échec.
    private(set) var recoLists: [RecoList] = []
    private(set) var recoErrors: [String: String] = [:]
    @ObservationIgnored private var recoLoadedAt: Date?
    @ObservationIgnored private var recoRun = 0

    /// Ces playlists changent au plus une fois par jour, et chacun de leurs titres est cherché
    /// partout : sans `force`, pas plus d'une fois par heure.
    func loadRecoLists(force: Bool = false) async {
        // Un second gregoarr (ancien réglage) y met aussi ses découvertes.
        let active = core.recoSources().contains(where: \.enabled) || core.discoveries().more
        if active, !force, let t = recoLoadedAt, Date().timeIntervalSince(t) < 3600 { return }
        recoRun += 1
        let run = recoRun
        recoLoadedAt = Date()
        let r = active ? await core.recoPlaylists() : RecoResult(lists: [], errors: [:])
        guard run == recoRun else { return }
        // Source en panne : ses playlists déjà affichées restent.
        recoLists = r.lists + recoLists.filter { l in r.errors.keys.contains { l.uid.hasPrefix($0 + ":") } }
        recoErrors = r.errors
    }

    func keepReco(_ uid: String, position: UInt32, kept: Bool) async {
        func set(_ v: Bool) {
            guard let i = recoLists.firstIndex(where: { $0.uid == uid }), let k = recoLists[i].tracks.firstIndex(where: { $0.position == position }) else { return }
            recoLists[i].tracks[k].kept = v
        }
        set(kept)
        do {
            try await core.recoKeep(uid: uid, position: position, kept: kept)
        } catch {
            set(!kept)
            toast(describe(error))
        }
    }

    /// « Garder » un titre : le service l'ajoute à la bibliothèque (affichage immédiat, annulé en cas d'échec).
    func setKept(_ kind: RecoKind, position: UInt32, kept: Bool) async {
        guard let id = reco(kind).playlist?.id else { return }
        recos[kind]?.setKept(id: id, position: position, kept)
        do {
            try await core.dailyKeep(weekly: kind == .weekly, playlistId: id, position: position, kept: kept)
            toast(kept ? "Gardé : ajouté à la bibliothèque" : "Ne sera pas gardé")
        } catch {
            recos[kind]?.setKept(id: id, position: position, !kept)
            toast(describe(error))
        }
    }

    /// Relit l'état des sources (sans réseau) : une clé révoquée affiche « Se reconnecter ».
    func refreshSources() {
        sources = core.sources()
    }

    /// Relit l'état du cœur (sans réseau).
    func reload() {
        sources = core.sources()
        libraries = core.libraries()
        preferences = core.preferences()
        refreshLastfm()
        if selectedLibraryID == nil || !libraries.contains(where: { $0.id == selectedLibraryID }) {
            selectedLibraryID = libraries.first?.id
        }
        if hasSources {
            autoSyncIndex()
            // Première source ajoutée : les Découvertes se chargent sans attendre un retour dans l'app.
            if recos.isEmpty { Task { await loadDaily() } }
        }
    }

    /// Redécouvre les serveurs Plex (adresses, partages) et leurs bibliothèques.
    func refreshLibraries(quiet: Bool = false) async {
        refreshing = true
        defer { refreshing = false }
        do {
            _ = try await core.refreshLibraries()
        } catch {
            if !quiet { toast(describe(error)) }
        }
        reload()
        // Écrans à relire, dont les films et séries : les bibliothèques vidéo d'un serveur ne sont
        // connues qu'après cette découverte (au lancement, elle finit souvent après le 1er affichage).
        revision += 1
    }

    func selectLibrary(id: String) {
        selectedLibraryID = id
        UserDefaults.standard.set(id, forKey: "larsen.library")
        autoSyncIndex()
    }

    /// Demande au serveur de rechercher les fichiers ajoutés ou modifiés.
    func scan(_ lib: Library) async {
        do {
            try await core.scanLibrary(libraryId: lib.id)
            toast("Analyse de « \(lib.title) » lancée sur le serveur")
        } catch {
            toast(describe(error))
        }
    }

    /// Coupe ou rallume une fonction d'une source gregoarr ; ce qui en dépend suit aussitôt.
    func gregoarrSwitch(_ source: String, _ key: String, on: Bool) {
        core.gregoarrSwitch(sourceId: source, key: key, on: on)
        reload()
        revision += 1
        Task {
            if on, key == "video" { await refreshLibraries(quiet: true) }
            if key == "daily" || key == "weekly" { await loadDaily(force: true) }
            if key == "plays" { await core.listensFlush() }
        }
    }

    func removeSource(_ source: SourceInfo) {
        core.removeSource(id: source.id)
        reload()
        // Découvertes, films et séries venus d'elle partent en même temps.
        revision += 1
        Task { await loadDaily(force: true) }
        toast(source.kind == .plex ? "Compte Plex déconnecté" : "Source « \(source.name) » retirée")
    }

    /// Déconnexion complète : toutes les sources (identifiants effacés du trousseau par le cœur),
    /// l'index local, le cache des pochettes. Sans source, RootView revient à l'écran d'accueil.
    func signOutAll() {
        for s in core.sources() { core.removeSource(id: s.id) }
        try? core.indexDelete()
        URLCache.shared.removeAllCachedResponses()
        ArtworkLoader.shared.purge()
        selectedLibraryID = nil
        UserDefaults.standard.removeObject(forKey: "larsen.library")
        ratings = [:]
        recos = [:]
        reload()
        toast("Déconnecté")
    }

    func setLrclib(_ on: Bool) {
        core.setLrclib(enabled: on)
        preferences = core.preferences()
    }

    func setMaxBitrate(_ kbps: UInt32) {
        core.setMaxBitrate(kbps: kbps)
        preferences = core.preferences()
    }

    func setMaxBitrateCellular(_ kbps: UInt32?) {
        core.setMaxBitrateCellular(kbps: kbps)
        preferences = core.preferences()
    }

    func toast(_ text: String) {
        toastText = text
        AccessibilityNotification.Announcement(text).post()
        toastTask?.cancel()
        toastTask = Task {
            try? await Task.sleep(for: .seconds(2.5))
            if !Task.isCancelled { toastText = nil }
        }
    }

    // MARK: - Notes et « J'aime »

    func state(_ t: Track) -> RatingState { ratings[t.uid] ?? RatingState(rating: t.rating, liked: t.liked) }
    func state(_ a: Album) -> RatingState { ratings[a.uid] ?? RatingState(rating: a.rating, liked: a.liked) }

    /// Note relue sur le serveur (titre en cours).
    func remember(_ uid: String, _ state: RatingState) { ratings[uid] = state }

    func rate(_ t: Track, halves: Int) async {
        await setRating(sourceId: t.sourceId, id: t.id, uid: t.uid, halves: halves, current: state(t))
    }

    func rate(_ a: Album, halves: Int) async {
        await setRating(sourceId: a.sourceId, id: a.id, uid: a.uid, halves: halves, current: state(a))
    }

    func toggleLike(_ t: Track) async {
        let s = state(t)
        await setLiked(sourceId: t.sourceId, id: t.id, uid: t.uid, kind: .track, liked: !s.liked, current: s, title: t.title)
    }

    func toggleLike(_ a: Album) async {
        let s = state(a)
        await setLiked(sourceId: a.sourceId, id: a.id, uid: a.uid, kind: .album, liked: !s.liked, current: s, title: a.title)
    }

    private func setRating(sourceId: String, id: String, uid: String, halves: Int, current: RatingState) async {
        let plex = isPlexSource(sourceId)
        // Subsonic : étoiles entières seulement.
        let wanted = max(0, min(10, plex ? halves : (halves + 1) / 2 * 2))
        let h = UInt8(wanted)
        ratings[uid] = RatingState(rating: h, liked: plex ? h >= 10 : current.liked)
        do {
            let saved = try await core.setRating(sourceId: sourceId, itemId: id, halves: h)
            ratings[uid] = RatingState(rating: saved, liked: plex ? saved >= 10 : current.liked)
        } catch {
            ratings[uid] = current
            toast("Note non enregistrée : \(describe(error))")
        }
    }

    private func setLiked(sourceId: String, id: String, uid: String, kind: ItemKind, liked: Bool, current: RatingState, title: String) async {
        // Plex : « J'aime » = 5 étoiles ; Subsonic : favori, indépendant de la note.
        ratings[uid] = isPlexSource(sourceId)
            ? RatingState(rating: liked ? 10 : 0, liked: liked)
            : RatingState(rating: current.rating, liked: liked)
        do {
            try await core.setLiked(sourceId: sourceId, itemId: id, kind: kind, liked: liked)
            toast(liked ? "« \(title) » : j'aime" : "« \(title) » : je n'aime plus")
        } catch {
            ratings[uid] = current
            toast(describe(error))
        }
    }
}

func isPlexSource(_ sourceId: String) -> Bool { sourceId.hasPrefix("plex:") }

/// Message lisible d'une erreur (les erreurs du cœur sont déjà en français).
func describe(_ error: Error) -> String {
    if let e = error as? CoreError { return e.description }
    return error.localizedDescription
}

/// Titres à ajouter à une playlist (feuille de choix).
struct PlaylistRequest: Identifiable {
    let id = UUID()
    let tracks: [Track]
}

extension VolumeMode {
    init(stored: String) {
        switch stored {
        case "off": self = .off
        case "track": self = .track
        case "album": self = .album
        default: self = .auto
        }
    }
    var stored: String {
        switch self {
        case .off: "off"
        case .auto: "auto"
        case .track: "track"
        case .album: "album"
        }
    }
}
