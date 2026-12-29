// Préchargement : les prochains titres de la file sont téléchargés en entier dans le cache,
// un par un, puis lus depuis l'iPhone. Plus de coupure dans les zones sans réseau (voiture,
// métro) tant que les titres préchargés durent.
//
// Seuls le titre en cours et les titres « à suivre » sont gardés (plus les derniers joués, pour
// « précédent ») :
// les autres fichiers sont supprimés au fil de la lecture. Le fichier d'origine si possible :
// l'Opus (Ogg), qu'AVPlayer ne lit pas, est recopié sans perte dans un CAF qu'il lit
// (`oggOpusToCaf`, mêmes paquets, aucun réencodage). Sinon un MP3 entier converti par le serveur.

import CryptoKit
import Foundation
import UniformTypeIdentifiers

@MainActor
final class Prefetcher {
    /// Choix proposés dans les Réglages (0 : désactivé).
    static let choices = [0, 2, 5, 10]

    /// Nombre de titres à précharger après le titre en cours.
    var count: Int {
        didSet {
            UserDefaults.standard.set(count, forKey: Self.countKey)
            if count == 0 { purge() } else { restart() }
        }
    }

    /// Fichier gardé hors ligne : rien à précharger.
    var kept: ((Track) -> URL?)?

    /// Appelé quand un titre est prêt sur l'iPhone (uid).
    var onReady: ((String) -> Void)?

    private static let countKey = "larsen.prefetch"
    /// Derniers titres joués gardés sur l'iPhone (bouton « précédent »).
    private static let keepRecent = 2
    private let core: LarsenCore
    private let dir: URL
    private let session: URLSession
    /// Fichiers complets présents (clé → fichier).
    private var files: [String: URL] = [:]
    private var wanted: [Track] = []
    private var recent: [Track] = []
    private var worker: Task<Void, Never>?
    private var failures: [String: Int] = [:]

