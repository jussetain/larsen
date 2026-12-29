// Lecteur plein écran : grande pochette (ou paroles synchronisées, ou file d'attente), titre et
// artiste, note en demi-étoiles et cœur, progression, commandes, sortie audio (AirPlay).
// Fond « Aura » : les halos de la pochette, plus intenses qu'ailleurs ; pas de disque qui tourne.

import AVKit
import SwiftUI

struct NowPlayingView: View {
    @Environment(Player.self) private var player
    @Environment(AppModel.self) private var model
    @Environment(Navigator.self) private var navigator
    @Environment(Jam.self) private var jam
    @State private var showEqualizer = false
    @State private var showJam = false
    @State private var pane: Pane = .artwork
    @State private var space = AuraSpace()
    /// Deux colonnes seulement si le lecteur est à peu près aussi large que haut ; en hauteur (déplié,
    /// portrait), une colonne avec une grande pochette remplit mieux l'écran.
    private var sideBySide: Bool { space.isWide && space.size.width > space.size.height * 0.9 }
    /// Écran bas (plié, à l'horizontale) : commandes resserrées.
    private var isShort: Bool { space.size.height > 0 && space.size.height < 420 }

    enum Pane { case artwork, lyrics, queue }

    var body: some View {
        ZStack {
            AuraBackground(palette: player.palette, intensity: 1.7)
            // Une colonne, ou deux (pochette, paroles ou file à gauche ; commandes à droite) quand
            // l'écran est large. AnyLayout : plier ou déplier garde le volet et son défilement.
            let layout = sideBySide
                ? AnyLayout(HStackLayout(spacing: 24))
                : AnyLayout(VStackLayout(spacing: 16))
            layout {
                Group {
                    switch pane {
                    case .artwork: artworkPane
                    case .lyrics: LyricsView()
                    case .queue: QueueView()
                    }
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .animation(.spring(duration: 0.4), value: pane)
                VStack(spacing: isShort ? 8 : 16) {
                    if jam.active {
                        Button {
                            showJam = true
                        } label: {
                            Label("Session \(jam.code) · \(jam.members.count)", systemImage: "person.2.wave.2")
                                .auraKicker(player.palette.accent)
                        }
                        .accessibilityLabel("Écoute à plusieurs, session \(jam.code)")
                    }
                    if let t = player.current {
                        info(t)
                    }
                    PlaybackProgress()
                    controls
                    bottomBar
                }
                .frame(maxWidth: sideBySide ? min(460, max(290, space.size.width * 0.48)) : 560)
            }
            .padding(.horizontal, 24)
            .padding(.top, isShort ? 12 : 24)
            .padding(.bottom, 8)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .onGeometryChange(for: CGSize.self) { $0.size } action: { space = AuraSpace(size: $0) }
        }
        .sheet(isPresented: $showEqualizer) {
            NavigationStack { EqualizerView().toolbar { Button("OK") { showEqualizer = false } } }
        }
        .sheet(isPresented: $showJam) { NavigationStack { JamView() } }
        .preferredColorScheme(.dark)
        .modifier(GlobalSheets())
    }

    // MARK: - Pochette

    private var artworkPane: some View {
        ArtworkView(key: player.current?.artwork, size: 1000, cornerRadius: AuraRadius.art, placeholder: "waveform")
            .auraCoverShadow()
            .scaleEffect(player.isPlaying ? 1 : 0.86)
            .animation(.spring(duration: 0.5, bounce: 0.25), value: player.isPlaying)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    // MARK: - Titre, note, « J'aime »

    private func info(_ t: Track) -> some View {
        let state = model.state(t)
        return VStack(alignment: .leading, spacing: 12) {
            HStack(alignment: .center, spacing: 12) {
                VStack(alignment: .leading, spacing: 4) {
                    Text(t.title)
                        .auraTitle(.title2)
                        .lineLimit(1)
                    Button {
                        navigator.openArtist(of: t)
                    } label: {
                        Text(t.artist)
                            .font(.aura(.body, .bold))
                            .foregroundStyle(Color.auraMuted)
                            .lineLimit(1)
                    }
                    .disabled(t.artistId == nil)
                    .accessibilityHint("Ouvre la page de l'artiste")
                }
                Spacer()
                Button {
                    Task { await player.toggleLike() }
                } label: {
                    Image(systemName: state.liked ? "heart.fill" : "heart")
                        .font(.title2)
                        .foregroundStyle(state.liked ? player.palette.accent : Color.auraText)
                        .contentTransition(.symbolEffect(.replace))
                        .frame(width: 44, height: 44)
                }
                .accessibilityLabel(state.liked ? "Je n'aime plus" : "J'aime")
                Menu {
                    TrackMenuItems(track: t)
                    Section {
                        Toggle(isOn: Binding(get: { player.stopAfterTrack }, set: { _ in player.toggleStopAfterTrack() })) {
                            Label("Arrêter après ce titre", systemImage: "stop.circle")
                        }
                        Button {
                            showEqualizer = true
                        } label: {
                            Label("Égaliseur", systemImage: "slider.vertical.3")
                        }
                        Button {
                            showJam = true
                        } label: {
                            Label("Écoute à plusieurs", systemImage: "person.2.wave.2")
                        }
                    }
                } label: {
                    Image(systemName: "ellipsis")
                        .font(.title3)
                        .frame(width: 44, height: 44)
                }
                .accessibilityLabel("Plus d'actions")
            }
            RatingStars(halves: Int(state.rating), allowHalves: t.isPlex, size: 20, color: player.palette.accent) { h in
                Task { await player.rate(h) }
            }
        }
        .foregroundStyle(Color.auraText)
        .buttonStyle(AuraPressStyle())
    }

    // MARK: - Progression

    // MARK: - Commandes

    private var controls: some View {
        HStack {
            Button {
                player.toggleShuffle()
            } label: {
                Image(systemName: "shuffle")
                    .font(.title3.weight(.semibold))
                    .foregroundStyle(player.shuffle ? player.palette.accent : Color.auraMuted)
                    .frame(width: 44, height: 44)
                    .overlay(alignment: .bottom) { ActiveDot(color: player.palette.accent, on: player.shuffle) }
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
                    .contentTransition(.symbolEffect(.replace))
            }
            .buttonStyle(AuraPlayButtonStyle(diameter: 76))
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
                    .font(.title3.weight(.semibold))
                    .foregroundStyle(player.repeatMode == .off ? Color.auraMuted : player.palette.accent)
                    .frame(width: 44, height: 44)
                    .overlay(alignment: .bottom) { ActiveDot(color: player.palette.accent, on: player.repeatMode != .off) }
            }
            .accessibilityLabel("Répétition")
            .accessibilityValue(player.repeatMode == .off ? "désactivée" : player.repeatMode == .all ? "toute la file" : "ce titre")
        }
        .foregroundStyle(Color.auraText)
        .buttonStyle(AuraPressStyle())
    }

    private var bottomBar: some View {
        HStack {
            Button {
                pane = pane == .lyrics ? .artwork : .lyrics
            } label: {
                Image(systemName: pane == .lyrics ? "quote.bubble.fill" : "quote.bubble")
                    .font(.title3)
                    .foregroundStyle(pane == .lyrics ? player.palette.accent : Color.auraText)
                    .frame(width: 44, height: 44)
                    .overlay(alignment: .bottom) { ActiveDot(color: player.palette.accent, on: pane == .lyrics) }
            }
            .accessibilityLabel(pane == .lyrics ? "Masquer les paroles" : "Paroles")
            Spacer()
            SleepTimerMenu()
            Spacer()
            AirPlayButton(active: player.palette.accent)
            Spacer()
            Button {
                pane = pane == .queue ? .artwork : .queue
            } label: {
                Image(systemName: "list.bullet")
                    .font(.title3)
                    .foregroundStyle(pane == .queue ? player.palette.accent : Color.auraText)
                    .frame(width: 44, height: 44)
                    .overlay(alignment: .bottom) { ActiveDot(color: player.palette.accent, on: pane == .queue) }
            }
            .accessibilityLabel(pane == .queue ? "Masquer la file d'attente" : "File d'attente")
        }
        .foregroundStyle(Color.auraText)
        .buttonStyle(AuraPressStyle())
        .padding(.horizontal, 12)
        .padding(.vertical, 2)
        .auraGlass(Capsule(), interactive: false)
    }
}

/// Choix de la sortie audio (AirPlay, Bluetooth, haut-parleur). Le sélecteur d'Apple
/// (AVRoutePickerView) posé tel quel dans la barre ne recevait pas toujours le toucher (gestes du
/// lecteur par-dessus) : un bouton SwiftUI déclenche son bouton interne.
struct AirPlayButton: View {
    var active: Color
    @State private var picker = AVRoutePickerView()

