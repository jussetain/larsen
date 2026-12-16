// Lecteur plein écran : grande pochette (ou paroles synchronisées, ou file d'attente), titre et
// artiste, note en demi-étoiles et cœur, progression, commandes, sortie audio (AirPlay).
// Fond teinté par la pochette ; pas de disque qui tourne.

import AVKit
import SwiftUI

struct NowPlayingView: View {
    @Environment(Player.self) private var player
    @Environment(AppModel.self) private var model
    @State private var pane: Pane = .artwork
    @State private var scrub: Double?

    enum Pane { case artwork, lyrics, queue }

    var body: some View {
        ZStack {
            NowPlayingBackground(image: player.artwork, color: player.tint)
            VStack(spacing: 18) {
                Group {
                    switch pane {
                    case .artwork: artworkPane
                    case .lyrics: LyricsView()
                    case .queue: QueueView()
                    }
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .animation(.spring(duration: 0.4), value: pane)
                if let t = player.current {
                    info(t)
                }
                progress
                controls
                bottomBar
            }
            .padding(.horizontal, 24)
            .padding(.top, 28)
            .padding(.bottom, 8)
        }
        .preferredColorScheme(.dark)
    }

    // MARK: - Pochette

    private var artworkPane: some View {
        ArtworkView(key: player.current?.artwork, size: 1000, cornerRadius: 14)
            .shadow(color: .black.opacity(0.5), radius: 30, y: 18)
            .scaleEffect(player.isPlaying ? 1 : 0.86)
            .animation(.spring(duration: 0.5, bounce: 0.25), value: player.isPlaying)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    // MARK: - Titre, note, « J'aime »

    private func info(_ t: Track) -> some View {
        let state = model.state(t)
        return VStack(alignment: .leading, spacing: 10) {
            HStack(alignment: .center, spacing: 12) {
                VStack(alignment: .leading, spacing: 3) {
                    Text(t.title)
                        .font(.title3.bold())
                        .lineLimit(1)
                    Text(t.artist)
                        .font(.body)
                        .foregroundStyle(.white.opacity(0.7))
                        .lineLimit(1)
                }
                Spacer()
                Button {
                    Task { await player.toggleLike() }
                } label: {
                    Image(systemName: state.liked ? "heart.fill" : "heart")
                        .font(.title2)
                        .foregroundStyle(state.liked ? Color.larsenPink : Color.white.opacity(0.85))
                        .contentTransition(.symbolEffect(.replace))
                        .frame(width: 44, height: 44)
                }
                .accessibilityLabel(state.liked ? "Je n'aime plus" : "J'aime")
                Menu {
                    TrackMenuItems(track: t)
                } label: {
                    Image(systemName: "ellipsis")
                        .font(.title3)
                        .frame(width: 44, height: 44)
                }
                .accessibilityLabel("Plus d'actions")
            }
            RatingStars(halves: Int(state.rating), allowHalves: t.isPlex, size: 20) { h in
                Task { await player.rate(h) }
            }
        }
        .foregroundStyle(.white)
        .buttonStyle(.plain)
    }

    // MARK: - Progression

    private var progress: some View {
        let shown = scrub ?? player.position
        let total = max(player.duration, 1)
        return VStack(spacing: 4) {
            Slider(
                value: Binding(get: { min(shown, total) }, set: { scrub = $0 }),
                in: 0...total,
                onEditingChanged: { editing in
                    if !editing, let s = scrub {
                        player.seek(to: s)
                        scrub = nil
                    }
                }
            )
            .tint(.white)
            .accessibilityLabel("Position dans le titre")
            .accessibilityValue("\(formatTime(shown)) sur \(formatTime(player.duration))")
            HStack {
                Text(formatTime(shown))
                Spacer()
                if player.isBuffering {
                    ProgressView().controlSize(.mini)
                }
                Spacer()
                Text("-" + formatTime(max(0, player.duration - shown)))
            }
            .font(.caption.monospacedDigit())
            .foregroundStyle(.white.opacity(0.6))
            .accessibilityHidden(true)
        }
    }

    // MARK: - Commandes

    private var controls: some View {
        HStack {
            Button {
                player.toggleShuffle()
            } label: {
                Image(systemName: "shuffle")
                    .font(.title3)
                    .foregroundStyle(player.shuffle ? Color.larsen : Color.white.opacity(0.6))
                    .frame(width: 44, height: 44)
            }
            .accessibilityLabel("Aléatoire")
            .accessibilityValue(player.shuffle ? "activé" : "désactivé")
            Spacer()
            Button {
                player.previous()
            } label: {
                Image(systemName: "backward.fill")
                    .font(.system(size: 30))
                    .frame(width: 56, height: 56)
            }
            .accessibilityLabel("Titre précédent")
            Spacer()
            Button {
                player.togglePlayPause()
            } label: {
                Image(systemName: player.isPlaying ? "pause.fill" : "play.fill")
                    .font(.system(size: 46))
                    .contentTransition(.symbolEffect(.replace))
                    .frame(width: 72, height: 72)
            }
            .accessibilityLabel(player.isPlaying ? "Pause" : "Lecture")
            Spacer()
            Button {
                player.next()
            } label: {
                Image(systemName: "forward.fill")
                    .font(.system(size: 30))
                    .frame(width: 56, height: 56)
            }
            .accessibilityLabel("Titre suivant")
            Spacer()
            Button {
                player.cycleRepeat()
            } label: {
                Image(systemName: player.repeatMode == .one ? "repeat.1" : "repeat")
                    .font(.title3)
                    .foregroundStyle(player.repeatMode == .off ? Color.white.opacity(0.6) : Color.larsen)
                    .frame(width: 44, height: 44)
            }
            .accessibilityLabel("Répétition")
            .accessibilityValue(player.repeatMode == .off ? "désactivée" : player.repeatMode == .all ? "toute la file" : "ce titre")
        }
        .foregroundStyle(.white)
        .buttonStyle(.plain)
    }

    private var bottomBar: some View {
        HStack {
            Button {
                pane = pane == .lyrics ? .artwork : .lyrics
            } label: {
                Image(systemName: pane == .lyrics ? "quote.bubble.fill" : "quote.bubble")
                    .font(.title3)
                    .frame(width: 44, height: 44)
            }
            .accessibilityLabel(pane == .lyrics ? "Masquer les paroles" : "Paroles")
            Spacer()
            AirPlayButton()
                .frame(width: 44, height: 44)
                .accessibilityLabel("Sortie audio")
            Spacer()
            Button {
                pane = pane == .queue ? .artwork : .queue
            } label: {
                Image(systemName: "list.bullet")
                    .font(.title3)
                    .foregroundStyle(pane == .queue ? Color.larsen : Color.white)
                    .frame(width: 44, height: 44)
            }
            .accessibilityLabel(pane == .queue ? "Masquer la file d'attente" : "File d'attente")
        }
        .foregroundStyle(.white.opacity(0.85))
        .buttonStyle(.plain)
    }
}

/// Fond : couleur de la pochette et pochette très floutée.
struct NowPlayingBackground: View {
    var image: UIImage?
    var color: Color?

    var body: some View {
        Color.black
            .overlay { (color ?? Color(white: 0.18)).opacity(0.85) }
            .overlay {
                if let image {
                    Image(uiImage: image)
                        .resizable()
                        .scaledToFill()
                        .blur(radius: 70)
                        .opacity(0.45)
                }
            }
            .overlay {
                LinearGradient(colors: [.clear, .black.opacity(0.55)], startPoint: .top, endPoint: .bottom)
            }
            .clipped()
            .ignoresSafeArea()
            .animation(.easeInOut(duration: 0.6), value: color)
    }
}

/// Choix de la sortie audio (AirPlay, Bluetooth, haut-parleur).
struct AirPlayButton: UIViewRepresentable {
    func makeUIView(context: Context) -> AVRoutePickerView {
        let v = AVRoutePickerView()
        v.tintColor = .white
        v.activeTintColor = UIColor(Color.larsen)
        v.prioritizesVideoDevices = false
        return v
    }

    func updateUIView(_ uiView: AVRoutePickerView, context: Context) {}
}

// MARK: - Paroles

struct LyricsView: View {
    @Environment(Player.self) private var player
    @Environment(AppModel.self) private var model
    @State private var lyrics: Lyrics?
    @State private var loading = false

    var body: some View {
        Group {
            if let lyrics {
                lyricsList(lyrics)
            } else if loading {
                ProgressView().tint(.white)
            } else {
                ContentUnavailableView(
                    "Pas de paroles",
                    systemImage: "quote.bubble",
                    description: Text(model.preferences.lrclib
                        ? "Aucune parole trouvée pour ce titre."
                        : "Aucune parole sur le serveur. Tu peux activer LRCLIB dans Réglages › Paroles.")
                )
            }
        }
        .task(id: player.current?.uid) { await load() }
    }

    private func currentLine(_ l: Lyrics) -> Int? {
        guard l.synced else { return nil }
        let p = player.position + 0.3
        return l.lines.lastIndex { ($0.time ?? .infinity) <= p }
    }

    private func lyricsList(_ l: Lyrics) -> some View {
        let active = currentLine(l)
        return ScrollViewReader { proxy in
            ScrollView(showsIndicators: false) {
                VStack(alignment: .leading, spacing: 18) {
                    ForEach(Array(l.lines.enumerated()), id: \.offset) { i, line in
                        Text(line.text.isEmpty ? "♪" : line.text)
                            .font(.title2.bold())
                            .foregroundStyle(!l.synced || i == active ? Color.white : Color.white.opacity(0.35))
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .id(i)
                            .contentShape(Rectangle())
                            .onTapGesture {
                                if let t = line.time { player.seek(to: t) }
                            }
                            .animation(.easeInOut(duration: 0.3), value: active)
                    }
                    Text("Paroles : \(l.provider)")
                        .font(.caption)
                        .foregroundStyle(.white.opacity(0.5))
                        .padding(.top, 12)
                }
                .padding(.vertical, 60)
            }
            .onChange(of: active) { _, new in
                if let new {
                    withAnimation(.easeInOut(duration: 0.45)) { proxy.scrollTo(new, anchor: .center) }
                }
            }
            .onAppear {
                if let active { proxy.scrollTo(active, anchor: .center) }
            }
        }
    }

    private func load() async {
        guard let t = player.current else {
            lyrics = nil
            return
        }
        lyrics = nil
        loading = true
        defer { loading = false }
        let found = try? await model.core.lyrics(track: t)
        guard player.current?.uid == t.uid else { return }
        lyrics = found ?? nil
    }
}

// MARK: - File d'attente

struct QueueView: View {
    @Environment(Player.self) private var player
    @State private var editing = false

    var body: some View {
        List {
            if let cur = player.current {
                Section("En lecture") {
                    TrackRow(track: cur)
                        .listRowBackground(Color.clear)
                }
            }
            Section {
                ForEach(Array(player.upcoming.enumerated()), id: \.offset) { i, t in
                    Button {
                        player.jump(to: player.index + 1 + i)
                    } label: {
                        TrackRow(track: t)
                    }
                    .listRowBackground(Color.clear)
                }
                .onMove { player.moveUpcoming(from: $0, to: $1) }
                .onDelete { player.removeUpcoming(at: $0) }
            } header: {
                HStack {
                    Text("À suivre")
                    Spacer()
                    Button(editing ? "OK" : "Modifier") { editing.toggle() }
                        .font(.subheadline.weight(.semibold))
                        .disabled(player.upcoming.isEmpty)
                }
            }
        }
        .listStyle(.plain)
        .scrollContentBackground(.hidden)
        .environment(\.editMode, .constant(editing ? .active : .inactive))
        .overlay {
            if player.upcoming.isEmpty && player.current == nil {
                ContentUnavailableView("File vide", systemImage: "list.bullet")
            }
        }
    }
}
