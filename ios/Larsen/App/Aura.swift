// Direction « Aura », reprise du bureau (ui/style.css) : immersif (la pochette en cours éclaire
// toute l'app), sombre et sobre (une seule police, Manrope, pas de cadres), avec une touche
// ludique (ressorts, halos, égaliseur). Ici : palette tirée de la pochette, fond animé,
// typographie et composants signature (boutons, logo, égaliseur, pochettes).

import SwiftUI
import UIKit

// MARK: - Couleurs de base

extension Color {
    /// Couleur qui suit le thème (clair / sombre) choisi dans les réglages ou par le système.
    static func dynamic(dark: UIColor, light: UIColor) -> Color {
        Color(uiColor: UIColor { $0.userInterfaceStyle == .light ? light : dark })
    }

    /// Fond « Aura » : #060608 en sombre, crème #f4f1ec en clair.
    static let auraBG = Color.dynamic(dark: UIColor(red: 6 / 255, green: 6 / 255, blue: 8 / 255, alpha: 1),
                                      light: UIColor(red: 244 / 255, green: 241 / 255, blue: 236 / 255, alpha: 1))
    /// Texte principal (blanc cassé #f5f3f0 / encre #17161a) et ses atténuations.
    static let auraText = Color.dynamic(dark: UIColor(red: 245 / 255, green: 243 / 255, blue: 240 / 255, alpha: 1),
                                        light: UIColor(red: 23 / 255, green: 22 / 255, blue: 26 / 255, alpha: 1))
    static let auraMuted = Color.auraText.opacity(0.6)
    static let auraFaint = Color.auraText.opacity(0.55)
    /// Surfaces discrètes (pas de cadres : un voile très léger, blanc en sombre, encre en clair).
    static let auraPanel = Color.dynamic(dark: UIColor.white.withAlphaComponent(0.06),
                                         light: UIColor.black.withAlphaComponent(0.05))
    /// Partie non jouée des barres (progression, étoiles vides).
    static let auraTrack = Color.dynamic(dark: UIColor.white.withAlphaComponent(0.24),
                                         light: UIColor.black.withAlphaComponent(0.16))

    init(hex: UInt32) {
        self.init(red: Double(hex >> 16 & 0xff) / 255, green: Double(hex >> 8 & 0xff) / 255, blue: Double(hex & 0xff) / 255)
    }

    /// Couleur TSL (teinte en degrés, saturation et luminosité en %), comme hsl() en CSS.
    static func hsl(_ h: Double, _ s: Double, _ l: Double) -> Color {
        Color(uiColor: .hsl(h, s, l))
    }
}

extension UIColor {
    static func hsl(_ h: Double, _ s: Double, _ l: Double) -> UIColor {
        let (r, g, b) = hslToRGB(h, s / 100, l / 100)
        return UIColor(red: r, green: g, blue: b, alpha: 1)
    }
}

private func hslToRGB(_ h: Double, _ s: Double, _ l: Double) -> (Double, Double, Double) {
    let c = (1 - abs(2 * l - 1)) * s
    let hp = (h.truncatingRemainder(dividingBy: 360) + 360).truncatingRemainder(dividingBy: 360) / 60
    let x = c * (1 - abs(hp.truncatingRemainder(dividingBy: 2) - 1))
    let (r, g, b): (Double, Double, Double) = switch hp {
    case ..<1: (c, x, 0)
    case ..<2: (x, c, 0)
    case ..<3: (0, c, x)
    case ..<4: (0, x, c)
    case ..<5: (x, 0, c)
    default: (c, 0, x)
    }
    let m = l - c / 2
    return (r + m, g + m, b + m)
}

