// Logo de Larsen : couleurs, traits et apparence au choix, et icône de l'écran d'accueil.
//
// Les images sont produites par tools/logo (source unique du dessin). Chaque combinaison existe en
// clair, en sombre et en teinté : iOS choisit seul pour l'écran d'accueil, le réglage « Apparence »
// ne concerne que le logo affiché dans l'app.

import SwiftUI

enum LogoPalette: String, CaseIterable, Identifiable {
    case mire, actuelle, salle, lagon, framboise, vumetre, cobalt
    var id: String { rawValue }

    var label: String {
        switch self {
        case .mire: "Mire"
        case .actuelle: "Braise"
        case .salle: "Salle obscure"
        case .lagon: "Lagon"
        case .framboise: "Framboise"
        case .vumetre: "Vumètre"
        case .cobalt: "Cobalt"
        }
    }
}

enum LogoStroke: String, CaseIterable, Identifiable {
    case plein, fils, trois
    var id: String { rawValue }

    var label: String {
        switch self {
        case .plein: "Plein"
        case .fils: "Fils"
        case .trois: "Trois bandes"
        }
    }
}

enum LogoAppearance: String, CaseIterable, Identifiable {
    case system, light, dark, tinted
    static let key = "larsen.logo.appearance"
    var id: String { rawValue }

    var label: String {
        switch self {
        case .system: "Système"
        case .light: "Clair"
        case .dark: "Sombre"
        case .tinted: "Teinté"
        }
    }

    /// Suffixe de l'image à afficher ; « Système » suit le thème de l'écran.
    func variant(_ scheme: ColorScheme) -> String {
        switch self {
        case .system: scheme == .dark ? "sombre" : "clair"
        case .light: "clair"
        case .dark: "sombre"
        case .tinted: "teinte"
        }
    }
}

struct LogoChoice: Equatable {
    var palette: LogoPalette = .mire
    var stroke: LogoStroke = .plein

    static let standard = LogoChoice()

    /// Nom du jeu d'icônes. Le logo d'origine a aussi le sien : sur iOS 26.1, des appareils gardent
    /// l'ancienne icône après `setAlternateIconName(nil)`, sans signaler d'erreur. Y revenir par un
    /// nom explicite évite ce cas.
    var iconName: String { "Logo-\(palette.rawValue)-\(stroke.rawValue)" }

    var label: String { "\(palette.label), \(stroke.label)" }

    /// Logo affiché dans l'app : le ruban sans fond.
    func symbolName(_ variant: String) -> String { "symbole-" + imageName(variant).dropFirst("logo-".count) }

    /// Aperçu de l'icône, avec son fond. En teinté (niveaux de gris), toutes les couleurs se valent.
    func imageName(_ variant: String) -> String {
        variant == "teinte" ? "logo-\(stroke.rawValue)-teinte" : "logo-\(palette.rawValue)-\(stroke.rawValue)-\(variant)"
    }

    init(palette: LogoPalette = .mire, stroke: LogoStroke = .plein) {
        self.palette = palette
        self.stroke = stroke
    }

    /// Icône installée : `nil` = icône principale. Nom inconnu : pas de choix.
    init?(iconName: String?) {
        guard let iconName else {
            self = .standard
            return
        }
        let parts = iconName.split(separator: "-").map(String.init)
        guard parts.count == 3, parts[0] == "Logo",
              let palette = LogoPalette(rawValue: parts[1]), let stroke = LogoStroke(rawValue: parts[2])
        else { return nil }
        self.init(palette: palette, stroke: stroke)
    }
}

/// Ce que le modèle demande au système ; remplacé dans les tests.
@MainActor
protocol IconSystem {
    var supportsAlternateIcons: Bool { get }
    var alternateIconName: String? { get }
    func setAlternateIconName(_ name: String?, completionHandler: (@MainActor @Sendable (Error?) -> Void)?)
}

extension UIApplication: IconSystem {}

