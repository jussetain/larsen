// Écoute à plusieurs : l'iPhone rejoint une session lancée sur un ordinateur (mêmes messages que
// ui/jam.js). L'hôte décide de la file et de la lecture ; ici, on suit : sa file est reflétée avec
// nos propres copies des titres, et la position recalée au-delà de 1,5 s d'écart.
//
// Lancer une session depuis l'iPhone n'est pas proposé : iOS suspend la page qui porte la connexion
// dès que l'app n'est plus à l'écran, et tous les invités seraient coupés. Pour un invité, la lecture
// continue sur les titres déjà reçus, et tout se recale au retour dans l'app.

import Foundation
import Observation

@MainActor
@Observable
final class Jam {
    enum Phase: Equatable { case idle, connecting, joined, reconnecting }
    struct Member: Identifiable, Equatable {
        let id: String
        let name: String
        let host: Bool
        let away: Bool
    }
    struct Item: Equatable {
        let id: String
        let track: JamTrack
    }

    private(set) var phase: Phase = .idle
    private(set) var code = ""
    private(set) var members: [Member] = []
    /// Tout le monde peut commander la lecture, réorganiser la file ?
    private(set) var canControl = false
    private(set) var canEdit = false
    /// Raison du dernier échec ou de la fin de la session.
    private(set) var note: String?
    var name = UserDefaults.standard.string(forKey: "larsen.jam.name") ?? "" {
        didSet { UserDefaults.standard.set(name, forKey: "larsen.jam.name") }
    }
    var active: Bool { phase != .idle }

    private unowned let model: AppModel
    private unowned let player: Player
    @ObservationIgnored private var channel: JamChannel?
    @ObservationIgnored private var me = ""
    /// Clé de cette participation : l'hôte nous reconnaît après une coupure.
    @ObservationIgnored private var key = ""
    @ObservationIgnored private var items: [Item] = []
    @ObservationIgnored private var seq = 0.0
    @ObservationIgnored private var version = 0.0
    @ObservationIgnored private var now = ""
    @ObservationIgnored private var playing = false
    @ObservationIgnored private var hostPosition = 0.0
    @ObservationIgnored private var hostAt = 0.0
    @ObservationIgnored private var clock = JamClock()
    @ObservationIgnored private var lastMessage = Date()
    @ObservationIgnored private var lastSeek = Date.distantPast
    @ObservationIgnored private var tries = 0
    @ObservationIgnored private var timer: Task<Void, Never>?
    /// Titres cherchés chez nous (clé du titre annoncé) : trouvé, ou introuvable.
    @ObservationIgnored private var found: [String: Task<Track?, Never>] = [:]
    @ObservationIgnored private var local: [String: Track?] = [:]
    @ObservationIgnored private var requests: [String: String] = [:]

    init(model: AppModel, player: Player) {
        self.model = model
        self.player = player
        player.jam = self
    }

    // MARK: - Rejoindre, quitter

    func join(_ text: String) {
        guard let c = jamCode(input: text) else {
            note = "Ce code n'est pas valide."
            return
        }
        if active, code == c { return }
        if active { leave() }
        code = c
        key = Self.random(12)
        note = nil
        (items, members, found, local, requests) = ([], [], [:], [:], [:])
        (seq, version, now, me, tries, clock) = (0, 0, "", "", 0, JamClock())
        phase = .connecting
        connect()
        timer = Task { [weak self] in
            var n = 0
            while !Task.isCancelled {
                try? await Task.sleep(for: .seconds(1))
                n += 1
                self?.beat(n)
            }
        }
    }

    func leave() {
        guard active else { return }
        send(["t": "bye"])
        end(nil)
    }

    private func connect() {
        channel?.close()
        let ch = JamChannel { [weak self] e in self?.handle(e) }
        channel = ch
        ch.join("larsen-jam-" + code.lowercased())
    }

    private func end(_ reason: String?) {
        guard active else { return }
        timer?.cancel()
        timer = nil
        let ch = channel
        channel = nil
        // Le message d'adieu a le temps de partir.
        Task {
            try? await Task.sleep(for: .milliseconds(300))
            ch?.close()
        }
        let joined = phase == .joined || phase == .reconnecting
        phase = .idle
        members = []
        note = reason
        if joined {
            player.jamEnded()
            if let reason { model.toast(reason) }
        }
    }