/// TSL d'une couleur RVB (0…255) : teinte en degrés, saturation et luminosité en %.
private func rgbToHSL(_ c: [Int]) -> (h: Double, s: Double, l: Double) {
    let r = Double(c[0]) / 255, g = Double(c[1]) / 255, b = Double(c[2]) / 255
    let mx = max(r, g, b), mn = min(r, g, b), l = (mx + mn) / 2
    var h = 0.0, s = 0.0
    if mx != mn {
        let d = mx - mn
        s = d / (1 - abs(2 * l - 1))
        h = mx == r ? ((g - b) / d).truncatingRemainder(dividingBy: 6) : mx == g ? (b - r) / d + 2 : (r - g) / d + 4
        h = (h * 60 + 360).truncatingRemainder(dividingBy: 360)
    }
    return (h.rounded(), (s * 100).rounded(), (l * 100).rounded())
}

// MARK: - Palette

/// Lumières d'une pochette : un accent (textes et commandes actives), son halo, et trois
/// couleurs d'ambiance pour les halos du fond.
struct AuraPalette: Equatable {
    var accent: Color
    var soft: Color
    var c1: Color
    var c2: Color
    var c3: Color

    /// Palette au repos (rien en lecture) : celle du bureau, corail, violet et ambre.
    static let rest = AuraPalette(
        accent: .dynamic(dark: UIColor(red: 0xf2 / 255, green: 0xb1 / 255, blue: 0x34 / 255, alpha: 1),
                         light: UIColor(red: 0xa8 / 255, green: 0x6a / 255, blue: 0x00 / 255, alpha: 1)),
        soft: Color(hex: 0xe0573a).opacity(0.3),
        c1: Color(hex: 0xe0573a),
        c2: Color(hex: 0x6b2bd9),
        c3: Color(hex: 0xf2b134)
    )

    init(accent: Color, soft: Color, c1: Color, c2: Color, c3: Color) {
        self.accent = accent
        self.soft = soft
        self.c1 = c1
        self.c2 = c2
        self.c3 = c3
    }

    /// Portage de accentFrom() (ui/app.js) : deux couleurs dominantes (RVB 0…255).
    init(dominant first: [Int], _ second: [Int]) {
        let p = rgbToHSL(first), q = rgbToHSL(second)
        let clamp = { (v: Double, lo: Double, hi: Double) in min(hi, max(lo, v)) }
        let sat = p.s < 12 ? p.s : max(p.s, 55)
        let sat2 = q.s < 12 ? q.s : max(q.s, 45)
        // Accent lumineux sur fond sombre, plus profond sur fond clair (contraste du texte).
        accent = .dynamic(dark: .hsl(p.h, sat, clamp(p.l, 62, 74)), light: .hsl(p.h, sat, clamp(p.l, 32, 40)))
        soft = Color.hsl(p.h, sat, 45).opacity(0.3)
        c1 = .hsl(p.h, sat, clamp(p.l, 42, 58))
        c2 = .hsl(q.h, sat2, clamp(q.l, 30, 50))
        c3 = .hsl(p.h + 30, sat, clamp(p.l, 58, 70))
    }
}

extension UIImage {
    /// Portage de palette_of() (src/plex.rs) : vignette 48×48, couleurs regroupées par cases de
    /// 16 niveaux, score = nombre × (0,12 + saturation), presque noir ou blanc très pénalisé ;
    /// la seconde couleur est la meilleure assez éloignée de la première.
    func dominantColors() -> ([Int], [Int])? {
        guard let cg = cgImage else { return nil }
        let side = 48
        var px = [UInt8](repeating: 0, count: side * side * 4)
        guard let ctx = CGContext(data: &px, width: side, height: side, bitsPerComponent: 8, bytesPerRow: side * 4,
                                  space: CGColorSpaceCreateDeviceRGB(),
                                  bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue) else { return nil }
        ctx.interpolationQuality = .medium
        ctx.draw(cg, in: CGRect(x: 0, y: 0, width: side, height: side))
        var bins: [Int: (Int, Int, Int, Int)] = [:]
        for i in stride(from: 0, to: px.count, by: 4) {
            let r = Int(px[i]), g = Int(px[i + 1]), b = Int(px[i + 2])
            let key = (r >> 4) << 8 | (g >> 4) << 4 | b >> 4
            let e = bins[key] ?? (0, 0, 0, 0)
            bins[key] = (e.0 + r, e.1 + g, e.2 + b, e.3 + 1)
        }
        let scored = bins.values.map { v -> ([Int], Double) in
            let c = [v.0 / v.3, v.1 / v.3, v.2 / v.3]
            let hsl = rgbToHSL(c)
            let lw = (10...92).contains(hsl.l) ? 1.0 : 0.08
            return (c, Double(v.3) * (0.12 + hsl.s / 100) * lw)
        }.sorted { $0.1 > $1.1 }
        guard let first = scored.first?.0 else { return nil }
        let dist = { (a: [Int], b: [Int]) in
            sqrt(Double((a[0] - b[0]) * (a[0] - b[0]) + (a[1] - b[1]) * (a[1] - b[1]) + (a[2] - b[2]) * (a[2] - b[2])))
        }
        let second = scored.first { dist($0.0, first) > 70 }?.0 ?? first
        return (first, second)
    }
}

