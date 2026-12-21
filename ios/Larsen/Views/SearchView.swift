// Recherche : films et séries de toutes les bibliothèques vidéo, puis, dans la bibliothèque
// musicale choisie, artistes, albums, titres. Avec un fournisseur de
// musique (gregoarr), aussi ce qui manque à la bibliothèque, à télécharger.

import SwiftUI

struct SearchView: View {
    @Environment(AppModel.self) private var model
    @Environment(Player.self) private var player
    @Environment(Downloads.self) private var downloads
    @Environment(VideoCatalog.self) private var catalog
    @State private var query = ""
    @State private var remote = RemoteResults(albums: [], songs: [])
    @State private var remoteError: String?
    @State private var results = SearchResults(artists: [], albums: [], tracks: [])
    @State private var searching = false
    @State private var errorText: String?

    private var videos: [VideoEntry] { catalog.search(query) }
    private var isEmpty: Bool {
        videos.isEmpty && results.artists.isEmpty && results.albums.isEmpty && results.tracks.isEmpty && remote.albums.isEmpty && remote.songs.isEmpty
    }
    private var showDownloads: Bool {
        query.trimmingCharacters(in: .whitespaces).isEmpty && !downloads.requests.isEmpty
    }

    var body: some View {
        List {
            if showDownloads {
                Section {
                    DownloadsSection()
                } header: {
                    SearchHeader(title: "Téléchargements")
                }
            }
            if !videos.isEmpty {
                Section {
                    ForEach(videos, id: \.item.uid) { e in
                        NavigationLink(value: e) { VideoRow(entry: e) }
                            .contextMenu { WatchedMenu(entry: e) }
                            .auraRow()
                    }
                } header: {
                    SearchHeader(title: "Films et séries")
                }
            }
            if !results.artists.isEmpty {
                Section {
                    ForEach(results.artists, id: \.uid) { a in
                        NavigationLink(value: a) { ArtistRow(artist: a) }
                            .auraRow()
                    }
                } header: {
                    SearchHeader(title: "Artistes")
                }
            }
            if !results.albums.isEmpty {
                Section {
                    ForEach(results.albums, id: \.uid) { al in
                        NavigationLink(value: al) { AlbumRow(album: al) }
                            .contextMenu { AlbumMenuItems(album: al) }
                            .auraRow()
                    }
                } header: {
                    SearchHeader(title: "Albums")
                }
            }
            if !results.tracks.isEmpty {
                Section {
                    ForEach(Array(results.tracks.enumerated()), id: \.offset) { i, t in
                        Button {
                            player.play(results.tracks, startAt: i)
                        } label: {
                            TrackRow(track: t)
                        }
                        .trackActions(t)
                        .auraRow()
                    }
                } header: {
                    SearchHeader(title: "Titres")
                }
            }
            if !remote.songs.isEmpty {
                Section {
                    ForEach(remote.songs, id: \.videoId) { s in
                        RemoteSongRow(song: s).auraRow()
                    }
                } header: {
                    SearchHeader(title: "Titres à télécharger")
                }
            }
            if !remote.albums.isEmpty {
                Section {
                    ForEach(remote.albums, id: \.browseId) { a in
                        RemoteAlbumRow(album: a).auraRow()
                    }
                } header: {
                    SearchHeader(title: "Albums à télécharger")
                }
            }
            if !downloads.enabled, !query.trimmingCharacters(in: .whitespaces).isEmpty, !searching {
                Label("Pour chercher aussi hors de votre bibliothèque : Réglages › Service musical › Recherche et téléchargements.", systemImage: "arrow.down.circle")
                    .font(.aura(.caption, .semibold))
                    .foregroundStyle(Color.auraFaint)
                    .auraRow()
            }
            if let remoteError, !query.trimmingCharacters(in: .whitespaces).isEmpty {
                Text("Hors bibliothèque : \(remoteError)")
                    .font(.aura(.caption, .semibold))
                    .foregroundStyle(Color.auraFaint)
                    .auraRow()
            }
        }
        .listStyle(.plain)
        .overlay {
            let q = query.trimmingCharacters(in: .whitespaces)
            if q.isEmpty && showDownloads {
                EmptyView()
            } else if q.isEmpty {
                ContentUnavailableView(
                    "Rechercher",
                    systemImage: "magnifyingglass",
                    description: Text(model.selectedLibrary.map { "Artistes, albums et titres de « \($0.title) »." } ?? "Ajoutez d'abord une source.")
                )
            } else if isEmpty && searching {
                ProgressView()
            } else if isEmpty, let errorText {
                ContentUnavailableView("Recherche impossible", systemImage: "wifi.exclamationmark", description: Text(errorText))
            } else if isEmpty {
                ContentUnavailableView.search(text: q)
            }
        }
        .auraScreen()
        .navigationTitle("Recherche")
        .searchable(text: $query, prompt: "Artistes, albums, titres")
        .autocorrectionDisabled()
        .task(id: "\(model.selectedLibrary?.id ?? "")|\(query)") { await search() }
        .task { await catalog.load() }
        .onAppear { downloads.resume() }
    }

