// Hors ligne : page des éléments gardés, réglages, et boutons « Garder hors ligne » des menus.

import SwiftUI

func formatBytes(_ n: UInt64) -> String { Int64(clamping: n).formatted(.byteCount(style: .file).locale(Locale(identifier: "fr"))) }

struct OfflineView: View {
    @Environment(AppModel.self) private var model
    @Environment(Offline.self) private var offline
    @Environment(Player.self) private var player
    @Environment(VideoPlayback.self) private var video

    private struct Group: Identifiable {
        let info: OfflineGroup
        var entries: [OfflineEntry]
        var id: String { info.id }
        var bytes: UInt64 { entries.reduce(0) { $0 + $1.bytes } }
        var ready: Int { entries.filter { !$0.file.isEmpty }.count }
    }

    private var groups: [Group] {
        var out: [Group] = []
        for e in offline.entries {
            for g in e.groups {
                if let i = out.firstIndex(where: { $0.id == g.id }) { out[i].entries.append(e) } else { out.append(Group(info: g, entries: [e])) }
            }
        }
        return out
    }

    var body: some View {
        List {
            if !offline.entries.isEmpty {
                Section { summary.auraRow() }
                let waiting = offline.waiting
                if !waiting.isEmpty {
                    Section {
                        ForEach(waiting, id: \.key) { e in
                            WaitingRow(entry: e).auraRow().swipeActions { delete(e) }
                        }
                    } header: {
                        SearchHeader(title: "File · \(waiting.count)")
                    }
                }
                ForEach(groups) { g in
                    Section {
                        ForEach(g.entries.filter { !$0.file.isEmpty }, id: \.key) { row($0, in: g.entries) }
                    } header: {
                        groupHeader(g)
                    }
                }
                let solo = offline.entries.filter { $0.solo && !$0.file.isEmpty }
                if !solo.isEmpty {
                    Section {
                        ForEach(solo, id: \.key) { row($0, in: solo) }
                    } header: {
                        SearchHeader(title: "Demandés seuls")
                    }
                }
            }
        }
        .listStyle(.plain)
        .overlay {
            if offline.entries.isEmpty {
                AuraEmptyView("Rien hors ligne", systemImage: "arrow.down.circle", message: "Dans le menu d'un titre, d'un album, d'une playlist, d'un film ou d'une série, choisissez « Garder hors ligne ».")
            }
        }
        .auraScreen()
        .navigationTitle("Hors ligne")
        .toolbar {
            if !offline.waiting.isEmpty {
                ToolbarItem(placement: .topBarTrailing) {
                    Button {
                        offline.paused.toggle()
                    } label: {
                        Image(systemName: offline.paused ? "play.circle" : "pause.circle")
                    }
                    .accessibilityLabel(offline.paused ? "Reprendre les téléchargements" : "Mettre en pause les téléchargements")
                }
            }
        }
        .task {
            await model.core.offlineRefresh()
            offline.reload()
        }
    }

