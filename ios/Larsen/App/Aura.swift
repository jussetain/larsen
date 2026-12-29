// Direction « Aura » : chaude et sobre (une seule police, Manrope, pas de cadres ni de halos), éclairée
// par la pochette en cours. Ici : couleurs, palette tirée de la pochette, fond animé, typographie,
// rayons et composants communs (boutons, égaliseur).

import SwiftUI
import UIKit

// MARK: - Couleurs de base

extension Color {
    /// Couleur qui suit le thème (clair / sombre) choisi dans les réglages ou par le système.
    static func dynamic(dark: UIColor, light: UIColor) -> Color {
        Color(uiColor: UIColor { $0.userInterfaceStyle == .light ? light : dark })
    }

    private static func aura(_ dark: UInt32, _ light: UInt32) -> Color {
        dynamic(dark: UIColor(hex: dark), light: UIColor(hex: light))
    }

    /// Fond de l'app.
    static let auraBG = aura(0x0c0b0a, 0xf6f2ea)
    /// Carte, panneau, ligne de formulaire.
    static let auraCard = aura(0x151412, 0xfffdf8)
    /// Champ, puce, image absente.
    static let auraField = aura(0x1f1d1a, 0xece6da)
    /// Partie non jouée des barres, segment actif.
    static let auraTrack = aura(0x2c2925, 0xded6c7)
    /// Filets.
    static let auraLine = aura(0x262320, 0xe3dccf)

    /// Texte principal, et fond du bouton principal (dont le texte prend la couleur du fond).
    static let auraText = aura(0xf5f0e6, 0x1d1a17)
    /// Texte long.
    static let auraSoft = aura(0xd3cdc2, 0x3a352e)
    /// Texte secondaire.
    static let auraMuted = aura(0xaca69b, 0x5c554a)
    /// Dates, aides.
    static let auraFaint = aura(0x8f897e, 0x6b6458)

    /// Accent au repos : sélection, progression, surtitre ; jamais un fond de bouton.
    static let auraAccent = aura(0xf0b23c, 0x805300)
    /// États, toujours accompagnés d'un mot ou d'une icône.
    static let auraOK = aura(0x4fdc9a, 0x0f6b45)
    static let auraOngoing = aura(0x5cc8ff, 0x0a6192)
    static let auraWaiting = aura(0xff9a5c, 0x9a4206)
    static let auraPlanned = aura(0xb8a2ff, 0x5a44c2)
    static let auraDanger = aura(0xff6b7d, 0xb0203a)

    /// Fonds des actions de balayage : iOS y écrit toujours en blanc, dans les deux thèmes.
    static let auraSwipe = Color(hex: 0x5c554a)

    init(hex: UInt32) {
        self.init(red: Double(hex >> 16 & 0xff) / 255, green: Double(hex >> 8 & 0xff) / 255, blue: Double(hex & 0xff) / 255)
    }

    /// Opacité, `wanted` au plus, d'une lumière d'ambiance de cette couleur posée sur le fond de l'app,
    /// pour que `text` y garde le contraste `ratio`.
    func ambient(_ wanted: Double, _ text: Color, _ ratio: CGFloat, _ scheme: ColorScheme) -> Double {
        let trait = UITraitCollection(userInterfaceStyle: scheme == .light ? .light : .dark)
        let resolved = { (c: Color) in UIColor(c).resolvedColor(with: trait) }
        return resolved(self).lightOpacity(min(1, wanted), on: resolved(.auraBG), keeping: resolved(text), ratio: ratio)
    }

    /// Couleur TSL (teinte en degrés, saturation et luminosité en %), comme hsl() en CSS.
    static func hsl(_ h: Double, _ s: Double, _ l: Double) -> Color {
        Color(uiColor: .hsl(h, s, l))
    }
}

