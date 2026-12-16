// Pages album, artiste et playlist, au fond teinté par la pochette.

import SwiftUI

struct AlbumView: View {
    @Environment(AppModel.self) private var model
    @Environment(Player.self) private var player
    let album: Album
    @State private var tracks: [Track] = []
    @State private var loading = false
    @State private var errorText: String?
    @State private var tint: Color?
    @State private var showArtist = false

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
                ForEach(Array(tracks.enumerated()), id: \.offset) { i, t in
                    Button {
                        player.play(tracks, startAt: i)
                    } label: {
                        TrackRow(track: t, showArtwork: false, number: Int(t.trackNumber))
                    }
                    .trackActions(t)
                    .listRowBackground(Color.clear)
                }
            } footer: {
                if !tracks.isEmpty {
                    Text("\(tracks.count) titres · \(formatLong(ms: tracks.reduce(0) { $0 + $1.durationMs }))")
                }
            }
        }
        .listStyle(.plain)
        .scrollContentBackground(.hidden)
        .background(TintBackground(color: tint))
        .overlay {
            if tracks.isEmpty && loading {
                ProgressView()
            } else if tracks.isEmpty, let errorText {
                ContentUnavailableView("Album indisponible", systemImage: "wifi.exclamationmark", description: Text(errorText))
            }
        }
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
            tint = await ArtworkLoader.shared.tint(album.artwork)
        }
        .task(id: album.uid) { await load() }
    }

    private var header: some View {
        let state = model.state(album)
        return VStack(spacing: 14) {
            ArtworkView(key: album.artwork, size: 800, cornerRadius: 14, placeholder: "square.stack")
                .frame(maxWidth: 280)
                .shadow(color: .black.opacity(0.45), radius: 24, y: 12)
            VStack(spacing: 4) {
                Text(album.title)
                    .font(.title2.bold())
                    .multilineTextAlignment(.center)
                Button {
                    showArtist = true
                } label: {
                    Text(album.artist)
                        .font(.title3)
                        .foregroundStyle(Color.larsen)
                }
                .buttonStyle(.borderless)
                .disabled(artist == nil)
                if album.year > 0 {
                    Text(String(album.year))
                        .font(.subheadline)
                        .foregroundStyle(.secondary)
                }
            }
            HStack(spacing: 12) {
                Button {
                    player.play(tracks)
                } label: {
                    Label("Lire", systemImage: "play.fill").frame(maxWidth: .infinity)
                }
                .glassButton(prominent: true)
                Button {
                    player.play(tracks, shuffled: true)
                } label: {
                    Label("Aléatoire", systemImage: "shuffle").frame(maxWidth: .infinity)
                }
                .glassButton()
            }
            .controlSize(.large)
            .disabled(tracks.isEmpty)
            HStack(spacing: 16) {
                RatingStars(halves: Int(state.rating), allowHalves: album.isPlex, size: 18) { h in
                    Task { await model.rate(album, halves: h) }
                }
                Button {
                    Task { await model.toggleLike(album) }
                } label: {
                    Image(systemName: state.liked ? "heart.fill" : "heart")
                        .font(.title3)
                        .foregroundStyle(state.liked ? Color.larsenPink : Color.secondary)
                }
                .buttonStyle(.borderless)
                .accessibilityLabel(state.liked ? "Je n'aime plus l'album" : "J'aime l'album")
            }
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, 8)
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
    let playlist: Playlist
    @State private var tracks: [Track] = []
    @State private var loading = false
    @State private var errorText: String?
    @State private var tint: Color?

    var body: some View {
        List {
            Section {
                VStack(spacing: 14) {
                    ArtworkView(key: playlist.artwork, size: 800, cornerRadius: 14, placeholder: "music.note.list")
                        .frame(maxWidth: 260)
                        .shadow(color: .black.opacity(0.45), radius: 24, y: 12)
                    Text(playlist.title)
                        .font(.title2.bold())
                        .multilineTextAlignment(.center)
                    if !playlist.summary.isEmpty {
                        Text(playlist.summary)
                            .font(.subheadline)
                            .foregroundStyle(.secondary)
                            .multilineTextAlignment(.center)
                    }
                    Text("\(playlist.trackCount) titres\(playlist.durationMs > 0 ? " · " + formatLong(ms: playlist.durationMs) : "")\(playlist.smart ? " · intelligente" : "")")
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                    HStack(spacing: 12) {
                        Button {
                            player.play(tracks)
                        } label: {
                            Label("Lire", systemImage: "play.fill").frame(maxWidth: .infinity)
                        }
                        .glassButton(prominent: true)
                        Button {
                            player.play(tracks, shuffled: true)
                        } label: {
                            Label("Aléatoire", systemImage: "shuffle").frame(maxWidth: .infinity)
                        }
                        .glassButton()
                    }
                    .controlSize(.large)
                    .disabled(tracks.isEmpty)
                }
                .frame(maxWidth: .infinity)
                .padding(.vertical, 8)
            }
            .listRowBackground(Color.clear)
            .listRowSeparator(.hidden)
            Section {
                ForEach(Array(tracks.enumerated()), id: \.offset) { i, t in
                    Button {
                        player.play(tracks, startAt: i)
                    } label: {
                        TrackRow(track: t)
                    }
                    .trackActions(t)
                    .listRowBackground(Color.clear)
                }
            }
        }
        .listStyle(.plain)
        .scrollContentBackground(.hidden)
        .background(TintBackground(color: tint))
        .overlay {
            if tracks.isEmpty && loading {
                ProgressView()
            } else if tracks.isEmpty, let errorText {
                ContentUnavailableView("Playlist indisponible", systemImage: "wifi.exclamationmark", description: Text(errorText))
            }
        }
        .navigationTitle(playlist.title)
        .navigationBarTitleDisplayMode(.inline)
        .refreshable { await load() }
        .task(id: playlist.uid) {
            tint = await ArtworkLoader.shared.tint(playlist.artwork)
        }
        .task(id: playlist.uid) { await load() }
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
    @State private var loading = false
    @State private var errorText: String?
    @State private var tint: Color?
    private let columns = [GridItem(.flexible(), spacing: 16), GridItem(.flexible(), spacing: 16)]

    private var artworkKey: String? { artist.artwork ?? albums.first?.artwork }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 24) {
                VStack(spacing: 14) {
                    ArtworkView(key: artworkKey, size: 600, cornerRadius: 110, placeholder: "music.mic")
                        .frame(width: 220, height: 220)
                        .shadow(color: .black.opacity(0.45), radius: 24, y: 12)
                    Text(artist.name)
                        .font(.largeTitle.bold())
                        .multilineTextAlignment(.center)
                    HStack(spacing: 12) {
                        Button {
                            player.play(top)
                        } label: {
                            Label("Lire", systemImage: "play.fill").frame(maxWidth: .infinity)
                        }
                        .glassButton(prominent: true)
                        Button {
                            Task { await shuffleAll() }
                        } label: {
                            Label("Aléatoire", systemImage: "shuffle").frame(maxWidth: .infinity)
                        }
                        .glassButton()
                    }
                    .controlSize(.large)
                    .disabled(albums.isEmpty && top.isEmpty)
                }
                .frame(maxWidth: .infinity)
                .padding(.horizontal)

                if !top.isEmpty {
                    VStack(alignment: .leading, spacing: 8) {
                        Text("Titres populaires")
                            .font(.title2.bold())
                            .accessibilityAddTraits(.isHeader)
                        ForEach(Array(top.prefix(5).enumerated()), id: \.offset) { i, t in
                            Button {
                                player.play(top, startAt: i)
                            } label: {
                                TrackRow(track: t)
                            }
                            .buttonStyle(.plain)
                            .contextMenu { TrackMenuItems(track: t) }
                            if i < min(top.count, 5) - 1 { Divider() }
                        }
                    }
                    .padding(.horizontal)
                }

                if !albums.isEmpty {
                    VStack(alignment: .leading, spacing: 12) {
                        Text("Albums")
                            .font(.title2.bold())
                            .accessibilityAddTraits(.isHeader)
                        LazyVGrid(columns: columns, spacing: 20) {
                            ForEach(albums, id: \.uid) { album in
                                NavigationLink(value: album) {
                                    AlbumCard(album: album)
                                }
                                .buttonStyle(.plain)
                                .contextMenu { AlbumMenuItems(album: album) }
                            }
                        }
                    }
                    .padding(.horizontal)
                }
            }
            .padding(.vertical)
        }
        .background(TintBackground(color: tint))
        .overlay {
            if albums.isEmpty && top.isEmpty && loading {
                ProgressView()
            } else if albums.isEmpty, let errorText {
                ContentUnavailableView("Artiste indisponible", systemImage: "wifi.exclamationmark", description: Text(errorText))
            }
        }
        .navigationTitle(artist.name)
        .navigationBarTitleDisplayMode(.inline)
        .refreshable { await load() }
        .task(id: artist.uid) { await load() }
        .task(id: artworkKey) {
            tint = await ArtworkLoader.shared.tint(artworkKey)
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
