// Films et séries de toutes les bibliothèques vidéo Plex (les siennes et celles des amis), chaque
// œuvre une seule fois (dédoublonnage dans le cœur). Gardés en mémoire pour les onglets Films,
// Séries, l'Accueil et la Recherche ; rechargés au retour dans l'app.

import Foundation

@MainActor
@Observable
final class VideoCatalog {
    private let model: AppModel
    private(set) var movies: [VideoEntry] = []
    private(set) var shows: [VideoEntry] = []
    private(set) var loading = false
    private(set) var errorText: String?
    /// Serveurs qui n'ont pas répondu au dernier chargement (les autres sont affichés).
    private(set) var unreachable: [String] = []
    /// Œuvres relues après une lecture, par identifiant de copie : les fiches ouvertes les suivent.
    private(set) var updated: [String: VideoEntry] = [:]
    private var loadedRevision = -1

    init(model: AppModel) {
        self.model = model
    }

    var libraries: [VideoLibrary] { model.core.videoLibraries() }
    var hasVideo: Bool { !libraries.isEmpty }

    /// Recharge si l'app est revenue au premier plan depuis le dernier chargement (ou `force`).
    func load(force: Bool = false) async {
        guard force || loadedRevision != model.revision, !loading else { return }
        loading = true
        defer { loading = false }
        // Bibliothèques redécouvertes pendant le chargement : on recommence avec la liste à jour.
        var revision: Int
        repeat {
            revision = model.revision
            await fetch(revision)
        } while revision != model.revision && !Task.isCancelled
    }

    private func fetch(_ revision: Int) async {
        let libs = libraries
        async let m = list(libs.filter { $0.kind == .movie })
        async let s = list(libs.filter { $0.kind == .show })
        do {
            let (mv, sh) = try await (m, s)
            movies = mv.entries
            shows = sh.entries
            unreachable = Array(Set(mv.unreachable + sh.unreachable)).sorted()
            errorText = nil
            loadedRevision = revision
        } catch {
            errorText = describe(error)
        }
    }

    private func list(_ libs: [VideoLibrary]) async throws -> VideoListing {
        libs.isEmpty ? VideoListing(entries: [], unreachable: []) : try await model.core.videoList(libraryIds: libs.map(\.id))
    }

    /// Films commencés, le plus récent d'abord.
    var resume: [VideoEntry] {
        movies.filter { $0.resumeMs > 0 && !$0.watched }
            .sorted { last($0) > last($1) }
    }

    /// Séries commencées et pas terminées, la plus récente d'abord.
    var ongoing: [VideoEntry] {
        shows.filter { s in s.copies.contains { $0.viewedLeafCount > 0 } && !s.watched }
            .sorted { last($0) > last($1) }
    }

    /// Films et séries ajoutés récemment, tous serveurs confondus.
    var recent: [VideoEntry] {
        Array((movies + shows).sorted { added($0) > added($1) }.prefix(20))
    }

    /// Films et séries qui répondent à la recherche, les meilleurs d'abord (règle du cœur, celle
    /// de la musique, sur le titre et le titre d'origine).
    func search(_ q: String) -> [VideoEntry] {
        q.trimmingCharacters(in: .whitespaces).count >= 2 ? Self.matching(q, in: movies + shows) : []
    }

    static func matching(_ q: String, in list: [VideoEntry]) -> [VideoEntry] {
        matchTitles(query: q, titles: list.map { e in e.copies.flatMap { [$0.title, $0.originalTitle] } }).map { list[Int($0)] }
    }

    /// Une lecture vient de finir : l'œuvre est relue sur les serveurs, puis remplacée partout.
    func refresh(_ entry: VideoEntry) async {
        invalidate()
        if let e = try? await model.core.videoRefresh(copies: entry.copies) {
            for c in e.copies { updated[c.uid] = e }
            if let i = movies.firstIndex(where: { $0.item.uid == e.item.uid }) { movies[i] = e }
        }
        // Séries : le nombre d'épisodes vus a pu changer.
        await load()
    }

    /// Une fiche a changé (vu, position) : la recharger au prochain affichage.
    func invalidate() { loadedRevision = -1 }

    private func last(_ e: VideoEntry) -> Int64 { e.copies.map(\.lastViewedAt).max() ?? 0 }
    private func added(_ e: VideoEntry) -> Int64 { e.copies.map(\.addedAt).max() ?? 0 }
}