extension UIColor {
    convenience init(hex: UInt32) {
        self.init(red: CGFloat(hex >> 16 & 0xff) / 255, green: CGFloat(hex >> 8 & 0xff) / 255, blue: CGFloat(hex & 0xff) / 255, alpha: 1)
    }

    private var rgb: (CGFloat, CGFloat, CGFloat) {
        var r: CGFloat = 0, g: CGFloat = 0, b: CGFloat = 0
        getRed(&r, green: &g, blue: &b, alpha: nil)
        return (r, g, b)
    }

    /// Luminance relative (WCAG).
    private var luminance: CGFloat {
        func linear(_ v: CGFloat) -> CGFloat { v <= 0.04045 ? v / 12.92 : pow((v + 0.055) / 1.055, 2.4) }
        let (r, g, b) = rgb
        return 0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b)
    }

    /// Contraste avec une autre couleur (WCAG), de 1 à 21.
    func contrast(with other: UIColor) -> CGFloat {
        let a = luminance, b = other.luminance
        return (max(a, b) + 0.05) / (min(a, b) + 0.05)
    }

    /// Cette couleur, recouverte de `top` à l'opacité `alpha`.
    func covered(by top: UIColor, _ alpha: CGFloat) -> UIColor {
        let (r, g, b) = rgb, (tr, tg, tb) = top.rgb
        return UIColor(red: r + (tr - r) * alpha, green: g + (tg - g) * alpha, blue: b + (tb - b) * alpha, alpha: 1)
    }

    /// Opacité, `wanted` au plus, à laquelle poser cette lumière sur `base` pour que `text` y garde le contraste `ratio`.
    func lightOpacity(_ wanted: Double, on base: UIColor, keeping text: UIColor, ratio: CGFloat) -> Double {
        var alpha = wanted
        while alpha > 0, text.contrast(with: base.covered(by: self, alpha)) < ratio { alpha -= 0.01 }
        return max(0, alpha)
    }

    /// Couleur TSL rendue lisible (4,5:1) sur le fond, les cartes et les champs du thème : seule la
    /// luminosité change.
    static func readable(_ h: Double, _ s: Double, _ l: Double, dark: Bool) -> UIColor {
        let trait = UITraitCollection(userInterfaceStyle: dark ? .dark : .light)
        let surfaces = [Color.auraBG, .auraCard, .auraField].map { UIColor($0).resolvedColor(with: trait) }
        var l = l
        while l > 0, l < 100, surfaces.contains(where: { hsl(h, s, l).contrast(with: $0) < 4.5 }) { l += dark ? 1 : -1 }
        return hsl(h, s, l)
    }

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

/// Lumières d'une pochette : un accent (textes et commandes actives) et trois couleurs d'ambiance
/// pour le fond.
struct AuraPalette: Equatable {
    /// Accent tiré de la pochette.
    var cover: Color
    var c1: Color
    var c2: Color
    var c3: Color

    /// Palette au repos (rien en lecture).
    static let rest = AuraPalette(accent: .auraAccent, c1: Color(hex: 0x1f7f7c), c2: Color(hex: 0xdd4b34), c3: Color(hex: 0xf0b23c))

    init(accent: Color, c1: Color, c2: Color, c3: Color) {
        cover = accent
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
        cover = .dynamic(dark: .readable(p.h, sat, clamp(p.l, 62, 74), dark: true),
                          light: .readable(p.h, sat, clamp(p.l, 32, 40), dark: false))
        c1 = .hsl(p.h, sat, clamp(p.l, 42, 58))
        c2 = .hsl(q.h, sat2, clamp(q.l, 30, 50))
        c3 = .hsl(p.h + 30, sat, clamp(p.l, 58, 70))
    }
}