    var body: some View {
        Button {
            picker.subviews.compactMap { $0 as? UIButton }.first?.sendActions(for: .touchUpInside)
        } label: {
            Image(systemName: "airplayaudio")
                .font(.title3)
                .frame(width: 44, height: 44)
                .contentShape(Rectangle())
        }
        .background(RoutePickerHost(picker: picker, active: active).frame(width: 1, height: 1).opacity(0.01))
        .accessibilityLabel("Sortie audio")
        .accessibilityHint("AirPlay, Bluetooth ou haut-parleur de l'iPhone")
    }
}

/// Sélecteur d'Apple, présent dans la vue (sinon il ne peut pas présenter sa liste) mais invisible.
private struct RoutePickerHost: UIViewRepresentable {
    let picker: AVRoutePickerView
    var active: Color

    func makeUIView(context: Context) -> AVRoutePickerView {
        picker.prioritizesVideoDevices = false
        picker.activeTintColor = UIColor(active)
        return picker
    }

    func updateUIView(_ uiView: AVRoutePickerView, context: Context) {
        uiView.activeTintColor = UIColor(active)
    }
}

/// Barre de progression du lecteur.
/// - Avec l'analyse Plex : la vraie forme sonore du titre, partie écoutée en accent, tête de lecture
///   blanche nette.
/// - Sans analyse (Subsonic) : barre classique avec curseur rond, pas de fausse forme.
/// Sous le doigt : la barre grandit, une bulle affiche le temps visé, retour haptique. Zone de
/// toucher de 44 pt ; réglable par VoiceOver (± 5 %).
struct AuraSeekBar: View {
    var value: Double
    var total: Double
    var color: Color
    var shape: [Float] = []
    var onScrub: (Double) -> Void
    var onCommit: () -> Void
    @GestureState private var dragging = false

