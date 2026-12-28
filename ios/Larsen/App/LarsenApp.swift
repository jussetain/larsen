// Larsen — application iOS native (SwiftUI).
//
// Toute la logique « serveur » (Plex, OpenSubsonic, paroles, écoutes) est dans le cœur Rust
// partagé (core/, crate larsen-core), appelé par les liaisons UniFFI générées en CI
// (Generated/larsen_core.swift). Ici : l'interface, le lecteur (AVQueuePlayer) et le Keychain.

import SwiftUI

@main
struct LarsenApp: App {
    @UIApplicationDelegateAdaptor(LarsenAppDelegate.self) private var appDelegate
    @State private var model: AppModel
    @State private var player: Player
    @State private var downloads: Downloads
    @State private var video: VideoPlayback
    @State private var catalog: VideoCatalog
    @State private var logo = LogoModel()
    @State private var navigator = Navigator()
    @State private var jam: Jam

    init() {
        let model = AppModel()
        _model = State(initialValue: model)
        _player = State(initialValue: Player(model: model))
        _downloads = State(initialValue: Downloads(model: model))
        let player = _player.wrappedValue
        _jam = State(initialValue: Jam(model: model, player: player))
        let catalog = VideoCatalog(model: model)
        _catalog = State(initialValue: catalog)
        _video = State(initialValue: VideoPlayback(model: model, music: player, catalog: catalog))
        AuraAppearance.install()
    }

    /// Thème choisi dans les réglages (« system », « light », « dark »).
    @AppStorage(AppearanceChoice.key) private var appearance = AppearanceChoice.system.rawValue

    var body: some Scene {
        WindowGroup {
            RootView()
                .environment(model)
                .environment(player)
                .environment(downloads)
                .environment(video)
                .environment(catalog)
                .environment(logo)
                .environment(navigator)
                .environment(jam)
                .environment(model.offline)
                .task { downloads.resume() }
                .onAppear { logo.refresh() }
                .font(.aura(.body))
                .tint(player.palette.accent)
                .preferredColorScheme(AppearanceChoice(rawValue: appearance)?.scheme)
        }
    }
}

/// Thème de l'app : celui du système, clair ou sombre.
enum AppearanceChoice: String, CaseIterable, Identifiable {
    case system, light, dark
    static let key = "larsen.appearance"
    var id: String { rawValue }

    var label: String {
        switch self {
        case .system: "Système"
        case .light: "Clair"
        case .dark: "Sombre"
        }
    }

    var scheme: ColorScheme? {
        switch self {
        case .system: nil
        case .light: .light
        case .dark: .dark
        }
    }
}
