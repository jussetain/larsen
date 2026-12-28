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
            ? AnyLayout(HStackLayout(alignment: .center, spacing: 24))
            : AnyLayout(VStackLayout(spacing: spacing))
        layout {
            art
            info.frame(maxWidth: space.isWide ? 520 : .infinity)
        }
    }
}

/// Boutons d'une fiche : côte à côte et de même largeur si leurs libellés tiennent, sinon le plus
/// long prend sa place, puis on passe à la ligne. Rien ne déborde de la page ni n'est tronqué
/// (colonne étroite de l'iPhone Duo plié, grandes tailles de texte).
struct AuraButtonRow: Layout {
    var spacing: CGFloat = 12

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let ideal = subviews.map { $0.sizeThatFits(.unspecified).width }
        let natural = ideal.reduce(0, +) + spacing * CGFloat(max(0, subviews.count - 1))
        let width = proposal.width.map { $0.isFinite ? $0 : natural } ?? natural
        let rows = Self.rows(ideal, width: width, spacing: spacing)
        let height = rows.map { rowHeight($0, subviews) }.reduce(0, +) + spacing * CGFloat(max(0, rows.count - 1))
        return CGSize(width: width, height: height)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        var y = bounds.minY
        for row in Self.rows(subviews.map { $0.sizeThatFits(.unspecified).width }, width: bounds.width, spacing: spacing) {
            let h = rowHeight(row, subviews)
            var x = bounds.minX
            for (i, w) in row {
                subviews[i].place(at: CGPoint(x: x, y: y), proposal: ProposedViewSize(width: w, height: h))
                x += w + spacing
            }
            y += h + spacing
        }
    }

    private func rowHeight(_ row: [(Int, CGFloat)], _ subviews: Subviews) -> CGFloat {
        row.map { subviews[$0.0].sizeThatFits(ProposedViewSize(width: $0.1, height: nil)).height }.max() ?? 0
    }

    /// Lignes : indice et largeur de chaque bouton, d'après leurs largeurs naturelles.
    static func rows(_ ideal: [CGFloat], width: CGFloat, spacing: CGFloat) -> [[(Int, CGFloat)]] {
        var lines: [[Int]] = []
        var used: CGFloat = 0
        for (i, w) in ideal.enumerated() {
            if !lines.isEmpty, used + spacing + w <= width {
                lines[lines.count - 1].append(i)
                used += spacing + w
            } else {
                lines.append([i])
                used = w
            }
        }
        return lines.map { line in
            var free = width - spacing * CGFloat(line.count - 1)
            var flexible = line
            var out: [Int: CGFloat] = [:]
            // Largeur égale, sauf pour les libellés plus longs que cette part, qui gardent la leur.
            while let big = flexible.first(where: { ideal[$0] > free / CGFloat(flexible.count) }), flexible.count > 1 {
                out[big] = ideal[big]
                free -= ideal[big]
                flexible.removeAll { $0 == big }
            }
            for i in flexible { out[i] = free / CGFloat(flexible.count) }
            return line.map { ($0, max(0, out[$0] ?? 0)) }
        }
    }
}

/// Garde la position dans une grille quand le nombre de colonnes change (plier, déplier, tourner) :
/// retient le premier élément visible au dernier défilement du doigt, et y revient.
/// La grille doit porter `scrollTargetLayout()`.
struct AuraKeepPlace: ViewModifier {
    @State private var position = ScrollPosition(idType: String.self)
    @State private var place: String?

    func body(content: Content) -> some View {
        content
            .scrollPosition($position, anchor: .top)
            .onScrollPhaseChange { old, new, context in
                guard new == .idle, old != .idle, old != .animating else { return }
                let g = context.geometry
                place = g.contentOffset.y + g.contentInsets.top > 40 ? position.viewID(type: String.self) : nil
            }
            .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { old, new in
                guard old > 0, abs(old - new) > 1, let place else { return }
                // Après la nouvelle mise en page des colonnes.
                Task { @MainActor in position.scrollTo(id: place, anchor: .top) }
            }
    }
}

extension View {
    /// Rangée horizontale : ombres des pochettes non rognées en haut et en bas, mais rien ne passe
    /// sous une colonne latérale du système (heure, onglets de l'iPhone Duo plié).
    func auraShelfClip() -> some View {
        scrollClipDisabled().clipShape(ShelfClip())
    }
}

private struct ShelfClip: Shape {
    func path(in rect: CGRect) -> Path { Path(rect.insetBy(dx: 0, dy: -40)) }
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

    /// iOS a réveillé l'app : des téléchargements hors ligne sont finis.
    func application(_ application: UIApplication, handleEventsForBackgroundURLSession identifier: String, completionHandler: @escaping () -> Void) {
        if identifier == BackgroundTransfer.identifier { BackgroundTransfer.wakeHandler = completionHandler } else { completionHandler() }
    }

    static func orientations(for size: CGSize) -> UIInterfaceOrientationMask {
        let long = max(size.width, size.height), short = min(size.width, size.height)
        guard long > 0 else { return .portrait }
        return short / long > 0.6 ? .all : .portrait
    }
}