    private func handle(_ e: JamChannel.Event) {
        guard active else { return }
        switch e {
        case .open:
            lastMessage = Date()
            tries = 0
            let shown = name.trimmingCharacters(in: .whitespaces)
            send(["t": "hello", "v": 1, "name": shown.isEmpty ? "iPhone" : String(shown.prefix(32)), "key": key])
            Task {
                for k in 0..<5 {
                    try? await Task.sleep(for: .milliseconds(k == 0 ? 150 : 350))
                    ping()
                }
            }
        case .message(let m):
            lastMessage = Date()
            receive(m)
        case .closed: lost()
        case .failed(let type):
            if phase == .reconnecting { lost() } else { end(Self.explain(type)) }
        }
    }

    /// Connexion perdue : quelques nouvelles tentatives, la lecture continue pendant ce temps.
    private func lost() {
        guard active else { return }
        guard phase != .connecting else { return end(Self.explain("timeout")) }
        tries += 1
        guard tries <= 8 else { return end("L'hôte a quitté la session.") }
        phase = .reconnecting
        let wanted = code
        Task {
            try? await Task.sleep(for: .seconds(2.5))
            if phase == .reconnecting, code == wanted { connect() }
        }
    }

    private static func explain(_ type: String) -> String {
        switch type {
        case "peer-unavailable": "Aucune session ne correspond à ce code, ou l'hôte n'est plus connecté."
        case "network", "server-error", "socket-error", "socket-closed": "Service de mise en relation injoignable : vérifiez votre connexion Internet."
        case "timeout": "La connexion n'a pas abouti : le réseau est peut-être trop restrictif."
        default: "Connexion impossible (\(type))."
        }
    }

    // MARK: - Messages

    private func send(_ m: [String: Any]) { channel?.send(m) }
    private func ping() { send(["t": "ping", "id": 1, "c": Self.nowMs]) }
    private static var nowMs: Double { (Date().timeIntervalSince1970 * 1000).rounded() }
    private static func random(_ n: Int) -> String { String((0..<n).map { _ in "ABCDEFGHJKMNPQRSTUVWXYZ23456789".randomElement()! }) }

    private func receive(_ m: [String: Any]) {
        switch m["t"] as? String {
        case "welcome":
            me = m["you"] as? String ?? ""
            roster(m)
            if phase == .connecting {
                player.jamStarted()
                model.toast("Vous avez rejoint la session \(code)")
            }
            phase = .joined
            seq = 0
        case "roster": roster(m)
        case "state":
            guard newer(m) else { return }
            version = Self.number(m["qv"])
            settings(m["settings"])
            items = (m["items"] as? [[String: Any]] ?? []).compactMap { o in
                guard let id = o["id"] as? String, let t = Self.track(o["d"]) else { return nil }
                return Item(id: id, track: t)
            }
            tick(m)
        case "tick":
            guard newer(m) else { return }
            if Self.number(m["qv"]) != version { send(["t": "sync"]) }
            tick(m)
        case "check":
            let wanted = (m["items"] as? [Any] ?? []).prefix(100).map { Self.track($0) }
            let req = m["req"] as? String ?? ""
            Task {
                var ok: [Bool] = []
                let tasks = wanted.map { $0.map(lookup) }
                for t in tasks { ok.append(await t?.value != nil) }
                send(["t": "avail", "req": req, "ok": ok])
            }
        case "result": result(m)
        case "notice":
            switch m["code"] as? String {
            case "no-control": model.toast("Seul l'hôte commande la lecture dans cette session")
            case "no-edit": model.toast("Seul l'hôte réorganise la file de cette session")
            case "stale": model.toast("La file a changé entre-temps : réessayez")
            default: break
            }
        case "pong": clock.add(sent: Self.number(m["c"]), host: Self.number(m["h"]), now: Self.nowMs)
        case "end": end(m["code"] as? String == "full" ? "Cette session est complète." : "L'hôte a terminé la session.")
        default: break
        }
    }