extension AuraPalette {
    /// Accent à afficher : la couleur fixe des réglages, sinon celle de la pochette.
    @MainActor var accent: Color { Looks.shared.fixed ?? cover }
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
        .custom(weight.rawValue, size: style.defaultSize, relativeTo: style).monospacedDigit()
    }

    /// Manrope à une taille fixe (commandes, chiffres), adaptée quand même à Dynamic Type.
    static func aura(size: CGFloat, _ weight: AuraWeight = .medium, relativeTo style: Font.TextStyle = .body) -> Font {
        .custom(weight.rawValue, size: size, relativeTo: style).monospacedDigit()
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
        font(.aura(.caption, .bold))
            .textCase(.uppercase)
            .tracking(1.8)
            .foregroundStyle(color)
    }

    /// Ombre neutre sous la grande pochette du lecteur, la seule de l'app.
    func auraCoverShadow() -> some View {
        shadow(color: .black.opacity(0.45), radius: 24, y: 16)
    }
}

/// Rayons : miniature et pastille, pochette et champ, carte et panneau. Boutons et puces : `Capsule` ;
/// artistes : cercle.
enum AuraRadius {
    static let mini: CGFloat = 6
    static let art: CGFloat = 10
    static let card: CGFloat = 14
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
    private var ambient: Double { Looks.shared.ambient.factor }