    private static let bars = 72

    var body: some View {
        GeometryReader { geo in
            let w = geo.size.width, h = geo.size.height
            let k = min(1, max(0, value))
            ZStack(alignment: .leading) {
                if shape.isEmpty { classic(width: w, k: k) } else { wave(k: k) }
                // Tête de lecture
                Capsule()
                    .fill(Color.auraText)
                    .frame(width: shape.isEmpty ? (dragging ? 20 : 14) : 3,
                           height: shape.isEmpty ? (dragging ? 20 : 14) : (dragging ? h : h * 0.8))
                    .position(x: min(w - 1.5, max(1.5, k * w)), y: h / 2)
            }
            .overlay(alignment: .topLeading) {
                if dragging {
                    Text(formatTime(k * total))
                        .font(.aura(.subheadline, .bold).monospacedDigit())
                        .foregroundStyle(Color.auraText)
                        .padding(.horizontal, 8)
                        .padding(.vertical, 4)
                        .auraGlass(Capsule(), interactive: false)
                        .fixedSize()
                        .position(x: min(w - 30, max(30, k * w)), y: -22)
                        .transition(.opacity.combined(with: .scale(scale: 0.8, anchor: .bottom)))
                }
            }
            .contentShape(Rectangle())
            .gesture(
                DragGesture(minimumDistance: 0)
                    .updating($dragging) { _, st, _ in st = true }
                    .onChanged { g in onScrub(min(1, max(0, g.location.x / w))) }
                    .onEnded { _ in onCommit() }
            )
            .animation(.spring(response: 0.3, dampingFraction: 0.7), value: dragging)
            .animation(.easeOut(duration: 0.4), value: shape)
        }
        .frame(height: 44)
        .sensoryFeedback(.impact(weight: .light), trigger: dragging)
        .accessibilityElement()
        .accessibilityAdjustableAction { dir in
            switch dir {
            case .increment: onScrub(min(1, value + 0.05))
            case .decrement: onScrub(max(0, value - 0.05))
            @unknown default: return
            }
            onCommit()
        }
    }

    /// Barre classique : piste, partie écoutée en accent.
    private func classic(width: CGFloat, k: Double) -> some View {
        let t: CGFloat = dragging ? 10 : 6
        return ZStack(alignment: .leading) {
            Capsule().fill(Color.auraTrack)
            Capsule().fill(color).frame(width: max(t, width * k))
        }
        .frame(height: t)
    }

    /// Forme sonore : barres arrondies, écoutées en accent, à venir en blanc atténué.
    private func wave(k: Double) -> some View {
        Canvas { ctx, size in
            let n = Self.bars
            let step = size.width / CGFloat(n)
            let barW = max(2, step * 0.62)
            for i in 0..<n {
                let v = CGFloat(shape[min(shape.count - 1, i * shape.count / n)])
                let bh = max(4, v * size.height)
                let rect = CGRect(x: CGFloat(i) * step + (step - barW) / 2, y: (size.height - bh) / 2, width: barW, height: bh)
                let played = (CGFloat(i) + 0.5) / CGFloat(n) <= k
                ctx.fill(Path(roundedRect: rect, cornerRadius: barW / 2),
                         with: .color(played ? color : Color.auraFaint.opacity(0.6)))
            }
        }
        .scaleEffect(y: dragging ? 1.15 : 1)
    }
}

/// Barre d'avancement et temps : seule vue du lecteur qui suit la position.
struct PlaybackProgress: View {
    @Environment(Player.self) private var player
    @State private var scrub: Double?

