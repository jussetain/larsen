import XCTest
@testable import Larsen

/// Les Découvertes du jour ne doivent jamais disparaître sans explication.
final class DailyTests: XCTestCase {
    private func playlist(titres n: Int) -> DailyPlaylist {
        let tracks = (0..<n).map { DailyTrack(position: UInt32($0 * 3), title: "Titre \($0)", artist: "A", album: "", duration: 200, cover: nil, because: "", kept: false, serverName: "", owned: false, track: nil) }
        return DailyPlaylist(id: 5, title: "Découvertes du jour", availableAt: "", seeds: [], tracks: tracks)
    }

    func testEnTeteDeLAccueil() {
        XCTAssertEqual(HomeBlock.allCases.first, .daily)
        XCTAssertTrue(HomeBlock.allCases.contains(.playlists))
    }

    func testVideOuEnEchecResteVisible() {
        for s in [DailyState.loaded(nil), .loaded(playlist(titres: 0)), .loading, DailyState.loading.failing("Clé refusée")] {
            XCTAssertNil(s.playlist)
            XCTAssertFalse(s.note?.isEmpty ?? true, "\(s) disparaîtrait de l'Accueil")
        }
        XCTAssertEqual(DailyState.loading.failing("Clé refusée").note, "Clé refusée")
        XCTAssertNil(DailyState.off.note)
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