    private func search() async {
        let q = query.trimmingCharacters(in: .whitespaces)
        guard !q.isEmpty, let lib = model.selectedLibrary else {
            results = SearchResults(artists: [], albums: [], tracks: [])
            remote = RemoteResults(albums: [], songs: [])
            errorText = nil
            remoteError = nil
            return
        }
        // Petite pause : on ne cherche pas à chaque lettre tapée.
        try? await Task.sleep(for: .milliseconds(300))
        guard !Task.isCancelled else { return }
        searching = true
        defer { searching = false }
        do {
            // Bibliothèque commune : toutes les bibliothèques à la fois, doublons fusionnés.
            let r = if let ids = model.commonLibraryIDs {
                try await model.core.searchMulti(libraryIds: ids, query: q)
            } else {
                try await model.core.search(libraryId: lib.id, query: q)
            }
            guard !Task.isCancelled else { return }
            results = r
            errorText = nil
        } catch {
            guard !Task.isCancelled else { return }
            results = SearchResults(artists: [], albums: [], tracks: [])
            errorText = describe(error)
        }
        await searchRemote(q)
    }

    /// Ce qui manque à la bibliothèque, chez le fournisseur. Après la recherche locale (dont les
    /// résultats retirent les doublons), et seulement une fois la frappe arrêtée : chaque requête
    /// interroge YouTube Music, à ménager.
    private func searchRemote(_ q: String) async {
        guard downloads.enabled, q.count >= 2 else {
            remote = RemoteResults(albums: [], songs: [])
            remoteError = nil
            return
        }
        try? await Task.sleep(for: .milliseconds(100))
        guard !Task.isCancelled else { return }
        do {
            let r = try await model.core.remoteSearch(query: q, local: results)
            guard !Task.isCancelled else { return }
            remote = r
            remoteError = nil
        } catch {
            guard !Task.isCancelled else { return }
            remote = RemoteResults(albums: [], songs: [])
            remoteError = describe(error)
        }
    }
}

/// En-tête de section de la recherche : kicker d'accent.
private struct SearchHeader: View {
    @Environment(Player.self) private var player
    let title: String

    var body: some View {
        Text(title)
            .auraKicker(player.palette.accent)
            .accessibilityAddTraits(.isHeader)
    }
}

/// Ligne de résultat : affiche, titre, nature et année.
struct VideoRow: View {
    let entry: VideoEntry

    var body: some View {
        let v = entry.item
        HStack(spacing: 12) {
            ArtworkView(key: v.poster, size: 200, cornerRadius: 6, placeholder: v.kind == .movie ? "film" : "tv", aspect: 2 / 3)
                .frame(width: 40)
            VStack(alignment: .leading, spacing: 2) {
                Text(v.title)
                    .font(.aura(.body, .semibold))
                    .foregroundStyle(Color.auraText)
                    .lineLimit(1)
                Text([v.kind == .movie ? "Film" : "Série", v.year > 0 ? String(v.year) : ""].filter { !$0.isEmpty }.joined(separator: " · "))
                    .font(.aura(.footnote, .semibold))
                    .foregroundStyle(Color.auraMuted)
            }
        }
        .accessibilityElement(children: .combine)
    }
}
