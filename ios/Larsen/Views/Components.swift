// Éléments d'interface partagés : formats, cartes, lignes de titres, étoiles, menus
// contextuels et actions de balayage. Couleurs, police et signes « Aura » : App/Aura.swift.

import SwiftUI

extension Track {
    var isPlex: Bool { isPlexSource(sourceId) }
}

extension Album {
    var isPlex: Bool { isPlexSource(sourceId) }
}

func formatTime(_ s: Double) -> String {
    guard s.isFinite, s >= 0 else { return "0:00" }
    let t = Int(s.rounded(.down))
    let h = t / 3600, m = (t % 3600) / 60, sec = t % 60
    return h > 0 ? String(format: "%d:%02d:%02d", h, m, sec) : String(format: "%d:%02d", m, sec)
}

func formatDuration(ms: UInt64) -> String { formatTime(Double(ms) / 1000) }

/// « 1 h 12 min » / « 42 min ».
func formatLong(ms: UInt64) -> String {
    let minutes = Int(ms / 60_000)
    return minutes >= 60 ? "\(minutes / 60) h \(minutes % 60) min" : "\(max(1, minutes)) min"
}

/// « 3,5 étoiles », « 0,5 étoile ».
func starsLabel(_ halves: Int) -> String {
    let v = Double(halves) / 2
    let txt = halves % 2 == 0 ? "\(halves / 2)" : String(format: "%.1f", v).replacingOccurrences(of: ".", with: ",")
    return "\(txt) étoile\(halves >= 4 ? "s" : "")"
}

extension View {
    /// Destinations de navigation communes à tous les onglets. Tout passe par des valeurs :
    /// mélanger `NavigationLink { vue }` et `NavigationLink(value:)` fait empiler la page
    /// ouverte sous la liste (la playlist s'ouvrait puis disparaissait).
    func larsenDestinations() -> some View {
        navigationDestination(for: Album.self) { AlbumView(album: $0) }
            .navigationDestination(for: LibraryRoute.self) { $0.view }
            .navigationDestination(for: Artist.self) { ArtistView(artist: $0) }
            .navigationDestination(for: Playlist.self) { PlaylistView(playlist: $0) }
            .navigationDestination(for: VideoEntry.self) { VideoDetailView(entry: $0) }
    }

    /// Balayages et menu contextuel d'un titre.
    /// `remove` : liste d'où une sélection peut être retirée (playlist modifiable).
    func trackActions(_ track: Track, remove: (([Track]) async -> Void)? = nil) -> some View {
        modifier(TrackActions(track: track, remove: remove))
    }
}

// MARK: - Cartes et lignes

struct AlbumCard: View {
    let album: Album

    var body: some View {
        CoverCard(artwork: album.artwork, title: album.title, subtitle: album.artist, placeholder: "square.stack")
    }
}

/// Carte de pochette (album, playlist) : pochette ombrée, titre en gras, sous-titre atténué.
struct CoverCard: View {
    @Environment(Player.self) private var player
    let artwork: String?
    let title: String
    let subtitle: String
    var placeholder = "square.stack"
    /// Provenance (serveurs), sous le sous-titre.
    var badge: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            ArtworkView(key: artwork, size: 400, cornerRadius: AuraRadius.art, placeholder: placeholder)
                .padding(.bottom, 8)
            Text(title)
                .font(.aura(.subheadline, .bold))
                .foregroundStyle(Color.auraText)
                .lineLimit(1)
            Text(subtitle)
                .font(.aura(.footnote, .semibold))
                .foregroundStyle(Color.auraMuted)
                .lineLimit(1)
                .padding(.top, 4)
            if let badge {
                Label(badge, systemImage: "person.2.fill")
                    .labelStyle(.titleAndIcon)
                    .font(.aura(.caption, .semibold))
                    .foregroundStyle(Color.auraFaint)
                    .lineLimit(1)
                    .padding(.top, 4)
            }
        }
        .accessibilityElement(children: .combine)
    }
}

struct AlbumRow: View {
    let album: Album

    var body: some View {
        HStack(spacing: 12) {
            ArtworkView(key: album.artwork, size: 120, cornerRadius: AuraRadius.mini, placeholder: "square.stack")
                .frame(width: 52, height: 52)
            VStack(alignment: .leading, spacing: 4) {
                Text(album.title).font(.aura(.body, .bold)).lineLimit(1)
                Text(album.year > 0 ? "\(album.artist) · \(String(album.year))" : album.artist)
                    .font(.aura(.subheadline, .semibold))
                    .foregroundStyle(Color.auraMuted)
                    .lineLimit(1)
            }
        }
        .accessibilityElement(children: .combine)
    }
}

