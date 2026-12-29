// Découvertes du jour et de la semaine : playlists d'un service compatible gregoarr (optionnel).
// Ses titres viennent de plusieurs serveurs (les siens, ceux des amis) : le cœur les a déjà
// cherchés dans les sources ; un titre introuvable est affiché grisé et sauté à la lecture.

import SwiftUI

/// Playlists recommandées par le service.
enum RecoKind: String, CaseIterable {
    case daily, weekly

    var title: String { self == .daily ? "Découvertes du jour" : "Découvertes de la semaine" }
    var rhythm: String { self == .daily ? "Nouveau chaque matin" : "Nouveau chaque lundi" }
    var empty: String { self == .daily ? "Pas encore de playlist aujourd'hui. Elle arrive chaque matin." : "Pas encore de playlist. Elle arrive chaque lundi." }

    /// À montrer en tête de la page Playlists ? Le service écrit aussi celle de la semaine dans
    /// Plex : si elle est déjà dans la liste, une seule ligne suffit.
    func listed(_ state: DailyState, among titles: [String]) -> Bool {
        !state.isBlocked && !titles.contains(state.playlist?.title ?? title)
    }
}

/// Ce que l'app sait d'une de ces playlists. À l'Accueil, chaque état a sa carte : seule une rangée
/// coupée dans « Rangées de l'accueil » ne montre rien.
enum DailyState: Equatable {
    /// Aucun gregoarr branché ; branché, mais les découvertes sont coupées.
    case unlinked, disabled
    /// Celle-ci seule est coupée, ou le serveur n'en propose pas à ce compte : rien à montrer.
    case off
    case loading, empty
    case failed(String)
    case ready(DailyPlaylist)

    static func loaded(_ p: DailyPlaylist?) -> DailyState {
        guard let p, !p.tracks.isEmpty else { return .empty }
        return .ready(p)
    }

    /// Playlists qu'un réglage empêche de charger, et pourquoi.
    static func blocked(_ s: ListensStatus) -> [RecoKind: DailyState] {
        if s.recoUnavailable { return [.daily: .off, .weekly: .off] }
        if !s.linked, s.url.trimmingCharacters(in: .whitespaces).isEmpty { return [.daily: .unlinked, .weekly: .unlinked] }
        if !s.daily, !s.weekly { return [.daily: .disabled, .weekly: .disabled] }
        return s.daily ? (s.weekly ? [:] : [.weekly: .off]) : [.daily: .off]
    }
    var isBlocked: Bool { needsSettings || self == .off }

    /// Bloquée par un réglage : une seule carte pour les deux playlists, vers ce réglage.
    var needsSettings: Bool { self == .unlinked || self == .disabled }

    /// Échec du chargement : une playlist déjà affichée reste.
    func failing(_ message: String) -> DailyState {
        if case .ready = self { self } else { .failed(message) }
    }

    var playlist: DailyPlaylist? {
        if case let .ready(p) = self { p } else { nil }
    }

