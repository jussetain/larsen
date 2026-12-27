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
    private var loadedRevision = -1

    init(model: AppModel) {
        self.model = model
    }

    var libraries: [VideoLibrary] { model.core.videoLibraries() }
    var hasVideo: Bool { !libraries.isEmpty }

    /// Recharge si l'app est revenue au premier plan depuis le dernier chargement (ou `force`).
    func load(force: Bool = false) async {
        guard force || loadedRevision != model.revision, !loading else { return }
        let libs = libraries
        loading = true
        defer { loading = false }
        async let m = list(libs.filter { $0.kind == .movie })
        async let s = list(libs.filter { $0.kind == .show })
        do {
            let (mv, sh) = try await (m, s)
            movies = mv
            shows = sh
            errorText = nil
            loadedRevision = model.revision
        } catch {
            errorText = describe(error)
        }
    }

    private func list(_ libs: [VideoLibrary]) async throws -> [VideoEntry] {
        libs.isEmpty ? [] : try await model.core.videoList(libraryIds: libs.map(\.id))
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

    func search(_ q: String) -> [VideoEntry] {
        let q = q.trimmingCharacters(in: .whitespaces)
        guard q.count >= 2 else { return [] }
        return (movies + shows).filter { Self.matches($0, q) }
    }

    /// Vrai si le titre, ou le titre d'origine d'une des copies, contient `q`. Les apostrophes
    /// courbes du clavier de l'iPhone (« Queen’s ») valent l'apostrophe droite des serveurs.
    static func matches(_ e: VideoEntry, _ q: String) -> Bool {
        let q = flat(q)
        let titles = [e.item.title] + e.copies.flatMap { [$0.title, $0.originalTitle] }
        return titles.contains { !$0.isEmpty && flat($0).localizedStandardContains(q) }
    }

    private static func flat(_ s: String) -> String {
        String(s.map { "\u{2019}\u{2018}\u{02BC}\u{0060}\u{00B4}".contains($0) ? "'" : $0 })
    }

    /// Une fiche a changé (vu, position) : la recharger au prochain affichage.
    func invalidate() { loadedRevision = -1 }

    private func last(_ e: VideoEntry) -> Int64 { e.copies.map(\.lastViewedAt).max() ?? 0 }
    private func added(_ e: VideoEntry) -> Int64 { e.copies.map(\.addedAt).max() ?? 0 }
}
