// Bibliothèque : albums (grille 2 colonnes, triable, chargée par pages), artistes, playlists,
// titres aimés.

import SwiftUI

struct LibraryView: View {
    @Environment(AppModel.self) private var model
    @Environment(Player.self) private var player
    @State private var recent: [Album] = []
    private let columns = [GridItem(.adaptive(minimum: 150), spacing: 14)]

    var body: some View {
        ScrollView {
            if let lib = model.selectedLibrary {
                VStack(alignment: .leading, spacing: 28) {
                    if model.indexReady {
                        AllLibrariesSection()
                    }
                    VStack(alignment: .leading, spacing: 14) {
                        Text("\(lib.title) · \(lib.serverName)")
                            .auraKicker(player.palette.accent)
                            .lineLimit(1)
                        AuraGlassGroup {
                        LazyVGrid(columns: columns, spacing: 14) {
                            NavigationLink(value: LibraryRoute.albums()) { LibraryTile(title: "Albums", symbol: "square.stack.fill") }
                            NavigationLink(value: LibraryRoute.artists) { LibraryTile(title: "Artistes", symbol: "music.mic") }
                            NavigationLink(value: LibraryRoute.playlists) { LibraryTile(title: "Playlists", symbol: "music.note.list") }
                            NavigationLink(value: LibraryRoute.liked) { LibraryTile(title: "Titres aimés", symbol: "heart.fill") }
                            NavigationLink(value: LibraryRoute.tracks) { LibraryTile(title: "Titres", symbol: "music.note") }
                            NavigationLink(value: LibraryRoute.explore) { LibraryTile(title: "Explorer", symbol: "safari.fill") }
                        }
                        .buttonStyle(AuraPressStyle())
                        }
                        Button {
                            Task { await player.shuffleLibrary(lib) }
                        } label: {
                            Label("Lecture aléatoire de la bibliothèque", systemImage: "shuffle")
                        }
                        .buttonStyle(AuraSecondaryButtonStyle())
                    }
                    if !recent.isEmpty {
                        VStack(alignment: .leading, spacing: 14) {
                            Text("Ajoutés récemment")
                                .auraTitle()
                                .accessibilityAddTraits(.isHeader)
                            LazyVGrid(columns: columns, spacing: 22) {
                                ForEach(recent, id: \.uid) { album in
                                    NavigationLink(value: album) { AlbumCard(album: album) }
                                        .buttonStyle(AuraPressStyle())
                                        .contextMenu { AlbumMenuItems(album: album) }
                                }
                            }
                        }
                    }
                }
                .padding(.horizontal)
                .padding(.top, 4)
                .padding(.bottom, 24)
            }
        }
        .auraScreen()
        .overlay {
            if model.selectedLibrary == nil {
                ContentUnavailableView("Aucune bibliothèque", systemImage: "music.note.house", description: Text("Ajoutez une source dans les Réglages."))
            }
        }
        .navigationTitle("Bibliothèque")
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) { LibraryPicker() }
        }
        .refreshable { await loadRecent() }
        .task(id: model.libraryTaskID) { await loadRecent() }
    }

    private func loadRecent() async {
        guard let lib = model.selectedLibrary else {
            recent = []
            return
        }
        recent = (try? await model.core.albums(libraryId: lib.id, sort: .recentlyAdded, offset: 0, limit: 12)) ?? recent
    }
}

/// Tuile d'entrée de la bibliothèque : icône d'accent lumineuse, titre en gras, voile léger.
struct LibraryTile: View {
    @Environment(Player.self) private var player
    let title: String
    let symbol: String

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Image(systemName: symbol)
                .font(.title2.weight(.semibold))
                .foregroundStyle(player.palette.accent)
                .shadow(color: player.palette.accent.opacity(0.5), radius: 8)
                .frame(height: 30, alignment: .leading) // même hauteur pour toutes les icônes : grille alignée
                .accessibilityHidden(true)
            Text(title)
                .font(.aura(.body, .heavy))
                .foregroundStyle(Color.auraText)
                .lineLimit(1)
                .minimumScaleFactor(0.8)
        }
        .frame(maxWidth: .infinity, minHeight: 86, alignment: .leading)
        .padding(.horizontal, 16)
        .contentShape(RoundedRectangle(cornerRadius: 20, style: .continuous))
        .auraGlass(RoundedRectangle(cornerRadius: 20, style: .continuous))
    }
}

