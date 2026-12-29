// Écoute à plusieurs lancée depuis l'iPhone : mêmes messages et mêmes règles que l'hôte de
// l'ordinateur (ui/jam.js). Notre file EST la file de la session : l'état complet part à chaque
// changement de file, un battement léger (titre, lecture, position) à chaque action et toutes les
// 3 s. Un titre proposé n'entre dans la file que si tous les participants l'ont trouvé chez eux.

import Foundation
import Observation

@MainActor
final class JamHost {
    static let maxGuests = 15
    /// Titres à venir et déjà joués envoyés aux invités.
    private static let ahead = 300, behind = 20

    final class Guest {
        let id: String
        let key: String
        var name: String
        var line: Int?
        var away = false
        var leaving: Task<Void, Never>?
        init(id: String, key: String, name: String, line: Int) { (self.id, self.key, self.name, self.line) = (id, key, name, line) }
    }

    /// Titres à suivre qu'un nouvel arrivant n'a pas : à l'hôte de décider.
    struct Missing: Identifiable, Equatable {
        let id: String
        let name: String
        let titles: [String]
        let items: Set<String>
    }

    let name: String
    var control = false { didSet { if control != oldValue { roster(); sync() } } }
    var edit = false { didSet { if edit != oldValue { roster(); sync() } } }
    private(set) var guests: [Guest] = []

    private unowned let jam: Jam
    private unowned let model: AppModel
    private unowned let player: Player
    private let send: ([String: Any], Int) -> Void
    private let hangUp: (Int) -> Void
    private let session = Jam.random(4)
    private var count = 0
    private var seq = 0
    private var version = 0
    private var sent: [String] = []
    /// Identifiant de chaque titre de notre file, et ce qu'on en dit aux autres.
    private(set) var ids: [String] = []
    private var uids: [String] = []
    private var known: [String: JamTrack] = [:]
    private var asks: [String: (guest: String, answer: CheckedContinuation<[Bool], Never>)] = [:]
    private var pending: Task<Void, Never>?
    private var over = false

    init(jam: Jam, model: AppModel, player: Player, name: String, send: @escaping ([String: Any], Int) -> Void, hangUp: @escaping (Int) -> Void) {
        (self.jam, self.model, self.player, self.name, self.send, self.hangUp) = (jam, model, player, name, send, hangUp)
        player.jamHosting()
        reconcile()
        watch()
    }

    // MARK: - File et état

    /// Suit la file, le titre et la lecture : tout changement part aussitôt.
    private func watch() {
        guard !over else { return }
        withObservationTracking {
            _ = (player.queue, player.index, player.isPlaying)
        } onChange: { [weak self] in
            Task { @MainActor in
                self?.syncSoon()
                self?.watch()
            }
        }
    }

