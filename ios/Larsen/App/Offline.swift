// Hors ligne : titres, films et épisodes gardés sur l'iPhone. La liste, les noms de fichiers et les
// règles sont dans le cœur (offline.rs) ; ici, la file de téléchargement.
//
// Un fichier lisible tel quel est confié à iOS (URLSession en arrière-plan) : il continue app
// fermée. Une vidéo à convertir est reçue segment par segment par le cœur, tant que l'app est
// ouverte ; interrompue, elle reprend où elle en était.

import Foundation
import Observation
import UIKit
import UniformTypeIdentifiers

@MainActor
@Observable
final class Offline {
    /// Pourquoi la file n'avance pas.
    enum Hold: Equatable {
        case paused, network, wifi, cap, space

        var label: String {
            switch self {
            case .paused: "En pause"
            case .network: "En attente du réseau"
            case .wifi: "En attente du Wi-Fi"
            case .cap: "Plafond atteint : augmentez-le ou supprimez des éléments"
            case .space: "Plus assez de place sur l'iPhone"
            }
        }
    }

    static let capChoices = [5, 10, 20, 50, 100, 200, 0]
    private static let gigabyte: Double = 1_000_000_000

    private(set) var entries: [OfflineEntry] = []
    /// Avancement du téléchargement en cours (clé → 0…1).
    private(set) var progress: [String: Double] = [:]
    private(set) var hold: Hold?
    private(set) var current: String?
    var paused = UserDefaults.standard.bool(forKey: "larsen.offline.paused") {
        didSet { save(paused, "larsen.offline.paused") }
    }
    /// Plafond en Go ; 0 : aucun.
    var cap = UserDefaults.standard.object(forKey: "larsen.offline.cap") as? Int ?? 20 {
        didSet { save(cap, "larsen.offline.cap") }
    }
    var wifiOnly = UserDefaults.standard.object(forKey: "larsen.offline.wifi") as? Bool ?? true {
        didSet { save(wifiOnly, "larsen.offline.wifi") }
    }
    /// Plafond de débit des vidéos ; 0 : originale.
    var videoKbps = UserDefaults.standard.integer(forKey: "larsen.offline.video") {
        didSet { save(videoKbps, "larsen.offline.video") }
    }

    @ObservationIgnored private let core: LarsenCore
    @ObservationIgnored private let dir: URL
    @ObservationIgnored private let transfer: BackgroundTransfer
    @ObservationIgnored private var worker: Task<Void, Never>?
    @ObservationIgnored private var byUID: [String: OfflineEntry] = [:]

    var used: UInt64 { entries.reduce(0) { $0 + $1.bytes } }
    var waiting: [OfflineEntry] { entries.filter { $0.file.isEmpty } }

    init(core: LarsenCore) {
        self.core = core
        var url = URL(fileURLWithPath: core.offlineDir(), isDirectory: true)
        // Re-téléchargeable : hors de la sauvegarde iCloud.
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try? url.setResourceValues(values)
        dir = url
        transfer = BackgroundTransfer(dir: url)
        reload()
        transfer.onProgress = { [weak self] key, p in self?.progress[key] = p }
        transfer.onDone = { [weak self] key, file, bytes in await self?.finish(key, file, bytes) }
        Task {
            await transfer.reconnect()
            start()
        }
    }

    // MARK: - Ce qui est gardé

    func reload() {
        entries = core.offlineEntries()
        byUID = [:]
        for e in entries {
            if let t = e.track { byUID[t.uid] = e }
            for c in e.video?.copies ?? [] { byUID[c.uid] = e }
        }
    }

    func entry(_ t: Track) -> OfflineEntry? { byUID[t.uid] }
    func entry(_ v: VideoEntry) -> OfflineEntry? { v.copies.lazy.compactMap { self.byUID[$0.uid] }.first }
    func hasGroup(_ id: String) -> Bool { entries.contains { $0.groups.contains { $0.id == id } } }

    private func path(_ e: OfflineEntry) -> URL? {
        guard !e.file.isEmpty else { return nil }
        let f = dir.appendingPathComponent(e.key).appendingPathComponent(e.file)
        return FileManager.default.fileExists(atPath: f.path) ? f : nil
    }

