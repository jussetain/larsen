// Téléchargements demandés au fournisseur de musique (gregoarr) : titres et albums absents de
// la bibliothèque, trouvés dans la recherche. On suit chaque demande jusqu'à l'import, puis on
// retrouve le titre sur les serveurs pour pouvoir l'écouter : à l'emplacement Plex que le
// fournisseur annonce une fois le fichier lu par Plex (2 à 4 minutes en général), sinon par
// titre et artiste.

import Foundation
import Observation

@MainActor
@Observable
final class Downloads {
    /// État d'un titre chez le fournisseur, vu de l'app.
    enum SongState: Equatable {
        case none
        case waiting
        case downloading
        /// Importé, pas encore visible sur les serveurs (scan Plex en attente).
        case importing
        case ready(Track)
        case failed(String)
    }

    /// Demandes suivies, les plus récentes d'abord.
    private(set) var requests: [RemoteRequest] = []
    /// Titres importés retrouvés sur les serveurs (videoId → titre jouable).
    private(set) var found: [String: Track] = [:]

    private let model: AppModel
    /// Une liste par service : les numéros de demande sont propres à chacun.
    private var idsKey: String { "larsen.remote.requests" + (service.isEmpty ? "" : ".\(service)") }
    @ObservationIgnored private var service = ""
    /// Le service a changé (source ajoutée, retirée, coupée) : ses demandes remplacent les autres.
    private func sameService() -> Bool {
        let now = model.core.remoteSource()
        guard now != service else { return true }
        poller?.cancel()
        poller = nil
        (requests, found) = ([], [:])
        service = now
        return false
    }
    /// Demandes gardées dans la liste (les plus anciennes, terminées, disparaissent).
    private static let keep = 20
    /// Délai entre deux vérifications pendant qu'une demande avance.
    private static let interval: Duration = .seconds(8)
    /// Recherche du titre importé sur les serveurs : abandon après ce délai.
    private static let findWindow: TimeInterval = 20 * 60
    @ObservationIgnored private var poller: Task<Void, Never>?
    @ObservationIgnored private var doneSince: [String: Date] = [:]
    @ObservationIgnored private var lastFind: [String: Date] = [:]
    @ObservationIgnored private var lastRefresh: [Int64: Date] = [:]

    init(model: AppModel) {
        self.model = model
    }

    var enabled: Bool { model.core.remoteEnabled() }

    /// Recharge les demandes enregistrées (lancement, retour dans l'app).
    func resume() {
        guard enabled else { return }
        _ = sameService()
        let ids = UserDefaults.standard.array(forKey: idsKey) as? [Int64] ?? []
        guard !ids.isEmpty, poller == nil else { return }
        Task {
            var list: [RemoteRequest] = []
            for id in ids {
                if let r = try? await model.core.remoteStatus(id: id) { list.append(r) }
            }
            guard sameService() else { return resume() }
            for r in list where !requests.contains(where: { $0.id == r.id }) { requests.append(r) }
            startPolling()
        }
    }

    /// App à l'arrière-plan (musique en cours) : rien à montrer, on cesse d'interroger. Au retour, le
    /// temps passé ailleurs ne compte pas dans la recherche des titres importés.
    func setBackground(_ away: Bool) {
        if away {
            awaySince = Date()
            poller?.cancel()
            poller = nil
        } else if let t = awaySince {
            awaySince = nil
            let gone = Date().timeIntervalSince(t)
            doneSince = doneSince.mapValues { $0.addingTimeInterval(gone) }
            requests.isEmpty ? resume() : startPolling()
        }
    }
    @ObservationIgnored private var awaySince: Date?

    /// Oublie tout (déconnexion).
    func clear() {
        poller?.cancel()
        poller = nil
        requests = []
        found = [:]
        UserDefaults.standard.removeObject(forKey: idsKey)
    }

    // MARK: Demandes

    func request(_ song: RemoteSong) async {
        await send(browseId: song.albumBrowseId, videoIds: [song.videoId], label: song.title)
    }

    func request(_ album: RemoteAlbum) async {
        await send(browseId: album.browseId, videoIds: [], label: album.title)
    }

    func retry(_ r: RemoteRequest) async {
        do {
            try await model.core.remoteRetry(id: r.id)
            model.toast("Nouvel essai lancé")
            await refresh(r.id)
            startPolling()
        } catch {
            model.toast(describe(error))
        }
    }

