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

    func testPasEncorePret() {
        XCTAssertEqual(["120", "-1", nil, "3", "9999"].map { BackgroundTransfer.Later(retryAfter: $0).seconds }, [120, 60, 60, 10, 600])
    }

    func testTailleAnnoncee() throws {
        func size(_ code: Int, _ h: [String: String]) throws -> Int64? {
            BackgroundTransfer.announced(try XCTUnwrap(HTTPURLResponse(url: URL(fileURLWithPath: "/x"), statusCode: code, httpVersion: nil, headerFields: h)))
        }
        XCTAssertEqual(try size(200, ["Content-Length": "500"]), 500)
        XCTAssertEqual(try size(206, ["Content-Length": "100", "Content-Range": "bytes 400-499/500"]), 500)
        XCTAssertNil(try size(200, [:]))
        XCTAssertNil(try size(206, ["Content-Range": "bytes 400-499/*"]))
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

private final class MemoryStore: SecretStore, @unchecked Sendable {
    var values: [String: String] = [:]
    func get(key: String) -> String? { values[key] }
    func set(key: String, value: String) -> Bool { values[key] = value; return true }
    func delete(key: String) { values[key] = nil }
}

@MainActor
final class ResumeStoreTests: XCTestCase {
    func testReprise() {
        let list = UserDefaults(suiteName: "larsen.test.reprise")!
        list.removePersistentDomain(forName: "larsen.test.reprise")
        let secrets = MemoryStore(), store = ResumeStore(store: secrets, list: list), data = Data([1, 2, 3])
        store.keep("a", data, url: "http://s/1", cellular: false)
        XCTAssertEqual(ResumeStore(store: secrets, list: list).take("a", url: "http://s/1", cellular: false), data, "survit à la fermeture")
        XCTAssertNil(store.take("a", url: "http://s/1", cellular: false), "ne sert qu'une fois")
        XCTAssertTrue(secrets.values.isEmpty)
        store.keep("a", data, url: "http://s/1", cellular: false)
        XCTAssertNil(store.take("a", url: "http://t/1", cellular: false), "autre adresse")
        store.keep("a", data, url: "http://s/1", cellular: true)
        XCTAssertNil(store.take("a", url: "http://s/1", cellular: false), "données mobiles interdites depuis")
        store.keep("a", data, url: "u", cellular: true)
        store.keep("b", data, url: "u", cellular: true)
        store.forget(except: ["b"])
        XCTAssertEqual(secrets.values.count, 1)
    }
}
