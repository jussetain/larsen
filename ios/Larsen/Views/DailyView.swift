// « Découvertes du jour » : playlist quotidienne d'un service compatible gregoarr (optionnel).
// Ses titres viennent de plusieurs serveurs (les siens, ceux des amis) : le cœur les a déjà
// cherchés dans les sources ; un titre introuvable est affiché grisé et sauté à la lecture.

import SwiftUI

/// Ce que l'app sait de la playlist du jour. `off` : service non branché ou option coupée, seul cas
/// où l'on n'affiche rien.
enum DailyState: Equatable {
    case off, loading, empty
    case failed(String)
    case ready(DailyPlaylist)

    static func loaded(_ p: DailyPlaylist?) -> DailyState {
        guard let p, !p.tracks.isEmpty else { return .empty }
        return .ready(p)
    }

    /// Échec du chargement : une playlist déjà affichée reste.
    func failing(_ message: String) -> DailyState {
        if case .ready = self { self } else { .failed(message) }
    }

    var playlist: DailyPlaylist? {
        if case let .ready(p) = self { p } else { nil }
    }

    /// Explication affichée à la place de la playlist.
    var note: String? {
        switch self {
        case .off, .ready: nil
        case .loading: "Chargement…"
        case .empty: "Pas encore de playlist aujourd'hui. Elle arrive chaque matin."
        case let .failed(m): m
        }
    }

    mutating func setKept(id: Int64, position: UInt32, _ kept: Bool) {
        guard case var .ready(p) = self, p.id == id, let i = p.tracks.firstIndex(where: { $0.position == position }) else { return }
        p.tracks[i].kept = kept
        self = .ready(p)
    }
}

extension DailyPlaylist {
    /// Titres jouables, dans l'ordre de la playlist.
    var playable: [Track] { tracks.compactMap(\.track) }

    /// « d'après Gotye, Portishead et Air » (artistes des morceaux de départ, sans doublon).
    var seedLine: String? {
        var seen = Set<String>()
        let artists = seeds.compactMap { s -> String? in
            let a = s.components(separatedBy: " – ").first?.trimmingCharacters(in: .whitespaces) ?? ""
            return a.isEmpty || !seen.insert(a.lowercased()).inserted ? nil : a
        }
        guard !artists.isEmpty else { return nil }
        let shown = Array(artists.prefix(3))
        let list = shown.count == 1 ? shown[0] : shown.dropLast().joined(separator: ", ") + " et " + shown.last!
        return "d'après \(list)\(artists.count > 3 ? "…" : "")"
    }
}

/// Pochette d'un titre du jour : celle du serveur si le titre est trouvé, sinon l'image du service.
struct DailyCover: View {
    let item: DailyTrack
    var size = 120
    var cornerRadius: CGFloat = AuraRadius.mini