    private func newer(_ m: [String: Any]) -> Bool {
        let s = Self.number(m["seq"])
        guard s > seq else { return false }
        seq = s
        return true
    }

    private func roster(_ m: [String: Any]) {
        members = (m["members"] as? [[String: Any]] ?? []).prefix(20).compactMap { o in
            guard let id = o["id"] as? String else { return nil }
            let n = String((o["name"] as? String ?? "").prefix(32))
            return Member(id: id, name: n.isEmpty ? "Invité" : n, host: o["host"] as? Bool ?? false, away: o["away"] as? Bool ?? false)
        }
        settings(m["settings"])
    }

    private func settings(_ v: Any?) {
        guard let s = v as? [String: Any] else { return }
        canControl = s["control"] as? String == "all"
        canEdit = s["edit"] as? String == "all"
    }

    private func tick(_ m: [String: Any]) {
        now = m["cur"] as? String ?? ""
        playing = m["playing"] as? Bool ?? false
        hostPosition = Self.number(m["pos"])
        hostAt = Self.number(m["at"])
        mirror()
    }

    private static func number(_ v: Any?) -> Double {
        let d = (v as? NSNumber)?.doubleValue ?? 0
        return d.isFinite ? d : 0
    }

    /// Titre annoncé par un autre participant : textes bornés, nombres vérifiés.
    static func track(_ v: Any?) -> JamTrack? {
        guard let o = v as? [String: Any] else { return nil }
        func s(_ k: String, _ n: Int = 200) -> String { String((o[k] as? String ?? "").prefix(n)) }
        guard !s("title").isEmpty else { return nil }
        return JamTrack(title: s("title"), artist: s("artist"), album: s("album"), durationMs: UInt64(min(max(0, number(o["durationMs"])), 1e9)),
                        guid: s("guid", 300), mbid: s("mbid", 80), srv: s("srv", 80), rk: s("rk", 80), kind: s("kind", 10))
    }

    // MARK: - Suivre l'hôte

    private func id(_ t: JamTrack) -> String { "\(t.kind)|\(t.srv)|\(t.rk)|\(t.title)" }

    private func lookup(_ t: JamTrack) -> Task<Track?, Never> {
        let k = id(t)
        if let r = found[k] { return r }
        let core = model.core, libs = model.libraries.map(\.id)
        let task = Task { await core.jamResolve(libraryIds: libs, track: t) }
        found[k] = task
        Task {
            local[k] = .some(await task.value)
            if active { mirror() }
        }
        return task
    }

    /// Titre à jouer pour un élément de la file ; à défaut, un bouchon qui en montre le nom.
    private func playable(_ item: Item) -> Track {
        if let t = local[id(item.track)] ?? nil { return t }
        let t = item.track
        return Track(uid: "\(Player.absent)|\(item.id)", sourceId: Player.absent, id: item.id, title: t.title, artist: t.artist, album: t.album,
                     albumId: nil, artistId: nil, durationMs: t.durationMs, trackNumber: 0, discNumber: 1, artwork: nil, rating: 0, liked: false,
                     partKey: nil, codec: "", bitrate: 0, guid: nil, mbid: nil, gainDb: nil, albumGainDb: nil, playlistItemId: nil)
    }

    private var expected: Double {
        (hostPosition + (playing ? max(0, Self.nowMs + clock.offset - hostAt) : 0)) / 1000
    }

    func mirror() {
        guard phase == .joined || phase == .reconnecting else { return }
        guard let at = items.firstIndex(where: { $0.id == now }) else {
            player.jamMirror([], ids: [], index: 0, playing: false, at: 0)
            return
        }
        // Le titre en cours et les suivants, quelques-uns à la fois.
        for item in items[at...].prefix(12) { _ = lookup(item.track) }
        let tracks = items.map(playable)
        // Déjà passé au titre suivant de notre côté, un peu en avance : on ne revient pas en arrière.
        let ahead = player.jamCurrent == items[safe: at + 1]?.id && player.jamCurrent != nil && playing
            && Double(items[at].track.durationMs) / 1000 - expected < 3 && player.position < 5
        player.jamMirror(tracks, ids: items.map(\.id), index: ahead ? at + 1 : at, playing: playing, at: expected)
        if !ahead { syncPosition() }
    }