    var body: some View {
        GeometryReader { geo in
            ZStack {
                Color.auraBG
                // La taille arrive parfois nulle au premier passage : les halos (et leur dérive,
                // une animation infinie figée sur ses valeurs de départ) n'apparaissent qu'avec
                // une vraie taille, et repartent de zéro si elle change (rotation).
                if geo.size.width > 0 && geo.size.height > 0 && !reduceTransparency && ambient > 0 {
                    AuraHalos(size: geo.size, palette: palette, intensity: intensity * ambient)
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
    @State private var lowPower = ProcessInfo.processInfo.isLowPowerModeEnabled

    /// La dérive tourne seulement au premier plan, hors économie d'énergie et « Réduire les animations ».
    private var moving: Bool { !reduceMotion && !Looks.shared.still && !lowPower && phase == .active }

    var body: some View {
        HaloLayer(look: HaloLook(size: size, palette: palette, intensity: intensity, light: scheme == .light), moving: moving)
            .frame(width: size.width, height: size.height)
            .onReceive(NotificationCenter.default.publisher(for: .NSProcessInfoPowerStateDidChange)) { _ in
                lowPower = ProcessInfo.processInfo.isLowPowerModeEnabled
            }
    }
}

/// Ce que les halos montrent à un instant donné. Ce sont des dégradés très doux : dessinés en petit
/// puis agrandis, ils sont identiques à l'œil et ne coûtent presque rien.
struct HaloLook: Equatable {
    var size: CGSize
    var palette: AuraPalette
    var intensity: Double
    var light: Bool
    static let shrink: CGFloat = 6

    /// Aller-retour adouci entre 0 et 1, en `seconds` par trajet.
    static func drift(_ t: TimeInterval, _ seconds: Double) -> CGFloat {
        CGFloat(0.5 - 0.5 * cos(.pi * t / seconds))
    }

    /// `t` nil : au repos.
    @MainActor func image(at t: TimeInterval?) -> CGImage? {
        let w = size.width / Self.shrink, h = size.height / Self.shrink
        guard w >= 1, h >= 1, let space = CGColorSpace(name: CGColorSpace.sRGB),
              let ctx = CGContext(data: nil, width: Int(w.rounded(.up)), height: Int(h.rounded(.up)), bitsPerComponent: 8, bytesPerRow: 0,
                                  space: space, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue) else { return nil }
        // Repère de l'écran : origine en haut.
        ctx.translateBy(x: 0, y: CGFloat(ctx.height))
        ctx.scaleBy(x: 1, y: -1)
        let trait = UITraitCollection(userInterfaceStyle: light ? .light : .dark)
        let scheme: ColorScheme = light ? .light : .dark
        func halo(_ color: Color, _ opacity: Double, _ diameter: CGFloat, _ x: CGFloat, _ y: CGFloat, _ zoom: CGFloat) {
            // Sur fond sombre les halos éclairent (screen) ; sur fond clair, simple voile coloré plus léger.
            // Jamais plus vive que ce que permet la lecture du texte posé dessus.
            let a = color.ambient(opacity * intensity * (light ? 0.6 : 1), intensity > 1 ? .auraMuted : .auraFaint, 4.8, scheme)
            let c = UIColor(color).resolvedColor(with: trait).cgColor
            guard let g = CGGradient(colorsSpace: space, colors: [1, 0.5, 0].map { c.copy(alpha: a * $0)! } as CFArray, locations: [0, 0.5, 1]) else { return }
            let o = CGPoint(x: w / 2 + x * zoom, y: h / 2 + y * zoom)
            ctx.drawRadialGradient(g, startCenter: o, startRadius: 0, endCenter: o, endRadius: diameter / 2 * zoom, options: [])
        }
        let (a, b, c) = t.map { (Self.drift($0, 28), Self.drift($0, 33), Self.drift($0, 24)) } ?? (0, 0, 0)
        ctx.setBlendMode(light ? .normal : .screen)
        halo(palette.c1, 0.36, w * 1.45, -w * 0.42 + a * w * 0.22, -h * 0.42 + a * h * 0.08, 1 + 0.15 * a)
        halo(palette.c2, 0.30, w * 1.25, w * 0.45 - b * w * 0.26, -h * 0.02 - b * h * 0.06, 1 - 0.1 * b)
        halo(palette.c3, 0.16, w, w * 0.12 + c * w * 0.2, h * 0.48 - c * h * 0.08, 1 + 0.2 * c)
        ctx.setBlendMode(.normal)
        let bg = UIColor(Color.auraBG).resolvedColor(with: trait).cgColor
        if let g = CGGradient(colorsSpace: space, colors: [bg.copy(alpha: 0)!, bg.copy(alpha: 0.6)!] as CFArray, locations: [0, 1]) {
            let o = CGPoint(x: w / 2, y: h * 0.3)
            ctx.drawRadialGradient(g, startCenter: o, startRadius: 0, endCenter: o, endRadius: max(w, h) * 0.78, options: .drawsAfterEndLocation)
        }
        return ctx.makeImage()
    }
}

/// Fait dériver les halos sans travail continu de l'app : une image toutes les deux secondes, et
/// c'est le système qui passe de l'une à l'autre, dix fois par seconde (la dérive avance de moins
/// d'un demi-point entre deux). Auparavant, tout l'écran était recomposé 60 fois par seconde.
private struct HaloLayer: UIViewRepresentable {
    let look: HaloLook
    let moving: Bool

    func makeUIView(context _: Context) -> HaloView { HaloView() }
    func updateUIView(_ v: HaloView, context _: Context) { v.set(look, moving: moving) }
}

final class HaloView: UIView {
    /// Même horloge pour tous les écrans : les halos ne sautent pas en changeant de page.
    private static let start = CACurrentMediaTime()
    private static let step: TimeInterval = 2
    private var look: HaloLook?
    private var moving = false
    private var timer: Timer?

    func set(_ l: HaloLook, moving m: Bool) {
        guard l != look || m != moving else { return }
        let first = look == nil
        (look, moving) = (l, m)
        // Changement de titre : les couleurs passent de l'une à l'autre.
        show(after: first ? 0 : 1.4, .easeInEaseOut)
        restart(after: first ? 0 : 1.4)
    }

    override func didMoveToWindow() {
        super.didMoveToWindow()
        restart(after: 0)
    }

    private func restart(after delay: TimeInterval) {
        timer?.invalidate()
        timer = nil
        // Hors de l'écran (autre onglet, page recouverte) : rien ne tourne.
        guard moving, window != nil else { return }
        let t = Timer(fire: Date(timeIntervalSinceNow: delay), interval: Self.step, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated { self?.show(after: Self.step, .linear) }
        }
        t.tolerance = 0.1
        RunLoop.main.add(t, forMode: .common)
        timer = t
    }

    /// Va, en `seconds`, jusqu'à l'image que les halos auront à ce moment-là.
    private func show(after seconds: TimeInterval, _ curve: CAMediaTimingFunctionName) {
        guard let next = look?.image(at: moving ? CACurrentMediaTime() - Self.start + seconds : nil) else { return }
        let now = layer.presentation()?.contents ?? layer.contents
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        layer.contents = next
        CATransaction.commit()
        layer.removeAnimation(forKey: "halo")
        guard let now, seconds > 0, window != nil else { return }
        let a = CABasicAnimation(keyPath: "contents")
        a.fromValue = now
        a.toValue = next
        a.duration = seconds
        a.timingFunction = CAMediaTimingFunction(name: curve)
        a.preferredFrameRateRange = CAFrameRateRange(minimum: 8, maximum: 15, preferred: 10)
        layer.add(a, forKey: "halo")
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
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        GeometryReader { geo in
            RadialGradient(colors: [palette.map { $0.c1.opacity($0.c1.ambient(scheme == .light ? 0.3 : 0.55, .auraMuted, 5.2, scheme)) } ?? .clear, .clear],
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
    /// En-tête ou note d'une section de formulaire : le gris du système est trop pâle en thème clair.
    func auraNote() -> some View {
        foregroundStyle(Color.auraMuted)
    }

    /// Écran « Aura » ; `tint` : teinte radiale de la page (pochette de l'album, de l'artiste…).
    func auraScreen(tint: AuraPalette? = nil) -> some View {
        modifier(AuraScreen(tint: tint))
    }

    /// Ligne de liste « Aura » : sans fond propre ni séparateur (pas de cadres).
    func auraRow() -> some View {
        listRowBackground(Color.clear).listRowSeparator(.hidden)
    }

    /// Lignes de formulaire « Aura » : carte et filets de l'app au lieu des gris du système.
    func auraFormRow() -> some View {
        listRowBackground(Color.auraCard)
            .listRowSeparatorTint(Color.auraLine)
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
            background(tint?.opacity(0.85) ?? Color.auraField, in: shape)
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

/// Appui : 0,97 ; rien si les animations sont réduites.
private struct AuraPress: ViewModifier {
    let pressed: Bool
    @Environment(\.accessibilityReduceMotion) private var systemStill
    private var reduceMotion: Bool { systemStill || Looks.shared.still }

    func body(content: Content) -> some View {
        content
            .scaleEffect(pressed && !reduceMotion ? 0.97 : 1)
            .animation(reduceMotion ? nil : .spring(response: 0.3, dampingFraction: 0.7), value: pressed)
    }
}

/// Bouton principal, un seul par zone : pilule pleine de la couleur du texte.
struct AuraPrimaryButtonStyle: ButtonStyle {
    @Environment(\.isEnabled) private var isEnabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.aura(.body, .bold))
            .foregroundStyle(Color.auraBG)
            .tint(Color.auraBG)
            .lineLimit(1)
            .minimumScaleFactor(0.75)
            .frame(maxWidth: .infinity, minHeight: 50)
            .padding(.horizontal, 16)
            .background(Color.auraText, in: Capsule())
            .contentShape(Capsule())
            .opacity(isEnabled ? 1 : 0.5)
            .modifier(AuraPress(pressed: configuration.isPressed))
    }
}

/// Bouton secondaire : pilule de verre neutre.
struct AuraSecondaryButtonStyle: ButtonStyle {
    @Environment(\.isEnabled) private var isEnabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.aura(.body, .bold))
            .foregroundStyle(Color.auraText)
            .lineLimit(1)
            .minimumScaleFactor(0.75)
            .frame(maxWidth: .infinity, minHeight: 50)
            .padding(.horizontal, 16)
            .contentShape(Capsule())
            .auraGlass(Capsule())
            .opacity(isEnabled ? 1 : 0.5)
            .modifier(AuraPress(pressed: configuration.isPressed))
    }
}

/// Gros bouton lecture du lecteur : rond plein de la couleur du texte.
struct AuraPlayButtonStyle: ButtonStyle {
    var diameter: CGFloat = 60

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.system(size: diameter * 0.36, weight: .bold))
            .foregroundStyle(Color.auraBG)
            .frame(width: diameter, height: diameter)
            .background(Color.auraText, in: Circle())
            .contentShape(Circle())
            .modifier(AuraPress(pressed: configuration.isPressed))
    }
}

/// Appui des pochettes et commandes sans fond.
struct AuraPressStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label.modifier(AuraPress(pressed: configuration.isPressed))
    }
}

// MARK: - Signes

/// Égaliseur animé du titre en cours (trois barres d'accent), figé en pause. Le mouvement est confié
/// au système : l'app ne redessine rien.
struct EqualizerBars: View {
    var color: Color
    var active: Bool
    @Environment(\.accessibilityReduceMotion) private var systemStill