// MARK: - Typographie (Manrope)

enum AuraWeight: String {
    case medium = "Manrope-Medium"
    case semibold = "Manrope-SemiBold"
    case bold = "Manrope-Bold"
    case heavy = "Manrope-ExtraBold"
}

extension Font {
    /// Manrope à la taille d'un style système : suit Dynamic Type.
    static func aura(_ style: Font.TextStyle, _ weight: AuraWeight = .medium) -> Font {
        // Taille de référence du style (taille de texte par défaut) : relativeTo l'agrandit selon
        // le réglage de l'utilisateur. Partir de preferredFont l'agrandirait deux fois.
        .custom(weight.rawValue, size: style.defaultSize, relativeTo: style)
    }

    /// Manrope à une taille fixe (commandes, chiffres), adaptée quand même à Dynamic Type.
    static func aura(size: CGFloat, _ weight: AuraWeight = .medium, relativeTo style: Font.TextStyle = .body) -> Font {
        .custom(weight.rawValue, size: size, relativeTo: style)
    }
}

extension Font.TextStyle {
    /// Tailles iOS des styles à la taille de texte par défaut (« Large »).
    var defaultSize: CGFloat {
        switch self {
        case .extraLargeTitle: 36
        case .extraLargeTitle2: 28
        case .largeTitle: 34
        case .title: 28
        case .title2: 22
        case .title3: 20
        case .headline, .body: 17
        case .callout: 16
        case .subheadline: 15
        case .footnote: 13
        case .caption: 12
        case .caption2: 11
        @unknown default: 17
        }
    }
}

extension View {
    /// Titre de section ou de page : Manrope ExtraBold, interlettrage resserré (−0,03 em).
    func auraTitle(_ style: Font.TextStyle = .title2) -> some View {
        font(.aura(style, .heavy))
            .tracking(-0.03 * style.defaultSize)
            .foregroundStyle(Color.auraText)
    }

    /// « Kicker » : petites capitales espacées couleur accent, au-dessus d'un titre.
    func auraKicker(_ color: Color) -> some View {
        font(.aura(size: 11.5, .heavy, relativeTo: .caption))
            .textCase(.uppercase)
            .tracking(1.8)
            .foregroundStyle(color)
    }

    /// Ombre profonde et halo d'accent d'une pochette.
    /// Ombre des grandes pochettes (en-têtes, lecteur), teintée par la palette.
    func auraCoverShadow(_ palette: AuraPalette, strong: Bool = false) -> some View {
        shadow(color: .black.opacity(strong ? 0.7 : 0.55), radius: strong ? 34 : 16, y: strong ? 26 : 12)
            .shadow(color: palette.soft, radius: strong ? 50 : 24)
    }

    /// Ombre des cartes de grilles : une seule, fixe (défilement fluide, pas d'invalidation à
    /// chaque changement de titre).
    func auraCardShadow() -> some View {
        shadow(color: .black.opacity(0.4), radius: 10, y: 7)
    }
}