    var body: some View {
        let shown = scrub ?? player.shown
        let total = max(player.duration, 1)
        VStack(spacing: 2) {
            AuraSeekBar(
                value: min(shown, total) / total,
                total: player.duration,
                color: player.palette.accent,
                shape: player.waveform,
                onScrub: { scrub = $0 * total },
                onCommit: {
                    if let s = scrub { player.seek(to: s) }
                    scrub = nil
                }
            )
            .accessibilityLabel("Position dans le titre")
            .accessibilityValue("\(formatTime(shown)) sur \(formatTime(player.duration))")
            HStack {
                Text(formatTime(shown))
                    .foregroundStyle(scrub == nil ? Color.auraText.opacity(0.85) : player.palette.accent)
                Spacer()
                if player.isBuffering {
                    ProgressView().controlSize(.mini)
                }
                Spacer()
                Text("-" + formatTime(max(0, player.duration - shown)))
                    .foregroundStyle(Color.auraMuted)
            }
            .font(.aura(.footnote, .bold).monospacedDigit())
            .accessibilityHidden(true)
        }
        .modifier(FollowsPlayback(.bar))
    }
}

/// Vue qui suit la lecture de près tant qu'elle est affichée.
struct FollowsPlayback: ViewModifier {
    @Environment(Player.self) private var player
    let detail: Player.Detail
    init(_ d: Player.Detail) { detail = d }

    func body(content: Content) -> some View {
        content
            .onAppear { player.follow(detail, true) }
            .onDisappear { player.follow(detail, false) }
    }
}

// MARK: - Paroles

struct LyricsView: View {
    @Environment(Player.self) private var player
    @Environment(AppModel.self) private var model
    @State private var lyrics: Lyrics?
    @State private var loading = false
    @State private var active: Int?

    var body: some View {
        Group {
            if let lyrics {
                lyricsList(lyrics)
            } else if loading {
                ProgressView().tint(Color.auraText)
            } else {
                AuraEmptyView(
                    "Pas de paroles",
                    systemImage: "quote.bubble",
                    message: model.preferences.lrclib
                        ? "Aucune parole trouvée pour ce titre."
                        : "Aucune parole sur le serveur. Vous pouvez activer LRCLIB dans Réglages › Paroles."
                )
            }
        }
        .task(id: player.current?.uid) { await load() }
    }