struct AlbumsGridView: View {
    @Environment(AppModel.self) private var model
    var title = "Albums"
    /// Filtre fixé par l'écran appelant (genre, décennie d'Explorer).
    var baseFilter = AlbumFilter(genre: nil, decade: nil, unplayed: false, rated: false)
    @State private var albums: [Album] = []
    @State private var sort: AlbumSort = .title
    @State private var unplayed = false
    @State private var rated = false
    @State private var loading = false
    @State private var exhausted = false
    @State private var errorText: String?
    private let page: UInt32 = 120
    private let columns = [GridItem(.adaptive(minimum: 150), spacing: 16)]

    var body: some View {
        ScrollView {
            LazyVGrid(columns: columns, spacing: 22) {
                ForEach(albums, id: \.uid) { album in
                    NavigationLink(value: album) {
                        AlbumCard(album: album)
                    }
                    .buttonStyle(AuraPressStyle())
                    .contextMenu { AlbumMenuItems(album: album) }
                    .onAppear {
                        if album.uid == albums.last?.uid { Task { await loadMore() } }
                    }
                }
            }
            .padding()
            if loading && !albums.isEmpty {
                ProgressView().padding()
            }
        }
        .overlay {
            if albums.isEmpty && loading {
                ProgressView()
            } else if albums.isEmpty, let errorText {
                ContentUnavailableView("Albums indisponibles", systemImage: "wifi.exclamationmark", description: Text(errorText))
            }
        }
        .auraScreen()
        .navigationTitle(title)
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                Menu {
                    Picker("Trier par", selection: $sort) {
                        Text("Titre").tag(AlbumSort.title)
                        Text("Artiste").tag(AlbumSort.artist)
                        Text("Année").tag(AlbumSort.year)
                        Text("Ajout récent").tag(AlbumSort.recentlyAdded)
                        Text("Écoute récente").tag(AlbumSort.recentlyPlayed)
                        Text("Plus écoutés").tag(AlbumSort.mostPlayed)
                        Text("Note").tag(AlbumSort.rating)
                        Text("Aléatoire").tag(AlbumSort.random)
                    }
                    Section("Filtrer") {
                        Toggle("Non écoutés", isOn: $unplayed)
                        Toggle("Notés", isOn: $rated)
                    }
                } label: {
                    Image(systemName: unplayed || rated ? "line.3.horizontal.decrease.circle.fill" : "arrow.up.arrow.down")
                }
                .accessibilityLabel("Trier et filtrer")
            }
        }
        .refreshable { await reload() }
        .task(id: "\(model.libraryTaskID)|\(String(describing: sort))|\(unplayed)|\(rated)") { await reload() }
    }

    private func reload() async {
        albums = []
        exhausted = false
        await loadMore()
    }

    private func loadMore() async {
        guard !loading, !exhausted, let lib = model.selectedLibrary else { return }
        loading = true
        defer { loading = false }
        do {
            let filter = AlbumFilter(genre: baseFilter.genre, decade: baseFilter.decade,
                                     unplayed: unplayed || baseFilter.unplayed, rated: rated || baseFilter.rated)
            let next = try await model.core.albumsFiltered(libraryId: lib.id, sort: sort, filter: filter,
                                                           offset: UInt32(albums.count), limit: page)
            let known = Set(albums.map(\.uid))
            albums += next.filter { !known.contains($0.uid) }
            exhausted = next.count < Int(page) || sort == .random
            errorText = nil
        } catch {
            errorText = describe(error)
            exhausted = true
        }
    }
}

struct ArtistsListView: View {
    @Environment(AppModel.self) private var model
    @State private var artists: [Artist] = []
    @State private var loading = false
    @State private var exhausted = false
    @State private var errorText: String?
    @State private var filter = ""
    private let page: UInt32 = 300

    private var shown: [Artist] {
        filter.isEmpty ? artists : artists.filter { $0.name.localizedCaseInsensitiveContains(filter) }
    }

    var body: some View {
        List {
            ForEach(shown, id: \.uid) { artist in
                NavigationLink(value: artist) { ArtistRow(artist: artist) }
                    .auraRow()
                    .onAppear {
                        if filter.isEmpty, artist.uid == artists.last?.uid { Task { await loadMore() } }
                    }
            }
        }
        .listStyle(.plain)
        .searchable(text: $filter, prompt: "Filtrer les artistes")
        .overlay {
            if artists.isEmpty && loading {
                ProgressView()
            } else if artists.isEmpty, let errorText {
                ContentUnavailableView("Artistes indisponibles", systemImage: "wifi.exclamationmark", description: Text(errorText))
            }
        }
        .auraScreen()
        .navigationTitle("Artistes")
        .refreshable {
            artists = []
            exhausted = false
            await loadMore()
        }
        .task(id: model.libraryTaskID) {
            artists = []
            exhausted = false
            await loadMore()
        }
    }

