// Mise en page selon la place réelle (iPhone, iPhone Duo plié ou déplié, iPad) : tout se décide
// d'après la taille et les zones sûres données par le système, jamais d'après le modèle.

import SwiftUI

/// Place donnée à un écran, zones sûres déduites.
struct AuraSpace: Equatable {
    var size: CGSize = .zero

    /// Assez large pour ranger un en-tête ou un lecteur sur deux colonnes : vraie largeur
    /// (déplié, iPad), ou écran plus large que haut (plié, à l'horizontale).
    var isWide: Bool {
        size.width >= 560 || (size.width >= 420 && size.width > size.height)
    }
}

extension EnvironmentValues {
    /// Place de l'écran courant (posée par `auraScreen`).
    @Entry var auraSpace = AuraSpace()
}

/// Mesure l'écran et transmet sa place à ce qu'il contient.
struct AuraSpaceReader: ViewModifier {
    @State private var space = AuraSpace()

    func body(content: Content) -> some View {
        content
            .environment(\.auraSpace, space)
            .onGeometryChange(for: CGSize.self) { $0.size } action: { space = AuraSpace(size: $0) }
    }
}

/// En-tête de fiche : image au-dessus du reste, ou à côté quand la place le permet. Les vues gardent
/// leur identité quand on plie ou déplie (images et états conservés).
struct AuraHeaderLayout<Art: View, Info: View>: View {
    @Environment(\.auraSpace) private var space
    var spacing: CGFloat = 18
    @ViewBuilder var art: Art
    @ViewBuilder var info: Info

    var body: some View {
        let layout = space.isWide
            ? AnyLayout(HStackLayout(alignment: .center, spacing: 28))
            : AnyLayout(VStackLayout(spacing: spacing))
        layout {
            art
            info.frame(maxWidth: space.isWide ? 520 : .infinity)
        }
    }
}

/// Boutons côte à côte si leurs libellés tiennent, sinon l'un sous l'autre : la rangée ne déborde
/// jamais de la page (colonne étroite de l'iPhone Duo plié, grandes tailles de texte).
struct AuraButtonRow<Content: View>: View {
    @ViewBuilder var content: Content

    var body: some View {
        ViewThatFits(in: .horizontal) {
            HStack(spacing: 12) { content }
            VStack(spacing: 10) { content }
        }
        .lineLimit(1)
    }
}

/// Image de fond d'une fiche, d'un bord à l'autre de l'écran, y compris sous les barres du système
/// (dont la colonne latérale de l'iPhone Duo plié). Elle suit le défilement.
struct AuraBackdrop: ViewModifier {
    let key: String?
    @State private var scrolled: CGFloat = 0

    func body(content: Content) -> some View {
        content
            .onScrollGeometryChange(for: CGFloat.self) { g in
                // Bornée : au-delà, l'image est sortie de l'écran, inutile de redessiner.
                min(1200, max(0, g.contentOffset.y + g.contentInsets.top))
            } action: { _, y in
                scrolled = y
            }
            .background {
                if let key {
                    GeometryReader { geo in
                        let w = geo.size.width
                        let h = max(1, min(w * 9 / 16, geo.size.height * 0.62))
                        ArtworkView(key: key, size: 1000, cornerRadius: 0, placeholder: "film", aspect: max(1, w) / h)
                            .frame(width: w, height: h)
                            .opacity(0.35)
                            .mask(LinearGradient(colors: [.black, .clear], startPoint: .top, endPoint: .bottom))
                            .offset(y: -scrolled)
                    }
                    .ignoresSafeArea()
                    .allowsHitTesting(false)
                    .accessibilityHidden(true)
                }
            }
    }
}

/// Orientations permises, d'après la forme de l'écran affiché : un écran allongé (iPhone classique)
/// reste en portrait ; un écran plus carré (iPhone Duo plié ou déplié, iPad) tourne librement.
/// Redemandé par le système quand l'écran change (pliage, dépliage).
final class LarsenAppDelegate: NSObject, UIApplicationDelegate {
    func application(_ application: UIApplication, supportedInterfaceOrientationsFor window: UIWindow?) -> UIInterfaceOrientationMask {
        guard let size = (window?.windowScene?.screen ?? window?.screen)?.bounds.size else { return .portrait }
        return Self.orientations(for: size)
    }

    static func orientations(for size: CGSize) -> UIInterfaceOrientationMask {
        let long = max(size.width, size.height), short = min(size.width, size.height)
        guard long > 0 else { return .portrait }
        return short / long > 0.6 ? .all : .portrait
    }
}
