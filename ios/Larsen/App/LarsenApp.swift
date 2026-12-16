// Larsen — application iOS native (SwiftUI).
//
// Toute la logique « serveur » (Plex, OpenSubsonic, paroles, écoutes) est dans le cœur Rust
// partagé (core/, crate larsen-core), appelé par les liaisons UniFFI générées en CI
// (Generated/larsen_core.swift). Ici : l'interface, le lecteur (AVQueuePlayer) et le Keychain.

import SwiftUI

@main
struct LarsenApp: App {
    @State private var model: AppModel
    @State private var player: Player

    init() {
        let model = AppModel()
        _model = State(initialValue: model)
        _player = State(initialValue: Player(model: model))
        AuraAppearance.install()
    }

    /// Thème choisi dans les réglages (« system », « light », « dark »).
    @AppStorage(AppearanceChoice.key) private var appearance = AppearanceChoice.system.rawValue

    var body: some Scene {
        WindowGroup {
            RootView()
                .environment(model)
                .environment(player)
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
