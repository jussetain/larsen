// Serveur interne du hors ligne : il ne sert que les fichiers du dossier partagé.

import XCTest
@testable import Larsen

final class OfflineTests: XCTestCase {
    private var folder: URL!

    override func setUpWithError() throws {
        folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: folder.appendingPathComponent("a"), withIntermediateDirectories: true)
        try Data("secret".utf8).write(to: folder.appendingPathComponent("autre.txt"))
        try Data("0123456789".utf8).write(to: folder.appendingPathComponent("a/s00000.ts"))
    }

    override func tearDown() { try? FileManager.default.removeItem(at: folder) }

    private func ask(_ path: String, _ headers: String = "") -> String {
        String(decoding: LocalServer.answer("GET \(path) HTTP/1.1\r\nHost: x\(headers)", folder: folder.appendingPathComponent("a"), secret: "cle"), as: UTF8.self)
    }

    func testServeurInterne() async throws {
        XCTAssertTrue(ask("/cle/s00000.ts").hasSuffix("\r\n\r\n0123456789"))
        XCTAssertTrue(ask("/cle/s00000.ts", "\r\nRange: bytes=2-4").hasSuffix("Content-Range: bytes 2-4/10\r\n\r\n234"))
        for p in ["/s00000.ts", "/faux/s00000.ts", "/cle/../autre.txt", "/cle/..%2Fautre.txt", "/cle/..", "/cle/absent.ts", "/"] {
            XCTAssertTrue(ask(p).hasPrefix("HTTP/1.1 404"), p)
        }
        let served = await LocalServer.shared.url(for: folder.appendingPathComponent("a/s00000.ts"))
        let url = try XCTUnwrap(served)
        XCTAssertEqual(url.host(), "127.0.0.1")
        let (data, _) = try await URLSession.shared.data(from: url)
        XCTAssertEqual(data.count, 10)
    }
}
