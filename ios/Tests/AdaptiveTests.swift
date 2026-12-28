// Règles de mise en page : elles ne regardent que la place donnée par le système.

import XCTest
@testable import Larsen

@MainActor
final class AdaptiveTests: XCTestCase {
    func testOrientations() {
        // Écrans allongés : portrait seulement, comme avant.
        XCTAssertEqual(LarsenAppDelegate.orientations(for: CGSize(width: 440, height: 956)), .portrait)
        XCTAssertEqual(LarsenAppDelegate.orientations(for: CGSize(width: 667, height: 375)), .portrait)
        // Écrans plus carrés (plié, déplié, iPad) : rotation libre, dans les deux sens.
        XCTAssertEqual(LarsenAppDelegate.orientations(for: CGSize(width: 466, height: 678)), .all)
        XCTAssertEqual(LarsenAppDelegate.orientations(for: CGSize(width: 951, height: 669)), .all)
        XCTAssertEqual(LarsenAppDelegate.orientations(for: .zero), .portrait)
    }

    func testDeuxColonnes() {
        XCTAssertFalse(AuraSpace(size: CGSize(width: 440, height: 850)).isWide, "iPhone classique")
        XCTAssertFalse(AuraSpace(size: CGSize(width: 382, height: 618)).isWide, "plié, portrait")
        XCTAssertTrue(AuraSpace(size: CGSize(width: 594, height: 406)).isWide, "plié, horizontal")
        XCTAssertTrue(AuraSpace(size: CGSize(width: 669, height: 902)).isWide, "déplié, portrait")
        XCTAssertFalse(AuraSpace().isWide, "pas encore mesuré")
    }

    func testRangeeDeBoutons() {
        func r(_ ideal: [CGFloat], _ w: CGFloat) -> [[CGFloat]] { AuraButtonRow.rows(ideal, width: w, spacing: 12).map { $0.map(\.1) } }
        XCTAssertEqual(r([100, 120], 312), [[150, 150]], "tiennent : même largeur")
        XCTAssertEqual(r([200, 50, 100], 424), [[200, 100, 100]], "le plus long garde sa largeur")
        XCTAssertEqual(r([200, 50, 140], 350), [[200, 138], [350]], "sinon, à la ligne")
        for w in stride(from: CGFloat(120), to: 900, by: 37) {
            for row in r([200, 50, 140], w) { XCTAssertLessThanOrEqual(row.reduce(0, +) + 12 * CGFloat(row.count - 1), w + 0.01, "ne déborde pas") }
        }
    }
}
