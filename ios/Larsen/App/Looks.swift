// Apparence et démarrage : mêmes réglages que l'ordinateur (ui/prefs.js), gardés sur l'iPhone.

import SwiftUI

/// Intensité des halos du fond.
enum AmbientLevel: String, CaseIterable, Identifiable {
    case off, subtle, normal, intense
    var id: String { rawValue }

    var label: String {
        switch self {
        case .off: "Éteinte"
        case .subtle: "Subtile"
        case .normal: "Normale"
        case .intense: "Intense"
        }
    }

    var factor: Double {
        switch self {
        case .off: 0
        case .subtle: 0.5
        case .normal: 1
        case .intense: 1.5
        }
    }
}

@MainActor @Observable
final class Looks {
    static let shared = Looks()

    var ambient = AmbientLevel(rawValue: Looks.text("ambient") ?? "") ?? .normal { didSet { Looks.save(ambient.rawValue, "ambient") } }
    /// Animations réduites dans Larsen seulement (le réglage d'iOS est toujours respecté).
    var still = Looks.flag("still", false) { didSet { Looks.save(still, "still") } }
    /// Couleur d'accent fixe (RVB 0…255), ou nil : tirée de la pochette.
    var accent: [Int]? = (UserDefaults.standard.array(forKey: "larsen.accent") as? [Int]).flatMap { $0.count == 3 ? $0 : nil } {
        didSet {
            UserDefaults.standard.set(accent, forKey: "larsen.accent")
            fixed = Looks.readable(accent)
        }
    }
    /// La même, ajustée pour rester lisible en clair comme en sombre.
    private(set) var fixed: Color?
    var compact = Looks.flag("compact", false) { didSet { Looks.save(compact, "compact") } }
    var greeting = Looks.flag("greeting", true) { didSet { Looks.save(greeting, "greeting") } }
    /// Reprendre la file au lancement, et relancer la lecture.
    var resume = Looks.flag("resume", true) { didSet { Looks.save(resume, "resume") } }
    var autoplay = Looks.flag("autoplay", false) { didSet { Looks.save(autoplay, "autoplay") } }
    /// Bibliothèque ouverte au lancement ; vide : la dernière.
    var library = Looks.text("library.start") ?? "" { didSet { Looks.save(library, "library.start") } }
    /// Tri des albums à l'ouverture de la page ; vide : le dernier choisi.
    var albumSort = Looks.text("albums.sort") ?? "" { didSet { Looks.save(albumSort, "albums.sort") } }

    private init() { fixed = Looks.readable(accent) }

    /// Largeur minimale d'une carte dans une grille.
    func column(_ normal: CGFloat) -> CGFloat { compact ? (normal * 0.72).rounded() : normal }

    private nonisolated static func readable(_ rgb: [Int]?) -> Color? { rgb.map { AuraPalette(dominant: $0, $0).cover } }
    private nonisolated static func text(_ k: String) -> String? { UserDefaults.standard.string(forKey: "larsen.\(k)") }
    private nonisolated static func flag(_ k: String, _ d: Bool) -> Bool { UserDefaults.standard.object(forKey: "larsen.\(k)") as? Bool ?? d }
    private nonisolated static func save(_ v: Any, _ k: String) { UserDefaults.standard.set(v, forKey: "larsen.\(k)") }
}

/// Tri des albums, avec le nom gardé dans les réglages.
extension AlbumSort {
    static let choices: [(AlbumSort, String, String)] = [
        (.title, "title", "Titre"), (.artist, "artist", "Artiste"), (.year, "year", "Année"),
        (.recentlyAdded, "added", "Ajout récent"), (.recentlyPlayed, "played", "Écoute récente"),
        (.mostPlayed, "most", "Plus écoutés"), (.rating, "rating", "Note"), (.random, "random", "Aléatoire"),
    ]
    var stored: String { Self.choices.first { $0.0 == self }?.1 ?? "title" }
    init(stored: String) { self = Self.choices.first { $0.1 == stored }?.0 ?? .title }
}

/// Réglages › Affichage.
struct LooksSettingsView: View {
    private static let start = [240, 178, 60]

    var body: some View {
        @Bindable var looks = Looks.shared
        Form {
            Group {
                Section {
                    Picker("Ambiance lumineuse", selection: $looks.ambient) {
                        ForEach(AmbientLevel.allCases) { Text($0.label).tag($0) }
                    }
                    Toggle("Réduire les animations", isOn: $looks.still)
                } footer: {
                    Text("Les halos de couleur tirés de la pochette qui éclairent le fond.").auraNote()
                }
                Section {
                    Picker("Couleur d'accent", selection: Binding(get: { looks.accent != nil }, set: { looks.accent = $0 ? Self.start : nil })) {
                        Text("Pochette").tag(false)
                        Text("Fixe").tag(true)
                    }
                    if let rgb = looks.accent {
                        ColorPicker("Couleur", selection: Binding(
                            get: { Color(red: Double(rgb[0]) / 255, green: Double(rgb[1]) / 255, blue: Double(rgb[2]) / 255) },
                            set: { looks.accent = Self.components($0) }
                        ), supportsOpacity: false)
                    }
                } footer: {
                    Text("La teinte choisie est éclaircie ou assombrie au besoin, pour que les textes restent lisibles.").auraNote()
                }
                Section {
                    Toggle("Affichage compact", isOn: $looks.compact)
                    Toggle("Message d'accueil", isOn: $looks.greeting)
                } footer: {
                    Text("Compact : pochettes plus petites et listes plus serrées.").auraNote()
                }
            }
            .auraFormRow()
        }
        .auraScreen()
        .navigationTitle("Affichage")
        .navigationBarTitleDisplayMode(.inline)
    }

    private static func components(_ c: Color) -> [Int] {
        var (r, g, b, a): (CGFloat, CGFloat, CGFloat, CGFloat) = (0, 0, 0, 0)
        UIColor(c).getRed(&r, green: &g, blue: &b, alpha: &a)
        return [r, g, b].map { Int((min(1, max(0, $0)) * 255).rounded()) }
    }
}
