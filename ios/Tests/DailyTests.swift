import XCTest
@testable import Larsen

/// Les Découvertes du jour ne doivent jamais disparaître sans explication.
final class DailyTests: XCTestCase {
    private func playlist(titres n: Int) -> DailyPlaylist {
        let tracks = (0..<n).map { DailyTrack(position: UInt32($0 * 3), title: "Titre \($0)", artist: "A", album: "", duration: 200, cover: nil, because: "", kept: false, serverName: "", owned: false, track: nil) }
        return DailyPlaylist(id: 5, title: "Découvertes du jour", availableAt: "", seeds: [], tracks: tracks)
    }

    func testEnTeteDeLAccueil() {
        XCTAssertEqual(HomeBlock.allCases.first, .recommended)
        XCTAssertTrue(HomeBlock.allCases.contains(.playlists))
    }

    func testVideOuEnEchecResteVisible() {
        for s in [DailyState.unlinked, .disabled, DailyState.loaded(nil), .loaded(playlist(titres: 0)), .loading, DailyState.loading.failing("Clé refusée")] {
            XCTAssertNil(s.playlist)
            for k in RecoKind.allCases {
                XCTAssertFalse(s.note(k)?.isEmpty ?? true, "\(k) : \(s) disparaîtrait de l'Accueil")
                XCTAssertEqual(k.listed(s, among: ["Ma playlist"]), !s.needsSettings)
            }
        }
        XCTAssertEqual(DailyState.loading.failing("Clé refusée").note(.daily), "Clé refusée")
    }

    /// Celle de la semaine est aussi dans Plex : une seule ligne, sauf si Plex ne la montre pas.
    func testSemaineDejaDansPlex() {
        XCTAssertFalse(RecoKind.weekly.listed(.empty, among: ["Découvertes de la semaine"]))
        XCTAssertTrue(RecoKind.weekly.listed(.empty, among: ["Découvertes du jour"]))
    }

    /// Réglages enregistrés par une version précédente, ou incomplets.
    func testReglagesDuService() {
        func blocked(url: String = "", linked: Bool = false, daily: Bool = true, weekly: Bool = true, none: Bool = false) -> [RecoKind: DailyState] {
            DailyState.blocked(ListensStatus(kind: "gregoarr", enabled: false, daily: daily, weekly: weekly, linked: linked, recoUnavailable: none, canKeep: true, acquire: true, url: url, hasKey: true, pending: 0, lastOk: 0, lastError: "", sentTotal: 0))
        }
        let old = "https://musique.example"
        XCTAssertEqual(blocked(), [.daily: .unlinked, .weekly: .unlinked])
        XCTAssertEqual(blocked(url: "  ", daily: false, weekly: false), [.daily: .unlinked, .weekly: .unlinked])
        XCTAssertEqual(blocked(url: old, daily: false, weekly: false), [.daily: .disabled, .weekly: .disabled])
        XCTAssertEqual(blocked(url: old), [:])
        // Source gregoarr : sans adresse à part ; une seule coupée disparaît sans rien dire.
        XCTAssertEqual(blocked(linked: true), [:])
        XCTAssertEqual(blocked(linked: true, weekly: false), [.weekly: .off])
        XCTAssertEqual(blocked(linked: true, daily: false), [.daily: .off])
        XCTAssertEqual(blocked(linked: true, daily: false, weekly: false), [.daily: .disabled, .weekly: .disabled])
        XCTAssertEqual(blocked(linked: true, daily: false, weekly: false, none: true), [.daily: .off, .weekly: .off])
        XCTAssertNil(DailyState.off.note(.daily))
        // Liste de rangées masquées enregistrée avant l'arrivée de celle de la semaine.
        XCTAssertTrue(HomeRow.shown("weekly", "random,playlists"))
    }

    /// Chaque recommandée a son interrupteur dans « Rangées de l'accueil ».
    func testInterrupteurs() {
        for k in RecoKind.allCases { XCTAssertTrue(HomeRow.music.contains { $0.id == k.rawValue }) }
    }

    /// Titres introuvables dans les sources : la playlist reste affichée, titres grisés.
    func testTitresIntrouvables() {
        let s = DailyState.loaded(playlist(titres: 2))
        XCTAssertEqual(s.playlist?.tracks.count, 2)
        XCTAssertEqual(s.failing("panne"), s, "une panne n'efface pas la playlist déjà affichée")
    }

    func testGarder() {
        var s = DailyState.loaded(playlist(titres: 2))
        s.setKept(id: 5, position: 3, true)
        XCTAssertEqual(s.playlist?.tracks[1].kept, true)
        s.setKept(id: 9, position: 0, true)
        XCTAssertEqual(s.playlist?.tracks[0].kept, false)
    }
}