    private var summary: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(offline.cap > 0 ? "\(formatBytes(offline.used)) sur \(offline.cap) Go" : formatBytes(offline.used))
                .font(.aura(.body, .bold))
            if offline.cap > 0 {
                ProgressView(value: min(1, Double(offline.used) / (Double(offline.cap) * 1e9))).tint(Color.auraAccent)
            }
            if let h = offline.hold {
                Label(h.label, systemImage: "pause.circle")
                    .font(.aura(.footnote, .semibold))
                    .foregroundStyle(Color.auraWaiting)
            }
        }
        .padding(.vertical, 8)
        .accessibilityElement(children: .combine)
    }

    private func groupHeader(_ g: Group) -> some View {
        HStack {
            VStack(alignment: .leading, spacing: 4) {
                SearchHeader(title: g.info.title)
                Text("\(g.ready) sur \(g.entries.count) · \(formatBytes(g.bytes))")
                    .font(.aura(.footnote, .semibold))
                    .foregroundStyle(Color.auraMuted)
                    .textCase(nil)
            }
            Spacer()
            Menu {
                Button(role: .destructive) {
                    offline.removeGroup(g.id)
                } label: {
                    Label("Retirer du hors ligne", systemImage: "trash")
                }
            } label: {
                Image(systemName: "ellipsis").frame(minWidth: 44, minHeight: 44)
            }
            .accessibilityLabel("Actions pour \(g.info.title)")
        }
    }

    @ViewBuilder private func row(_ e: OfflineEntry, in list: [OfflineEntry]) -> some View {
        if let t = e.track {
            Button {
                let tracks = list.filter { !$0.file.isEmpty }.compactMap(\.track)
                player.play(tracks, startAt: tracks.firstIndex { $0.uid == t.uid } ?? 0)
            } label: {
                TrackRow(track: t)
            }
            .contextMenu { TrackMenuItems(track: t) }
            .auraRow()
            .swipeActions { delete(e) }
        } else if let v = e.video {
            Button {
                Task { await video.play(v, startMs: v.resumeMs) }
            } label: {
                OfflineVideoRow(entry: v, bytes: e.bytes, h264Instead: e.h264Instead)
            }
            .contextMenu { WatchedMenu(entry: v) }
            .auraRow()
            .swipeActions { delete(e) }
        }
    }

    private func delete(_ e: OfflineEntry) -> some View {
        Button(role: .destructive) {
            offline.remove(e)
        } label: {
            Label("Retirer", systemImage: "trash")
        }
        .tint(Color.auraDanger)
    }
}

private struct OfflineVideoRow: View {
    let entry: VideoEntry
    let bytes: UInt64
    let h264Instead: Bool

    var body: some View {
        let v = entry.item
        HStack(spacing: 12) {
            ArtworkView(key: v.poster, size: 600, cornerRadius: AuraRadius.mini, placeholder: v.kind == .movie ? "film" : "tv", aspect: 2 / 3)
                .frame(width: 44)
            VStack(alignment: .leading, spacing: 4) {
                Text(v.title).font(.aura(.body, .bold)).foregroundStyle(Color.auraText).lineLimit(1)
                Text([v.kind == .episode ? "\(v.showTitle) · S\(v.season) É\(v.episode)" : v.year > 0 ? String(v.year) : "", formatBytes(bytes)].filter { !$0.isEmpty }.joined(separator: " · "))
                    .font(.aura(.footnote, .semibold))
                    .foregroundStyle(Color.auraMuted)
                    .lineLimit(1)
                if h264Instead {
                    Text("Convertie en H.264 : ce serveur n'envoie pas le HEVC dans un format lisible sur iPhone.").auraNote()
                }
                if entry.resumeMs > 0 { ProgressBar(entry: entry) }
            }
            Spacer(minLength: 0)
            if entry.watched { Image(systemName: "checkmark.circle.fill").foregroundStyle(Color.auraMuted).accessibilityLabel("Vu") }
        }
        .contentShape(Rectangle())
    }
}

private struct WaitingRow: View {
    @Environment(Offline.self) private var offline
    let entry: OfflineEntry

    var body: some View {
        HStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 4) {
                Text(entry.track?.title ?? entry.video?.item.title ?? "").font(.aura(.body, .bold)).lineLimit(1)
                if !entry.error.isEmpty {
                    Text(entry.error).font(.aura(.footnote, .semibold)).foregroundStyle(Color.auraDanger).lineLimit(3)
                } else if offline.current == entry.key {
                    ProgressView(value: offline.progress[entry.key] ?? 0).tint(Color.auraOngoing)
                    if offline.converting.contains(entry.key) {
                        Text("Conversion par le serveur").auraNote()
                    } else if entry.byApp {
                        Text("Conversion par le serveur : gardez Larsen ouvert.").auraNote()
                    }
                } else {
                    Text("En attente").font(.aura(.footnote, .semibold)).foregroundStyle(Color.auraMuted)
                }
            }
            Spacer(minLength: 0)
            if !entry.error.isEmpty {
                Button("Réessayer") { offline.retry(entry) }.font(.aura(.footnote, .bold)).buttonStyle(.borderless)
            }
        }
    }
}

