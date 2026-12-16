// Racine : accueil de première connexion, ou onglets (Accueil, Bibliothèque, Recherche,
// Réglages) avec le mini-lecteur au-dessus de la barre d'onglets et le lecteur plein écran.

import SwiftUI

struct RootView: View {
    @Environment(AppModel.self) private var model
    @Environment(Player.self) private var player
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
        .onChange(of: scenePhase) { _, phase in
            switch phase {
            case .background:
                player.persist()
            case .active:
                Task { await model.core.listensFlush() }
            default:
                break
            }
        }
    }
}

enum AppTab: Hashable {
    case home, library, search, settings
}

struct MainTabs: View {
    @State private var tab: AppTab = .home
    @State private var showPlayer = false
    @Namespace private var namespace

    var body: some View {
        TabView(selection: $tab) {
            Tab("Accueil", systemImage: "house.fill", value: AppTab.home) {
                NavigationStack { HomeView().larsenDestinations() }
            }
            Tab("Bibliothèque", systemImage: "square.stack.fill", value: AppTab.library) {
                NavigationStack { LibraryView().larsenDestinations() }
            }
            Tab("Réglages", systemImage: "gearshape.fill", value: AppTab.settings) {
                NavigationStack { SettingsView() }
            }
            Tab("Recherche", systemImage: "magnifyingglass", value: AppTab.search, role: .search) {
                NavigationStack { SearchView().larsenDestinations() }
            }
        }
        .modifier(MiniPlayerHost(namespace: namespace) { showPlayer = true })
        .sheet(isPresented: $showPlayer) {
            NowPlayingView()
                .presentationDragIndicator(.visible)
                .navigationTransition(.zoom(sourceID: "mini-player", in: namespace))
        }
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
                    MiniPlayer(open: open)
                        .matchedTransitionSource(id: "mini-player", in: namespace)
                }
        } else {
            content.overlay(alignment: .bottom) {
                MiniPlayer(open: open)
                    .frame(height: 56)
                    .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
                    .matchedTransitionSource(id: "mini-player", in: namespace)
                    .padding(.horizontal, 10)
                    .padding(.bottom, 56)
            }
        }
    }
}

struct MiniPlayer: View {
    @Environment(Player.self) private var player
    @Environment(AppModel.self) private var model
    let open: () -> Void

    var body: some View {
        let pal = player.palette
        HStack(spacing: 12) {
            ArtworkView(key: player.current?.artwork, size: 120, cornerRadius: 8, placeholder: "waveform")
                .frame(width: 38, height: 38)
                .shadow(color: pal.soft, radius: 8)
            VStack(alignment: .leading, spacing: 1) {
                Text(player.current?.title ?? "Rien en lecture")
                    .font(.aura(.subheadline, .heavy))
                    .foregroundStyle(Color.auraText)
                    .lineLimit(1)
                if let artist = player.current?.artist {
                    Text(artist)
                        .font(.aura(.caption, .semibold))
                        .foregroundStyle(Color.auraMuted)
                        .lineLimit(1)
                } else {
                    Text("Mélange toute ta bibliothèque")
                        .font(.aura(.caption, .semibold))
                        .foregroundStyle(Color.auraFaint)
                        .lineLimit(1)
                }
            }
            Spacer(minLength: 4)
            if player.current == nil {
                if let lib = model.selectedLibrary {
                    Button {
                        Task { await player.shuffleLibrary(lib) }
                    } label: {
                        Image(systemName: "shuffle")
                            .font(.title3)
                            .frame(width: 40, height: 40)
                            .contentShape(Rectangle())
                    }
                    .accessibilityLabel("Lecture aléatoire de la bibliothèque")
                }
            } else {
                Button {
                    player.togglePlayPause()
                } label: {
                    Image(systemName: player.isPlaying ? "pause.fill" : "play.fill")
                        .font(.title3)
                        .contentTransition(.symbolEffect(.replace))
                        .frame(width: 40, height: 40)
                        .contentShape(Rectangle())
                }
                .accessibilityLabel(player.isPlaying ? "Pause" : "Lecture")
                Button {
                    player.next()
                } label: {
                    Image(systemName: "forward.fill")
                        .font(.title3)
                        .frame(width: 40, height: 40)
                        .contentShape(Rectangle())
                }
                .accessibilityLabel("Titre suivant")
            }
        }
        .buttonStyle(AuraPressStyle(scale: 0.85))
        .foregroundStyle(Color.auraText)
        .padding(.horizontal, 12)
        .frame(maxHeight: .infinity)
        .background {
            // Verre teinté par la pochette, comme la barre de lecture du bureau.
            LinearGradient(colors: [pal.c1.opacity(0.32), .clear, pal.c2.opacity(0.26)], startPoint: .leading, endPoint: .trailing)
                .animation(.easeInOut(duration: 1.4), value: pal)
        }
        .overlay(alignment: .bottom) {
            if player.current != nil {
                MiniProgress(color: pal.accent)
                    .padding(.horizontal, 22)
                    .padding(.bottom, 3)
            }
        }
        .contentShape(Rectangle())
        .onTapGesture {
            if player.current != nil { open() }
        }
        .accessibilityElement(children: .contain)
        .accessibilityAction(named: "Ouvrir le lecteur") { open() }
    }
}

/// Fine progression du mini-lecteur.
private struct MiniProgress: View {
    @Environment(Player.self) private var player
    var color: Color

    var body: some View {
        GeometryReader { geo in
            let k = player.duration > 0 ? min(1, max(0, player.position / player.duration)) : 0
            Capsule()
                .fill(color)
                .frame(width: geo.size.width * k, height: 2)
                .shadow(color: color, radius: 3)
        }
        .frame(height: 2)
        .accessibilityHidden(true)
    }
}
