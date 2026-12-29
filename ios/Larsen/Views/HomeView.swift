// Accueil : Découvertes du jour et de la semaine, films et séries à reprendre ou ajoutés récemment, puis rangées d'albums (ajoutés / écoutés récemment, plus écoutés, mieux notés, à
// découvrir) et playlists de la bibliothèque choisie.

import SwiftUI

/// Blocs de l'Accueil, dans l'ordre d'affichage. Les Découvertes ouvrent la page : placées
/// sous les films et séries, elles ne se voyaient plus sans faire défiler.
enum HomeBlock: CaseIterable {
    case recommended, video, library, albums, playlists
}

struct HomeView: View {
    @Environment(AppModel.self) private var model
    @Environment(Player.self) private var player
    @Environment(VideoCatalog.self) private var catalog
    @AppStorage(HomeRow.key) private var hidden = ""
    @State private var shelves: [Shelf] = []
    @State private var playlists: [Playlist] = []
    @State private var loading = false
    @State private var errorText: String?
    @State private var playlistsError: String?
    @State private var showSettings = false
    /// Page ouverte dans les réglages : gardée ici, car iOS reconstruit la feuille quand on tourne,
    /// plie ou déplie.
    @State private var settingsPath: [SettingsPage] = []
    @Environment(LogoModel.self) private var logo

    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 32) {
                if !NetworkKind.shared.online {
                    NavigationLink(value: LibraryRoute.offline) {
                        Label("Pas de réseau · Voir le hors ligne", systemImage: "arrow.down.circle")
                    }
                    .buttonStyle(AuraSecondaryButtonStyle())
                    .padding(.horizontal)
                }
                ForEach(HomeBlock.allCases, id: \.self) { block($0) }
            }
            .padding(.top, 4)
            .padding(.bottom, 24)
        }
        .auraScreen()
        .overlay {
            if model.selectedLibrary == nil && !catalog.hasVideo {
                AuraEmptyView(
                    "Aucune bibliothèque",
                    systemImage: "music.note.house",
                    message: "Aucun serveur ne répond pour l'instant. Tirez vers le bas pour réessayer, ou ajoutez une source dans les Réglages.",
                    actionTitle: "Réessayer"
                ) {
                    await model.refreshLibraries()
                    await load()
                }
            }
        }
        .navigationTitle("Accueil")
        .toolbar {
            ToolbarItem(placement: .topBarLeading) {
                Button {
                    showSettings = true
                } label: {
                    Image(systemName: "gearshape")
                }
                .accessibilityLabel("Réglages")
            }
            ToolbarItem(placement: .topBarTrailing) { LibraryPicker() }
        }
        .onChange(of: settingsPath.isEmpty) { _, left in
            if left { logo.draft = nil }
        }
        .sheet(isPresented: $showSettings, onDismiss: { settingsPath = [] }) {
            NavigationStack(path: $settingsPath) {
                SettingsView()
                    .toolbar {
                        ToolbarItem(placement: .confirmationAction) {
                            Button("OK") { showSettings = false }
                        }
                    }
            }
        }
        .refreshable {
            if model.selectedLibrary == nil { await model.refreshLibraries() }
            async let d: Void = model.loadDaily(force: true)
            await load()
            await d
            await catalog.load(force: true)
        }
        .task(id: model.libraryTaskID) { await load() }
        // Ici et non sur les rangées vidéo : tant qu'elles sont vides, leur tâche ne partirait pas.
        .task(id: model.revision) { await catalog.load() }
    }

    @ViewBuilder private func block(_ b: HomeBlock) -> some View {
        switch b {
        case .recommended:
            ForEach(RecoKind.allCases.filter { HomeRow.shown($0.rawValue, hidden) }, id: \.self) { k in
                DailyHomeSection(kind: k) {
                    settingsPath = SettingsPage.recoSetting(model)
                    showSettings = true
                }
            }
            if HomeRow.shown("for-you", hidden) { RecoShelf() }
        case .video: VideoHomeShelves()
        case .library: libraryHeader
        case .albums: albumShelves
        case .playlists: playlistShelf
        }
    }

    @ViewBuilder private var libraryHeader: some View {
        if let lib = model.selectedLibrary {
            VStack(alignment: .leading, spacing: 12) {
                Text(Looks.shared.greeting ? "\(greeting) · \(lib.title)" : lib.title)
                    .auraKicker(player.palette.accent)
                    .lineLimit(1)
                AuraButtonRow {
                    Button {
                        Task { await player.shuffleLibrary(lib) }
                    } label: {
                        Label("Aléatoire", systemImage: "shuffle")
                    }
                    .buttonStyle(AuraPrimaryButtonStyle())
                    NavigationLink(value: LibraryRoute.liked) {
                        Label("Titres aimés", systemImage: "heart.fill")
                    }
                    .buttonStyle(AuraSecondaryButtonStyle())
                }
            }
            .padding(.horizontal)
        }
    }

    @ViewBuilder private var albumShelves: some View {
        // Dans la page, et non par-dessus : le reste de l'Accueil peut déjà être affiché.
        if model.selectedLibrary != nil, shelves.isEmpty {
            if loading {
                AuraSkeleton(shape: .covers, count: 4).padding(.horizontal)
            } else if let errorText {
                AuraErrorView("Connexion impossible", errorText) { await load() }
            }
        }
        ForEach(shelves.filter { HomeRow.shown($0.id, hidden) }, id: \.id) { shelf in
            ShelfView(shelf: shelf)
        }
    }

    @ViewBuilder private var playlistShelf: some View {
        if !playlists.isEmpty, HomeRow.shown("playlists", hidden) {
            VStack(alignment: .leading, spacing: 12) {
                Text("Playlists")
                    .auraTitle()
                    .padding(.horizontal)
                    .accessibilityAddTraits(.isHeader)
                ScrollView(.horizontal, showsIndicators: false) {
                    LazyHStack(alignment: .top, spacing: 12) {
                        ForEach(playlists, id: \.uid) { p in
                            NavigationLink(value: p) {
                                CoverCard(artwork: p.artwork, title: p.title, subtitle: "\(p.trackCount) titres", placeholder: "music.note.list")
                                    .frame(width: Looks.shared.column(150))
                            }
                            .buttonStyle(AuraPressStyle())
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
                .auraShelfClip()
            }
        }
        if playlists.isEmpty, let playlistsError, errorText == nil, HomeRow.shown("playlists", hidden) {
            AuraErrorView("Playlists indisponibles", playlistsError) { await load() }
        }
    }

    /// Salutation selon l'heure, en kicker.
    private var greeting: String {
        switch Calendar.current.component(.hour, from: .now) {
        case 5..<12: "Bonjour"
        case 12..<18: "Bon après-midi"
        case 18..<23: "Bonsoir"
        default: "Bonne nuit"
        }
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
        do {
            playlists = try await model.core.playlists(libraryId: lib.id)
            playlistsError = nil
        } catch {
            playlistsError = describe(error)
        }
    }
}

struct ShelfView: View {
    let shelf: Shelf

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text(shelf.title)
                .auraTitle()
                .padding(.horizontal)
                .accessibilityAddTraits(.isHeader)
            ScrollView(.horizontal, showsIndicators: false) {
                LazyHStack(alignment: .top, spacing: 12) {
                    ForEach(shelf.albums, id: \.uid) { album in
                        NavigationLink(value: album) {
                            AlbumCard(album: album).frame(width: Looks.shared.column(150))
                        }
                        .buttonStyle(AuraPressStyle())
                        .contextMenu { AlbumMenuItems(album: album) }
                    }
                }
                .scrollTargetLayout()
            }
            .contentMargins(.horizontal, 16, for: .scrollContent)
            .scrollTargetBehavior(.viewAligned)
            .auraShelfClip()
        }
    }
}
