// Pages album, artiste et playlist : fond « Aura » et teinte radiale tirée de la pochette.

import SwiftUI

struct AlbumView: View {
    @Environment(AppModel.self) private var model
    @Environment(Player.self) private var player
    let album: Album
    @State private var tracks: [Track] = []
    @State private var loading = false
    @State private var errorText: String?
    @State private var tint: AuraPalette?
    @State private var showArtist = false
    @State private var similar: [Album] = []

    private var artist: Artist? {
        guard let id = album.artistId else { return nil }
        return Artist(uid: "\(album.sourceId)|\(id)", sourceId: album.sourceId, id: id, name: album.artist, artwork: nil, albumCount: 0, liked: false)
    }

    var body: some View {
        List {
            Section {
                header
            }
            .listRowBackground(Color.clear)
            .listRowSeparator(.hidden)
            Section {
                if tracks.isEmpty && loading {
                    AuraSkeleton(shape: .rows).auraRow()
                } else if tracks.isEmpty, let errorText {
                    AuraErrorView("Album indisponible", errorText) { await load() }.auraRow()
                }
                ForEach(Array(tracks.enumerated()), id: \.offset) { i, t in
                    Button {
                        player.play(tracks, startAt: i)
                    } label: {
                        TrackRow(track: t, showArtwork: false, number: Int(t.trackNumber), hideArtist: album.artist)
                    }
                    .trackActions(t)
                    .listRowBackground(Color.clear)
                    .listRowSeparator(.hidden)
                }
                // Une ligne, pas un pied de section : celui d'une liste simple s'épingle sur fond blanc.
                if !tracks.isEmpty {
                    Text("\(tracks.count) titres · \(formatLong(ms: tracks.reduce(0) { $0 + $1.durationMs }))")
                        .auraKicker(Color.auraFaint)
                        .padding(.top, 8)
                        .auraRow()
                }
            }
            if !similar.isEmpty {
                ShelfView(shelf: Shelf(id: "similar", title: "Albums similaires", albums: similar))
                    .listRowInsets(EdgeInsets(top: 16, leading: 0, bottom: 16, trailing: 0))
                    .auraRow()
            }
        }
        .listStyle(.plain)
        .auraScreen(tint: tint)
        .task(id: album.uid) { similar = (try? await model.core.similarAlbums(album: album)) ?? [] }
        .navigationTitle(album.title)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                Menu {
                    AlbumMenuItems(album: album)
                    if artist != nil {
                        Divider()
                        Button {
                            showArtist = true
                        } label: {
                            Label("Voir l'artiste", systemImage: "music.mic")
                        }
                    }
                } label: {
                    Image(systemName: "ellipsis")
                }
                .accessibilityLabel("Plus d'actions")
            }
        }
        .navigationDestination(isPresented: $showArtist) {
            if let artist { ArtistView(artist: artist) }
        }
        .refreshable { await load() }
        .task(id: album.uid) {
            tint = await ArtworkLoader.shared.palette(album.artwork)
        }
        .task(id: album.uid) { await load() }
    }

    private var header: some View {
        let state = model.state(album)
        let accent = (tint ?? player.palette).accent
        return AuraHeaderLayout {
            ArtworkView(key: album.artwork, size: 800, cornerRadius: AuraRadius.art, placeholder: "square.stack")
                .frame(maxWidth: 270)
                .padding(.top, 8)
        } info: {
            VStack(spacing: 16) {
            VStack(spacing: 8) {
                Text(album.year > 0 ? "Album · \(String(album.year))" : "Album")
                    .auraKicker(accent)
                Text(album.title)
                    .auraTitle(.title)
                    .multilineTextAlignment(.center)
                Button {
                    showArtist = true
                } label: {
                    Text(album.artist)
                        .font(.aura(.title3, .bold))
                        .foregroundStyle(Color.auraMuted)
                }
                .buttonStyle(.borderless)
                .disabled(artist == nil)
            }
            AuraButtonRow {
                Button {
                    player.play(tracks)
                } label: {
                    Label("Lire", systemImage: "play.fill")
                }
                .buttonStyle(AuraPrimaryButtonStyle())
                Button {
                    player.play(tracks, shuffled: true)
                } label: {
                    Label("Aléatoire", systemImage: "shuffle")
                }
                .buttonStyle(AuraSecondaryButtonStyle())
            }
            .disabled(tracks.isEmpty)
            HStack(spacing: 16) {
                RatingStars(halves: Int(state.rating), allowHalves: album.isPlex, size: 18, color: accent) { h in
                    Task { await model.rate(album, halves: h) }
                }
                Button {
                    Task { await model.toggleLike(album) }
                } label: {
                    Image(systemName: state.liked ? "heart.fill" : "heart")
                        .font(.title3)
                        .foregroundStyle(state.liked ? accent : Color.auraFaint)
                        .contentTransition(.symbolEffect(.replace))
                        .frame(width: 44, height: 44)
                }
                .buttonStyle(AuraPressStyle())
                .accessibilityLabel(state.liked ? "Je n'aime plus l'album" : "J'aime l'album")
            }
            }
        }
        .frame(maxWidth: .infinity)
        .padding(.bottom, 4)
    }

    private func load() async {
        loading = true
        defer { loading = false }
        do {
            tracks = try await model.core.albumTracks(sourceId: album.sourceId, albumId: album.id)
            errorText = nil
        } catch {
            errorText = describe(error)
        }
    }
}

