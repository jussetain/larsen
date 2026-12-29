// Bibliothèque : albums (grille 2 colonnes, triable, chargée par pages), artistes, playlists,
// titres aimés.

import SwiftUI

struct LibraryView: View {
    @Environment(Navigator.self) private var navigator
    @Environment(AppModel.self) private var model
    @Environment(Player.self) private var player
    @State private var recent: [Album] = []
    private let columns = [GridItem(.adaptive(minimum: 150), spacing: 12)]

    var body: some View {
        ScrollView {
            if let lib = model.selectedLibrary {
                VStack(alignment: .leading, spacing: 24) {
                    if model.indexReady {
                        AllLibrariesSection()
                    }
                    VStack(alignment: .leading, spacing: 12) {
                        Text("\(lib.title) · \(lib.serverName)")
                            .auraKicker(player.palette.accent)
                            .lineLimit(1)
                        AuraGlassGroup {
                        LazyVGrid(columns: columns, spacing: 12) {
                            NavigationLink(value: LibraryRoute.albums()) { LibraryTile(title: "Albums", symbol: "square.stack.fill") }
                            NavigationLink(value: LibraryRoute.artists) { LibraryTile(title: "Artistes", symbol: "music.mic") }
                            NavigationLink(value: LibraryRoute.playlists) { LibraryTile(title: "Playlists", symbol: "music.note.list") }
                            NavigationLink(value: LibraryRoute.liked) { LibraryTile(title: "Titres aimés", symbol: "heart.fill") }
                            NavigationLink(value: LibraryRoute.tracks) { LibraryTile(title: "Titres", symbol: "music.note") }
                            NavigationLink(value: LibraryRoute.explore) { LibraryTile(title: "Explorer", symbol: "safari.fill") }
                            NavigationLink(value: LibraryRoute.offline) { LibraryTile(title: "Hors ligne", symbol: "arrow.down.circle.fill") }
                        }
                        .buttonStyle(AuraPressStyle())
                        }
                        Button {
                            Task { await player.shuffleLibrary(lib) }
                        } label: {
                            Label("Lecture aléatoire de la bibliothèque", systemImage: "shuffle")
                        }
                        .buttonStyle(AuraSecondaryButtonStyle())
                        Button {
                            navigator.showJam = true
                        } label: {
                            Label("Écoute à plusieurs", systemImage: "person.2.wave.2")
                        }
                        .buttonStyle(AuraSecondaryButtonStyle())
                    }
                    if !recent.isEmpty {
                        VStack(alignment: .leading, spacing: 12) {
                            Text("Ajouts récents")
                                .auraTitle()
                                .accessibilityAddTraits(.isHeader)
                            LazyVGrid(columns: columns, spacing: 24) {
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
                AuraEmptyView("Aucune bibliothèque", systemImage: "music.note.house", message: "Ajoutez une source dans les Réglages.")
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
    @ScaledMetric(relativeTo: .title2) private var iconHeight = 30

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Image(systemName: symbol)
                .font(.title2.weight(.semibold))
                .foregroundStyle(player.palette.accent)
                .frame(height: iconHeight, alignment: .leading) // même hauteur pour toutes les icônes : grille alignée
                .accessibilityHidden(true)
            Text(title)
                .font(.aura(.body, .bold))
                .foregroundStyle(Color.auraText)
                .lineLimit(1)
                .minimumScaleFactor(0.8)
        }
        .frame(maxWidth: .infinity, minHeight: 62, alignment: .leading)
        .padding(.vertical, 12)
        .padding(.horizontal, 16)
        .contentShape(RoundedRectangle(cornerRadius: AuraRadius.card, style: .continuous))
        .auraGlass(RoundedRectangle(cornerRadius: AuraRadius.card, style: .continuous))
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
            LazyVGrid(columns: columns, spacing: 24) {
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
            .scrollTargetLayout()
            .padding()
            if loading && !albums.isEmpty {
                ProgressView().padding()
            }
        }
        .modifier(AuraKeepPlace())
        .overlay {
            if albums.isEmpty && loading {
                AuraSkeleton(shape: .covers).page()
            } else if albums.isEmpty, let errorText {
                AuraErrorView("Albums indisponibles", errorText) { await reload() }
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
                AuraSkeleton(shape: .rows).page()
            } else if artists.isEmpty, let errorText {
                AuraErrorView("Artistes indisponibles", errorText) { await reload() }
            }
        }
        .auraScreen()
        .navigationTitle("Artistes")
        .refreshable { await reload() }
        .task(id: model.libraryTaskID) { await reload() }
    }

    private func reload() async {
        artists = []
        exhausted = false
        await loadMore()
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
    @State private var importing = false
    @Environment(AppModel.self) private var model
    @Environment(Player.self) private var player
    @State private var playlists: [Playlist] = []
    @State private var loading = false
    @State private var errorText: String?

    var body: some View {
        List {
            ForEach(RecoKind.allCases.filter { $0.listed(model.reco($0), among: playlists.map(\.title)) }, id: \.self) { k in
                NavigationLink(value: LibraryRoute.reco(k)) { DailyPlaylistRow(kind: k) }
                    .auraRow()
            }
            ForEach(playlists, id: \.uid) { p in
                NavigationLink(value: p) { PlaylistRow(playlist: p) }
                    .auraRow()
                    .swipeActions(edge: .leading) {
                        Button {
                            Task { await player.playPlaylist(p, shuffled: true) }
                        } label: {
                            Label("Aléatoire", systemImage: "shuffle")
                        }
                        .tint(.auraSwipe)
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
                AuraSkeleton(shape: .rows).page()
            } else if playlists.isEmpty, let errorText {
                AuraErrorView("Playlists indisponibles", errorText) { await load() }
            } else if playlists.isEmpty && !loading {
                AuraEmptyView("Aucune playlist", systemImage: "music.note.list", message: "Créez des playlists sur votre serveur, elles apparaîtront ici.") { await load() }
            }
        }
        .auraScreen()
        .navigationTitle("Playlists")
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                Button {
                    importing = true
                } label: {
                    Image(systemName: "square.and.arrow.down")
                }
                .accessibilityLabel("Importer une playlist")
            }
        }
        .sheet(isPresented: $importing, onDismiss: { Task { await load() } }) {
            NavigationStack { PlaylistImportView() }
        }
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
                AuraSkeleton(shape: .rows).page()
            } else if tracks.isEmpty, let errorText {
                AuraErrorView("Titres indisponibles", errorText) { await load() }
            } else if tracks.isEmpty && !loading {
                AuraEmptyView("Aucun titre aimé", systemImage: "heart", message: "Touchez le cœur d'un titre pour le retrouver ici.") { await load() }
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