    private func syncPosition() {
        guard player.jamCurrent == now, player.current?.sourceId != Player.absent, player.duration > 0 else { return }
        let want = min(expected, player.duration - 0.3)
        let gap = abs(player.position - want)
        if playing ? gap > 1.5 && Date().timeIntervalSince(lastSeek) > 2.5 : gap > 0.25 {
            lastSeek = Date()
            player.jamSeek(want)
        }
    }

    private func beat(_ n: Int) {
        guard phase == .joined else { return }
        if n % 10 == 0 { ping() }
        if playing, player.isPlaying { syncPosition() }
        if Date().timeIntervalSince(lastMessage) > 25 { lost() }
    }

    // MARK: - Demandes à l'hôte

    func control(_ op: String, _ extra: [String: Any] = [:]) {
        guard phase == .joined else { return model.toast("Pas de connexion à l'hôte de la session") }
        guard canControl else { return model.toast("Seul l'hôte commande la lecture dans cette session") }
        send(["t": "ctl", "op": op].merging(extra) { a, _ in a })
    }

    /// Propose des titres ; l'hôte vérifie que tous les participants les ont. `mode` : now, next, end.
    func propose(_ tracks: [Track], mode: String) {
        guard phase == .joined else { return model.toast("Pas de connexion à l'hôte de la session") }
        let list = tracks.filter { $0.sourceId != Player.absent }.prefix(mode == "now" ? 25 : 100).map(jamTrack)
        guard !list.isEmpty else { return }
        let req = Self.random(8)
        requests[req] = list[0].title
        model.toast(list.count > 1 ? "Vérification de \(list.count) titres auprès des participants…" : "Vérification de « \(list[0].title) » auprès des participants…")
        send(["t": "propose", "req": req, "mode": mode == "now" && !canControl ? "next" : mode, "items": list.map { t in
            ["title": t.title, "artist": t.artist, "album": t.album, "durationMs": t.durationMs, "guid": t.guid, "mbid": t.mbid, "srv": t.srv, "rk": t.rk, "kind": t.kind] as [String: Any]
        }])
        Task {
            try? await Task.sleep(for: .seconds(45))
            if requests.removeValue(forKey: req) != nil { model.toast("L'hôte n'a pas répondu") }
        }
    }

    /// Nouvel ordre des titres à suivre (éléments retirés compris).
    func edit(_ ids: [String]) {
        guard phase == .joined else { return model.toast("Pas de connexion à l'hôte de la session") }
        guard canEdit else { return model.toast("Seul l'hôte réorganise la file de cette session") }
        send(["t": "edit", "qv": version, "ids": ids])
    }

    private func result(_ m: [String: Any]) {
        guard let title = requests.removeValue(forKey: m["req"] as? String ?? "") else { return }
        let ok = Int(Self.number(m["ok"]))
        let refused = m["refused"] as? [[String: Any]] ?? []
        if let first = refused.first {
            let who = Array(Set(refused.flatMap { $0["who"] as? [String] ?? [] })).sorted().joined(separator: ", ")
            let what = refused.count > 1 ? "\(refused.count) titres indisponibles" : "« \(first["title"] as? String ?? "") » indisponible"
            model.toast("\(what) pour \(who)")
        } else if ok > 0 {
            model.toast(ok > 1 ? "\(ok) titres ajoutés à la session" : "« \(title) » ajouté à la session")
        }
    }
}

/// Décalage entre notre horloge et celle de l'hôte, d'après le meilleur des derniers allers-retours.
struct JamClock {
    private var samples: [(trip: Double, offset: Double)] = []
    var offset: Double { samples.min { $0.trip < $1.trip }?.offset ?? 0 }

    mutating func add(sent: Double, host: Double, now: Double) {
        let trip = now - sent
        guard trip >= 0, trip < 10_000 else { return }
        samples.append((trip, host - (sent + now) / 2))
        if samples.count > 12 { samples.removeFirst() }
    }
}

extension Array {
    subscript(safe i: Int) -> Element? { indices.contains(i) ? self[i] : nil }
}
