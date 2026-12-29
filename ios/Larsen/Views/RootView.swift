// Racine : accueil de première connexion, ou onglets (Accueil, Films, Séries, Musique,
// Recherche ; les Réglages s'ouvrent depuis l'Accueil) avec le mini-lecteur au-dessus de la
// barre d'onglets et le lecteur plein écran.

import SwiftUI

struct RootView: View {
    @Environment(AppModel.self) private var model
    @Environment(Player.self) private var player
    @Environment(Downloads.self) private var downloads
    @Environment(\.scenePhase) private var scenePhase

    var body: some View {
        Group {
            if model.hasSources {
                MainTabs()
            } else {
                OnboardingView()
            }
        }
        .overlay(alignment: .top) {
            if let text = model.toastText {
                ToastView(text: text)
                    .padding(.top, 8)
                    .transition(.move(edge: .top).combined(with: .opacity))
            }
        }
        .animation(.spring(duration: 0.35), value: model.toastText)
        .modifier(LinkHandler())
        .task { await player.restoreQueue() }
        .onChange(of: [NetworkKind.shared.online, NetworkKind.shared.cellular]) { old, new in
            model.offline.networkChanged()
            // Réseau revenu : positions et écoutes gardées partent.
            if new[0], !old[0] { Task { await model.core.listensFlush() } }
        }
        .onChange(of: Energy.shared.strain) { _, s in
            model.offline.networkChanged()
            if s == nil { model.autoSyncIndex() }
        }
        .onChange(of: scenePhase) { _, phase in
            switch phase {
            case .background:
                player.persist()
                model.didEnterBackground()
                downloads.setBackground(true)
            case .active:
                Task { await model.core.listensFlush() }
                model.didBecomeActive()
                downloads.setBackground(false)
            default:
                break
            }
        }
    }
}

enum AppTab: Hashable {
    case home, movies, shows, library, search
}

struct MainTabs: View {
    @Environment(Navigator.self) private var navigator
    @Environment(AppModel.self) private var model
    @Namespace private var namespace

    var body: some View {
        @Bindable var navigator = navigator
        TabView(selection: $navigator.tab) {
            Tab("Accueil", systemImage: "house.fill", value: AppTab.home) {
                NavigationStack(path: navigator.path(.home)) { HomeView().larsenDestinations() }
            }
            Tab("Films", systemImage: "film.fill", value: AppTab.movies) {
                NavigationStack(path: navigator.path(.movies)) { VideoGridView(kind: .movie).larsenDestinations() }
            }
            Tab("Séries", systemImage: "tv.fill", value: AppTab.shows) {
                NavigationStack(path: navigator.path(.shows)) { VideoGridView(kind: .show).larsenDestinations() }
            }
            Tab("Musique", systemImage: "music.note", value: AppTab.library) {
                NavigationStack(path: navigator.path(.library)) { LibraryView().larsenDestinations() }
            }
            Tab("Chercher", systemImage: "magnifyingglass", value: AppTab.search, role: .search) {
                NavigationStack(path: navigator.path(.search)) { SearchView().larsenDestinations() }
            }
        }
        .task { await openOffline() }
        .modifier(MiniPlayerHost(namespace: namespace) { navigator.showPlayer = true })
        // Lecteur ouvert : c'est lui qui présente ces feuilles (sinon elles le refermeraient).
        .modifier(GlobalSheets(active: !navigator.showPlayer))
        .sheet(isPresented: $navigator.showPlayer) {
            NowPlayingView()
                // iPad : grande feuille (sinon simple fenêtre de formulaire au milieu de l'écran).
                .presentationSizing(.page)
                .presentationDragIndicator(.visible)
                .navigationTransition(.zoom(sourceID: "mini-player", in: namespace))
        }
    }

    /// Lancée sans réseau, l'app s'ouvre sur ce qui est lisible : la liste « Hors ligne ».
    private func openOffline() async {
        let net = NetworkKind.shared
        for _ in 0..<20 where !net.known { try? await Task.sleep(for: .milliseconds(100)) }
        guard net.known, !net.online, model.offline.entries.contains(where: { !$0.file.isEmpty }), navigator.untouched else { return }
        navigator.open(LibraryRoute.offline, in: .home)
    }
}

/// Mini-lecteur : accessoire de la barre d'onglets (iOS 26, Liquid Glass), sinon posé au-dessus.
struct MiniPlayerHost: ViewModifier {
    let namespace: Namespace.ID
    let open: () -> Void

    func body(content: Content) -> some View {
        if #available(iOS 26.0, *) {
            content
                .tabBarMinimizeBehavior(.onScrollDown)
                .tabViewBottomAccessory {
                    MiniPlayerAccessory(open: open)
                        .matchedTransitionSource(id: "mini-player", in: namespace)
                }
        } else {
            content.overlay(alignment: .bottom) {
                MiniPlayer(open: open)
                    .frame(height: 56)
                    .background(.regularMaterial, in: RoundedRectangle(cornerRadius: AuraRadius.card, style: .continuous))
                    .matchedTransitionSource(id: "mini-player", in: namespace)
                    .padding(.horizontal, 8)
                    .padding(.bottom, 56)
            }
        }
    }
}