    var body: some View {
        Bars(color: UIColor(color), moving: active && !systemStill && !Looks.shared.still)
            .frame(width: 13, height: 14)
            .accessibilityHidden(true)
    }

    private struct Bars: UIViewRepresentable {
        let color: UIColor
        let moving: Bool
        func makeUIView(context _: Context) -> BarsView { BarsView() }
        func updateUIView(_ v: BarsView, context _: Context) { v.set(color, moving) }
    }

    final class BarsView: UIView {
        private let bars = (0..<3).map { _ in CALayer() }
        private var moving = false

        override init(frame: CGRect) {
            super.init(frame: frame)
            for (i, b) in bars.enumerated() {
                b.cornerRadius = 1.5
                b.bounds = CGRect(x: 0, y: 0, width: 3, height: 14 * 0.45)
                b.position = CGPoint(x: 1.5 + CGFloat(i) * 5, y: 7)
                layer.addSublayer(b)
            }
        }

        @available(*, unavailable) required init?(coder _: NSCoder) { fatalError() }

        func set(_ color: UIColor, _ on: Bool) {
            CATransaction.begin()
            CATransaction.setDisableActions(true)
            for b in bars { b.backgroundColor = color.resolvedColor(with: traitCollection).cgColor }
            CATransaction.commit()
            guard on != moving else { return }
            moving = on
            animate()
        }

