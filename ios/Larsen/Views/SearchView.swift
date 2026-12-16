// Recherche dans la bibliothèque choisie : artistes, albums, titres.

import SwiftUI

struct SearchView: View {
    @Environment(AppModel.self) private var model
    @Environment(Player.self) private var player
    @State private var query = ""
    @State private var results = SearchResults(artists: [], albums: [], tracks: [])
    @State private var searching = false
    @State private var errorText: String?

    private var isEmpty: Bool { results.artists.isEmpty && results.albums.isEmpty && results.tracks.isEmpty }

    var body: some View {
        List {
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
        }
        .listStyle(.plain)
        .overlay {
            let q = query.trimmingCharacters(in: .whitespaces)
            if q.isEmpty {
                ContentUnavailableView(
                    "Rechercher",
                    systemImage: "magnifyingglass",
                    description: Text(model.selectedLibrary.map { "Artistes, albums et titres de « \($0.title) »." } ?? "Ajoute d'abord une source.")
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
    }

    private func search() async {
        let q = query.trimmingCharacters(in: .whitespaces)
        guard !q.isEmpty, let lib = model.selectedLibrary else {
            results = SearchResults(artists: [], albums: [], tracks: [])
            errorText = nil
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
