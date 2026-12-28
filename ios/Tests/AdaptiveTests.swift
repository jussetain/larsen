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
}