    func file(_ t: Track) -> URL? { entry(t).flatMap(path) }

    /// Vidéo prête à lire sans réseau.
    func ready(_ v: VideoEntry) -> OfflineEntry? { entry(v).flatMap { path($0) == nil || $0.version == nil ? nil : $0 } }

    /// Adresse à donner à AVPlayer si cette version, avec ces pistes, est sur l'iPhone.
    func url(_ version: VideoVersion, audio: Int64?, subtitle: Int64?) async -> URL? {
        guard let e = byUID[version.copy.uid], let v = e.version, let file = path(e),
              v.copy.uid == version.copy.uid, v.partId == version.partId, e.audio == audio, e.subtitle == subtitle else { return nil }
        return file.pathExtension == "m3u8" ? await LocalServer.shared.url(for: file) : file
    }

    // MARK: - Demandes

    func add(_ tracks: [Track], group: OfflineGroup? = nil) { added(core.offlineAdd(tracks: tracks, videos: [], group: group)) }
    func add(_ videos: [VideoEntry], group: OfflineGroup? = nil) { added(core.offlineAdd(tracks: [], videos: videos, group: group)) }

    private func added(_: UInt32) {
        reload()
        start()
    }

    func remove(_ e: OfflineEntry) {
        core.offlineRemove(key: e.key)
        removed()
    }

    func removeGroup(_ id: String) {
        core.offlineRemoveGroup(id: id)
        removed()
    }

    func removeAll() {
        core.offlineRemoveAll()
        removed()
    }

    private func removed() {
        reload()
        let keys = Set(entries.map(\.key))
        transfer.cancel { !keys.contains($0) }
        progress = progress.filter { keys.contains($0.key) }
        start()
    }

    func retry(_ e: OfflineEntry? = nil) {
        for x in entries where !x.error.isEmpty && (e == nil || x.key == e?.key) { core.offlineFailed(key: x.key, error: "") }
        reload()
        start()
    }

    private func save(_ v: Any, _ key: String) {
        UserDefaults.standard.set(v, forKey: key)
        if blocked != nil { suspend() } else { start() }
    }

    // MARK: - File

    private var blocked: Hold? {
        let n = NetworkKind.shared
        if paused { return .paused }
        if !n.online { return .network }
        return wifiOnly && n.cellular ? .wifi : nil
    }

    /// Réseau ou réglage changé.
    func networkChanged() {
        if blocked != nil { suspend() } else { start() }
    }

    private func suspend() {
        hold = waiting.isEmpty ? nil : blocked
        core.offlineStop()
        // Les transferts confiés à iOS attendent d'eux-mêmes le bon réseau ; la pause les arrête.
        if paused { transfer.cancel { _ in true } }
    }

    func start() {
        hold = nil
        guard worker == nil else { return }
        worker = Task {
            while let e = entries.first(where: { $0.file.isEmpty && $0.error.isEmpty }) {
                if let b = blocked { hold = b; break }
                current = e.key
                do {
                    guard try await download(e) else { break }
                } catch {
                    reload()
                    // Coupure, pause ou suppression : l'élément attend, sans être en échec.
                    if blocked == nil, entries.contains(where: { $0.key == e.key && $0.file.isEmpty }) {
                        core.offlineFailed(key: e.key, error: describe(error))
                    }
                }
                progress[e.key] = nil
                reload()
            }
            current = nil
            worker = nil
        }
    }

    /// Place disponible ? Sinon la file s'arrête, et dit pourquoi.
    private func fits(_ bytes: UInt64) -> Bool {
        let free = (try? dir.resourceValues(forKeys: [.volumeAvailableCapacityForImportantUsageKey]).volumeAvailableCapacityForImportantUsage) ?? 0
        if free > 0, UInt64(free) < bytes + 1_000_000_000 {
            hold = .space
        } else if !offlineFits(used: used, next: bytes, cap: UInt64(Double(cap) * Self.gigabyte)) {
            hold = .cap
        }
        return hold == nil
    }

