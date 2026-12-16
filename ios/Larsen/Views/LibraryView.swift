// Bibliothèque : albums (grille 2 colonnes, triable, chargée par pages), artistes, playlists,
// titres aimés.

import SwiftUI

struct LibraryView: View {
    @Environment(AppModel.self) private var model
    @Environment(Player.self) private var player

    var body: some View {
        List {
            if let lib = model.selectedLibrary {
                Section {
                    NavigationLink { AlbumsGridView() } label: { Label("Albums", systemImage: "square.stack") }
                    NavigationLink { ArtistsListView() } label: { Label("Artistes", systemImage: "music.mic") }
                    NavigationLink { PlaylistsListView() } label: { Label("Playlists", systemImage: "music.note.list") }
                    NavigationLink { LikedTracksView() } label: { Label("Titres aimés", systemImage: "heart") }
                } header: {
                    Text("\(lib.title) · \(lib.serverName)")
                }
                Section {
                    Button {
                        Task { await player.shuffleLibrary(lib) }
                    } label: {
                        Label("Lecture aléatoire de la bibliothèque", systemImage: "shuffle")
                    }
                }
            }
        }
        .overlay {
            if model.selectedLibrary == nil {
                ContentUnavailableView("Aucune bibliothèque", systemImage: "music.note.house", description: Text("Ajoute une source dans les Réglages."))
            }
        }
        .auraScreen(player.palette)
        .navigationTitle("Bibliothèque")
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) { LibraryPicker() }
        }
    }
}

struct AlbumsGridView: View {
    @Environment(AppModel.self) private var model
    @State private var albums: [Album] = []
    @State private var sort: AlbumSort = .title
    @State private var loading = false
    @State private var exhausted = false
    @State private var errorText: String?
    private let page: UInt32 = 120
    private let columns = [GridItem(.flexible(), spacing: 16), GridItem(.flexible(), spacing: 16)]

    var body: some View {
        ScrollView {
            LazyVGrid(columns: columns, spacing: 20) {
                ForEach(albums, id: \.uid) { album in
                    NavigationLink(value: album) {
                        AlbumCard(album: album)
                    }
                    .buttonStyle(.plain)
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
        .navigationTitle("Albums")
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                Menu {
                    Picker("Trier par", selection: $sort) {
                        Text("Titre").tag(AlbumSort.title)
                        Text("Artiste").tag(AlbumSort.artist)
                        Text("Ajout récent").tag(AlbumSort.recentlyAdded)
                        Text("Année").tag(AlbumSort.year)
                    }
                } label: {
                    Image(systemName: "arrow.up.arrow.down")
                }
                .accessibilityLabel("Trier")
            }
        }
        .refreshable { await reload() }
        .task(id: "\(model.selectedLibrary?.id ?? "")|\(String(describing: sort))") { await reload() }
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
            let next = try await model.core.albums(libraryId: lib.id, sort: sort, offset: UInt32(albums.count), limit: page)
            albums += next.filter { a in !albums.contains { $0.uid == a.uid } }
            exhausted = next.count < Int(page)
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
        .navigationTitle("Artistes")
        .refreshable {
            artists = []
            exhausted = false
            await loadMore()
        }
        .task(id: model.selectedLibrary?.id) {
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
                ContentUnavailableView("Aucune playlist", systemImage: "music.note.list", description: Text("Crée des playlists sur ton serveur, elles apparaîtront ici."))
            }
        }
        .navigationTitle("Playlists")
        .refreshable { await load() }
        .task(id: model.selectedLibrary?.id) { await load() }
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
            }
        }
        .listStyle(.plain)
        .overlay {
            if tracks.isEmpty && loading {
                ProgressView()
            } else if tracks.isEmpty, let errorText {
                ContentUnavailableView("Titres indisponibles", systemImage: "wifi.exclamationmark", description: Text(errorText))
            } else if tracks.isEmpty && !loading {
                ContentUnavailableView("Aucun titre aimé", systemImage: "heart", description: Text("Touche le cœur d'un titre pour le retrouver ici."))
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
        .task(id: model.selectedLibrary?.id) { await load() }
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