    private func send(browseId: String, videoIds: [String], label: String) async {
        if !sameService() { resume() }
        do {
            let r = try await model.core.remoteRequest(browseId: browseId, videoIds: videoIds)
            upsert(r, front: true)
            model.toast("Téléchargement demandé : \(label)")
            startPolling()
        } catch {
            model.toast(describe(error))
        }
    }

    // MARK: États

    func state(videoId: String) -> SongState {
        if let t = found[videoId] { return .ready(t) }
        guard let t = requests.lazy.flatMap(\.tracks).first(where: { $0.videoId == videoId }) else { return .none }
        switch t.state {
        case "downloading": return .downloading
        case "done": return .importing
        case "failed": return .failed(t.error ?? "Échec du téléchargement")
        default: return .waiting
        }
    }

    /// Demande en cours pour cet album (s'il a été demandé depuis l'app).
    func request(browseId: String) -> RemoteRequest? {
        requests.first { $0.browseId == browseId }
    }

    /// Titres prêts d'une demande, dans l'ordre de l'album.
    func playable(_ r: RemoteRequest) -> [Track] {
        r.tracks.sorted { $0.position < $1.position }.compactMap { found[$0.videoId] }
    }

    /// Demande terminée : plus rien en attente, et chaque titre importé retrouvé (ou abandonné).
    private func settled(_ r: RemoteRequest) -> Bool {
        guard r.pending == 0 else { return false }
        return r.tracks.allSatisfy { t in
            t.state != "done" || found[t.videoId] != nil || (doneSince[t.videoId].map { Date().timeIntervalSince($0) > Self.findWindow } ?? false)
        }
    }

    // MARK: Suivi

    private func upsert(_ r: RemoteRequest, front: Bool = false) {
        if let i = requests.firstIndex(where: { $0.id == r.id }) {
            requests[i] = r
            if front { requests.insert(requests.remove(at: i), at: 0) }
        } else {
            requests.insert(r, at: 0)
        }
        if requests.count > Self.keep { requests.removeLast(requests.count - Self.keep) }
        UserDefaults.standard.set(requests.map(\.id), forKey: idsKey)
    }

    private func refresh(_ id: Int64) async {
        if let r = try? await model.core.remoteStatus(id: id) { upsert(r) }
    }

    private func startPolling() {
        guard poller == nil else { return }
        poller = Task { [weak self] in
            while !Task.isCancelled {
                guard let self else { return }
                guard self.sameService() else { return self.resume() }
                let open = self.requests.filter { !self.settled($0) }
                if open.isEmpty { break }
                for r in open where self.needsRefresh(r) {
                    self.lastRefresh[r.id] = Date()
                    await self.refresh(r.id)
                }
                await self.findImported()
                try? await Task.sleep(for: Self.interval)
            }
            // Arrêtée de l'extérieur : une autre a pu prendre la suite.
            if !Task.isCancelled { self?.poller = nil }
        }
    }

    /// État à relire : tant que des titres avancent, et aussi, au plus toutes les 30 s, tant qu'un
    /// titre importé n'est pas retrouvé et que le fournisseur n'a pas encore annoncé où Plex le range.
    private func needsRefresh(_ r: RemoteRequest) -> Bool {
        if r.pending > 0 { return true }
        let now = Date()
        let waiting = r.tracks.contains { t in
            t.state == "done" && found[t.videoId] == nil && t.ratingKey == nil
                && (doneSince[t.videoId].map { now.timeIntervalSince($0) <= Self.findWindow } ?? true)
        }
        guard waiting else { return false }
        return lastRefresh[r.id].map { now.timeIntervalSince($0) >= 30 } ?? true
    }

    /// Cherche sur les serveurs les titres importés pas encore retrouvés (au plus toutes les 30 s
    /// par titre, car chaque recherche interroge toutes les bibliothèques ; tout de suite quand le
    /// fournisseur vient d'annoncer l'emplacement Plex).
    private func findImported() async {
        let now = Date()
        for r in requests {
            for t in r.tracks where t.state == "done" && found[t.videoId] == nil {
                let since = doneSince[t.videoId] ?? now
                doneSince[t.videoId] = since
                guard now.timeIntervalSince(since) <= Self.findWindow else { continue }
                let attempt = t.videoId + "|" + (t.ratingKey ?? "")
                if let last = lastFind[attempt], now.timeIntervalSince(last) < 30 { continue }
                lastFind[attempt] = now
                if let track = try? await model.core.remoteFind(title: t.title, artist: t.artist, server: t.server, ratingKey: t.ratingKey) {
                    found[t.videoId] = track
                    model.toast("Prêt à écouter : \(t.title)")
                }
            }
        }
    }
}