    var body: some View {
        if let key = item.track?.artwork {
            ArtworkView(key: key, size: size, cornerRadius: cornerRadius)
        } else {
            AsyncImage(url: item.cover.flatMap(URL.init(string:))) { phase in
                if let img = phase.image {
                    img.resizable().scaledToFill()
                } else {
                    Image(systemName: "music.note").font(.title2).foregroundStyle(Color.auraMuted)
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .aspectRatio(1, contentMode: .fit)
            .background(Color.auraField)
            .clipShape(RoundedRectangle(cornerRadius: cornerRadius, style: .continuous))
            .accessibilityHidden(true)
        }
    }
}

/// Carte mise en avant sur l'Accueil.
struct DailyCard: View {
    @Environment(Player.self) private var player
    let daily: DailyPlaylist

    var body: some View {
        let covers = Array(daily.tracks.filter { $0.track?.artwork != nil || $0.cover != nil }.prefix(4))
        VStack(alignment: .leading, spacing: 12) {
            NavigationLink(value: LibraryRoute.daily) {
                HStack(spacing: 16) {
                    Grid(horizontalSpacing: 4, verticalSpacing: 4) {
                        ForEach(0..<2, id: \.self) { r in
                            GridRow {
                                ForEach(0..<2, id: \.self) { c in
                                    let k = r * 2 + c
                                    if k < covers.count {
                                        DailyCover(item: covers[k], size: 160, cornerRadius: 0)
                                    } else {
                                        Rectangle().fill(Color.auraField).aspectRatio(1, contentMode: .fit)
                                    }
                                }
                            }
                        }
                    }
                    .frame(width: 116, height: 116)
                    .clipShape(RoundedRectangle(cornerRadius: AuraRadius.art, style: .continuous))
                    VStack(alignment: .leading, spacing: 4) {
                        Text("Nouveau chaque matin")
                            .auraKicker(player.palette.accent)
                        Text(daily.title)
                            .auraTitle()
                            .lineLimit(2)
                        Text("\(daily.playable.count) titres\(daily.seedLine.map { " · " + $0 } ?? "")")
                            .font(.aura(.subheadline, .semibold))
                            .foregroundStyle(Color.auraMuted)
                            .lineLimit(2)
                    }
                    Spacer(minLength: 0)
                    Image(systemName: "chevron.right")
                        .font(.footnote.bold())
                        .foregroundStyle(Color.auraFaint)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(AuraPressStyle())
            AuraButtonRow {
                Button {
                    player.play(daily.playable)
                } label: {
                    Label("Lire", systemImage: "play.fill")
                }
                .buttonStyle(AuraPrimaryButtonStyle())
                Button {
                    player.play(daily.playable, shuffled: true)
                } label: {
                    Label("Aléatoire", systemImage: "shuffle")
                }
                .buttonStyle(AuraSecondaryButtonStyle())
            }
            .disabled(daily.playable.isEmpty)
        }
        .padding(16)
        .background(Color.auraCard, in: RoundedRectangle(cornerRadius: AuraRadius.card, style: .continuous))
        .padding(.horizontal)
    }
}

/// Découvertes du jour à l'Accueil : la carte, ou la raison de son absence.
struct DailyHomeSection: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        if let daily = model.daily {
            DailyCard(daily: daily)
        } else if let note = model.dailyState.note {
            VStack(alignment: .leading, spacing: 12) {
                Text("Découvertes du jour")
                    .auraTitle()
                    .accessibilityAddTraits(.isHeader)
                Text(note)
                    .font(.aura(.subheadline, .semibold))
                    .foregroundStyle(Color.auraMuted)
                if model.dailyState != .loading {
                    Button("Réessayer") { Task { await model.loadDaily(force: true) } }
                        .buttonStyle(AuraSecondaryButtonStyle())
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(16)
            .background(Color.auraCard, in: RoundedRectangle(cornerRadius: AuraRadius.card, style: .continuous))
            .padding(.horizontal)
        }
    }
}

/// Découvertes du jour en tête de la page Playlists.
struct DailyPlaylistRow: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        HStack(spacing: 12) {
            Group {
                if let first = model.daily?.tracks.first(where: { $0.track?.artwork != nil || $0.cover != nil }) {
                    DailyCover(item: first)
                } else {
                    Image(systemName: "sparkles")
                        .foregroundStyle(Color.auraMuted)
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                        .background(Color.auraField, in: RoundedRectangle(cornerRadius: AuraRadius.mini, style: .continuous))
                }
            }
            .frame(width: 52, height: 52)
            VStack(alignment: .leading, spacing: 4) {
                Text(model.daily?.title ?? "Découvertes du jour").font(.aura(.body, .bold)).lineLimit(1)
                Text(model.dailyState.note ?? "\(model.daily?.playable.count ?? 0) titres · nouveau chaque matin")
                    .font(.aura(.subheadline, .semibold))
                    .foregroundStyle(Color.auraMuted)
                    .lineLimit(2)
            }
        }
        .accessibilityElement(children: .combine)
    }
}

struct DailyView: View {
    @Environment(AppModel.self) private var model
    @Environment(Player.self) private var player

    var body: some View {
        List {
            if let daily = model.daily {
                Section {
                    VStack(spacing: 8) {
                        Text("Nouveau chaque matin · \(daily.playable.count) titres")
                            .auraKicker(player.palette.accent)
                        Text(daily.title)
                            .auraTitle(.title)
                            .multilineTextAlignment(.center)
                        if let line = daily.seedLine {
                            Text(line)
                                .font(.aura(.subheadline, .semibold))
                                .foregroundStyle(Color.auraMuted)
                                .multilineTextAlignment(.center)
                        }
                        AuraButtonRow {
                            Button {
                                player.play(daily.playable)
                            } label: {
                                Label("Lire", systemImage: "play.fill")
                            }
                            .buttonStyle(AuraPrimaryButtonStyle())
                            Button {
                                player.play(daily.playable, shuffled: true)
                            } label: {
                                Label("Aléatoire", systemImage: "shuffle")
                            }
                            .buttonStyle(AuraSecondaryButtonStyle())
                        }
                        .disabled(daily.playable.isEmpty)
                        .padding(.top, 8)
                        Text("Gardez un titre pour l'ajouter à votre bibliothèque ; les autres disparaissent au bout de 7 jours.")
                            .font(.aura(.footnote, .semibold))
                            .foregroundStyle(Color.auraFaint)
                            .multilineTextAlignment(.center)
                            .padding(.top, 4)
                    }
                    .frame(maxWidth: .infinity)
                    .padding(.vertical, 8)
                }
                .listRowBackground(Color.clear)
                .listRowSeparator(.hidden)
                Section {
                    ForEach(daily.tracks, id: \.position) { item in
                        DailyRow(item: item) {
                            guard let t = item.track, let i = daily.playable.firstIndex(where: { $0.uid == t.uid }) else { return }
                            player.play(daily.playable, startAt: i)
                        }
                        .listRowBackground(Color.clear)
                        .listRowSeparator(.hidden)
                        .swipeActions(edge: .leading) {
                            Button {
                                Task { await model.setDailyKept(position: item.position, kept: !item.kept) }
                            } label: {
                                Label(item.kept ? "Ne plus garder" : "Garder", systemImage: item.kept ? "minus.circle" : "plus.circle")
                            }
                            .tint(.auraSwipe)
                        }
                    }
                }
            }
        }
        .listStyle(.plain)
        .auraScreen()
        .overlay {
            switch model.dailyState {
            case .ready: EmptyView()
            case .loading: AuraSkeleton(shape: .rows).page()
            case let .failed(m): AuraErrorView("Découvertes indisponibles", m) { await model.loadDaily(force: true) }
            case .off: AuraEmptyView("Découvertes coupées", systemImage: "sparkles", message: "Branchez le service musical et ouvrez l'option « Découvertes du jour » dans les Réglages.")
            case .empty:
                AuraEmptyView("Pas encore de découvertes", systemImage: "sparkles",
                                       message: "La playlist du jour arrive chaque matin.") { await model.loadDaily(force: true) }
            }
        }
        .navigationTitle("Découvertes du jour")
        .navigationBarTitleDisplayMode(.inline)
        .refreshable { await model.loadDaily(force: true) }
    }
}

struct DailyRow: View {
    @Environment(AppModel.self) private var model
    @Environment(Player.self) private var player
    let item: DailyTrack
    let play: () -> Void

    private var isCurrent: Bool { item.track.map { $0.uid == player.current?.uid } ?? false }

    var body: some View {
        let accent = player.palette.accent
        HStack(spacing: 12) {
            Button(action: play) {
                HStack(spacing: 12) {
                    DailyCover(item: item)
                        .frame(width: 46, height: 46)
                    VStack(alignment: .leading, spacing: 4) {
                        Text(item.title)
                            .font(.aura(.body, .bold))
                            .foregroundStyle(isCurrent ? accent : Color.auraText)
                            .lineLimit(1)
                        Text(item.artist)
                            .font(.aura(.subheadline, .semibold))
                            .foregroundStyle(Color.auraMuted)
                            .lineLimit(1)
                        Text(subtitle)
                            .font(.aura(.caption, .semibold))
                            .foregroundStyle(Color.auraFaint)
                            .lineLimit(1)
                    }
                    Spacer(minLength: 6)
                    if isCurrent {
                        EqualizerBars(color: accent, active: player.isPlaying)
                    }
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .disabled(item.track == nil)
            .opacity(item.track == nil ? 0.45 : 1)
            .accessibilityElement(children: .combine)
            .accessibilityValue(isCurrent ? "En lecture" : "")
            Button {
                Task { await model.setDailyKept(position: item.position, kept: !item.kept) }
            } label: {
                Image(systemName: item.kept ? "checkmark.circle.fill" : "plus.circle")
                    .font(.title3)
                    .foregroundStyle(item.kept ? accent : Color.auraFaint)
                    .frame(width: 36, height: 36)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.borderless)
            .accessibilityLabel(item.kept ? "Gardé, ne plus garder" : "Garder dans ma bibliothèque")
        }
        .padding(.vertical, 2)
    }

    /// « d'après Gotye – Hearts A Mess · ServeurAmi » (serveur d'un ami seulement), ou la raison de l'absence.
    private var subtitle: String {
        guard let t = item.track else { return "Introuvable sur vos serveurs pour l'instant" }
        var parts: [String] = []
        if !item.because.isEmpty { parts.append("d'après \(item.because)") }
        // Serveur réellement utilisé (le titre a pu être trouvé ailleurs que là où le service l'annonçait).
        if let lib = model.libraries.first(where: { $0.sourceId == t.sourceId }), !lib.owned {
            parts.append(lib.serverName)
        }
        return parts.joined(separator: " · ")
    }
}