    private func lyricsList(_ l: Lyrics) -> some View {
        ScrollViewReader { proxy in
            ScrollView(showsIndicators: false) {
                VStack(alignment: .leading, spacing: 16) {
                    ForEach(Array(l.lines.enumerated()), id: \.offset) { i, line in
                        Text(line.text.isEmpty ? "♪" : line.text)
                            .font(.aura(.title2, .heavy))
                            .tracking(-0.5)
                            .foregroundStyle(!l.synced || i == active ? Color.auraText : Color.auraMuted)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .id(i)
                            .contentShape(Rectangle())
                            .onTapGesture {
                                if let t = line.time { player.seek(to: t) }
                            }
                            .animation(.easeInOut(duration: 0.3), value: active)
                    }
                    Text("Paroles : \(l.provider)")
                        .auraKicker(Color.auraMuted)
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
        .background { LyricsClock(lyrics: l, active: $active) }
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

/// Suit la position de lecture et ne publie que les changements de ligne active.
private struct LyricsClock: View {
    @Environment(Player.self) private var player
    let lyrics: Lyrics
    @Binding var active: Int?

    var body: some View {
        let line = current
        Color.clear
            .modifier(FollowsPlayback(.lyrics))
            .onChange(of: line, initial: true) { _, new in if new != active { active = new } }
    }

    private var current: Int? {
        guard lyrics.synced else { return nil }
        let p = player.shown + 0.3
        return lyrics.lines.lastIndex { ($0.time ?? .infinity) <= p }
    }
}

// MARK: - File d'attente

struct QueueView: View {
    @Environment(Player.self) private var player
    @State private var editing = false
    private var upcoming: [Track] { player.upcoming }

    /// « 12 titres · 48 min » : ce qu'il reste à écouter après le titre en cours.
    private var upcomingSummary: String {
        let n = player.upcoming.count
        let ms = player.upcoming.reduce(UInt64(0)) { $0 + $1.durationMs }
        let min = Int(ms / 60_000)
        let time = min >= 60 ? "\(min / 60) h \(String(format: "%02d", min % 60))" : "\(min) min"
        return "\(n) titre\(n > 1 ? "s" : "") · \(time)"
    }

    var body: some View {
        List {
            if let cur = player.current {
                Section {
                    TrackRow(track: cur)
                        .listRowBackground(Color.clear)
                } header: {
                    Text("En lecture").auraNote()
                }
            }
            Section {
                ForEach(QueueEntry.list(upcoming)) { e in
                    Button {
                        player.jump(to: player.index + 1 + e.offset)
                    } label: {
                        TrackRow(track: e.track)
                    }
                    .listRowBackground(Color.clear)
                }
                .onMove { player.moveUpcoming(from: $0, to: $1) }
                .onDelete { player.removeUpcoming(at: $0) }
            } header: {
                HStack {
                    VStack(alignment: .leading, spacing: 4) {
                        Text("À suivre")
                        if !player.upcoming.isEmpty {
                            Text(upcomingSummary)
                                .font(.aura(.caption, .semibold))
                                .foregroundStyle(Color.auraMuted)
                                .textCase(nil)
                        }
                    }
                    Spacer()
                    Button(editing ? "OK" : "Modifier") { editing.toggle() }
                        .font(.subheadline.weight(.semibold))
                        .disabled(player.upcoming.isEmpty)
                    Menu {
                        QueueMenuItems()
                    } label: {
                        Image(systemName: "ellipsis.circle")
                            .font(.body.weight(.semibold))
                            .frame(width: 44, height: 44)
                    }
                    .accessibilityLabel("Actions sur la file")
                    .disabled(player.upcoming.isEmpty)
                }
            }
        }
        .listStyle(.plain)
        .scrollContentBackground(.hidden)
        .environment(\.editMode, .constant(editing ? .active : .inactive))
        .overlay {
            if player.upcoming.isEmpty && player.current == nil {
                AuraEmptyView("File vide", systemImage: "list.bullet")
            }
        }
    }
}

/// Minuteur de sommeil : durées, fin du titre, fin de l'album ; lune allumée quand il tourne.
struct SleepTimerMenu: View {
    @Environment(Player.self) private var player
    private static let minutes = [5, 15, 30, 45, 60, 90]

    var body: some View {
        let on = player.sleep != nil
        Menu {
            if let s = player.sleep {
                Section {
                    Button(role: .destructive) {
                        player.setSleep(nil)
                    } label: {
                        Label("Couper le minuteur", systemImage: "xmark")
                    }
                } header: {
                    Text("Arrêt : \(s.label)").auraNote()
                }
            }
            Section {
                ForEach(Self.minutes, id: \.self) { m in
                    Button("\(m) minutes") { player.setSleep(.at(Date().addingTimeInterval(Double(m) * 60))) }
                }
                Button("Fin du titre") { player.setSleep(.endOfTrack) }
                Button("Fin de l'album") { player.setSleep(.endOfAlbum) }
            }
        } label: {
            Image(systemName: on ? "moon.zzz.fill" : "moon.zzz")
                .font(.title3)
                .foregroundStyle(on ? player.palette.accent : Color.auraText)
                .frame(width: 44, height: 44)
                .overlay(alignment: .bottom) { ActiveDot(color: player.palette.accent, on: on) }
        }
        .accessibilityLabel("Minuteur de sommeil")
        .accessibilityValue(player.sleep?.label ?? "désactivé")
    }
}

/// Actions sur la file d'attente (vider ; enregistrer comme playlist).
struct QueueMenuItems: View {
    @Environment(Player.self) private var player
    @Environment(AppModel.self) private var model

    var body: some View {
        Button {
            model.playlistRequest = PlaylistRequest(tracks: (player.current.map { [$0] } ?? []) + player.upcoming)
        } label: {
            Label("Enregistrer comme playlist", systemImage: "text.badge.plus")
        }
        Button(role: .destructive) {
            player.clearUpcoming()
        } label: {
            Label("Vider la file", systemImage: "trash")
        }
    }
}

/// Ligne de file : identité stable même si un titre y figure plusieurs fois.
struct QueueEntry: Identifiable {
    let id: String
    let offset: Int
    let track: Track

    static func list(_ tracks: [Track]) -> [QueueEntry] {
        var seen: [String: Int] = [:]
        return tracks.enumerated().map { i, t in
            let n = seen[t.uid, default: 0]
            seen[t.uid] = n + 1
            return QueueEntry(id: "\(t.uid)#\(n)", offset: i, track: t)
        }
    }
}
