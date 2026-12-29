// Sélection de plusieurs titres, comme au clic multiple sur l'ordinateur : « Sélectionner » dans le
// menu d'un titre, puis on touche les autres. Les actions prennent la place du mini-lecteur.

import SwiftUI

@MainActor
@Observable
final class TrackSelection {
    static let shared = TrackSelection()
    /// Titres choisis, dans l'ordre des touches ; vide : pas de sélection en cours.
    private(set) var tracks: [Track] = []
    /// Retirer de la playlist affichée, si la sélection en vient.
    @ObservationIgnored private(set) var remove: (([Track]) async -> Void)?

    var active: Bool { !tracks.isEmpty }
    var canRemove: Bool { active && remove != nil }

    func start(_ t: Track, remove: (([Track]) async -> Void)?) {
        tracks = [t]
        self.remove = remove
    }

    func toggle(_ t: Track) {
        if let i = tracks.firstIndex(where: { $0.uid == t.uid }) { tracks.remove(at: i) } else { tracks.append(t) }
    }

    func clear() {
        tracks = []
        remove = nil
    }

    /// Rend la sélection et la termine.
    func take() -> [Track] {
        defer { clear() }
        return tracks
    }
}

/// Barre d'actions de la sélection.
struct SelectionBar: View {
    @Environment(Player.self) private var player
    @Environment(AppModel.self) private var model
    private var selection: TrackSelection { .shared }

    var body: some View {
        HStack(spacing: 0) {
            Button { selection.clear() } label: { icon("xmark") }
                .accessibilityLabel("Terminer la sélection")
            Text(selection.tracks.count == 1 ? "1 titre" : "\(selection.tracks.count) titres")
                .font(.aura(.subheadline, .bold))
                .lineLimit(1)
                .minimumScaleFactor(0.7)
                .frame(maxWidth: .infinity, alignment: .leading)
            Button { player.play(selection.take()) } label: { icon("play.fill") }
                .accessibilityLabel("Lire")
            Button { player.playNext(selection.take()) } label: { icon("text.line.first.and.arrowtriangle.forward") }
                .accessibilityLabel("Lire ensuite")
            Button { player.enqueue(selection.take()) } label: { icon("text.append") }
                .accessibilityLabel("Ajouter à la file")
            Button { model.playlistRequest = PlaylistRequest(tracks: selection.take()) } label: { icon("text.badge.plus") }
                .accessibilityLabel("Ajouter à une playlist")
            if selection.canRemove {
                Button {
                    let remove = selection.remove
                    let list = selection.take()
                    Task { await remove?(list) }
                } label: { icon("trash") }
                    .accessibilityLabel("Retirer de la playlist")
            }
        }
        .dynamicTypeSize(...DynamicTypeSize.accessibility1)
        .buttonStyle(AuraPressStyle())
        .foregroundStyle(Color.auraText)
        .padding(.horizontal, 4)
        .frame(maxHeight: .infinity)
    }

    private func icon(_ name: String) -> some View {
        Image(systemName: name)
            .font(.body.weight(.semibold))
            .frame(width: 42, height: 44)
            .contentShape(Rectangle())
    }
}

/// Pendant une sélection, toucher la ligne la coche au lieu de la lire.
struct Selectable: ViewModifier {
    let track: Track

    func body(content: Content) -> some View {
        let selection = TrackSelection.shared
        if selection.active {
            let on = selection.tracks.contains { $0.uid == track.uid }
            HStack(spacing: 12) {
                Image(systemName: on ? "checkmark.circle.fill" : "circle")
                    .font(.title3)
                    .foregroundStyle(on ? AnyShapeStyle(.tint) : AnyShapeStyle(Color.auraFaint))
                content.allowsHitTesting(false)
            }
            .contentShape(Rectangle())
            .onTapGesture { selection.toggle(track) }
            .accessibilityElement(children: .combine)
            .accessibilityAddTraits(on ? [.isButton, .isSelected] : .isButton)
        } else {
            content
        }
    }
}

/// « Titres similaires » : les plus proches d'un titre, d'après le serveur.
struct SimilarTracksView: View {
    @Environment(AppModel.self) private var model
    @Environment(Player.self) private var player
    let track: Track
    @State private var tracks: [Track] = []
    @State private var loading = true
    @State private var errorText: String?

    var body: some View {
        List {
            if !tracks.isEmpty {
                Text("Proches de « \(track.title) »").auraKicker(Color.auraFaint).auraRow()
            }
            ForEach(Array(tracks.enumerated()), id: \.offset) { i, t in
                Button { player.play(tracks, startAt: i) } label: { TrackRow(track: t) }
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
            } else if tracks.isEmpty {
                AuraEmptyView("Aucun titre similaire", systemImage: "waveform", message: "L'analyse sonique n'est peut-être pas activée sur ce serveur (Plex Pass).")
            }
        }
        .navigationTitle("Titres similaires")
        .navigationBarTitleDisplayMode(.inline)
        .task { await load() }
    }

    private func load() async {
        loading = true
        defer { loading = false }
        do {
            tracks = try await model.core.similarTracks(track: track)
            errorText = nil
        } catch {
            errorText = describe(error)
        }
    }
}