    /// Faux : plus de place, la file s'arrête.
    private func download(_ e: OfflineEntry) async throws -> Bool {
        if transfer.isRunning(e.key) {
            try await transfer.wait(e.key)
            return true
        }
        if let t = e.track {
            guard fits(t.durationMs / 8 * UInt64(t.bitrate)) else { return false }
            if let a = t.artwork { _ = await ArtworkLoader.shared.image(a, size: 400) }
            try await transfer.fetch(e.key, try await core.downloadSource(track: t), cellular: !wifiOnly)
            return true
        }
        guard let v = e.video else { return true }
        let kbps = UInt32(clamping: videoKbps)
        let source = try await core.offlinePrepare(key: e.key, maxKbps: kbps)
        guard fits(source.bytes) else { return false }
        for a in [v.item.poster, v.item.backdrop].compactMap({ $0 }) { _ = await ArtworkLoader.shared.image(a, size: 600) }
        if let s = source.stream {
            try await transfer.fetch(e.key, s, cellular: !wifiOnly)
        } else {
            try await convert(e.key, kbps)
        }
        return true
    }

    private func convert(_ key: String, _ kbps: UInt32) async throws {
        // Quelques minutes de sursis quand l'app passe en arrière-plan.
        let grace = UIApplication.shared.beginBackgroundTask(withName: "Hors ligne")
        var done: UInt64 = 0
        let watch = Task {
            while !Task.isCancelled {
                if let p = core.offlineProgress(key: key), p.total > 0 {
                    done = p.done
                    progress[key] = Double(p.done) / Double(p.total)
                }
                try? await Task.sleep(for: .seconds(1))
            }
        }
        defer {
            watch.cancel()
            UIApplication.shared.endBackgroundTask(grace)
        }
        var before: UInt64 = 0
        while true {
            do {
                return try await core.offlineConvert(key: key, maxKbps: kbps)
            } catch {
                // Coupée après avoir avancé (app suspendue, réseau) : on reprend.
                guard blocked == nil, done > before, entries.contains(where: { $0.key == key }) else { throw error }
                before = done
            }
        }
    }

    /// Fichier reçu : l'Opus est recopié sans perte dans un CAF qu'AVPlayer lit.
    private func finish(_ key: String, _ file: String, _ bytes: UInt64) async {
        var (file, bytes) = (file, bytes)
        let folder = dir.appendingPathComponent(key)
        let src = folder.appendingPathComponent(file)
        if Prefetcher.isOgg(src) {
            let dst = folder.appendingPathComponent("audio.caf")
            let (a, b) = (src.path, dst.path)
            do {
                try await Task.detached(priority: .utility) { try oggOpusToCaf(src: a, dst: b) }.value
            } catch {
                core.offlineFailed(key: key, error: describe(error))
                reload()
                return
            }
            try? FileManager.default.removeItem(at: src)
            file = "audio.caf"
            bytes = UInt64((try? dst.resourceValues(forKeys: [.fileSizeKey]).fileSize) ?? 0)
        }
        core.offlineDone(key: key, file: file, bytes: bytes)
        reload()
    }
}

/// Transferts confiés à iOS : ils continuent app en arrière-plan ou fermée. L'étiquette d'une tâche
/// est le dossier de l'élément ; le fichier y est posé dès sa réception.
final class BackgroundTransfer: NSObject, URLSessionDownloadDelegate, @unchecked Sendable {
    static let identifier = "com.jussetain.larsen.offline"
    /// Rendu à iOS quand il a réveillé l'app pour la fin des transferts (AppDelegate).
    @MainActor static var wakeHandler: (() -> Void)?

    @MainActor var onProgress: ((String, Double) -> Void)?
    @MainActor var onDone: ((String, String, UInt64) async -> Void)?
    private let dir: URL
    private var session: URLSession!
    @MainActor private var tasks: [String: URLSessionDownloadTask] = [:]
    @MainActor private var waiters: [String: CheckedContinuation<Void, Error>] = [:]
    /// Résultat du déplacement, posé par le délégué avant la fin de la tâche.
    private let lock = NSLock()
    private var moved: [Int: Result<(String, UInt64), Error>] = [:]