    /// Regroupe les changements d'un même geste.
    func syncSoon() {
        guard pending == nil, !over else { return }
        pending = Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(40))
            self?.pending = nil
            self?.sync()
        }
    }

    /// Un identifiant par titre de la file ; ceux qui y étaient gardent le leur.
    private func reconcile() {
        let now = player.queue.map(\.uid)
        guard now != uids else { return }
        ids = Self.match(old: uids, ids: ids, new: now) { _ in
            count += 1
            return session + String(count, radix: 36)
        }
        uids = now
        for (i, id) in ids.enumerated() where known[id] == nil { known[id] = jamTrack(t: player.queue[i]) }
        let kept = Set(ids)
        known = known.filter { kept.contains($0.key) }
    }

    /// Rend à chaque titre son ancien identifiant (dans l'ordre, un doublon a le sien) ; un titre
    /// remplacé sur place par une autre copie garde aussi celui de sa place.
    static func match(old: [String], ids: [String], new: [String], fresh: (Int) -> String) -> [String] {
        var free: [String: [String]] = [:]
        for (u, id) in zip(old, ids) { free[u, default: []].append(id) }
        var out: [String?] = new.map { u in
            guard let id = free[u]?.first else { return nil }
            free[u]?.removeFirst()
            return id
        }
        let used = Set(out.compactMap { $0 })
        if old.count == new.count {
            for i in new.indices where out[i] == nil && !used.contains(ids[i]) { out[i] = ids[i] }
        }
        return new.indices.map { out[$0] ?? fresh($0) }
    }

    private var window: Range<Int> {
        let lo = max(0, player.index - Self.behind)
        return lo..<max(lo, min(ids.count, player.index + 1 + Self.ahead))
    }

    private func tick() -> [String: Any] {
        seq += 1
        return ["t": "tick", "seq": seq, "qv": version, "cur": ids[safe: player.index] ?? "", "playing": player.current != nil && player.isPlaying,
                "pos": Int(player.exactPosition * 1000), "at": Jam.nowMs]
    }

    private var settings: [String: Any] { ["control": control ? "all" : "host", "edit": edit ? "all" : "host"] }

    private func state() -> [String: Any] {
        var m = tick()
        m["t"] = "state"
        m["settings"] = settings
        m["items"] = window.compactMap { i in known[ids[i]].map { ["id": ids[i], "d": Jam.message($0)] as [String: Any] } }
        return m
    }

    /// File changée : état complet ; sinon un simple battement.
    func sync() {
        guard !over else { return }
        reconcile()
        let now = Array(ids[window])
        if now != sent {
            sent = now
            version += 1
            broadcast(state())
        } else {
            broadcast(tick())
        }
    }

    private func broadcast(_ m: @autoclosure () -> [String: Any]) {
        let lines = guests.compactMap { $0.away ? nil : $0.line }
        guard !lines.isEmpty else { return }
        let m = m()
        for l in lines { send(m, l) }
    }

    private var people: [[String: Any]] {
        [["id": "host", "name": name, "host": true]] + guests.map { ["id": $0.id, "name": $0.name, "host": false, "away": $0.away] }
    }

    private func roster() {
        broadcast(["t": "roster", "members": people, "settings": settings])
        jam.show([.init(id: "host", name: name, host: true, away: false)] + guests.map { .init(id: $0.id, name: $0.name, host: false, away: $0.away) })
    }

    // MARK: - Propositions

    /// Ajoute des titres si tous les participants les ont. `from` : l'invité qui propose, ou nous.
    @discardableResult
    func propose(_ list: [(JamTrack, Track?)], mode: String, from: String = "host") async -> (ok: Int, mode: String, refused: [(title: String, who: [String])]) {
        let others = guests.filter { $0.id != from && $0.line != nil && !$0.away }
        let messages = list.map { Jam.message($0.0) }
        let asking = others.map { g in Task { await ask(g, messages) } }
        var answers: [[Bool]] = []
        for a in asking { answers.append(await a.value) }
        guard !over else { return (0, mode, []) }
        var good: [Track] = [], refused: [(String, [String])] = [], missing: [(String, [String])] = []
        for (k, item) in list.enumerated() {
            var who = item.1 == nil ? [name] : []
            for (j, g) in others.enumerated() where answers[j][safe: k] != true { who.append(g.name) }
            if who.isEmpty, let t = item.1 { good.append(t) } else {
                refused.append((item.0.title, who))
                missing.append((Jam.key(item.0), who))
            }
        }
        announce(missing)
        var applied = mode == "now" && from != "host" && !control ? "next" : mode
        if !good.isEmpty {
            if player.current == nil { applied = "now" }
            player.jamInsert(good, mode: applied)
            syncSoon()
        }
        return (good.count, applied, refused)
    }

    private func announce(_ missing: [(String, [String])]) {
        guard !missing.isEmpty else { return }
        jam.learn(missing)
        broadcast(["t": "na", "list": missing.map { ["k": $0.0, "who": $0.1] as [String: Any] }])
    }

    private func ask(_ g: Guest, _ items: [[String: Any]]) async -> [Bool] {
        guard let line = g.line else { return items.map { _ in false } }
        let req = Jam.random(8)
        return await withCheckedContinuation { c in
            asks[req] = (g.id, c)
            send(["t": "check", "req": req, "items": items], line)
            Task {
                try? await Task.sleep(for: .seconds(20))
                answer(req, [])
            }
        }
    }

    private func answer(_ req: String, _ ok: [Bool]) {
        asks.removeValue(forKey: req)?.answer.resume(returning: ok)
    }

    /// Nouvel arrivant : la suite de la file est vérifiée pour lui.
    private func checkLate(_ g: Guest) async {
        let list = Array(ids.dropFirst(player.index).prefix(51))
        guard !list.isEmpty else { return }
        let ok = await ask(g, list.compactMap { known[$0].map(Jam.message) })
        guard !over, guests.contains(where: { $0 === g }), !g.away else { return }
        let bad = list.enumerated().filter { ok[safe: $0.offset] != true }.map(\.element)
        guard !bad.isEmpty else { return }
        announce(bad.compactMap { known[$0].map { (Jam.key($0), [g.name]) } })
        let current = ids[safe: player.index]
        if let current, bad.contains(current), let t = known[current] { model.toast("\(g.name) ne peut pas lire « \(t.title) »") }
        let later = bad.filter { $0 != current }
        guard !later.isEmpty else { return }
        jam.missing = Missing(id: Jam.random(6), name: g.name, titles: later.compactMap { known[$0]?.title }, items: Set(later))
    }

    /// Retire pour tout le monde des titres à suivre.
    func drop(_ items: Set<String>) {
        reconcile()
        let offsets = ids.indices.filter { $0 > player.index && items.contains(ids[$0]) }.map { $0 - player.index - 1 }
        guard !offsets.isEmpty else { return }
        player.removeUpcoming(at: IndexSet(offsets))
        model.toast(offsets.count > 1 ? "\(offsets.count) titres retirés de la session" : "1 titre retiré de la session")
    }

    // MARK: - Invités

    func left(_ line: Int) {
        guard let g = guests.first(where: { $0.line == line }) else { return }
        g.away = true
        g.line = nil
        roster()
        g.leaving?.cancel()
        g.leaving = Task { [weak self] in
            try? await Task.sleep(for: .seconds(20))
            guard !Task.isCancelled else { return }
            self?.remove(g, "\(g.name) a quitté la session (connexion perdue)")
        }
    }

    /// Toutes les connexions sont tombées d'un coup.
    func allLeft() {
        for l in guests.compactMap(\.line) { left(l) }
    }

    private func remove(_ g: Guest, _ message: String) {
        guard let i = guests.firstIndex(where: { $0 === g }) else { return }
        g.leaving?.cancel()
        guests.remove(at: i)
        for (req, a) in asks where a.guest == g.id { answer(req, []) }
        if let l = g.line { hangUp(l) }
        g.line = nil
        roster()
        model.toast(message)
    }

    private func admit(_ line: Int, _ m: [String: Any]) {
        let key = String((m["key"] as? String ?? "").prefix(40))
        let name = Jam.clean(m["name"])
        let back = key.isEmpty ? nil : guests.first { $0.key == key }
        let g: Guest
        if let back {
            if let old = back.line, old != line { hangUp(old) }
            back.leaving?.cancel()
            (back.line, back.away, back.name) = (line, false, name)
            g = back
        } else {
            guard guests.count < Self.maxGuests else {
                send(["t": "end", "code": "full"], line)
                Task {
                    try? await Task.sleep(for: .milliseconds(200))
                    hangUp(line)
                }
                return
            }
            g = Guest(id: Jam.random(8), key: key, name: name, line: line)
            guests.append(g)
        }
        reconcile()
        send(["t": "welcome", "you": g.id, "members": people, "settings": settings], line)
        send(state(), line)
        roster()
        if back == nil {
            model.toast("\(name) a rejoint la session")
            Task { await checkLate(g) }
        }
    }

    func receive(_ m: [String: Any], from line: Int) {
        let kind = m["t"] as? String
        guard let g = guests.first(where: { $0.line == line }) else {
            if kind == "hello" { admit(line, m) }
            return
        }
        switch kind {
        case "ping": send(["t": "pong", "id": Jam.number(m["id"]), "c": Jam.number(m["c"]), "h": Jam.nowMs], line)
        case "sync": send(state(), line)
        case "avail":
            let req = m["req"] as? String ?? ""
            if asks[req]?.guest == g.id { answer(req, (m["ok"] as? [Any] ?? []).map { $0 as? Bool ?? false }) }
        case "propose":
            let wanted = (m["items"] as? [Any] ?? []).prefix(100).compactMap(Jam.track)
            let mode = (m["mode"] as? String).flatMap { ["now", "next", "end"].contains($0) ? $0 : nil } ?? "end"
            let req = String((m["req"] as? String ?? "").prefix(20))
            Task {
                var list: [(JamTrack, Track?)] = []
                let found = wanted.map { jam.lookup($0) }
                for (t, f) in zip(wanted, found) { list.append((t, await f.value)) }
                let r = await propose(list, mode: mode, from: g.id)
                guard let l = g.line else { return }
                send(["t": "result", "req": req, "ok": r.ok, "mode": r.mode, "first": wanted.first?.title ?? "",
                      "refused": r.refused.map { ["title": $0.title, "who": $0.who] as [String: Any] }], l)
            }
        case "ctl":
            guard control else { return send(["t": "notice", "code": "no-control"], line) }
            command(m)
        case "edit":
            guard edit else {
                send(["t": "notice", "code": "no-edit"], line)
                return send(state(), line)
            }
            reconcile()
            guard Int(Jam.number(m["qv"])) == version, Array(ids[window]) == sent else {
                send(["t": "notice", "code": "stale"], line)
                return send(state(), line)
            }
            reorder((m["ids"] as? [Any] ?? []).prefix(Self.ahead + 50).compactMap { $0 as? String })
        case "bye": remove(g, "\(g.name) a quitté la session")
        default: break
        }
    }

    private func command(_ m: [String: Any]) {
        switch m["op"] as? String {
        case "play": if !player.isPlaying { player.resume() }
        case "pause": player.pause()
        case "seek": player.seek(to: Jam.number(m["ms"]) / 1000)
        case "next": player.next()
        case "prev": player.previous()
        case "jump": if let i = ids.firstIndex(of: m["id"] as? String ?? "") { player.jump(to: i) }
        default: break
        }
        syncSoon()
    }

    /// Nouvel ordre des titres à suivre ; ceux qui manquent sont retirés. Au-delà de ce que
    /// l'invité voyait de la file, rien ne bouge.
    private func reorder(_ wanted: [String]) {
        let start = min(player.index + 1, ids.count), seen = window.upperBound
        var rest = Dictionary(zip(ids[start..<max(start, seen)], player.queue[start..<max(start, seen)]), uniquingKeysWith: { a, _ in a })
        let next = wanted.compactMap { rest.removeValue(forKey: $0) }
        player.jamReorder(next + player.queue[max(start, seen)...])
        syncSoon()
    }

    func close() {
        broadcast(["t": "end"])
        over = true
        pending?.cancel()
        for g in guests { g.leaving?.cancel() }
        for req in Array(asks.keys) { answer(req, []) }
    }
}