/// Barres de navigation (titres en Manrope) : réglées une fois au lancement.
@MainActor
enum AuraAppearance {
    static func install() {
        let large = UIFont(name: AuraWeight.heavy.rawValue, size: 34) ?? .systemFont(ofSize: 34, weight: .heavy)
        let inline = UIFont(name: AuraWeight.heavy.rawValue, size: 17) ?? .systemFont(ofSize: 17, weight: .bold)
        let metrics = UIFontMetrics(forTextStyle: .largeTitle)
        let nav = UINavigationBar.appearance()
        nav.largeTitleTextAttributes = [
            .font: metrics.scaledFont(for: large),
            .kern: -1.0,
            .foregroundColor: UIColor(Color.auraText),
        ]
        nav.titleTextAttributes = [
            .font: UIFontMetrics(forTextStyle: .headline).scaledFont(for: inline),
            .foregroundColor: UIColor(Color.auraText),
        ]
    }
}

// MARK: - Fond animé

/// Fond « Aura » : trois halos de la pochette qui dérivent lentement (fusion « screen »), un
/// vignettage et du grain. Les halos sont des dégradés radiaux (pas de flou à recalculer) et ne
/// bougent pas si « Réduire les animations » est activé.
struct AuraBackground: View {
    var palette: AuraPalette
    /// Intensité des halos : 1 dans les pages, plus dans le lecteur plein écran.
    var intensity: Double = 1
    @Environment(\.accessibilityReduceTransparency) private var reduceTransparency

    var body: some View {
        GeometryReader { geo in
            ZStack {
                Color.auraBG
                // La taille arrive parfois nulle au premier passage : les halos (et leur dérive,
                // une animation infinie figée sur ses valeurs de départ) n'apparaissent qu'avec
                // une vraie taille, et repartent de zéro si elle change (rotation).
                if geo.size.width > 0 && geo.size.height > 0 && !reduceTransparency {
                    AuraHalos(size: geo.size, palette: palette, intensity: intensity)
                        .id("\(Int(geo.size.width))x\(Int(geo.size.height))")
                }
                AuraGrain()
            }
            .frame(width: geo.size.width, height: geo.size.height)
            .clipped()
        }
        .ignoresSafeArea()
        .allowsHitTesting(false)
        .accessibilityHidden(true)
    }
}

/// Les trois halos et le vignettage, pour une taille donnée.
private struct AuraHalos: View {
    let size: CGSize
    var palette: AuraPalette
    var intensity: Double
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.colorScheme) private var scheme
    @Environment(\.scenePhase) private var phase
    @State private var drift = false
    @State private var lowPower = ProcessInfo.processInfo.isLowPowerModeEnabled

    /// La dérive tourne seulement au premier plan, hors économie d'énergie et « Réduire les animations ».
    private var moving: Bool { !reduceMotion && !lowPower && phase == .active }

    var body: some View {
        let w = size.width, h = size.height
        ZStack {
            halo(palette.c1, opacity: 0.36, diameter: w * 1.45)
                .offset(x: -w * 0.42 + (drift ? w * 0.22 : 0), y: -h * 0.42 + (drift ? h * 0.08 : 0))
                .scaleEffect(drift ? 1.15 : 1)
                .animation(motion(28), value: drift)
            halo(palette.c2, opacity: 0.30, diameter: w * 1.25)
                .offset(x: w * 0.45 - (drift ? w * 0.26 : 0), y: -h * 0.02 - (drift ? h * 0.06 : 0))
                .scaleEffect(drift ? 0.9 : 1)
                .animation(motion(33), value: drift)
            halo(palette.c3, opacity: 0.16, diameter: w * 1.0)
                .offset(x: w * 0.12 + (drift ? w * 0.2 : 0), y: h * 0.48 - (drift ? h * 0.08 : 0))
                .scaleEffect(drift ? 1.2 : 1)
                .animation(motion(24), value: drift)
            RadialGradient(colors: [.clear, Color.auraBG.opacity(0.6)], center: UnitPoint(x: 0.5, y: 0.3),
                           startRadius: 0, endRadius: max(w, h) * 0.78)
        }
        .frame(width: w, height: h)
        .animation(.easeInOut(duration: 1.4), value: palette)
        .drawingGroup()
        .onAppear { drift = moving }
        .onChange(of: moving) { _, on in drift = on }
        .onReceive(NotificationCenter.default.publisher(for: .NSProcessInfoPowerStateDidChange)) { _ in
            lowPower = ProcessInfo.processInfo.isLowPowerModeEnabled
        }
    }

    private func halo(_ color: Color, opacity: Double, diameter: CGFloat) -> some View {
        Circle()
            .fill(RadialGradient(colors: [color, color.opacity(0.5), .clear], center: .center, startRadius: 0, endRadius: diameter / 2))
            .frame(width: diameter, height: diameter)
            // Sur fond sombre les halos éclairent (screen) ; sur fond clair, simple voile coloré plus léger.
            .opacity(min(1, opacity * intensity * (scheme == .light ? 0.6 : 1)))
            .blendMode(scheme == .light ? .normal : .screen)
    }

    private func motion(_ seconds: Double) -> Animation? {
        moving ? .easeInOut(duration: seconds).repeatForever(autoreverses: true) : .easeInOut(duration: 1.2)
    }
}