        /// iOS retire les animations d'une vue qui quitte l'écran, ou d'une app en arrière-plan.
        override func didMoveToWindow() {
            super.didMoveToWindow()
            if window != nil { animate() }
        }

        private func animate() {
            for (i, b) in bars.enumerated() {
                b.removeAllAnimations()
                guard moving else { continue }
                let a = CAKeyframeAnimation(keyPath: "bounds.size.height")
                a.values = (0...12).map { (k: Int) -> Double in
                    let phase: Double = Double(k) / 12 * 2 * Double.pi + Double(i) * 1.9
                    return 14 * (0.35 + 0.325 * (1 + sin(phase)))
                }
                a.duration = 0.9
                a.repeatCount = .infinity
                a.isRemovedOnCompletion = false
                a.preferredFrameRateRange = CAFrameRateRange(minimum: 15, maximum: 30, preferred: 30)
                b.add(a, forKey: "bars")
            }
        }
    }
}

/// Point sous une commande active (aléatoire, répétition, file d'attente).
struct ActiveDot: View {
    var color: Color
    var on: Bool

    var body: some View {
        Circle()
            .fill(color)
            .frame(width: 4, height: 4)
            .opacity(on ? 1 : 0)
            .animation(.spring(duration: 0.3), value: on)
            .accessibilityHidden(true)
    }
}
