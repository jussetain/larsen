// Couleurs : contrastes lisibles, y compris avec un accent tiré d'une pochette et une lumière d'ambiance.

import SwiftUI
import XCTest
@testable import Larsen

@MainActor
final class AuraTests: XCTestCase {
    private func ui(_ c: Color, _ style: UIUserInterfaceStyle) -> UIColor {
        UIColor(c).resolvedColor(with: UITraitCollection(userInterfaceStyle: style))
    }

    private let surfaces: [Color] = [.auraBG, .auraCard, .auraField]

    func testTextesEtEtats() {
        for style in [UIUserInterfaceStyle.dark, .light] {
            for text in [Color.auraText, .auraSoft, .auraMuted, .auraFaint, .auraAccent, .auraOK, .auraOngoing, .auraWaiting, .auraPlanned, .auraDanger] {
                for surface in surfaces {
                    XCTAssertGreaterThanOrEqual(ui(text, style).contrast(with: ui(surface, style)), 4.5, "\(text) \(surface) \(style.rawValue)")
                }
            }
        }
        XCTAssertGreaterThanOrEqual(UIColor.white.contrast(with: UIColor(Color.auraSwipe)), 4.5)
    }

    /// Toutes les teintes, vives ou ternes, très sombres ou très claires.
    func testAccentDePochette() {
        for r in stride(from: 0, through: 255, by: 51) {
            for g in stride(from: 0, through: 255, by: 51) {
                for b in stride(from: 0, through: 255, by: 51) {
                    let p = AuraPalette(dominant: [r, g, b], [b, r, g])
                    for style in [UIUserInterfaceStyle.dark, .light] {
                        for surface in surfaces {
                            XCTAssertGreaterThanOrEqual(ui(p.accent, style).contrast(with: ui(surface, style)), 4.49, "\(r),\(g),\(b)")
                        }
                        let scheme: ColorScheme = style == .dark ? .dark : .light
                        for light in [p.c1, p.c2, p.c3] {
                            let alpha = light.ambient(0.36, .auraFaint, 4.8, scheme)
                            let base = ui(.auraBG, style).covered(by: ui(light, style), alpha)
                            XCTAssertGreaterThanOrEqual(ui(.auraFaint, style).contrast(with: base), 4.5, "\(r),\(g),\(b)")
                        }
                    }
                }
            }
        }
    }
}