/// Grain très léger (6 %), image de bruit générée une fois et répétée.
struct AuraGrain: View {
    private static let noise: UIImage = {
        let side = 128
        var px = [UInt8](repeating: 0, count: side * side * 4)
        var seed: UInt32 = 0x9e37_79b9
        for i in stride(from: 0, to: px.count, by: 4) {
            seed ^= seed << 13
            seed ^= seed >> 17
            seed ^= seed << 5
            let v = UInt8(truncatingIfNeeded: seed)
            px[i] = v
            px[i + 1] = v
            px[i + 2] = v
            px[i + 3] = 255
        }
        let ctx = CGContext(data: &px, width: side, height: side, bitsPerComponent: 8, bytesPerRow: side * 4,
                            space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
        return ctx?.makeImage().map { UIImage(cgImage: $0, scale: 2, orientation: .up) } ?? UIImage()
    }()

    var body: some View {
        Image(uiImage: Self.noise)
            .resizable(resizingMode: .tile)
            .opacity(0.06)
            .blendMode(.overlay)
    }
}

/// Teinte radiale en haut d'une page (album, artiste, playlist), comme .page-tint du bureau.
struct AuraPageTint: View {
    var palette: AuraPalette?

    var body: some View {
        GeometryReader { geo in
            RadialGradient(colors: [(palette?.c1 ?? .clear).opacity(0.55), .clear],
                           center: UnitPoint(x: 0.2, y: 0), startRadius: 0, endRadius: min(geo.size.width * 1.1, 560)) // éteinte avant le bas du cadre
                .frame(height: 560)
                .frame(maxHeight: .infinity, alignment: .top)
        }
        .ignoresSafeArea()
        .animation(.easeInOut(duration: 1.2), value: palette)
        .allowsHitTesting(false)
        .accessibilityHidden(true)
    }
}

/// Écran « Aura » : fond animé de la palette du titre en cours, listes et défilements transparents.
private struct AuraScreen: ViewModifier {
    @Environment(Player.self) private var player
    var tint: AuraPalette?

    func body(content: Content) -> some View {
        content
            .modifier(AuraSpaceReader())
            .scrollContentBackground(.hidden)
            .background {
                ZStack {
                    AuraBackground(palette: player.palette)
                    if let tint { AuraPageTint(palette: tint) }
                }
            }
    }
}

extension View {
    /// Écran « Aura » ; `tint` : teinte radiale de la page (pochette de l'album, de l'artiste…).
    func auraScreen(tint: AuraPalette? = nil) -> some View {
        modifier(AuraScreen(tint: tint))
    }

    /// Ligne de liste « Aura » : sans fond propre ni séparateur (pas de cadres).
    func auraRow() -> some View {
        listRowBackground(Color.clear).listRowSeparator(.hidden)
    }

