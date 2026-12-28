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
    /// Dernière recherche menée à son terme : tant qu'elle diffère de la saisie, on ne sait pas encore.
    @State private var searched = ""
    @State private var showSettings = false
    /// Playlists de toutes les bibliothèques cherchées (chargées une fois).
    @State private var allPlaylists: [Playlist] = []
    @State private var playlists: [Playlist] = []
    @AppStorage("larsen.search.recent") private var recentRaw = ""
    private var recent: [String] { recentRaw.split(separator: "\n").map(String.init) }
    @State private var errorText: String?

    private var typed: String { query.trimmingCharacters(in: .whitespaces) }
    private var searching: Bool { typed != searched }
    private var videos: [VideoEntry] { catalog.search(query) }
    /// Rien dans la bibliothèque (il peut rester des propositions à télécharger).
    private var notOwned: Bool {
        videos.isEmpty && playlists.isEmpty && results.artists.isEmpty && results.albums.isEmpty && results.tracks.isEmpty
    }
    private var isEmpty: Bool { notOwned && remote.albums.isEmpty && remote.songs.isEmpty }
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
            if typed.isEmpty, !recent.isEmpty {
                Section {
                    ForEach(recent, id: \.self) { q in
                        Button {
                            query = q
                        } label: {
                            Label(q, systemImage: "clock")
                                .font(.aura(.body, .semibold))
                                .frame(maxWidth: .infinity, minHeight: 32, alignment: .leading)
                                .contentShape(Rectangle())
                        }
                        .foregroundStyle(Color.auraText)
                        .swipeActions {
                            Button(role: .destructive) {
                                recentRaw = recent.filter { $0 != q }.joined(separator: "\n")
                            } label: {
                                Label("Retirer", systemImage: "trash")
                            }
                        }
                        .auraRow()
                    }
                    Button("Effacer les recherches récentes") { recentRaw = "" }
                        .font(.aura(.footnote, .bold))
                        .foregroundStyle(Color.auraMuted)
                        .auraRow()
                } header: {
                    SearchHeader(title: "Recherches récentes")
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
            if !playlists.isEmpty {
                Section {
                    ForEach(playlists, id: \.uid) { p in
                        NavigationLink(value: p) { PlaylistRow(playlist: p) }
                            .auraRow()
                    }
                } header: {
                    SearchHeader(title: "Playlists")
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
            if notOwned, !isEmpty, !searching {
                Text("Rien dans votre bibliothèque pour « \(typed) ».")
                    .font(.aura(.callout, .semibold))
                    .foregroundStyle(Color.auraMuted)
                    .auraRow()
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
            if !downloads.enabled, !isEmpty, !typed.isEmpty, !searching {
                Label("Pour chercher aussi hors de votre bibliothèque : Réglages › Service musical › Recherche et téléchargements.", systemImage: "arrow.down.circle")
                    .font(.aura(.caption, .semibold))
                    .foregroundStyle(Color.auraFaint)
                    .auraRow()
            }
            if !typed.isEmpty, !searching {
                ForEach([VideoKind.movie, .show], id: \.self) { kind in
                    if let page = model.core.gregoarrPage(query: typed, kind: kind).flatMap(URL.init) {
                        Link(destination: page) {
                            Label(kind == .movie ? "Demander un film sur gregoarr" : "Demander une série sur gregoarr", systemImage: "arrow.up.forward.square")
                                .font(.aura(.callout, .semibold))
                        }
                        .auraRow()
                    }
                }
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
            if q.isEmpty && (showDownloads || !recent.isEmpty) {
                EmptyView()
            } else if q.isEmpty {
                AuraEmptyView(
                    "Chercher",
                    systemImage: "magnifyingglass",
                    message: model.selectedLibrary.map { "Artistes, albums et titres de « \($0.title) »." } ?? "Ajoutez d'abord une source."
                )
            } else if isEmpty && searching {
                AuraSkeleton(shape: .rows).page()
            } else if isEmpty, let errorText {
                AuraErrorView("Recherche impossible", errorText) { await search() }
            } else if isEmpty {
                AuraEmptyView(
                    "Rien dans votre bibliothèque",
                    systemImage: "magnifyingglass",
                    message: "Aucun artiste, album, titre, film ou série ne correspond à « \(q) »."
                        + (downloads.enabled ? "" : " Pour chercher aussi ailleurs, activez « Recherche et téléchargements » dans Réglages › Service musical."),
                    actionTitle: "Ouvrir les réglages",
                    action: downloads.enabled ? nil : { showSettings = true }
                )
            }
        }
        .auraScreen()
        .sheet(isPresented: $showSettings) {
            NavigationStack {
                SettingsView()
                    .toolbar {
                        ToolbarItem(placement: .confirmationAction) {
                            Button("OK") { showSettings = false }
                        }
                    }
            }
        }
        .navigationTitle("Chercher")
        .searchable(text: $query, prompt: catalog.hasVideo ? "Musique, films, séries" : "Artistes, albums, titres")
        .autocorrectionDisabled()
        .onSubmit(of: .search) { remember(typed) }
        .task(id: model.libraryTaskID) { await loadPlaylists() }
        .task(id: "\(model.selectedLibrary?.id ?? "")|\(downloads.enabled)|\(query)") { await search() }
        .task { await catalog.load() }
        .onAppear { downloads.resume() }
    }

    private func search() async {
        let q = query.trimmingCharacters(in: .whitespaces)
        guard !q.isEmpty, let lib = model.selectedLibrary else {
            results = SearchResults(artists: [], albums: [], tracks: [])
            playlists = []
            remote = RemoteResults(albums: [], songs: [])
            errorText = nil
            remoteError = nil
            searched = q
            return
        }
        // Petite pause : on ne cherche pas à chaque lettre tapée.
        try? await Task.sleep(for: .milliseconds(300))
        guard !Task.isCancelled else { return }
        do {
            // Bibliothèque commune : toutes les bibliothèques à la fois, doublons fusionnés.
            let r = if let ids = model.commonLibraryIDs {
                try await model.core.searchMulti(libraryIds: ids, query: q)
            } else {
                try await model.core.search(libraryId: lib.id, query: q)
            }
            guard !Task.isCancelled else { return }
            results = r
            playlists = matchTitles(query: q, titles: allPlaylists.map { [$0.title] }).map { allPlaylists[Int($0)] }
            errorText = nil
        } catch {
            guard !Task.isCancelled else { return }
            results = SearchResults(artists: [], albums: [], tracks: [])
            errorText = describe(error)
        }
        await searchRemote(q)
        guard !Task.isCancelled else { return }
        searched = q
        // Recherche gardée quand on s'y arrête, pas à chaque lettre.
        try? await Task.sleep(for: .seconds(2))
        if !Task.isCancelled, !isEmpty { remember(q) }
    }

    /// Dix dernières recherches ; « dire » puis « dire straits » n'en font qu'une.
    private func remember(_ q: String) {
        guard q.count >= 2 else { return }
        let rest = recent.filter { !q.lowercased().hasPrefix($0.lowercased()) }
        recentRaw = ([q] + rest).prefix(10).joined(separator: "\n")
    }

    private func loadPlaylists() async {
        guard let lib = model.selectedLibrary else { return }
        var seen = Set<String>(), all: [Playlist] = []
        for id in model.commonLibraryIDs ?? [lib.id] {
            all += ((try? await model.core.playlists(libraryId: id)) ?? []).filter { seen.insert($0.uid).inserted }
        }
        allPlaylists = all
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
struct SearchHeader: View {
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
            ArtworkView(key: v.poster, size: 200, cornerRadius: AuraRadius.mini, placeholder: v.kind == .movie ? "film" : "tv", aspect: 2 / 3)
                .frame(width: 40)
            VStack(alignment: .leading, spacing: 4) {
                Text(v.title)
                    .font(.aura(.body, .bold))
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