    /// Explication affichée à la place de la playlist.
    func note(_ kind: RecoKind) -> String? {
        switch self {
        case .ready, .off: nil
        case .unlinked: "Aucun serveur gregoarr n'est branché : ajoutez-le dans Réglages › Sources pour recevoir vos découvertes du jour et de la semaine."
        case .disabled: "Les découvertes du jour et de la semaine sont coupées dans les Réglages."
        case .loading: "Chargement…"
        case .empty: kind.empty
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
    let kind: RecoKind
    let daily: DailyPlaylist

    var body: some View {
        let covers = Array(daily.tracks.filter { $0.track?.artwork != nil || $0.cover != nil }.prefix(4))
        VStack(alignment: .leading, spacing: 12) {
            NavigationLink(value: LibraryRoute.reco(kind)) {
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
                        Text(kind.rhythm)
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

/// Découvertes à l'Accueil : la carte, ou la raison de son absence.
struct DailyHomeSection: View {
    @Environment(AppModel.self) private var model
    @AppStorage(HomeRow.key) private var hidden = ""
    let kind: RecoKind
    /// Ouvre le réglage en cause.
    let openService: () -> Void

    private var state: DailyState { model.reco(kind) }

    /// Même explication déjà donnée par la carte du jour (service en panne) : une fois suffit.
    private var note: String? {
        let n = model.reco(kind).note(kind)
        let said = kind == .weekly && HomeRow.shown(RecoKind.daily.rawValue, hidden) && n == model.reco(.daily).note(.daily)
        return said ? nil : n
    }

    var body: some View {
        if let daily = model.reco(kind).playlist {
            DailyCard(kind: kind, daily: daily)
        } else if let note {
            VStack(alignment: .leading, spacing: 12) {
                Text(state.needsSettings ? "Découvertes" : kind.title)
                    .auraTitle()
                    .accessibilityAddTraits(.isHeader)
                Text(note)
                    .font(.aura(.subheadline, .semibold))
                    .foregroundStyle(Color.auraMuted)
                if state.needsSettings {
                    AuraButtonRow {
                        Button("Régler", action: openService)
                            .buttonStyle(AuraPrimaryButtonStyle())
                        Button("Masquer") {
                            for k in RecoKind.allCases where HomeRow.shown(k.rawValue, hidden) { hidden = HomeRow.toggled(k.rawValue, hidden) }
                            model.toast("À remettre dans Réglages › Recommandations")
                        }
                        .buttonStyle(AuraSecondaryButtonStyle())
                    }
                } else if state != .loading {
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

/// Découvertes en tête de la page Playlists.
struct DailyPlaylistRow: View {
    @Environment(AppModel.self) private var model
    let kind: RecoKind
    private var daily: DailyPlaylist? { model.reco(kind).playlist }

    var body: some View {
        HStack(spacing: 12) {
            Group {
                if let first = daily?.tracks.first(where: { $0.track?.artwork != nil || $0.cover != nil }) {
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
                Text(daily?.title ?? kind.title).font(.aura(.body, .bold)).lineLimit(1)
                Text(model.reco(kind).note(kind) ?? "\(daily?.playable.count ?? 0) titres · \(kind.rhythm.lowercased())")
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
    let kind: RecoKind

    var body: some View {
        List {
            if let daily = model.reco(kind).playlist {
                Section {
                    VStack(spacing: 8) {
                        Text("\(kind.rhythm) · \(daily.playable.count) titres")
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
                        if model.canKeepDaily {
                            Text("Gardez un titre pour l'ajouter à votre bibliothèque\(kind == .daily ? " ; les autres disparaissent au bout de 7 jours" : "").")
                                .font(.aura(.footnote, .semibold))
                                .foregroundStyle(Color.auraFaint)
                                .multilineTextAlignment(.center)
                                .padding(.top, 4)
                        }
                    }
                    .frame(maxWidth: .infinity)
                    .padding(.vertical, 8)
                }
                .listRowBackground(Color.clear)
                .listRowSeparator(.hidden)
                Section {
                    ForEach(daily.tracks, id: \.position) { item in
                        DailyRow(item: item, keep: model.canKeepDaily ? { Task { await model.setKept(kind, position: item.position, kept: !item.kept) } } : nil) {
                            guard let t = item.track, let i = daily.playable.firstIndex(where: { $0.uid == t.uid }) else { return }
                            player.play(daily.playable, startAt: i)
                        }
                        .listRowBackground(Color.clear)
                        .listRowSeparator(.hidden)
                        .swipeActions(edge: .leading) {
                            if model.canKeepDaily {
                                Button {
                                    Task { await model.setKept(kind, position: item.position, kept: !item.kept) }
                                } label: {
                                    Label(item.kept ? "Ne plus garder" : "Garder", systemImage: item.kept ? "minus.circle" : "plus.circle")
                                }
                                .tint(.auraSwipe)
                            }
                        }
                    }
                }
            }
        }
        .listStyle(.plain)
        .auraScreen()
        .overlay {
            switch model.reco(kind) {
            case .ready: EmptyView()
            case .loading: AuraSkeleton(shape: .rows).page()
            case let .failed(m): AuraErrorView("Découvertes indisponibles", m) { await model.loadDaily(force: true) }
            case .unlinked, .disabled, .off: AuraEmptyView("Découvertes coupées", systemImage: "sparkles", message: model.reco(kind).note(kind) ?? "")
            case .empty:
                AuraEmptyView("Pas encore de découvertes", systemImage: "sparkles",
                                       message: kind.empty) { await model.loadDaily(force: true) }
            }
        }
        .navigationTitle(kind.title)
        .navigationBarTitleDisplayMode(.inline)
        .refreshable { await model.loadDaily(force: true) }
    }
}

struct DailyRow: View {
    @Environment(AppModel.self) private var model
    @Environment(Player.self) private var player
    let item: DailyTrack
    /// Absent : la source ne sait pas « garder ».
    var keep: (() -> Void)?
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
                        if !subtitle.isEmpty {
                            Text(subtitle)
                                .font(.aura(.caption, .semibold))
                                .foregroundStyle(Color.auraFaint)
                                .lineLimit(1)
                        }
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
            if let keep {
            Button(action: keep) {
                Image(systemName: item.kept ? "checkmark.circle.fill" : "plus.circle")
                    .font(.title3)
                    .foregroundStyle(item.kept ? accent : Color.auraFaint)
                    .frame(width: 36, height: 36)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.borderless)
            .accessibilityLabel(item.kept ? "Gardé, ne plus garder" : "Garder dans ma bibliothèque")
            }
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
