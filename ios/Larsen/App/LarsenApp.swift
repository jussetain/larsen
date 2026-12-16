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

    var body: some Scene {
        WindowGroup {
            RootView()
                .environment(model)
                .environment(player)
                .font(.aura(.body))
                .tint(player.palette.accent)
                .preferredColorScheme(.dark)
        }
    }
}