struct ArtistRow: View {
    let artist: Artist

    var body: some View {
        HStack(spacing: 12) {
            ArtworkView(key: artist.artwork, size: 120, cornerRadius: 26, placeholder: "music.mic")
                .frame(width: 52, height: 52)
            Text(artist.name).font(.aura(.body, .bold)).lineLimit(1)
        }
        .accessibilityElement(children: .combine)
    }
}

struct PlaylistRow: View {
    let playlist: Playlist

    var body: some View {
        HStack(spacing: 12) {
            ArtworkView(key: playlist.artwork, size: 120, cornerRadius: AuraRadius.mini, placeholder: "music.note.list")
                .frame(width: 52, height: 52)
            VStack(alignment: .leading, spacing: 4) {
                Text(playlist.title).font(.aura(.body, .bold)).lineLimit(1)
                Text(playlist.summary.isEmpty ? "\(playlist.trackCount) titres" : playlist.summary)
                    .font(.aura(.subheadline, .semibold))
                    .foregroundStyle(Color.auraMuted)
                    .lineLimit(1)
            }
        }
        .accessibilityElement(children: .combine)
    }
}

struct TrackRow: View {
    @Environment(Player.self) private var player
    @Environment(AppModel.self) private var model
    let track: Track
    var showArtwork = true
    var number: Int?
    /// Artiste à ne pas répéter (celui de l'album affiché) : sous-titre masqué s'il est identique.
    var hideArtist: String?

    private var isCurrent: Bool { player.current?.uid == track.uid }

    var body: some View {
        let state = model.state(track)
        let accent = player.palette.accent
        let missing = player.jam?.missing(track) ?? []
        HStack(spacing: 12) {
            if showArtwork {
                ArtworkView(key: track.artwork, size: 120)
                    .frame(width: Looks.shared.compact ? 34 : 46, height: Looks.shared.compact ? 34 : 46)
            } else {
                ZStack {
                    if isCurrent {
                        EqualizerBars(color: accent, active: player.isPlaying)
                    } else {
                        Text(number.map { String($0) } ?? "")
                            .font(.aura(.subheadline, .bold).monospacedDigit())
                            .foregroundStyle(Color.auraFaint)
                    }
                }
                .frame(minWidth: 24, alignment: .trailing)
            }
            VStack(alignment: .leading, spacing: 4) {
                Text(track.title)
                    .font(.aura(.body, .bold))
                    .foregroundStyle(isCurrent ? accent : Color.auraText)
                    .lineLimit(1)
                if track.artist != hideArtist {
                    Text(track.artist)
                        .font(.aura(.subheadline, .semibold))
                        .foregroundStyle(Color.auraMuted)
                        .lineLimit(1)
                }
            }
            Spacer(minLength: 6)
            if isCurrent && showArtwork {
                EqualizerBars(color: accent, active: player.isPlaying)
            }
            if state.liked {
                Image(systemName: "heart.fill")
                    .font(.caption)
                    .foregroundStyle(accent)
                    .accessibilityLabel("Aimé")
            } else if state.rating > 0 {
                StarsBadge(halves: Int(state.rating))
            }
            Text(formatDuration(ms: track.durationMs))
                .font(.aura(.footnote, .semibold).monospacedDigit())
                .foregroundStyle(Color.auraFaint)
        }
        .padding(.vertical, Looks.shared.compact ? 0 : 2)
        .contentShape(Rectangle())
        .accessibilityElement(children: .combine)
        .accessibilityValue(isCurrent ? "En lecture" : missing.isEmpty ? "" : "Indisponible pour \(missing.joined(separator: ", "))")
        // Écoute à plusieurs : titre qu'un participant n'a pas.
        .opacity(missing.isEmpty ? 1 : 0.4)
    }
}

/// Petite note dans les listes : « ★ 3,5 ».
struct StarsBadge: View {
    let halves: Int

    var body: some View {
        HStack(spacing: 2) {
            Image(systemName: halves % 2 == 1 && halves < 2 ? "star.leadinghalf.filled" : "star.fill")
            Text(halves % 2 == 0 ? "\(halves / 2)" : String(format: "%.1f", Double(halves) / 2).replacingOccurrences(of: ".", with: ","))
        }
        .font(.aura(.caption, .bold))
        .foregroundStyle(.tint)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("Note : \(starsLabel(halves))")
    }
}

/// Note en étoiles. Plex : demi-étoiles (moitié gauche d'une étoile = ½) ; Subsonic : étoiles
/// entières. Toucher la note actuelle l'efface.
struct RatingStars: View {
    let halves: Int
    let allowHalves: Bool
    var size: CGFloat = 22
    var color: Color = .accentColor
    let onSet: (Int) -> Void

