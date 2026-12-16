// Accueil : rangées d'albums (ajoutés / écoutés récemment, plus écoutés, mieux notés, à
// découvrir) et playlists de la bibliothèque choisie.

import SwiftUI

struct HomeView: View {
    @Environment(AppModel.self) private var model
    @Environment(Player.self) private var player
    @State private var shelves: [Shelf] = []
    @State private var playlists: [Playlist] = []
    @State private var loading = false
    @State private var errorText: String?

    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 28) {
                if let lib = model.selectedLibrary {
                    HStack(spacing: 12) {
                        Button {
                            Task { await player.shuffleLibrary(lib) }
                        } label: {
                            Label("Aléatoire", systemImage: "shuffle")
                                .frame(maxWidth: .infinity)
                        }
                        .glassButton(prominent: true)
                        NavigationLink {
                            LikedTracksView()
                        } label: {
                            Label("Titres aimés", systemImage: "heart.fill")
                                .frame(maxWidth: .infinity)
                        }
                        .glassButton()
                    }
                    .controlSize(.large)
                    .padding(.horizontal)
                }
                ForEach(shelves, id: \.id) { shelf in
                    ShelfView(shelf: shelf)
                }
                if !playlists.isEmpty {
                    VStack(alignment: .leading, spacing: 10) {
                        Text("Playlists")
                            .font(.title2.bold())
                            .padding(.horizontal)
                            .accessibilityAddTraits(.isHeader)
                        ScrollView(.horizontal, showsIndicators: false) {
                            LazyHStack(alignment: .top, spacing: 14) {
                                ForEach(playlists, id: \.uid) { p in
                                    NavigationLink(value: p) {
                                        VStack(alignment: .leading, spacing: 6) {
                                            ArtworkView(key: p.artwork, size: 400, cornerRadius: 10, placeholder: "music.note.list")
                                            Text(p.title)
                                                .font(.subheadline.weight(.semibold))
                                                .lineLimit(1)
                                            Text("\(p.trackCount) titres")
                                                .font(.footnote)
                                                .foregroundStyle(.secondary)
                                        }
                                        .frame(width: 150)
                                        .accessibilityElement(children: .combine)
                                    }
                                    .buttonStyle(.plain)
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
                            .scrollTargetLayout()
                        }
                        .contentMargins(.horizontal, 16, for: .scrollContent)
                        .scrollTargetBehavior(.viewAligned)
                    }
                }
            }
            .padding(.vertical)
        }
        .overlay {
            if model.selectedLibrary == nil {
                ContentUnavailableView(
                    "Aucune bibliothèque",
                    systemImage: "music.note.house",
                    description: Text("Aucun serveur ne répond pour l'instant. Tire vers le bas pour réessayer, ou ajoute une source dans les Réglages.")
                )
            } else if shelves.isEmpty && loading {
                ProgressView()
            } else if shelves.isEmpty, let errorText {
                ContentUnavailableView {
                    Label("Connexion impossible", systemImage: "wifi.exclamationmark")
                } description: {
                    Text(errorText)
                } actions: {
                    Button("Réessayer") { Task { await load() } }
                }
            }
        }
        .navigationTitle("Accueil")
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) { LibraryPicker() }
        }
        .refreshable {
            if model.selectedLibrary == nil { await model.refreshLibraries() }
            await load()
        }
        .task(id: model.selectedLibrary?.id) { await load() }
    }

    private func load() async {
        guard let lib = model.selectedLibrary else {
            shelves = []
            playlists = []
            return
        }
        loading = true
        defer { loading = false }
        do {
            let s = try await model.core.home(libraryId: lib.id)
            shelves = s
            errorText = nil
        } catch {
            errorText = describe(error)
        }
        playlists = (try? await model.core.playlists(libraryId: lib.id)) ?? playlists
    }
}

struct ShelfView: View {
    let shelf: Shelf

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(shelf.title)
                .font(.title2.bold())
                .padding(.horizontal)
                .accessibilityAddTraits(.isHeader)
            ScrollView(.horizontal, showsIndicators: false) {
                LazyHStack(alignment: .top, spacing: 14) {
                    ForEach(shelf.albums, id: \.uid) { album in
                        NavigationLink(value: album) {
                            AlbumCard(album: album).frame(width: 150)
                        }
                        .buttonStyle(.plain)
                        .contextMenu { AlbumMenuItems(album: album) }
                    }
                }
                .scrollTargetLayout()
            }
            .contentMargins(.horizontal, 16, for: .scrollContent)
            .scrollTargetBehavior(.viewAligned)
        }
    }
}
