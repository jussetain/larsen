// Hors ligne : titres, films et épisodes gardés sur l'iPhone. La liste, les noms de fichiers et les
// règles sont dans le cœur (offline.rs) ; ici, la file de téléchargement.
//
// Un fichier est confié à iOS (URLSession en arrière-plan) : il continue app fermée. Une vidéo que
// l'iPhone ne lit pas est convertie par Plex dans sa file de téléchargement ; tant qu'elle n'est pas
// prête, le serveur répond 503 et iOS retente à l'heure qu'il indique. Serveur sans cette file :
// le cœur reçoit la conversion segment par segment, app ouverte, et reprend où il en était.

import AVFoundation
import Foundation
import Observation
import UIKit
import UniformTypeIdentifiers

@MainActor
@Observable
final class Offline {
    /// Pourquoi la file n'avance pas.
    enum Hold: Equatable {
        case paused, network, wifi, hot, saving, cap, space

        var label: String {
            switch self {
            case .paused: "En pause"
            case .network: "En attente du réseau"
            case .wifi: "En attente du Wi-Fi"
            case .hot: "En attente : l'iPhone est chaud"
            case .saving: "En attente : économie d'énergie (reprend sur secteur)"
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
    /// Conversions attendues du serveur : `progress` est alors leur avancement.
    private(set) var converting: Set<String> = []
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
    /// Conversions refusées par le serveur pendant l'attente : à reprendre autrement.
    @ObservationIgnored private var refused: Set<String> = []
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
        transfer.onProgress = { [weak self] key, n, total in
            guard let self else { return }
            // Taille réelle enfin connue (conversion) : la place est revérifiée.
            if self.progress[key] == nil || self.converting.contains(key), !self.fits(total) {
                self.transfer.cancel { $0 == key }
                return
            }
            self.converting.remove(key)
            self.progress[key] = Double(n) / Double(total)
        }
        transfer.onDone = { [weak self] key, file, bytes in await self?.finish(key, file, bytes) }
        Task {
            await transfer.reconnect()
            transfer.forget(except: Set(entries.map(\.key)))
            // Réveillée par la fin d'un transfert, l'app en reçoit d'abord le résultat.
            try? await Task.sleep(for: .seconds(1))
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
        transfer.forget(except: keys)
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
        if wifiOnly, n.cellular { return .wifi }
        switch Energy.shared.strain {
        case .hot: return .hot
        case .saving: return .saving
        case nil: return nil
        }
    }

    /// Réseau, réglage, chaleur ou économie d'énergie changés.
    func networkChanged() {
        if blocked != nil { suspend() } else { start() }
    }

    private func suspend() {
        hold = waiting.isEmpty ? nil : blocked
        core.offlineStop()
        // Les transferts confiés à iOS attendent d'eux-mêmes le bon réseau ; la pause les arrête.
        // Ce qui est déjà reçu est gardé : la suite reprendra là, si le serveur le permet.
        if paused { transfer.pause() }
    }

    func start() {
        hold = nil
        guard worker == nil else { return }
        worker = Task {
            while let e = entries.first(where: { $0.file.isEmpty && $0.error.isEmpty }) {
                if let b = blocked { hold = b; break }
                current = e.key
                var again = false
                do {
                    guard try await download(e) else { break }
                } catch {
                    reload()
                    again = refused.remove(e.key) != nil
                    // Plus de place : l'élément attend.
                    if hold == .cap || hold == .space {
                        progress[e.key] = nil
                        converting.remove(e.key)
                        break
                    }
                    // Coupure, pause ou suppression : l'élément attend, sans être en échec.
                    if !again, blocked == nil, entries.contains(where: { $0.key == e.key && $0.file.isEmpty }) {
                        core.offlineFailed(key: e.key, error: describe(error))
                    }
                }
                progress[e.key] = nil
                converting.remove(e.key)
                reload()
            }
            current = nil
            worker = nil
        }
    }

    /// Place disponible ? Sinon la file s'arrête, et dit pourquoi.
    private func fits(_ bytes: UInt64) -> Bool {
        let free = (try? dir.resourceValues(forKeys: [.volumeAvailableCapacityForImportantUsageKey]).volumeAvailableCapacityForImportantUsage) ?? 0
        switch offlineSpace(used: used, next: bytes, cap: UInt64(Double(cap) * Self.gigabyte), free: free > 0 ? UInt64(free) : nil) {
        case .cap: hold = .cap
        case .disk: hold = .space
        case nil: return true
        }
        return false
    }

    /// Faux : plus de place, la file s'arrête.
    private func download(_ e: OfflineEntry) async throws -> Bool {
        if transfer.isRunning(e.key) {
            let watch = follow(e.key)
            defer { watch.cancel() }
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
        reload()
        guard fits(source.bytes) else { return false }
        guard entries.contains(where: { $0.key == e.key && $0.file.isEmpty }) else { return true }
        for a in [v.item.poster, v.item.backdrop].compactMap({ $0 }) { _ = await ArtworkLoader.shared.image(a, size: 600) }
        if let s = source.stream {
            let watch = follow(e.key)
            defer { watch.cancel() }
            try await transfer.fetch(e.key, s, cellular: !wifiOnly)
        } else {
            try await convert(e.key, kbps)
        }
        return true
    }

    /// App ouverte, le serveur est interrogé pendant qu'il convertit : avancement, et téléchargement
    /// dès que c'est prêt plutôt qu'à l'heure confiée à iOS.
    private func follow(_ key: String) -> Task<Void, Never> {
        Task {
            while !Task.isCancelled {
                if transfer.isDelayed(key) {
                    switch await core.offlineConversion(key: key) {
                    case .running(let p)?:
                        converting.insert(key)
                        progress[key] = p
                    case .ready?:
                        if let s = try? await core.offlinePrepare(key: key, maxKbps: UInt32(clamping: videoKbps)).stream, !Task.isCancelled {
                            transfer.restart(key, s, cellular: !wifiOnly)
                        }
                    case .failed?:
                        refused.insert(key)
                        transfer.cancel { $0 == key }
                    case nil: break
                    }
                }
                // Écran éteint (musique en cours), personne ne regarde l'avancement.
                try? await Task.sleep(for: .seconds(UIApplication.shared.applicationState == .background ? 30 : 4))
            }
        }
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
        if entries.first(where: { $0.key == key })?.video != nil,
           await (try? AVURLAsset(url: folder.appendingPathComponent(file)).load(.isPlayable)) != true {
            try? FileManager.default.removeItem(at: folder.appendingPathComponent(file))
            if !core.offlineUnreadable(key: key) { core.offlineFailed(key: key, error: "Le fichier reçu n'est pas lisible sur l'iPhone.") }
            reload()
            return
        }
        core.offlineDone(key: key, file: file, bytes: bytes)
        reload()
    }

    /// Éléments prêts dont toutes les copies viennent de cette source.
    func kept(from source: String) -> [OfflineEntry] {
        let keys = Set(core.offlineFrom(sourceId: source))
        return entries.filter { keys.contains($0.key) && !$0.file.isEmpty }
    }

    /// Source sur le point d'être retirée : ses téléchargements en attente partent, et ses fichiers
    /// si la personne l'a choisi. À appeler avant le retrait.
    func leaving(_ source: String, deleteFiles: Bool) {
        let keys = Set(core.offlineFrom(sourceId: source))
        for e in entries where keys.contains(e.key) && (deleteFiles || e.file.isEmpty) { core.offlineRemove(key: e.key) }
        removed()
    }
}

/// Transferts confiés à iOS : ils continuent app en arrière-plan ou fermée. L'étiquette d'une tâche
/// est le dossier de l'élément ; le fichier y est posé dès sa réception.
final class BackgroundTransfer: NSObject, URLSessionDownloadDelegate, @unchecked Sendable {
    static let identifier = "com.jussetain.larsen.offline"
    /// Rendu à iOS quand il a réveillé l'app pour la fin des transferts (AppDelegate).
    @MainActor static var wakeHandler: (() -> Void)?

    @MainActor var onProgress: ((String, UInt64, UInt64) -> Void)?
    @MainActor var onDone: ((String, String, UInt64) async -> Void)?
    private let dir: URL
    private var session: URLSession!
    @MainActor private var tasks: [String: URLSessionDownloadTask] = [:]
    @MainActor private var waiters: [String: CheckedContinuation<Void, Error>] = [:]
    /// Tâches qu'iOS relancera plus tard : le serveur convertit encore.
    @MainActor private var delayed: Set<String> = []
    @MainActor private let saved = ResumeStore()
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
            guard let k = t.taskDescription, t.state == .running || t.state == .suspended else { continue }
            tasks[k] = t
            if t.earliestBeginDate != nil, t.countOfBytesReceived == 0 { delayed.insert(k) }
        }
    }

    @MainActor func isRunning(_ key: String) -> Bool { tasks[key] != nil }

    @MainActor func wait(_ key: String) async throws {
        guard tasks[key] != nil else { return }
        try await withCheckedThrowingContinuation { waiters[key] = $0 }
    }

    @MainActor func isDelayed(_ key: String) -> Bool { delayed.contains(key) }

    @MainActor func fetch(_ key: String, _ s: StreamInfo, cellular: Bool) async throws {
        guard let r = Self.request(s, cellular: cellular) else { throw URLError(.badURL) }
        guard let kept = saved.take(key, url: s.url, cellular: cellular) else {
            launch(key, r)
            return try await wait(key)
        }
        do {
            begin(key, session.downloadTask(withResumeData: kept))
            try await wait(key)
        } catch let e where !Self.stopped(e) && tasks[key] == nil {
            // Fichier changé, début perdu ou serveur sans reprise : du début, une fois. Simple coupure
            // (nouvelle reprise gardée) : le prochain essai continuera.
            guard NetworkKind.shared.online, !saved.has(key) else { throw e }
            launch(key, r)
            try await wait(key)
        }
    }

    /// Remplace la tâche en attente ; `wait` suit la nouvelle.
    @MainActor func restart(_ key: String, _ s: StreamInfo, cellular: Bool) {
        guard let old = tasks[key], let r = Self.request(s, cellular: cellular) else { return }
        launch(key, r)
        old.cancel()
    }

    @MainActor private func launch(_ key: String, _ r: URLRequest, after delay: TimeInterval? = nil) {
        begin(key, session.downloadTask(with: r), after: delay)
    }

    @MainActor private func begin(_ key: String, _ t: URLSessionDownloadTask, after delay: TimeInterval? = nil) {
        t.taskDescription = key
        t.earliestBeginDate = delay.map { Date(timeIntervalSinceNow: $0) }
        tasks[key] = t
        if delay == nil { delayed.remove(key) } else { delayed.insert(key) }
        t.resume()
    }

    private static func stopped(_ e: Error) -> Bool { (e as? URLError)?.code == .cancelled }

    /// Arrête tout en gardant de quoi reprendre chaque fichier où il en était (iOS n'en donne le
    /// moyen que si le serveur accepte les plages et date son fichier).
    @MainActor func pause() {
        for (k, t) in tasks {
            guard let r = t.originalRequest, let url = r.url?.absoluteString else { t.cancel(); continue }
            let cellular = t.currentRequest?.allowsCellularAccess ?? r.allowsCellularAccess
            t.cancel { data in
                guard let data else { return }
                Task { @MainActor in self.saved.keep(k, data, url: url, cellular: cellular) }
            }
        }
    }

    /// Oublie les reprises des éléments qui ne sont plus demandés.
    @MainActor func forget(except keys: Set<String>) { saved.forget(except: keys) }

    private static func request(_ s: StreamInfo, cellular: Bool) -> URLRequest? {
        guard let url = URL(string: s.url) else { return nil }
        var r = URLRequest(url: url)
        for (k, v) in s.headers { r.setValue(v, forHTTPHeaderField: k) }
        r.allowsCellularAccess = cellular
        return r
    }

    /// « Pas encore prêt » : délai avant de redemander, borné (-1 ou absent : inconnu).
    struct Later: Error, Equatable {
        let seconds: TimeInterval
        init(retryAfter: String?) {
            let s = retryAfter.flatMap(TimeInterval.init) ?? -1
            seconds = s < 0 ? 60 : min(max(s, 10), 600)
        }
    }

    /// Taille annoncée du fichier entier, reprise après coupure comprise.
    static func announced(_ r: HTTPURLResponse) -> Int64? {
        if r.statusCode == 206 { return r.value(forHTTPHeaderField: "Content-Range")?.split(separator: "/").last.flatMap { Int64($0) } }
        return r.expectedContentLength > 0 ? r.expectedContentLength : nil
    }

    @MainActor func cancel(_ which: (String) -> Bool) {
        for (k, t) in tasks where which(k) { t.cancel() }
    }

    func urlSession(_: URLSession, downloadTask t: URLSessionDownloadTask, didWriteData _: Int64, totalBytesWritten n: Int64, totalBytesExpectedToWrite total: Int64) {
        guard total > 0, let k = t.taskDescription else { return }
        let id = t.taskIdentifier
        guard (t.response as? HTTPURLResponse).map({ (200..<300).contains($0.statusCode) }) ?? true else { return }
        Task { @MainActor in
            guard self.tasks[k]?.taskIdentifier == id else { return }
            self.delayed.remove(k)
            self.onProgress?(k, UInt64(n), UInt64(total))
        }
    }

    func urlSession(_: URLSession, downloadTask t: URLSessionDownloadTask, didFinishDownloadingTo tmp: URL) {
        // Le fichier temporaire disparaît au retour de cette fonction.
        let r = Result { () throws -> (String, UInt64) in
            guard let k = t.taskDescription, let http = t.response as? HTTPURLResponse else { throw URLError(.badServerResponse) }
            if http.statusCode == 503 { throw Later(retryAfter: http.value(forHTTPHeaderField: "Retry-After")) }
            guard (200..<300).contains(http.statusCode) else { throw CoreError.Failure(message: "Le serveur a répondu \(http.statusCode).") }
            let type = http.mimeType.flatMap { UTType(mimeType: $0) }
            if type?.conforms(to: .text) == true || type?.conforms(to: .json) == true { throw CoreError.Failure(message: "Réponse inattendue du serveur.") }
            let known = type.flatMap { $0.conforms(to: .audiovisualContent) ? $0.preferredFilenameExtension : nil }
            let ext = (t.originalRequest?.url?.pathExtension).flatMap { $0.isEmpty || $0 == "view" || $0.count > 5 ? nil : $0 }
            let size = Int64(try tmp.resourceValues(forKeys: [.fileSizeKey]).fileSize ?? 0)
            guard size > 0, Self.announced(http).map({ $0 == size }) ?? true else { throw CoreError.Failure(message: "Fichier incomplet : réessayez.") }
            let folder = dir.appendingPathComponent(k)
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            let dest = folder.appendingPathComponent("media.\(known ?? ext ?? "mp4")")
            try? FileManager.default.removeItem(at: dest)
            try FileManager.default.moveItem(at: tmp, to: dest)
            return (dest.lastPathComponent, UInt64(size))
        }
        lock.withLock { moved[t.taskIdentifier] = r }
    }

    func urlSession(_: URLSession, task t: URLSessionTask, didCompleteWithError error: Error?) {
        let r = lock.withLock { moved.removeValue(forKey: t.taskIdentifier) }
        guard let k = t.taskDescription else { return }
        let id = t.taskIdentifier
        Task { @MainActor in
            // Tâche remplacée par `restart`.
            if let now = tasks[k], now.taskIdentifier != id { return }
            if case .failure(let e)? = r, let later = e as? Later, var request = t.originalRequest {
                request.allowsCellularAccess = t.currentRequest?.allowsCellularAccess ?? request.allowsCellularAccess
                launch(k, request, after: later.seconds)
                return
            }
            var failure = error
            // Coupure : iOS peut avoir gardé le début du fichier.
            if let u = error as? URLError, u.code != .cancelled, let data = u.downloadTaskResumeData, let q = t.originalRequest, let url = q.url?.absoluteString {
                saved.keep(k, data, url: url, cellular: t.currentRequest?.allowsCellularAccess ?? q.allowsCellularAccess)
            }
            switch r {
            case .success(let f)? where error == nil: await onDone?(k, f.0, f.1)
            case .failure(let e)?: failure = failure ?? e
            default: break
            }
            tasks[k] = nil
            delayed.remove(k)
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

/// De quoi reprendre un téléchargement arrêté, app fermée comprise. Ces données d'iOS contiennent
/// la requête, donc le jeton du serveur : elles vont au Trousseau, jamais dans un fichier.
@MainActor
final class ResumeStore {
    private struct Kept: Codable {
        let url: String
        let cellular: Bool
        let data: Data
    }

    private let store: SecretStore
    private let list: UserDefaults
    private static let index = "larsen.offline.resume"

    init(store: SecretStore = KeychainStore(), list: UserDefaults = .standard) {
        (self.store, self.list) = (store, list)
    }

    private var keys: [String] {
        get { list.stringArray(forKey: Self.index) ?? [] }
        set { list.set(newValue, forKey: Self.index) }
    }

    func keep(_ key: String, _ data: Data, url: String, cellular: Bool) {
        guard let v = try? JSONEncoder().encode(Kept(url: url, cellular: cellular, data: data)),
              store.set(key: "resume.\(key)", value: v.base64EncodedString()) else { return }
        if !keys.contains(key) { keys.append(key) }
    }

    func has(_ key: String) -> Bool { keys.contains(key) }

    /// Rend et oublie la reprise d'un élément. Rien si l'adresse n'est plus la même ou si le droit
    /// aux données mobiles a changé : la tâche reprise garderait l'ancienne requête.
    func take(_ key: String, url: String, cellular: Bool) -> Data? {
        guard keys.contains(key) else { return nil }
        let raw = store.get(key: "resume.\(key)").flatMap { Data(base64Encoded: $0) }
        drop(key)
        guard let k = raw.flatMap({ try? JSONDecoder().decode(Kept.self, from: $0) }), k.url == url, k.cellular == cellular else { return nil }
        return k.data
    }

    func forget(except wanted: Set<String>) {
        for k in keys where !wanted.contains(k) { drop(k) }
    }

    private func drop(_ key: String) {
        store.delete(key: "resume.\(key)")
        keys.removeAll { $0 == key }
    }
}