struct PlaylistView: View {
    @Environment(AppModel.self) private var model
    @Environment(Player.self) private var player
    @Environment(\.dismiss) private var dismiss
    let playlist: Playlist
    @State private var title: String?
    @State private var renaming = false
    @State private var newTitle = ""
    @State private var confirmDelete = false
    @State private var editing = false
    @State private var tracks: [Track] = []
    @State private var loading = false
    @State private var errorText: String?
    @State private var tint: AuraPalette?

    var body: some View {
        List {
            Section {
                AuraHeaderLayout(spacing: 12) {
                    ArtworkView(key: playlist.artwork, size: 800, cornerRadius: AuraRadius.art, placeholder: "music.note.list")
                        .frame(maxWidth: 260)
                } info: {
                    VStack(spacing: 12) {
                    VStack(spacing: 8) {
                        Text("Playlist · \(playlist.trackCount) titres\(playlist.durationMs > 0 ? " · " + formatLong(ms: playlist.durationMs) : "")\(playlist.smart ? " · intelligente" : "")")
                            .auraKicker((tint ?? player.palette).accent)
                            .multilineTextAlignment(.center)
                        Text(title ?? playlist.title)
                            .auraTitle(.title)
                            .multilineTextAlignment(.center)
                        if !playlist.summary.isEmpty {
                            Text(playlist.summary)
                                .font(.aura(.subheadline, .semibold))
                                .foregroundStyle(Color.auraMuted)
                                .multilineTextAlignment(.center)
                        }
                    }
                    AuraButtonRow {
                        Button {
                            player.play(tracks)
                        } label: {
                            Label("Lire", systemImage: "play.fill")
                        }
                        .buttonStyle(AuraPrimaryButtonStyle())
                        Button {
                            player.play(tracks, shuffled: true)
                        } label: {
                            Label("Aléatoire", systemImage: "shuffle")
                        }
                        .buttonStyle(AuraSecondaryButtonStyle())
                    }
                    .disabled(tracks.isEmpty)
                    }
                }
                .frame(maxWidth: .infinity)
                .padding(.vertical, 8)
            }
            .listRowBackground(Color.clear)
            .listRowSeparator(.hidden)
            Section {
                if tracks.isEmpty && loading {
                    AuraSkeleton(shape: .rows).auraRow()
                } else if tracks.isEmpty, let errorText {
                    AuraErrorView("Playlist indisponible", errorText) { await load() }.auraRow()
                }
                ForEach(Array(tracks.enumerated()), id: \.element.uid) { i, t in
                    Button {
                        player.play(tracks, startAt: i)
                    } label: {
                        TrackRow(track: t)
                    }
                    .trackActions(t, remove: playlist.smart ? nil : { gone in
                        let ids = Set(gone.map(\.uid))
                        await remove(IndexSet(tracks.indices.filter { ids.contains(tracks[$0].uid) }))
                    })
                    .listRowBackground(Color.clear)
                    .listRowSeparator(.hidden)
                }
                .onDelete(perform: playlist.smart ? nil : { offsets in Task { await remove(offsets) } })
                .onMove(perform: playlist.smart ? nil : { from, to in Task { await move(from, to) } })
            }
        }
        .listStyle(.plain)
        .environment(\.editMode, .constant(editing ? .active : .inactive))
        .auraScreen(tint: tint)
        .toolbar {
            if playlist.smart {
                ToolbarItem(placement: .topBarTrailing) {
                    Menu {
                        OfflineButton(target: .playlist(playlist))
                    } label: {
                        Image(systemName: "ellipsis.circle")
                    }
                    .accessibilityLabel("Plus d'actions")
                }
            } else {
                ToolbarItem(placement: .topBarTrailing) {
                    Menu {
                        OfflineButton(target: .playlist(playlist))
                        Button {
                            editing.toggle()
                        } label: {
                            Label(editing ? "Terminer" : "Réordonner", systemImage: "arrow.up.arrow.down")
                        }
                        Button {
                            newTitle = title ?? playlist.title
                            renaming = true
                        } label: {
                            Label("Renommer", systemImage: "pencil")
                        }
                        Button(role: .destructive) {
                            confirmDelete = true
                        } label: {
                            Label("Supprimer la playlist", systemImage: "trash")
                        }
                    } label: {
                        Image(systemName: editing ? "checkmark.circle.fill" : "ellipsis.circle")
                    }
                    .accessibilityLabel("Plus d'actions")
                }
            }
        }
        .alert("Renommer la playlist", isPresented: $renaming) {
            TextField("Nom", text: $newTitle)
            Button("Renommer") { Task { await rename() } }
            Button("Annuler", role: .cancel) {}
        }
        .confirmationDialog("Supprimer « \(title ?? playlist.title) » ?", isPresented: $confirmDelete, titleVisibility: .visible) {
            Button("Supprimer", role: .destructive) { Task { await deletePlaylist() } }
        } message: {
            Text("La playlist est supprimée sur le serveur ; les titres restent dans la bibliothèque.")
        }
        .navigationTitle(playlist.title)
        .navigationBarTitleDisplayMode(.inline)
        .refreshable { await load() }
        .task(id: playlist.uid) {
            tint = await ArtworkLoader.shared.palette(playlist.artwork)
        }
        .task(id: playlist.uid) { await load() }
    }