/// Mini-lecteur dans l'accessoire de la barre d'onglets (iOS 26) : version compacte quand la
/// barre se replie au défilement (le bouton « suivant » s'efface).
@available(iOS 26.0, *)
struct MiniPlayerAccessory: View {
    @Environment(\.tabViewBottomAccessoryPlacement) private var placement
    let open: () -> Void

    var body: some View {
        MiniPlayer(open: open, compact: placement == .inline)
    }
}

/// Mini-lecteur : pochette, titre et artiste, lecture / pause entourée de l'anneau d'avancement,
/// titre suivant. Pas de teinte par-dessus : le verre du système reste net.
struct MiniPlayer: View {
    @Environment(Player.self) private var player
    @Environment(AppModel.self) private var model
    let open: () -> Void
    var compact = false
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        if TrackSelection.shared.active { SelectionBar() } else { bar }
    }

    private var bar: some View {
        HStack(spacing: 12) {
            ArtworkView(key: player.current?.artwork, size: 120, cornerRadius: AuraRadius.mini, placeholder: "waveform")
                .frame(width: compact ? 30 : 40, height: compact ? 30 : 40)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 4) {
                Text(player.current?.title ?? "Rien en lecture")
                    .font(.aura(.subheadline, .bold))
                    .foregroundStyle(Color.auraText)
                    .lineLimit(1)
                // Hauteur imposée par iOS : une seule ligne en très grande taille de texte.
                if !compact && !typeSize.isAccessibilitySize {
                    Text(player.current?.artist ?? "Toute la bibliothèque en aléatoire")
                        .font(.aura(.caption, .semibold))
                        .foregroundStyle(player.current == nil ? Color.auraFaint : Color.auraMuted)
                        .lineLimit(1)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .accessibilityElement(children: .combine)
            .accessibilityAddTraits(player.current == nil ? [] : .isButton)
            .accessibilityHint(player.current == nil ? "" : "Ouvre le lecteur")
            if player.current == nil {
                if let lib = model.selectedLibrary {
                    Button {
                        Task { await player.shuffleLibrary(lib) }
                    } label: {
                        Image(systemName: "shuffle")
                            .font(.body.weight(.semibold))
                            .frame(width: 44, height: 44)
                            .contentShape(Rectangle())
                    }
                    .accessibilityLabel("Lecture aléatoire de la bibliothèque")
                }
            } else {
                Button {
                    player.togglePlayPause()
                } label: {
                    Image(systemName: player.isPlaying ? "pause.fill" : "play.fill")
                        .font(.system(size: 15, weight: .bold))
                        .contentTransition(.symbolEffect(.replace))
                        .frame(width: 34, height: 34)
                        .overlay { ProgressRing(color: player.palette.accent) }
                        .frame(width: 44, height: 44)
                        .contentShape(Rectangle())
                }
                .accessibilityLabel(player.isPlaying ? "Pause" : "Lecture")
                if !compact {
                    Button {
                        player.next()
                    } label: {
                        Image(systemName: "forward.fill")
                            .font(.body.weight(.semibold))
                            .frame(width: 44, height: 44)
                            .contentShape(Rectangle())
                    }
                    .accessibilityLabel("Titre suivant")
                }
            }
        }
        .dynamicTypeSize(...DynamicTypeSize.accessibility1)
        .buttonStyle(AuraPressStyle())
        .foregroundStyle(Color.auraText)
        .padding(.leading, compact ? 8 : 10)
        .padding(.trailing, 4)
        .frame(maxHeight: .infinity)
        .contentShape(Rectangle())
        .onTapGesture {
            if player.current != nil { open() }
        }
        .accessibilityElement(children: .contain)
        .accessibilityAction(named: "Ouvrir le lecteur") { open() }
    }
}

/// Anneau d'avancement autour du bouton lecture du mini-lecteur.
private struct ProgressRing: View {
    @Environment(Player.self) private var player
    var color: Color

    var body: some View {
        let k = player.duration > 0 ? min(1, max(0, player.shown / player.duration)) : 0
        ZStack {
            Circle().stroke(Color.auraTrack, lineWidth: 2.5)
            Circle()
                .trim(from: 0, to: k)
                .stroke(color, style: StrokeStyle(lineWidth: 2.5, lineCap: .round))
                .rotationEffect(.degrees(-90))
        }
        .accessibilityHidden(true)
    }
}

/// Feuilles ouvertes depuis n'importe quel menu : ajout à une playlist, infos techniques.
struct GlobalSheets: ViewModifier {
    @Environment(Jam.self) private var jam
    @Environment(AppModel.self) private var model
    var active = true

    func body(content: Content) -> some View {
        content
            .modifier(JamQuestion(active: active && !jam.panel))
            .sheet(item: Binding(get: { active ? model.playlistRequest : nil }, set: { model.playlistRequest = $0 })) { r in
                PlaylistPickerSheet(request: r)
            }
            .sheet(item: Binding(get: { active ? model.detailsTrack.map(DetailsRequest.init) : nil },
                                 set: { model.detailsTrack = $0?.track })) { r in
                TrackDetailsSheet(track: r.track)
            }
    }
}

private struct DetailsRequest: Identifiable {
    let track: Track
    var id: String { track.uid }
}
