// « Découvertes du jour » : playlist quotidienne d'un service compatible gregoarr (optionnel).
// Ses titres viennent de plusieurs serveurs (les siens, ceux des amis) : le cœur les a déjà
// cherchés dans les sources ; un titre introuvable est affiché grisé et sauté à la lecture.

import SwiftUI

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
    var cornerRadius: CGFloat = 8

    var body: some View {
        if let key = item.track?.artwork {
            ArtworkView(key: key, size: size, cornerRadius: cornerRadius)
        } else {
            AsyncImage(url: item.cover.flatMap(URL.init(string:))) { phase in
                if let img = phase.image {
                    img.resizable().scaledToFill()
                } else {
                    Image(systemName: "music.note").font(.title2).foregroundStyle(.secondary)
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .aspectRatio(1, contentMode: .fit)
            .background(Color.auraPanel)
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
        VStack(alignment: .leading, spacing: 14) {
            NavigationLink(value: LibraryRoute.daily) {
                HStack(spacing: 16) {
                    Grid(horizontalSpacing: 3, verticalSpacing: 3) {
                        ForEach(0..<2, id: \.self) { r in
                            GridRow {
                                ForEach(0..<2, id: \.self) { c in
                                    let k = r * 2 + c
                                    if k < covers.count {
                                        DailyCover(item: covers[k], size: 160, cornerRadius: 0)
                                    } else {
                                        Rectangle().fill(Color.auraPanel).aspectRatio(1, contentMode: .fit)
                                    }
                                }
                            }
                        }
                    }
                    .frame(width: 116, height: 116)
                    .clipShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
                    .auraCoverShadow(player.palette)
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
            .buttonStyle(AuraPressStyle(scale: 0.98))
            HStack(spacing: 12) {
                Button {
                    player.play(daily.playable)
                } label: {
                    Label("Lire", systemImage: "play.fill")
                }
                .buttonStyle(AuraPrimaryButtonStyle(palette: player.palette))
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
        .background(Color.auraPanel, in: RoundedRectangle(cornerRadius: 22, style: .continuous))
        .padding(.horizontal)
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
                        HStack(spacing: 12) {
                            Button {
                                player.play(daily.playable)
                            } label: {
                                Label("Lire", systemImage: "play.fill")
                            }
                            .buttonStyle(AuraPrimaryButtonStyle(palette: player.palette))
                            Button {
                                player.play(daily.playable, shuffled: true)
                            } label: {
                                Label("Aléatoire", systemImage: "shuffle")
                            }
                            .buttonStyle(AuraSecondaryButtonStyle())
                        }
                        .disabled(daily.playable.isEmpty)
                        .padding(.top, 6)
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
                            .tint(item.kept ? .gray : player.palette.accent)
                        }
                    }
                }
            }
        }
        .listStyle(.plain)
        .auraScreen()
        .overlay {
            if model.daily == nil {
                ContentUnavailableView("Pas encore de découvertes", systemImage: "sparkles",
                                       description: Text("La playlist du jour arrive chaque matin."))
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
                    VStack(alignment: .leading, spacing: 2) {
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