    private func symbol(_ k: Int) -> String {
        if halves >= 2 * k { return "star.fill" }
        if halves == 2 * k - 1 { return "star.leadinghalf.filled" }
        return "star"
    }

    var body: some View {
        HStack(spacing: 2) {
            ForEach(1...5, id: \.self) { k in
                Image(systemName: symbol(k))
                    .font(.system(size: size))
                    .foregroundStyle(halves >= 2 * k - 1 ? color : Color.auraFaint)
                    .symbolEffect(.bounce, value: halves >= 2 * k - 1)
                    .frame(width: size + 8, height: max(44, size + 8))
                    .contentShape(Rectangle())
                    .onTapGesture(coordinateSpace: .local) { p in
                        let half = allowHalves && p.x < (size + 8) / 2
                        let v = half ? 2 * k - 1 : 2 * k
                        onSet(v == halves ? 0 : v)
                    }
            }
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("Note")
        .accessibilityValue(halves == 0 ? "Aucune" : starsLabel(halves))
        .accessibilityAdjustableAction { direction in
            let step = allowHalves ? 1 : 2
            switch direction {
            case .increment: onSet(min(10, halves + step))
            case .decrement: onSet(max(0, halves - step))
            @unknown default: break
            }
        }
    }
}

// MARK: - Menus et balayages

struct TrackActions: ViewModifier {
    @Environment(Player.self) private var player
    let track: Track
    var remove: (([Track]) async -> Void)?

    func body(content: Content) -> some View {
        content
            .modifier(Selectable(track: track))
            .swipeActions(edge: .leading, allowsFullSwipe: true) {
                Button {
                    player.playNext([track])
                } label: {
                    Label("Lire ensuite", systemImage: "text.line.first.and.arrowtriangle.forward")
                }
                .tint(.auraSwipe)
            }
            .swipeActions(edge: .trailing, allowsFullSwipe: true) {
                Button {
                    player.enqueue([track])
                } label: {
                    Label("À la file", systemImage: "text.append")
                }
                .tint(.auraSwipe)
            }
            .contextMenu {
                TrackMenuItems(track: track)
                Button {
                    TrackSelection.shared.start(track, remove: remove)
                } label: {
                    Label("Sélectionner", systemImage: "checkmark.circle")
                }
            }
    }
}

struct TrackMenuItems: View {
    @Environment(Navigator.self) private var navigator
    @Environment(Player.self) private var player
    @Environment(AppModel.self) private var model
    let track: Track

    var body: some View {
        let state = model.state(track)
        Button {
            player.play([track])
        } label: {
            Label("Lire", systemImage: "play")
        }
        if track.sourceId != Player.absent { openItems }
        Button {
            player.playNext([track])
        } label: {
            Label("Lire ensuite", systemImage: "text.line.first.and.arrowtriangle.forward")
        }
        Button {
            player.enqueue([track])
        } label: {
            Label("Ajouter à la file", systemImage: "text.append")
        }
        Button {
            Task { await player.startRadio { try await model.core.radioForTrack(track: track) } }
        } label: {
            Label("Radio du titre", systemImage: "dot.radiowaves.left.and.right")
        }
        if track.sourceId != Player.absent {
            Button {
                navigator.openMusic(LibraryRoute.similar(track))
            } label: {
                Label("Titres similaires", systemImage: "waveform")
            }
        }
        Button {
            model.playlistRequest = PlaylistRequest(tracks: [track])
        } label: {
            Label("Ajouter à une playlist…", systemImage: "text.badge.plus")
        }
        if track.sourceId != Player.absent { OfflineButton(target: .track(track)) }
        Button {
            model.detailsTrack = track
        } label: {
            Label("Infos techniques", systemImage: "info.circle")
        }
        Divider()
        Button {
            Task { await model.toggleLike(track) }
        } label: {
            Label(state.liked ? "Je n'aime plus" : "J'aime", systemImage: state.liked ? "heart.slash" : "heart")
        }
        RatingMenu(current: Int(state.rating), allowHalves: track.isPlex) { h in
            Task { await model.rate(track, halves: h) }
        }
    }

    @ViewBuilder private var openItems: some View {
        if track.albumId != nil {
            Button {
                navigator.openAlbum(of: track)
            } label: {
                Label("Voir l'album", systemImage: "square.stack")
            }
        }
        if track.artistId != nil {
            Button {
                navigator.openArtist(of: track)
            } label: {
                Label("Voir l'artiste", systemImage: "music.mic")
            }
        }
    }
}

struct AlbumMenuItems: View {
    @Environment(Player.self) private var player
    @Environment(AppModel.self) private var model
    let album: Album