    private func remove(_ offsets: IndexSet) async {
        let gone = offsets.map { tracks[$0] }
        tracks.remove(atOffsets: offsets)
        do {
            for t in gone { try await model.core.removeFromPlaylist(playlist: playlist, track: t) }
        } catch {
            model.toast(describe(error))
        }
        await load()
    }

    private func move(_ from: IndexSet, _ to: Int) async {
        guard let i = from.first else { return }
        let moved = tracks[i]
        tracks.move(fromOffsets: from, toOffset: to)
        let at = tracks.firstIndex { $0.uid == moved.uid } ?? 0
        do {
            try await model.core.movePlaylistItem(playlist: playlist, track: moved, after: at > 0 ? tracks[at - 1] : nil)
        } catch {
            model.toast(describe(error))
        }
        await load()
    }

    private func rename() async {
        let t = newTitle.trimmingCharacters(in: .whitespaces)
        guard !t.isEmpty else { return }
        do {
            try await model.core.renamePlaylist(playlist: playlist, title: t)
            title = t
        } catch {
            model.toast(describe(error))
        }
    }

    private func deletePlaylist() async {
        do {
            try await model.core.deletePlaylist(playlist: playlist)
            model.toast("Playlist supprimée")
            dismiss()
        } catch {
            model.toast(describe(error))
        }
    }

    private func load() async {
        loading = true
        defer { loading = false }
        do {
            tracks = try await model.core.playlistTracks(sourceId: playlist.sourceId, playlistId: playlist.id)
            errorText = nil
        } catch {
            errorText = describe(error)
        }
    }
}

struct ArtistView: View {
    @Environment(AppModel.self) private var model
    @Environment(Player.self) private var player
    let artist: Artist
    @State private var albums: [Album] = []
    @State private var top: [Track] = []
    @State private var biography = ""
    @State private var loading = false
    @State private var errorText: String?
    @State private var tint: AuraPalette?
    private var columns: [GridItem] { [GridItem(.adaptive(minimum: Looks.shared.column(150)), spacing: 16)] }