    init(core: LarsenCore) {
        self.core = core
        let caches = FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask)[0]
        dir = caches.appendingPathComponent("Larsen/Prefetch", isDirectory: true)
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let config = URLSessionConfiguration.default
        config.waitsForConnectivity = true // trou de réseau : on attend qu'il revienne
        config.timeoutIntervalForRequest = 60
        config.timeoutIntervalForResource = 20 * 60
        config.requestCachePolicy = .reloadIgnoringLocalCacheData
        config.urlCache = nil
        session = URLSession(configuration: config)
        count = UserDefaults.standard.object(forKey: Self.countKey) as? Int ?? 2
        for f in (try? FileManager.default.contentsOfDirectory(at: dir, includingPropertiesForKeys: nil)) ?? [] {
            if f.pathExtension == "part" {
                try? FileManager.default.removeItem(at: f)
            } else {
                files[f.deletingPathExtension().lastPathComponent] = f
            }
        }
    }

    /// Fichier préchargé d'un titre, s'il est complet : à la qualité du réseau en cours, sinon à
    /// l'autre (préchargé en Wi-Fi, lu en voiture).
    func localURL(_ t: Track) -> URL? {
        if let f = kept?(t) { return f }
        for k in keys(t) {
            guard let f = files[k] else { continue }
            if FileManager.default.fileExists(atPath: f.path) { return f }
            files[k] = nil
        }
        return nil
    }

    /// Nouvelle fenêtre : titre en cours et titres à suivre, dans l'ordre de lecture.
    func update(current: Track?, upcoming: [Track]) {
        if let c = current {
            recent.removeAll { $0.uid == c.uid }
            recent.append(c)
            if recent.count > Self.keepRecent + 1 { recent.removeFirst(recent.count - Self.keepRecent - 1) }
        }
        // Téléphone chaud : seulement le titre suivant, les autres viendront à leur tour.
        var next = Array(upcoming.prefix(Energy.shared.strain == .hot ? 1 : count))
        // Le titre en cours aussi, après les suivants : y revenir (« précédent », choix dans la
        // file, répétition) le relit depuis l'iPhone, sans redemander de conversion au serveur.
        // Jamais s'il faudrait une conversion Plex : elle gênerait celle du flux en cours.
        if count > 0, let c = current, !next.contains(where: { $0.uid == c.uid }), !core.downloadConverts(track: c) {
            next.append(c)
        }
        guard next.map(\.uid) != wanted.map(\.uid) || worker == nil else {
            evict()
            return
        }
        wanted = next
        evict()
        restart()
    }

    /// Supprime tous les fichiers préchargés (préchargement coupé, déconnexion).
    func purge() {
        worker?.cancel()
        worker = nil
        wanted = []
        recent = []
        files = [:]
        try? FileManager.default.removeItem(at: dir)
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    }

    // MARK: - Interne

    /// Clé de fichier : titre et qualité (changer de débit invalide les fichiers convertis).
    private func key(_ t: Track, _ bitrate: UInt32) -> String {
        let raw = "\(t.uid)#\(bitrate)"
        return SHA256.hash(data: Data(raw.utf8)).prefix(16).map { String(format: "%02x", $0) }.joined()
    }

    /// Clés possibles d'un titre : qualité du réseau en cours d'abord, puis l'autre.
    private func keys(_ t: Track) -> [String] {
        let p = core.preferences(), active = core.activeBitrate()
        let other = active == p.maxBitrate ? p.maxBitrateCellular ?? active : p.maxBitrate
        return (active == other ? [active] : [active, other]).map { key(t, $0) }
    }

    /// Garde les titres voulus et les derniers joués ; supprime le reste.
    private func evict() {
        let keep = Set((wanted + recent).flatMap(keys))
        for (k, f) in files where !keep.contains(k) {
            try? FileManager.default.removeItem(at: f)
            files[k] = nil
        }
    }

    private func restart() {
        worker?.cancel()
        let list = wanted
        guard count > 0, !list.isEmpty else {
            worker = nil
            return
        }
        worker = Task { [weak self] in
            for t in list {
                guard let self, !Task.isCancelled else { return }
                if self.localURL(t) != nil || (self.failures[t.uid] ?? 0) >= 2 { continue }
                do {
                    try await self.download(t)
                    self.onReady?(t.uid)
                } catch is CancellationError {
                    return
                } catch {
                    if (error as? URLError)?.code == .cancelled { return }
                    self.failures[t.uid, default: 0] += 1
                }
            }
        }
    }

    /// Fichier Ogg (Opus d'origine) ? Reconnu à sa signature « OggS ».
    nonisolated static func isOgg(_ url: URL) -> Bool {
        guard let h = try? FileHandle(forReadingFrom: url) else { return false }
        defer { try? h.close() }
        return (try? h.read(upToCount: 4)) == Data("OggS".utf8)
    }

    private func download(_ t: Track) async throws {
        let s = try await core.downloadSource(track: t)
        guard let url = URL(string: s.url) else { throw URLError(.badURL) }
        var req = URLRequest(url: url)
        for (k, v) in s.headers { req.setValue(v, forHTTPHeaderField: k) }
        let (tmp, resp) = try await session.download(for: req)
        try Task.checkCancellation()
        guard let http = resp as? HTTPURLResponse, (200..<300).contains(http.statusCode) else {
            try? FileManager.default.removeItem(at: tmp)
            throw URLError(.badServerResponse)
        }
        // Extension d'après le type annoncé (AVFoundation reconnaît le format par elle), sinon
        // d'après l'adresse (fichier d'origine Plex), sinon MP3 (conversion).
        let ext = http.mimeType.flatMap { UTType(mimeType: $0) }.flatMap { $0.conforms(to: .audio) ? $0.preferredFilenameExtension : nil }
            ?? (url.pathExtension.isEmpty || url.pathExtension == "view" ? nil : url.pathExtension)
            ?? "mp3"
        let k = key(t, core.activeBitrate())
        var dest = dir.appendingPathComponent("\(k).\(ext)")
        try? FileManager.default.removeItem(at: dest)
        if Self.isOgg(tmp) {
            // Opus d'origine : recopié dans un CAF, hors du fil principal (quelques Mo à lire).
            let ogg = dir.appendingPathComponent("\(k).ogg.part")
            try? FileManager.default.removeItem(at: ogg)
            try FileManager.default.moveItem(at: tmp, to: ogg)
            dest = dir.appendingPathComponent("\(k).caf")
            let (src, dst) = (ogg.path, dest.path)
            defer { try? FileManager.default.removeItem(at: ogg) }
            try await Task.detached(priority: .utility) { try oggOpusToCaf(src: src, dst: dst) }.value
            if Task.isCancelled {
                try? FileManager.default.removeItem(at: dest)
                throw CancellationError()
            }
        } else {
            try FileManager.default.moveItem(at: tmp, to: dest)
        }
        // Encore voulu ? (la file a pu changer pendant le téléchargement)
        guard (wanted + recent).contains(where: { keys($0).contains(k) }) else {
            try? FileManager.default.removeItem(at: dest)
            return
        }
        files[k] = dest
    }
}