    /// Ligne de formulaire « Aura » : voile blanc très léger au lieu du gris système.
    func auraFormRow() -> some View {
        listRowBackground(Color.auraPanel)
    }
}

// MARK: - Verre

extension View {
    /// Liquid Glass (iOS 26+) dans une forme, teinté par la pochette si `tint`, réactif au toucher si
    /// `interactive`. Avant iOS 26 : voile translucide de même forme.
    @ViewBuilder
    func auraGlass<S: Shape>(_ shape: S, tint: Color? = nil, interactive: Bool = true) -> some View {
        if #available(iOS 26.0, *) {
            glassEffect(auraGlassStyle(tint: tint, interactive: interactive), in: shape)
        } else {
            background(tint?.opacity(0.85) ?? Color.auraPanel, in: shape)
        }
    }
}

@available(iOS 26.0, *)
private func auraGlassStyle(tint: Color?, interactive: Bool) -> Glass {
    var g = Glass.regular
    if let tint { g = g.tint(tint) }
    if interactive { g = g.interactive() }
    return g
}

/// Regroupe des éléments de verre voisins : ils fusionnent et se séparent comme ceux du système.
struct AuraGlassGroup<Content: View>: View {
    var spacing: CGFloat = 16
    @ViewBuilder var content: Content

    var body: some View {
        if #available(iOS 26.0, *) {
            GlassEffectContainer(spacing: spacing) { content }
        } else {
            content
        }
    }
}

// MARK: - Boutons

/// Bouton principal : pilule de verre teintée par l'accent de la pochette, texte sombre, halo.
struct AuraPrimaryButtonStyle: ButtonStyle {
    var palette: AuraPalette
    @Environment(\.isEnabled) private var isEnabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.aura(.body, .heavy))
            // Texte sombre sur l'accent lumineux (sombre), blanc sur l'accent profond (clair).
            .foregroundStyle(Color.dynamic(dark: UIColor(red: 10 / 255, green: 10 / 255, blue: 12 / 255, alpha: 1), light: .white))
            .lineLimit(1)
            .minimumScaleFactor(0.75)
            .frame(maxWidth: .infinity, minHeight: 50)
            .padding(.horizontal, 14)
            .contentShape(Capsule())
            .auraGlass(Capsule(), tint: palette.accent)
            .scaleEffect(configuration.isPressed ? 0.97 : 1)
            .opacity(isEnabled ? 1 : 0.5)
            .animation(.spring(response: 0.35, dampingFraction: 0.55), value: configuration.isPressed)
    }
}

/// Bouton secondaire : pilule de verre clair, texte blanc.
struct AuraSecondaryButtonStyle: ButtonStyle {
    @Environment(\.isEnabled) private var isEnabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.aura(.body, .bold))
            .foregroundStyle(Color.auraText)
            .lineLimit(1)
            .minimumScaleFactor(0.75)
            .frame(maxWidth: .infinity, minHeight: 50)
            .padding(.horizontal, 14)
            .contentShape(Capsule())
            .auraGlass(Capsule())
            .scaleEffect(configuration.isPressed ? 0.97 : 1)
            .opacity(isEnabled ? 1 : 0.5)
            .animation(.spring(response: 0.35, dampingFraction: 0.55), value: configuration.isPressed)
    }
}

/// Gros bouton lecture : rond de verre laiteux, sans halo.
struct AuraPlayButtonStyle: ButtonStyle {
    var palette: AuraPalette
    var diameter: CGFloat = 60

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.system(size: diameter * 0.36, weight: .bold))
            .foregroundStyle(Color(hex: 0x0a0a0c))
            .frame(width: diameter, height: diameter)
            .contentShape(Circle())
            .auraGlass(Circle(), tint: .white)
            .scaleEffect(configuration.isPressed ? 0.9 : 1)
            .animation(.spring(response: 0.4, dampingFraction: 0.5), value: configuration.isPressed)
    }
}