// MARK: - Menus

/// « Garder hors ligne » ou « Retirer du hors ligne ».
struct OfflineButton: View {
    enum Target {
        case track(Track), album(Album), playlist(Playlist), video(VideoEntry)
    }

    @Environment(AppModel.self) private var model
    @Environment(Offline.self) private var offline
    let target: Target

    var body: some View {
        if kept {
            Button(role: .destructive, action: remove) { Label("Retirer du hors ligne", systemImage: "xmark.circle") }
        } else {
            Button {
                Task { await add() }
            } label: {
                Label("Garder hors ligne", systemImage: "arrow.down.circle")
            }
        }
    }

    private var group: OfflineGroup? {
        switch target {
        case .track: nil
        case .album(let a): OfflineGroup(id: a.uid, kind: .album, title: a.title)
        case .playlist(let p): OfflineGroup(id: p.uid, kind: .playlist, title: p.title)
        case .video(let v):
            switch v.item.kind {
            case .show: OfflineGroup(id: v.item.uid, kind: .show, title: v.item.title)
            case .season: OfflineGroup(id: v.item.uid, kind: .season, title: "\(v.item.showTitle) · Saison \(v.item.season)")
            default: nil
            }
        }
    }

    private var single: OfflineEntry? {
        switch target {
        case .track(let t): offline.entry(t)
        case .video(let v): offline.entry(v)
        default: nil
        }
    }

    private var kept: Bool { group.map { offline.hasGroup($0.id) } ?? (single != nil) }

    private func remove() {
        if let group { offline.removeGroup(group.id) } else if let single { offline.remove(single) }
    }

    private func add() async {
        do {
            switch target {
            case .track(let t): offline.add([t])
            case .album(let a): offline.add(try await model.core.albumTracks(sourceId: a.sourceId, albumId: a.id), group: group)
            case .playlist(let p): offline.add(try await model.core.playlistTracks(sourceId: p.sourceId, playlistId: p.id), group: group)
            case .video(let v):
                if group == nil { offline.add([v]) } else { offline.add(try await VideoPlayback.next(of: v, core: model.core).1, group: group) }
            }
            model.toast(offline.hold?.label ?? "Ajouté au hors ligne")
        } catch {
            model.toast(describe(error))
        }
    }
}

// MARK: - Réglages

struct OfflineSettingsSection: View {
    @Environment(Offline.self) private var offline
    @State private var confirm = false

    var body: some View {
        @Bindable var offline = offline
        Section {
            NavigationLink(value: SettingsPage.offline) { LabeledContent("Éléments gardés", value: formatBytes(offline.used)) }
            Picker("Plafond", selection: $offline.cap) {
                ForEach(Offline.capChoices, id: \.self) { Text($0 == 0 ? "Aucun" : "\($0) Go").tag($0) }
            }
            Picker("Qualité des vidéos", selection: $offline.videoKbps) {
                ForEach(VideoQuality.choices, id: \.self) { Text(VideoQuality.label($0)).tag(Int($0)) }
            }
            Toggle("Seulement en Wi-Fi", isOn: $offline.wifiOnly)
            if !offline.entries.isEmpty {
                Button("Tout supprimer de l'iPhone", role: .destructive) { confirm = true }
                    .confirmationDialog("Supprimer tous les éléments gardés hors ligne ?", isPresented: $confirm, titleVisibility: .visible) {
                        Button("Tout supprimer", role: .destructive) { offline.removeAll() }
                    }
            }
        } header: {
            Text("Hors ligne").auraNote()
        } footer: {
            Text("Titres et vidéos MP4 ou MOV sont copiés tels quels. Les autres vidéos (MKV…) sont d'abord converties par le serveur, même Larsen fermé ; un serveur Plex ancien, ou qui n'autorise pas les téléchargements, demande de garder Larsen ouvert. L'audio et les sous-titres sont ceux de vos langues préférées. Positions et écoutes sont envoyées au retour du réseau.").auraNote()
        }
    }
}