/// Logo choisi. L'icône réellement installée fait foi : le choix n'est retenu que si iOS l'accepte.
@MainActor
@Observable
final class LogoModel {
    private(set) var choice: LogoChoice {
        didSet { defaults.set(choice.iconName, forKey: Self.key) }
    }
    private(set) var applying = false
    var failure: String?
    /// Combinaison à l'essai dans les réglages, pas encore installée.
    var draft: LogoChoice?
    /// Demandes sans réponse. Tant qu'il y en a, ne jamais lire `alternateIconName` ni demander une
    /// autre icône : ces appels bloquent l'app jusqu'à ce que le message d'iOS (« Vous avez modifié l'icône ») soit fermé.
    @ObservationIgnored private var pending = 0

    static let key = "larsen.logo.icon"
    /// Demandé à l'usage : `UIApplication` n'existe pas encore quand l'app crée ses modèles.
    @ObservationIgnored private let provider: @MainActor () -> IconSystem
    @ObservationIgnored private let defaults: UserDefaults
    private var system: IconSystem { provider() }
    @ObservationIgnored private let known: Set<String>
    @ObservationIgnored private let timeout: Duration

    /// Icônes de rechange réellement déclarées dans l'app.
    nonisolated static var declaredIcons: Set<String> {
        var names = Set<String>()
        for key in ["CFBundleIcons", "CFBundleIcons~ipad"] {
            let icons = Bundle.main.object(forInfoDictionaryKey: key) as? [String: Any]
            names.formUnion((icons?["CFBundleAlternateIcons"] as? [String: Any] ?? [:]).keys)
        }
        return names
    }

    init(
        system: @escaping @MainActor () -> IconSystem = { UIApplication.shared }, defaults: UserDefaults = .standard,
        known: Set<String> = LogoModel.declaredIcons, timeout: Duration = .seconds(60)
    ) {
        provider = system
        self.defaults = defaults
        self.known = known
        self.timeout = timeout
        choice = LogoChoice(iconName: defaults.string(forKey: Self.key)) ?? .standard
    }

    /// Change l'icône, puis le logo de l'app. En cas d'échec, rien ne change et `failure` l'explique.
    func apply(_ wanted: LogoChoice) async {
        guard !applying, wanted != choice else { return }
        failure = nil
        let name = wanted.iconName
        // Un nom inconnu peut bloquer tous les changements suivants jusqu'au redémarrage : ne jamais l'envoyer.
        guard system.supportsAlternateIcons, known.contains(name) else {
            failure = "Cette icône n'est pas disponible sur cet appareil."
            return
        }
        guard pending == 0 else {
            failure = "iOS n'a pas encore répondu à la demande précédente. Redémarrez l'appareil si rien ne change."
            return
        }
        applying = true
        defer { applying = false }
        switch await request(wanted) {
        case true: break
        case false: failure = "iOS n'a pas changé l'icône. Réessayez ; si le problème persiste, redémarrez l'appareil."
        case nil: failure = "iOS n'a pas répondu. Si l'icône ne change pas, redémarrez l'appareil, puis réessayez."
        }
    }

    /// Relit l'icône installée : au lancement, et si iOS a répondu après le délai.
    func refresh() {
        guard pending == 0, let current = LogoChoice(iconName: system.alternateIconName), current != choice else { return }
        choice = current
    }

    /// Réponse d'iOS, qui n'arrive qu'une fois son message fermé ; nil si elle tarde trop. Une réponse
    /// tardive est quand même prise en compte.
    private func request(_ wanted: LogoChoice) async -> Bool? {
        let answers = AsyncStream<Bool?> { stream in
            pending += 1
            system.setAlternateIconName(wanted.iconName) { [weak self] error in
                self?.pending -= 1
                if error == nil {
                    self?.choice = wanted
                    self?.failure = nil
                    self?.draft = nil
                }
                stream.yield(error == nil)
                stream.finish()
            }
            Task { [timeout] in
                try? await Task.sleep(for: timeout)
                stream.yield(nil)
                stream.finish()
            }
        }
        for await answer in answers { return answer }
        return nil
    }
}
