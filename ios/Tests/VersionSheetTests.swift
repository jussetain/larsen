// Feuille « Version » : ne doit jamais planter, quelle que soit la liste reçue du serveur.

import SwiftUI
import XCTest
@testable import Larsen

@MainActor
final class VersionSheetTests: XCTestCase {
    private func item(_ kind: VideoKind) -> VideoItem {
        VideoItem(uid: "plex:x|1", sourceId: "plex:x", id: "1", kind: kind, title: "Titre", originalTitle: "", year: 0, summary: "",
                  poster: nil, backdrop: nil, durationMs: 0, viewOffsetMs: 0, watched: false, lastViewedAt: 0, addedAt: 0,
                  tmdb: nil, imdb: nil, tvdb: nil, showId: nil, showTitle: "", season: 0, episode: 0,
                  leafCount: 0, viewedLeafCount: 0, genres: [], owned: true)
    }

    private func version(_ kind: VideoKind, _ index: UInt32 = 0, audio: Int = 0, subtitles: Int = 0, label: String = "") -> VideoVersion {
        func tracks(_ n: Int, _ base: Int64) -> [VideoTrackOption] {
            (0..<n).map { VideoTrackOption(id: base + Int64($0), label: "Piste \($0)", language: "", selected: false, forced: false) }
        }
        return VideoVersion(copy: item(kind), serverName: "Démo", mediaIndex: index, partId: 0, label: label, width: 0, height: 0,
                            audio: tracks(audio, 10), subtitles: tracks(subtitles, 20), markers: [], chapters: [], native: false, partKey: "", size: 0, bitrate: 0, hevc: false)
    }

    /// Affiche réellement la feuille : SwiftUI évalue alors son contenu et ses liaisons.
    private func show(_ kind: VideoKind, _ versions: [VideoVersion], index: Int = 0) {
        let entry = VideoEntry(item: item(kind), copies: [item(kind)], resumeMs: 0, watched: false)
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first!
        let window = UIWindow(windowScene: scene)
        window.rootViewController = UIHostingController(rootView: VersionSheet(entry: entry, versions: versions) { _ in })
        window.makeKeyAndVisible()
        window.layoutIfNeeded()
        RunLoop.main.run(until: Date().addingTimeInterval(0.4))
        window.isHidden = true
    }

    /// Le plantage du build 21.9 : feuille ouverte avec une liste encore vide.
    func testListeVide() {
        show(.movie, [])
        show(.episode, [])
    }

    func testUneOuPlusieursVersions() {
        for kind in [VideoKind.movie, .episode] {
            show(kind, [version(kind, audio: 2, subtitles: 1, label: "1080p")])
            show(kind, [version(kind, audio: 2, label: "4K"), version(kind, 1, audio: 1, subtitles: 2, label: "1080p")])
        }
    }

    /// Champs média absents : ni pistes, ni définition, ni codec.
    func testChampsAbsents() {
        show(.movie, [version(.movie)])
        show(.episode, [version(.episode, audio: 1), version(.episode, 1)])
    }
}
