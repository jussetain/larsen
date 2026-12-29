// Petit serveur HTTP interne : AVPlayer n'ouvre une liste HLS que par le réseau. Il n'écoute que
// sur 127.0.0.1, ne sert que le dossier de la vidéo en cours, et seulement à qui connaît le chemin
// tiré au hasard à chaque ouverture.

import Foundation
import Network

actor LocalServer {
    static let shared = LocalServer()
    private var listener: NWListener?
    private let queue = DispatchQueue(label: "larsen.local")

    /// Adresse locale d'un fichier ; remplace le partage précédent (iOS ferme l'écoute d'une app
    /// suspendue : une écoute neuve à chaque lecture).
    func url(for file: URL) async -> URL? {
        listener?.cancel()
        let params = NWParameters.tcp
        params.requiredLocalEndpoint = .hostPort(host: "127.0.0.1", port: .any)
        guard let l = try? NWListener(using: params) else { return nil }
        let (folder, secret) = (file.deletingLastPathComponent(), UUID().uuidString)
        l.newConnectionHandler = { [queue] c in
            c.start(queue: queue)
            Self.serve(c, folder: folder, secret: secret, buffer: Data())
        }
        let port: UInt16? = await withCheckedContinuation { done in
            let once = Once()
            l.stateUpdateHandler = { state in
                switch state {
                case .ready: if once.first() { done.resume(returning: l.port?.rawValue) }
                case .failed, .cancelled: if once.first() { done.resume(returning: nil) }
                default: break
                }
            }
            l.start(queue: queue)
        }
        guard let port else { return nil }
        listener = l
        return URL(string: "http://127.0.0.1:\(port)/\(secret)/\(file.lastPathComponent)")
    }

    private final class Once: @unchecked Sendable {
        private var used = false
        func first() -> Bool {
            defer { used = true }
            return !used
        }
    }

    private static func serve(_ c: NWConnection, folder: URL, secret: String, buffer: Data) {
        c.receive(minimumIncompleteLength: 1, maximumLength: 16_384) { data, _, ended, error in
            var buffer = buffer
            if let data { buffer.append(data) }
            if let end = buffer.range(of: Data("\r\n\r\n".utf8)) {
                let head = String(decoding: buffer[..<end.lowerBound], as: UTF8.self)
                c.send(content: answer(head, folder: folder, secret: secret), completion: .contentProcessed { e in
                    if e != nil { return c.cancel() }
                    serve(c, folder: folder, secret: secret, buffer: Data(buffer[end.upperBound...]))
                })
            } else if ended || error != nil || buffer.count > 65_536 {
                c.cancel()
            } else {
                serve(c, folder: folder, secret: secret, buffer: buffer)
            }
        }
    }

    /// Réponse à une requête : en-têtes et corps.
    static func answer(_ head: String, folder: URL, secret: String) -> Data {
        let lines = head.components(separatedBy: "\r\n")
        let first = lines[0].split(separator: " ")
        let refused = Data("HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n".utf8)
        guard first.count >= 2, first[0] == "GET" || first[0] == "HEAD" else { return refused }
        let parts = first[1].split(separator: "/")
        // Un nom simple dans le dossier, jamais un chemin.
        guard parts.count == 2, parts[0] == secret, parts[1].allSatisfy({ $0.isASCII && ($0.isLetter || $0.isNumber || $0 == ".") }), !parts[1].hasPrefix("."),
              let body = try? Data(contentsOf: folder.appendingPathComponent(String(parts[1])), options: .mappedIfSafe) else { return refused }
        let types = ["m3u8": "application/vnd.apple.mpegurl", "ts": "video/mp2t", "m4s": "video/iso.segment", "mp4": "video/mp4", "aac": "audio/aac"]
        let type = types[parts[1].split(separator: ".").last.map(String.init) ?? ""] ?? "application/octet-stream"
        var (status, range, extra) = ("200 OK", 0..<body.count, "")
        if let r = lines.first(where: { $0.lowercased().hasPrefix("range: bytes=") }) {
            let b = r.dropFirst("range: bytes=".count).split(separator: "-", omittingEmptySubsequences: false)
            if let a = b.first.flatMap({ Int($0) }), a >= 0, a < body.count {
                let z = min(b.count > 1 ? Int(b[1]) ?? body.count - 1 : body.count - 1, body.count - 1)
                if z >= a {
                    range = a..<(z + 1)
                    (status, extra) = ("206 Partial Content", "Content-Range: bytes \(a)-\(z)/\(body.count)\r\n")
                }
            }
        }
        var out = Data("HTTP/1.1 \(status)\r\nContent-Type: \(type)\r\nContent-Length: \(range.count)\r\nAccept-Ranges: bytes\r\n\(extra)\r\n".utf8)
        if first[0] == "GET" { out.append(body.subdata(in: range)) }
        return out
    }
}