/// Ressort à l'appui pour les pochettes et commandes sans fond.
struct AuraPressStyle: ButtonStyle {
    var scale: CGFloat = 0.96

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .scaleEffect(configuration.isPressed ? scale : 1)
            .animation(.spring(response: 0.35, dampingFraction: 0.6), value: configuration.isPressed)
    }
}

// MARK: - Signes

/// Logo Larsen : carré arrondi en dégradé conique de la palette, percé en son centre.
struct LarsenMark: View {
    var palette: AuraPalette = .rest
    var size: CGFloat = 64

    private static func hex(_ v: UInt32, _ a: Double = 1) -> Color {
        Color(red: Double(v >> 16 & 0xff) / 255, green: Double(v >> 8 & 0xff) / 255, blue: Double(v & 0xff) / 255, opacity: a)
    }

    /// Le logo : la boule « Aura » (mêmes dégradés que l'icône de l'app, ui/logo.svg).
    var body: some View {
        let r = size / 2
        ZStack {
            Circle().fill(RadialGradient(stops: [
                .init(color: Self.hex(0xffe0a0), location: 0),
                .init(color: Self.hex(0xf2994a), location: 0.35),
                .init(color: Self.hex(0xe0573a), location: 0.55),
                .init(color: Self.hex(0x8a3df0), location: 0.78),
                .init(color: Self.hex(0x4a1fa8), location: 1),
            ], center: UnitPoint(x: 0.325, y: 0.3), startRadius: 0, endRadius: r * 1.75))
            // ombre propre en bas à droite : le volume
            Circle().fill(RadialGradient(stops: [
                .init(color: Self.hex(0x0a0612, 0), location: 0.55),
                .init(color: Self.hex(0x0a0612, 0.9), location: 1),
            ], center: UnitPoint(x: 0.35, y: 0.325), startRadius: 0, endRadius: r * 1.45))
            // reflet
            Circle().fill(RadialGradient(colors: [.white.opacity(0.7), .white.opacity(0)],
                                         center: UnitPoint(x: 0.31, y: 0.275), startRadius: 0, endRadius: r * 0.55))
            // liseré violet côté bas-droite
            Circle().fill(RadialGradient(stops: [
                .init(color: Self.hex(0xb07cff, 0), location: 0.8),
                .init(color: Self.hex(0xb07cff, 0.75), location: 1),
            ], center: .center, startRadius: 0, endRadius: r))
            .mask(LinearGradient(stops: [.init(color: .clear, location: 0.45), .init(color: .black, location: 1)],
                                 startPoint: UnitPoint(x: 0.2, y: 0.2), endPoint: UnitPoint(x: 0.9, y: 0.9)))
        }
        .frame(width: size, height: size)
        .shadow(color: Self.hex(0xe0573a, 0.55), radius: size * 0.22, y: size * 0.04)
        .accessibilityHidden(true)
    }
}

/// Égaliseur animé du titre en cours (trois barres d'accent), figé en pause.
struct EqualizerBars: View {
    var color: Color
    var active: Bool
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        TimelineView(.animation(minimumInterval: 1 / 30, paused: !active || reduceMotion)) { ctx in
            let t = ctx.date.timeIntervalSinceReferenceDate
            HStack(alignment: .center, spacing: 2) {
                ForEach(0..<3, id: \.self) { i in
                    let phase = t * (2 * .pi / 0.9) + Double(i) * 1.9
                    let k = active && !reduceMotion ? 0.35 + 0.65 * (0.5 + 0.5 * sin(phase)) : 0.45
                    Capsule()
                        .fill(color)
                        .frame(width: 3, height: 14 * k)
                }
            }
            .frame(width: 13, height: 14)
        }
        .accessibilityHidden(true)
    }
}

/// Point lumineux sous une commande active (aléatoire, répétition, file d'attente).
struct ActiveDot: View {
    var color: Color
    var on: Bool

    var body: some View {
        Circle()
            .fill(color)
            .frame(width: 4, height: 4)
            .shadow(color: color, radius: 3)
            .opacity(on ? 1 : 0)
            .animation(.spring(duration: 0.3), value: on)
            .accessibilityHidden(true)
    }
}