    private var artworkKey: String? { artist.artwork ?? albums.first?.artwork }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 24) {
                AuraHeaderLayout(spacing: 12) {
                    ArtworkView(key: artworkKey, size: 600, cornerRadius: 110, placeholder: "music.mic")
                        .frame(width: 210, height: 210)
                } info: {
                    VStack(spacing: 12) {
                    VStack(spacing: 8) {
                        Text(albums.isEmpty ? "Artiste" : "Artiste · \(albums.count) album\(albums.count > 1 ? "s" : "")")
                            .auraKicker((tint ?? player.palette).accent)
                        Text(artist.name)
                            .auraTitle(.largeTitle)
                            .multilineTextAlignment(.center)
                    }
                    AuraButtonRow {
                        Button {
                            player.play(top)
                        } label: {
                            Label("Lire", systemImage: "play.fill")
                        }
                        .buttonStyle(AuraPrimaryButtonStyle())
                        Button {
                            Task { await shuffleAll() }
                        } label: {
                            Label("Aléatoire", systemImage: "shuffle")
                        }
                        .buttonStyle(AuraSecondaryButtonStyle())
                    }
                    .disabled(albums.isEmpty && top.isEmpty)
                    Button {
                        Task { await player.startRadio { try await model.core.radioForArtist(artist: artist) } }
                    } label: {
                        Label("Radio de l'artiste", systemImage: "dot.radiowaves.left.and.right")
                    }
                    .buttonStyle(AuraSecondaryButtonStyle())
                    }
                }
                .frame(maxWidth: .infinity)
                .padding(.horizontal)

                if albums.isEmpty && top.isEmpty && loading {
                    AuraSkeleton(shape: .rows).padding(.horizontal)
                } else if albums.isEmpty, let errorText {
                    AuraErrorView("Artiste indisponible", errorText) { await load() }
                }
                if !top.isEmpty {
                    VStack(alignment: .leading, spacing: 8) {
                        Text("Titres populaires")
                            .auraTitle()
                            .accessibilityAddTraits(.isHeader)
                        ForEach(Array(top.prefix(5).enumerated()), id: \.offset) { i, t in
                            Button {
                                player.play(top, startAt: i)
                            } label: {
                                TrackRow(track: t)
                            }
                            .buttonStyle(AuraPressStyle())
                            .contextMenu { TrackMenuItems(track: t) }
                        }
                    }
                    .padding(.horizontal)
                }

                // Albums classés comme sur le bureau : albums, EP et singles, compilations, live, apparitions.
                ForEach(AlbumKindGroup.groups(albums), id: \.title) { group in
                    VStack(alignment: .leading, spacing: 12) {
                        Text(group.title)
                            .auraTitle()
                            .accessibilityAddTraits(.isHeader)
                        LazyVGrid(columns: columns, spacing: 24) {
                            ForEach(group.albums, id: \.uid) { album in
                                NavigationLink(value: album) {
                                    AlbumCard(album: album)
                                }
                                .buttonStyle(AuraPressStyle())
                                .contextMenu { AlbumMenuItems(album: album) }
                            }
                        }
                    }
                    .padding(.horizontal)
                }

                if !biography.isEmpty { BiographyView(text: biography).padding(.horizontal) }

                SimilarArtistsShelf(artist: artist)
            }
            .padding(.vertical)
        }
        .auraScreen(tint: tint)
        .navigationTitle(artist.name)
        .navigationBarTitleDisplayMode(.inline)
        .refreshable { await load() }
        .task(id: artist.uid) { await load() }
        .task(id: artist.uid) { biography = (try? await model.core.artistBiography(artist: artist)) ?? "" }
        .task(id: artworkKey) {
            tint = await ArtworkLoader.shared.palette(artworkKey)
        }
    }

    private func load() async {
        loading = true
        defer { loading = false }
        do {
            albums = try await model.core.artistAlbums(sourceId: artist.sourceId, artistId: artist.id)
            errorText = nil
        } catch {
            errorText = describe(error)
        }
        top = (try? await model.core.artistTopTracks(sourceId: artist.sourceId, artistId: artist.id, artistName: artist.name)) ?? top
    }

    /// Tous les titres de l'artiste, mélangés.
    private func shuffleAll() async {
        var all: [Track] = []
        for a in albums.prefix(30) {
            if let t = try? await model.core.albumTracks(sourceId: a.sourceId, albumId: a.id) { all += t }
        }
        if all.isEmpty { all = top }
        player.play(all, shuffled: true)
    }
}

/// Regroupe les albums d'un artiste par type (Album.kind du cœur).
struct AlbumKindGroup {
    let title: String
    let albums: [Album]

    static func groups(_ albums: [Album]) -> [AlbumKindGroup] {
        let order: [(String, Set<String>)] = [
            ("Albums", ["album", ""]),
            ("EP et singles", ["ep", "single"]),
            ("Compilations", ["compilation"]),
            ("Live", ["live"]),
            ("Apparitions", ["appearance"]),
        ]
        var used = Set<String>()
        var out: [AlbumKindGroup] = []
        for (title, kinds) in order {
            let list = albums.filter { kinds.contains($0.kind.lowercased()) && !used.contains($0.uid) }
            used.formUnion(list.map(\.uid))
            if !list.isEmpty { out.append(AlbumKindGroup(title: title, albums: list)) }
        }
        let rest = albums.filter { !used.contains($0.uid) }
        if !rest.isEmpty { out.append(AlbumKindGroup(title: "Autres", albums: rest)) }
        return out
    }
}