    init(dir: URL) {
        self.dir = dir
        super.init()
        let c = URLSessionConfiguration.background(withIdentifier: Self.identifier)
        c.isDiscretionary = false
        c.sessionSendsLaunchEvents = true
        c.urlCache = nil
        session = URLSession(configuration: c, delegate: self, delegateQueue: nil)
    }

    /// Transferts lancés avant la fermeture de l'app.
    @MainActor func reconnect() async {
        for case let t as URLSessionDownloadTask in await session.allTasks {
            if let k = t.taskDescription, t.state == .running || t.state == .suspended { tasks[k] = t }
        }
    }

    @MainActor func isRunning(_ key: String) -> Bool { tasks[key] != nil }

    @MainActor func wait(_ key: String) async throws {
        guard tasks[key] != nil else { return }
        try await withCheckedThrowingContinuation { waiters[key] = $0 }
    }

    @MainActor func fetch(_ key: String, _ s: StreamInfo, cellular: Bool) async throws {
        guard let url = URL(string: s.url) else { throw URLError(.badURL) }
        var r = URLRequest(url: url)
        for (k, v) in s.headers { r.setValue(v, forHTTPHeaderField: k) }
        r.allowsCellularAccess = cellular
        let t = session.downloadTask(with: r)
        t.taskDescription = key
        tasks[key] = t
        t.resume()
        try await wait(key)
    }

    @MainActor func cancel(_ which: (String) -> Bool) {
        for (k, t) in tasks where which(k) { t.cancel() }
    }

    func urlSession(_: URLSession, downloadTask t: URLSessionDownloadTask, didWriteData _: Int64, totalBytesWritten n: Int64, totalBytesExpectedToWrite total: Int64) {
        guard total > 0, let k = t.taskDescription else { return }
        Task { @MainActor in self.onProgress?(k, Double(n) / Double(total)) }
    }

    func urlSession(_: URLSession, downloadTask t: URLSessionDownloadTask, didFinishDownloadingTo tmp: URL) {
        // Le fichier temporaire disparaît au retour de cette fonction.
        let r = Result { () throws -> (String, UInt64) in
            guard let k = t.taskDescription, let http = t.response as? HTTPURLResponse else { throw URLError(.badServerResponse) }
            guard (200..<300).contains(http.statusCode) else { throw CoreError.Failure(message: "Le serveur a répondu \(http.statusCode).") }
            let type = http.mimeType.flatMap { UTType(mimeType: $0) }
            if type?.conforms(to: .text) == true || type?.conforms(to: .json) == true { throw CoreError.Failure(message: "Réponse inattendue du serveur.") }
            let known = type.flatMap { $0.conforms(to: .audiovisualContent) ? $0.preferredFilenameExtension : nil }
            let ext = (t.originalRequest?.url?.pathExtension).flatMap { $0.isEmpty || $0 == "view" || $0.count > 5 ? nil : $0 }
            let folder = dir.appendingPathComponent(k)
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            let dest = folder.appendingPathComponent("media.\(known ?? ext ?? "mp4")")
            try? FileManager.default.removeItem(at: dest)
            try FileManager.default.moveItem(at: tmp, to: dest)
            return (dest.lastPathComponent, UInt64(try dest.resourceValues(forKeys: [.fileSizeKey]).fileSize ?? 0))
        }
        lock.withLock { moved[t.taskIdentifier] = r }
    }

    func urlSession(_: URLSession, task t: URLSessionTask, didCompleteWithError error: Error?) {
        let r = lock.withLock { moved.removeValue(forKey: t.taskIdentifier) }
        guard let k = t.taskDescription else { return }
        Task { @MainActor in
            var failure = error
            switch r {
            case .success(let f)? where error == nil: await onDone?(k, f.0, f.1)
            case .failure(let e)?: failure = failure ?? e
            default: break
            }
            tasks[k] = nil
            let w = waiters.removeValue(forKey: k)
            if let failure { w?.resume(throwing: failure) } else { w?.resume() }
        }
    }

    func urlSessionDidFinishEvents(forBackgroundURLSession _: URLSession) {
        Task { @MainActor in
            // Le temps de confier le téléchargement suivant à iOS.
            try? await Task.sleep(for: .seconds(8))
            Self.wakeHandler?()
            Self.wakeHandler = nil
        }
    }
}
