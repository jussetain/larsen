// Logo : icônes déclarées, choix conservé, refus et silence d'iOS.

import XCTest
@testable import Larsen

@MainActor
private final class FakeIcons: IconSystem {
    enum Answer { case ok, error, late }
    var supportsAlternateIcons = true
    private var installed: String?
    /// Comme iOS : lire l'icône pendant une demande bloquerait l'app.
    var alternateIconName: String? {
        get { XCTAssertNil(waiting, "lecture pendant une demande"); return installed }
        set { installed = newValue }
    }
    var waiting: (() -> Void)?
    var answer = Answer.ok
    var asked: [String?] = []

    func setAlternateIconName(_ name: String?, completionHandler: (@MainActor @Sendable (Error?) -> Void)?) {
        asked.append(name)
        switch answer {
        case .ok: alternateIconName = name; completionHandler?(nil)
        case .error: completionHandler?(CocoaError(.fileNoSuchFile))
        case .late: waiting = { [weak self] in self?.waiting = nil; self?.installed = name; completionHandler?(nil) }
        }
    }
}

@MainActor
final class LogoTests: XCTestCase {
    private let all = LogoPalette.allCases.flatMap { p in LogoStroke.allCases.map { LogoChoice(palette: p, stroke: $0) } }
    private var defaults: UserDefaults!

    override func setUp() async throws {
        defaults = UserDefaults(suiteName: "logo-tests")
        defaults.removePersistentDomain(forName: "logo-tests")
    }

    private func model(_ icons: FakeIcons, known: Set<String>? = nil) -> LogoModel {
        LogoModel(system: { icons }, defaults: defaults, known: known ?? LogoModel.declaredIcons, timeout: .milliseconds(200))
    }

    func testToutEstDansLApp() {
        XCTAssertEqual(all.count, 21)
        XCTAssertEqual(LogoModel.declaredIcons, Set(all.map(\.iconName)))
        for c in all {
            for v in ["clair", "sombre", "teinte"] {
                XCTAssertNotNil(UIImage(named: c.imageName(v)), "\(c.iconName) \(v)")
                let symbol = UIImage(named: c.symbolName(v))
                XCTAssertNotNil(symbol, "\(c.iconName) \(v), sans fond")
                XCTAssertNotEqual(symbol?.cgImage?.alphaInfo, CGImageAlphaInfo.none)
            }
            XCTAssertEqual(LogoChoice(iconName: c.iconName), c)
        }
        XCTAssertEqual(LogoChoice(iconName: nil), .standard)
        XCTAssertNil(LogoChoice(iconName: "AppIcon"))
    }

    func testChoixConserveEtRetour() async {
        let icons = FakeIcons(), wanted = LogoChoice(palette: .lagon, stroke: .fils)
        let m = model(icons)
        XCTAssertEqual(m.choice, .standard)
        await m.apply(wanted)
        XCTAssertEqual(m.choice, wanted)
        XCTAssertEqual(model(icons).choice, wanted, "après relance")
        await m.apply(.standard)
        XCTAssertEqual(icons.asked, ["Logo-lagon-fils", "Logo-mire-plein"], "jamais nil")
        XCTAssertEqual(model(icons).choice, .standard)
    }

    func testRefusEtSilence() async {
        let icons = FakeIcons(), m = model(icons), wanted = LogoChoice(palette: .cobalt)
        icons.answer = .error
        await m.apply(wanted)
        XCTAssertEqual(m.choice, .standard)
        XCTAssertNotNil(m.failure)
        XCTAssertFalse(m.applying)
        icons.answer = .late
        await m.apply(wanted)
        XCTAssertEqual(m.choice, .standard)
        XCTAssertNotNil(m.failure)
        XCTAssertFalse(m.applying, "la page reste utilisable")
        m.refresh()
        let asked = icons.asked.count
        await m.apply(LogoChoice(palette: .salle))
        XCTAssertEqual(icons.asked.count, asked, "pas de seconde demande en attendant")
        icons.waiting?()
        XCTAssertEqual(m.choice, wanted, "réponse tardive")
        XCTAssertNil(m.failure)
        m.refresh()
        XCTAssertEqual(m.choice, wanted)
    }

    func testNomInconnuJamaisEnvoye() async {
        let icons = FakeIcons(), m = model(icons, known: ["Logo-mire-plein"])
        await m.apply(LogoChoice(palette: .salle))
        XCTAssertTrue(icons.asked.isEmpty)
        XCTAssertNotNil(m.failure)
    }

    func testIconeInstalleeFaitFoi() {
        let icons = FakeIcons(), m = model(icons)
        icons.alternateIconName = "Logo-salle-trois"
        m.refresh()
        XCTAssertEqual(m.choice, LogoChoice(palette: .salle, stroke: .trois))
        icons.alternateIconName = nil
        m.refresh()
        XCTAssertEqual(m.choice, .standard)
    }
}