    var body: some View {
        let state = model.state(album)
        Button {
            Task { await player.playAlbum(album) }
        } label: {
            Label("Lire", systemImage: "play")
        }
        Button {
            Task { await player.playAlbum(album, shuffled: true) }
        } label: {
            Label("Lecture aléatoire", systemImage: "shuffle")
        }
        Button {
            Task { await player.queueAlbum(album, next: true) }
        } label: {
            Label("Lire ensuite", systemImage: "text.line.first.and.arrowtriangle.forward")
        }
        Button {
            Task { await player.queueAlbum(album, next: false) }
        } label: {
            Label("Ajouter à la file", systemImage: "text.append")
        }
        Button {
            Task { await player.startRadio { try await model.core.radioForAlbum(album: album) } }
        } label: {
            Label("Radio de l'album", systemImage: "dot.radiowaves.left.and.right")
        }
        Button {
            Task {
                if let t = try? await model.core.albumTracks(sourceId: album.sourceId, albumId: album.id), !t.isEmpty {
                    model.playlistRequest = PlaylistRequest(tracks: t)
                }
            }
        } label: {
            Label("Ajouter à une playlist…", systemImage: "text.badge.plus")
        }
        OfflineButton(target: .album(album))
        Divider()
        Button {
            Task { await model.toggleLike(album) }
        } label: {
            Label(state.liked ? "Je n'aime plus" : "J'aime", systemImage: state.liked ? "heart.slash" : "heart")
        }
        RatingMenu(current: Int(state.rating), allowHalves: album.isPlex) { h in
            Task { await model.rate(album, halves: h) }
        }
    }
}

/// Sous-menu « Noter » : de ½ à 5 étoiles (Plex) ou de 1 à 5 (Subsonic), et « Effacer la note ».
struct RatingMenu: View {
    let current: Int
    let allowHalves: Bool
    let onSet: (Int) -> Void

    var body: some View {
        Menu {
            ForEach(Array(stride(from: allowHalves ? 1 : 2, through: 10, by: allowHalves ? 1 : 2)), id: \.self) { h in
                Button {
                    onSet(h)
                } label: {
                    if h == current {
                        Label(starsLabel(h), systemImage: "checkmark")
                    } else {
                        Text(starsLabel(h))
                    }
                }
            }
            if current > 0 {
                Divider()
                Button(role: .destructive) {
                    onSet(0)
                } label: {
                    Label("Effacer la note", systemImage: "star.slash")
                }
            }
        } label: {
            Label("Noter", systemImage: "star")
        }
    }
}

/// Choix de la bibliothèque (sections Plex, y compris partagées, et sources Subsonic).
struct LibraryPicker: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        if model.libraries.count > 1 {
            Menu {
                Picker("Bibliothèque", selection: Binding(
                    get: { model.selectedLibrary?.id ?? "" },
                    set: { model.selectLibrary(id: $0) }
                )) {
                    ForEach(model.libraries, id: \.id) { lib in
                        Text("\(lib.title) · \(lib.serverName)").tag(lib.id)
                    }
                }
            } label: {
                Image(systemName: "music.note.house")
            }
            .accessibilityLabel("Changer de bibliothèque")
        }
    }
}

/// Message éphémère en haut de l'écran.
struct ToastView: View {
    let text: String

    var body: some View {
        Text(text)
            .font(.aura(.subheadline, .bold))
            .multilineTextAlignment(.center)
            .padding(.horizontal, 16)
            .padding(.vertical, 8)
            .background(.regularMaterial, in: Capsule())
            .padding(.horizontal, 24)
            .accessibilityAddTraits(.isStaticText)
    }
}

/// Écrans de liste ouverts depuis la Bibliothèque, l'Accueil ou Explorer.
enum LibraryRoute: Hashable {
    case albums(title: String = "Albums", filter: AlbumFilter = AlbumFilter())
    case artists, playlists, liked, tracks, explore, offline
    case reco(RecoKind)
    case recoList(String)
    case similar(Track)
    case allAlbums, allArtists, allTracks

    @ViewBuilder var view: some View {
        switch self {
        case let .albums(title, filter): AlbumsGridView(title: title, baseFilter: filter)
        case .artists: ArtistsListView()
        case .playlists: PlaylistsListView()
        case .liked: LikedTracksView()
        case .tracks: TracksListView()
        case .explore: ExploreView()
        case let .reco(kind): DailyView(kind: kind)
        case let .recoList(uid): RecoListView(uid: uid)
        case let .similar(track): SimilarTracksView(track: track)
        case .offline: OfflineView()
        case .allAlbums: AllAlbumsView()
        case .allArtists: AllArtistsView()
        case .allTracks: AllTracksView()
        }
    }
}