    private func loadMore() async {
        guard !loading, !exhausted, let lib = model.selectedLibrary else { return }
        loading = true
        defer { loading = false }
        do {
            let next = try await model.core.artists(libraryId: lib.id, offset: UInt32(artists.count), limit: page)
            artists += next
            exhausted = next.count < Int(page)
            errorText = nil
        } catch {
            errorText = describe(error)
            exhausted = true
        }
    }
}

struct PlaylistsListView: View {
    @Environment(AppModel.self) private var model
    @Environment(Player.self) private var player
    @State private var playlists: [Playlist] = []
    @State private var loading = false
    @State private var errorText: String?

    var body: some View {
        List {
            ForEach(playlists, id: \.uid) { p in
                NavigationLink(value: p) { PlaylistRow(playlist: p) }
                    .auraRow()
                    .swipeActions(edge: .leading) {
                        Button {
                            Task { await player.playPlaylist(p, shuffled: true) }
                        } label: {
                            Label("Aléatoire", systemImage: "shuffle")
                        }
                        .tint(.indigo)
                    }
                    .contextMenu {
                        Button {
                            Task { await player.playPlaylist(p) }
                        } label: {
                            Label("Lire", systemImage: "play")
                        }
                        Button {
                            Task { await player.playPlaylist(p, shuffled: true) }
                        } label: {
                            Label("Lecture aléatoire", systemImage: "shuffle")
                        }
                    }
            }
        }
        .listStyle(.plain)
        .overlay {
            if playlists.isEmpty && loading {
                ProgressView()
            } else if playlists.isEmpty, let errorText {
                ContentUnavailableView("Playlists indisponibles", systemImage: "wifi.exclamationmark", description: Text(errorText))
            } else if playlists.isEmpty && !loading {
                ContentUnavailableView("Aucune playlist", systemImage: "music.note.list", description: Text("Créez des playlists sur votre serveur, elles apparaîtront ici."))
            }
        }
        .auraScreen()
        .navigationTitle("Playlists")
        .refreshable { await load() }
        .task(id: model.libraryTaskID) { await load() }
    }

    private func load() async {
        guard let lib = model.selectedLibrary else { return }
        loading = true
        defer { loading = false }
        do {
            playlists = try await model.core.playlists(libraryId: lib.id)
            errorText = nil
        } catch {
            errorText = describe(error)
        }
    }
}

struct LikedTracksView: View {
    @Environment(AppModel.self) private var model
    @Environment(Player.self) private var player
    @State private var tracks: [Track] = []
    @State private var loading = false
    @State private var errorText: String?

    var body: some View {
        List {
            ForEach(Array(tracks.enumerated()), id: \.offset) { i, t in
                Button {
                    player.play(tracks, startAt: i)
                } label: {
                    TrackRow(track: t)
                }
                .trackActions(t)
                .auraRow()
            }
        }
        .listStyle(.plain)
        .auraScreen()
        .overlay {
            if tracks.isEmpty && loading {
                ProgressView()
            } else if tracks.isEmpty, let errorText {
                ContentUnavailableView("Titres indisponibles", systemImage: "wifi.exclamationmark", description: Text(errorText))
            } else if tracks.isEmpty && !loading {
                ContentUnavailableView("Aucun titre aimé", systemImage: "heart", description: Text("Touchez le cœur d'un titre pour le retrouver ici."))
            }
        }
        .navigationTitle("Titres aimés")
        .toolbar {
            ToolbarItemGroup(placement: .topBarTrailing) {
                Button {
                    player.play(tracks, shuffled: true)
                } label: {
                    Image(systemName: "shuffle")
                }
                .accessibilityLabel("Lecture aléatoire")
                .disabled(tracks.isEmpty)
                Button {
                    player.play(tracks)
                } label: {
                    Image(systemName: "play.fill")
                }
                .accessibilityLabel("Lire")
                .disabled(tracks.isEmpty)
            }
        }
        .refreshable { await load() }
        .task(id: model.libraryTaskID) { await load() }
    }

    private func load() async {
        guard let lib = model.selectedLibrary else { return }
        loading = true
        defer { loading = false }
        do {
            tracks = try await model.core.likedTracks(libraryId: lib.id)
            errorText = nil
        } catch {
            errorText = describe(error)
        }
    }
}
