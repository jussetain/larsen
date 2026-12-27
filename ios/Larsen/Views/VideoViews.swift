// Films et séries : onglets en grille d'affiches, rangées de l'Accueil, fiche (film, série,
// saison, épisode) et feuille « Version » (copie, audio, sous-titres). Toutes les copies d'une
// œuvre (serveurs à soi et des amis) sont réunies par le cœur.

import SwiftUI

// MARK: - Onglets Films et Séries

struct VideoGridView: View {
    @Environment(VideoCatalog.self) private var catalog
    @Environment(AppModel.self) private var model
    let kind: VideoKind
    @State private var filter = ""

    private var title: String { kind == .movie ? "Films" : "Séries" }
    private var all: [VideoEntry] { kind == .movie ? catalog.movies : catalog.shows }
    private var shown: [VideoEntry] {
        let q = filter.trimmingCharacters(in: .whitespaces)
        return q.isEmpty ? all : all.filter { VideoCatalog.matches($0, q) }
    }

    var body: some View {
        ScrollView {
            LazyVGrid(columns: [GridItem(.adaptive(minimum: 104, maximum: 170), spacing: 14, alignment: .top)], spacing: 20) {
                ForEach(shown, id: \.item.uid) { e in
                    NavigationLink(value: e) { PosterCard(entry: e) }
                        .buttonStyle(AuraPressStyle())
                        .contextMenu { WatchedMenu(entry: e) }
                }
            }
            .padding(.horizontal)
            .padding(.vertical, 8)
        }
        .auraScreen()
        .overlay {
            if !catalog.hasVideo {
                ContentUnavailableView(
                    kind == .movie ? "Aucun film" : "Aucune série",
                    systemImage: kind == .movie ? "film" : "tv",
                    description: Text("Aucune bibliothèque de \(kind == .movie ? "films" : "séries") sur vos serveurs Plex ni sur ceux de vos amis.")
                )
            } else if all.isEmpty && catalog.loading {
                ProgressView()
            } else if all.isEmpty, let e = catalog.errorText {
                ContentUnavailableView {
                    Label("Connexion impossible", systemImage: "wifi.exclamationmark")
                } description: {
                    Text(e)
                } actions: {
                    Button("Réessayer") { Task { await catalog.load(force: true) } }
                }
            } else if !all.isEmpty && shown.isEmpty {
                ContentUnavailableView.search(text: filter)
            }
        }
        .searchable(text: $filter, placement: .navigationBarDrawer(displayMode: .automatic), prompt: "Filtrer les \(title.lowercased())")
        .navigationTitle(title)
        .refreshable { await catalog.load(force: true) }
        .task(id: model.revision) { await catalog.load() }
    }
}

/// Affiche (2/3), titre, année ; barre de reprise ou coche « vu ».
struct PosterCard: View {
    let entry: VideoEntry

    private var subtitle: String {
        let v = entry.item
        switch v.kind {
        case .show:
            let n = entry.copies.map(\.leafCount).max() ?? 0
            return n > 0 ? "\(n) épisode\(n > 1 ? "s" : "")" : (v.year > 0 ? String(v.year) : "")
        case .episode: return "S\(v.season) É\(v.episode)"
        default: return v.year > 0 ? String(v.year) : ""
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            ArtworkView(key: entry.item.poster, size: 600, cornerRadius: 10, placeholder: entry.item.kind == .movie ? "film" : "tv", aspect: 2 / 3)
                .overlay(alignment: .bottom) { ProgressBar(entry: entry).padding(6) }
                .overlay(alignment: .topTrailing) {
                    if entry.watched {
                        Image(systemName: "checkmark.circle.fill")
                            .symbolRenderingMode(.palette)
                            .foregroundStyle(.white, .black.opacity(0.55))
                            .padding(6)
                            .accessibilityLabel("Vu")
                    }
                }
                .auraCardShadow()
                .padding(.bottom, 8)
            Text(entry.item.title)
                .font(.aura(.subheadline, .bold))
                .foregroundStyle(Color.auraText)
                .lineLimit(1)
            Text(subtitle)
                .font(.aura(.footnote, .semibold))
                .foregroundStyle(Color.auraMuted)
                .lineLimit(1)
                .padding(.top, 2)
        }
        .accessibilityElement(children: .combine)
    }
}

private struct ProgressBar: View {
    let entry: VideoEntry

    var body: some View {
        let d = entry.item.durationMs
        if entry.resumeMs > 0, d > 0, !entry.watched {
            GeometryReader { g in
                Capsule().fill(.black.opacity(0.5))
                    .overlay(alignment: .leading) {
                        Capsule().fill(.white).frame(width: g.size.width * min(1, Double(entry.resumeMs) / Double(d)))
                    }
            }
            .frame(height: 4)
            .accessibilityHidden(true)
        }
    }
}

/// Rangée horizontale d'affiches (Accueil, saisons).
struct PosterShelf: View {
    let title: String
    let entries: [VideoEntry]

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(title)
                .auraTitle()
                .padding(.horizontal)
                .accessibilityAddTraits(.isHeader)
            ScrollView(.horizontal, showsIndicators: false) {
                LazyHStack(alignment: .top, spacing: 14) {
                    ForEach(entries, id: \.item.uid) { e in
                        NavigationLink(value: e) { PosterCard(entry: e).frame(width: 120) }
                            .buttonStyle(AuraPressStyle())
                            .contextMenu { WatchedMenu(entry: e) }
                    }
                }
                .scrollTargetLayout()
            }
            .contentMargins(.horizontal, 16, for: .scrollContent)
            .scrollTargetBehavior(.viewAligned)
            .scrollClipDisabled()
        }
    }
}

/// Rangées vidéo de l'Accueil : à reprendre, séries en cours, ajoutés récemment.
struct VideoHomeShelves: View {
    @Environment(VideoCatalog.self) private var catalog
    @Environment(AppModel.self) private var model

    var body: some View {
        Group {
            if !catalog.resume.isEmpty { PosterShelf(title: "Reprendre", entries: catalog.resume) }
            if !catalog.ongoing.isEmpty { PosterShelf(title: "Séries en cours", entries: catalog.ongoing) }
            if !catalog.recent.isEmpty { PosterShelf(title: "Ajoutés récemment", entries: catalog.recent) }
        }
        .task(id: model.revision) { await catalog.load() }
    }
}

// MARK: - « Vu » / « Pas vu »

struct WatchedMenu: View {
    @Environment(AppModel.self) private var model
    @Environment(VideoCatalog.self) private var catalog
    let entry: VideoEntry
    var done: ((Bool) -> Void)?

    var body: some View {
        Button {
            let target = !entry.watched
            Task {
                do {
                    try await model.core.videoSetWatched(copies: entry.copies, watched: target)
                    done?(target)
                    catalog.invalidate()
                    await catalog.load()
                } catch {
                    model.toast(describe(error))
                }
            }
        } label: {
            if entry.watched {
                Label("Marquer comme pas vu", systemImage: "eye.slash")
            } else {
                Label("Marquer comme vu", systemImage: "eye")
            }
        }
    }
}

// MARK: - Fiche

struct VideoDetailView: View {
    @Environment(AppModel.self) private var model
    @Environment(VideoPlayback.self) private var video
    @Environment(VideoCatalog.self) private var catalog
    @Environment(\.openURL) private var openURL
    @State var entry: VideoEntry
    @State private var children: [VideoEntry] = []
    @State private var loadingChildren = false
    @State private var versions: [VideoVersion] = []
    @State private var showVersion = false
    @State private var starting = false

    private var v: VideoItem { entry.item }
    private var playable: Bool { v.kind == .movie || v.kind == .episode }

    private var facts: String {
        var parts: [String] = []
        if v.kind == .episode { parts.append("\(v.showTitle) · Saison \(v.season), épisode \(v.episode)") }
        if v.year > 0 && v.kind != .episode { parts.append(String(v.year)) }
        if v.durationMs > 0 && playable { parts.append(formatDuration(v.durationMs)) }
        if v.kind == .show || v.kind == .season {
            let n = entry.copies.map(\.leafCount).max() ?? 0
            if n > 0 { parts.append("\(n) épisode\(n > 1 ? "s" : "")") }
        }
        return parts.joined(separator: " · ")
    }

    private var servers: String {
        let names = Set(entry.copies.map { c in model.core.videoLibraries().first { $0.sourceId == c.sourceId }?.serverName ?? "Plex" })
        return names.sorted().joined(separator: ", ")
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 20) {
                header
                if playable { actions }
                if !v.summary.isEmpty {
                    Text(v.summary)
                        .font(.aura(.body))
                        .foregroundStyle(Color.auraText.opacity(0.85))
                        .padding(.horizontal)
                }
                Label("Sur \(servers)", systemImage: entry.copies.count > 1 ? "square.stack.3d.up" : "server.rack")
                    .font(.aura(.footnote, .semibold))
                    .foregroundStyle(Color.auraFaint)
                    .padding(.horizontal)
                if v.kind == .show || v.kind == .season { childrenList }
            }
            .padding(.bottom, 32)
        }
        .auraScreen()
        .navigationTitle(v.kind == .season ? v.title : "")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                Menu {
                    WatchedMenu(entry: entry) {
                        entry.watched = $0
                        entry.resumeMs = 0
                    }
                    if v.kind == .movie || v.kind == .show {
                        Button {
                            trailer()
                        } label: {
                            Label("Bande-annonce", systemImage: "play.rectangle")
                        }
                    }
                } label: {
                    Image(systemName: "ellipsis.circle")
                }
                .accessibilityLabel("Plus")
            }
        }
        .sheet(isPresented: $showVersion) {
            VersionSheet(entry: entry, versions: versions) { req in
                showVersion = false
                video.play(req)
            }
            .presentationDetents([.medium, .large])
        }
        .task(id: entry.item.uid) {
            if v.kind == .show || v.kind == .season { await loadChildren() }
        }
    }

    private var header: some View {
        HStack(alignment: .bottom, spacing: 16) {
            ArtworkView(key: v.poster, size: 600, cornerRadius: 12, placeholder: v.kind == .movie ? "film" : "tv", aspect: 2 / 3)
                .frame(width: 120)
                .auraCardShadow()
            VStack(alignment: .leading, spacing: 6) {
                Text(v.title)
                    .font(.aura(.title2, .heavy))
                    .foregroundStyle(Color.auraText)
                    .lineLimit(3)
                    .accessibilityAddTraits(.isHeader)
                if !facts.isEmpty {
                    Text(facts)
                        .font(.aura(.subheadline, .semibold))
                        .foregroundStyle(Color.auraMuted)
                }
                if entry.watched {
                    Label("Vu", systemImage: "checkmark.circle.fill")
                        .font(.aura(.footnote, .bold))
                        .foregroundStyle(Color.auraMuted)
                }
            }
        }
        .padding(.horizontal)
        .padding(.top, 8)
        .background(alignment: .top) {
            if let b = v.backdrop {
                ArtworkView(key: b, size: 1000, cornerRadius: 0, placeholder: "film", aspect: 16 / 9)
                    .opacity(0.35)
                    .mask(LinearGradient(colors: [.black, .clear], startPoint: .top, endPoint: .bottom))
                    .offset(y: -80)
                    .allowsHitTesting(false)
            }
        }
    }

    private var actions: some View {
        HStack(spacing: 12) {
            Button {
                Task { await play(startMs: entry.resumeMs) }
            } label: {
                if starting {
                    ProgressView()
                } else if entry.resumeMs > 0 {
                    Label("Reprendre à \(formatDuration(entry.resumeMs))", systemImage: "play.fill")
                } else {
                    Label("Lire", systemImage: "play.fill")
                }
            }
            .buttonStyle(AuraPrimaryButtonStyle(palette: .rest))
            .disabled(starting)
            if entry.resumeMs > 0 {
                Button {
                    Task { await play(startMs: 0) }
                } label: {
                    Image(systemName: "arrow.counterclockwise")
                }
                .buttonStyle(AuraSecondaryButtonStyle())
                .accessibilityLabel("Lire depuis le début")
            }
            Button {
                Task {
                    await loadVersions()
                    if !versions.isEmpty { showVersion = true }
                }
            } label: {
                Label("Version", systemImage: "slider.horizontal.3")
            }
            .buttonStyle(AuraSecondaryButtonStyle())
        }
        .padding(.horizontal)
    }

    @ViewBuilder private var childrenList: some View {
        if loadingChildren && children.isEmpty {
            ProgressView().frame(maxWidth: .infinity)
        } else if v.kind == .show {
            PosterShelf(title: "Saisons", entries: children)
        } else {
            VStack(alignment: .leading, spacing: 4) {
                Text("Épisodes")
                    .auraTitle()
                    .padding(.horizontal)
                    .accessibilityAddTraits(.isHeader)
                ForEach(children, id: \.item.uid) { e in
                    NavigationLink(value: e) { EpisodeRow(entry: e) }
                        .buttonStyle(AuraPressStyle(scale: 0.98))
                        .contextMenu { WatchedMenu(entry: e) }
                }
            }
        }
    }

    private func loadChildren() async {
        loadingChildren = true
        defer { loadingChildren = false }
        do {
            children = try await model.core.videoChildren(copies: entry.copies)
        } catch {
            model.toast(describe(error))
        }
    }

    private func loadVersions() async {
        guard versions.isEmpty else { return }
        do {
            versions = try await model.core.videoVersions(copies: entry.copies)
            if versions.isEmpty { model.toast("Aucune version lisible sur les serveurs joignables.") }
        } catch {
            model.toast(describe(error))
        }
    }

    /// Lecture avec la version conseillée (meilleur serveur) et les pistes enregistrées sur Plex.
    private func play(startMs: UInt64) async {
        starting = true
        defer { starting = false }
        await loadVersions()
        guard let first = versions.first else { return }
        video.play(VideoRequest(entry: entry, version: first, audio: nil, subtitle: nil, startMs: startMs))
        catalog.invalidate()
    }

    /// Bande-annonce : recherche dans le navigateur (Plex ne la sert pas aux applications tierces).
    private func trailer() {
        var c = URLComponents(string: "https://www.youtube.com/results")!
        c.queryItems = [URLQueryItem(name: "search_query", value: "\(v.title) \(v.year > 0 ? String(v.year) : "") bande-annonce")]
        if let url = c.url { openURL(url) }
    }
}

private struct EpisodeRow: View {
    let entry: VideoEntry

    var body: some View {
        let v = entry.item
        HStack(spacing: 12) {
            ArtworkView(key: v.backdrop ?? v.poster, size: 400, cornerRadius: 8, placeholder: "tv", aspect: 16 / 9)
                .frame(width: 120)
                .overlay(alignment: .bottom) { ProgressBar(entry: entry).padding(4) }
            VStack(alignment: .leading, spacing: 3) {
                Text("\(v.episode). \(v.title)")
                    .font(.aura(.subheadline, .bold))
                    .foregroundStyle(Color.auraText)
                    .lineLimit(2)
                Text(v.durationMs > 0 ? formatDuration(v.durationMs) : "")
                    .font(.aura(.footnote, .semibold))
                    .foregroundStyle(Color.auraMuted)
            }
            Spacer(minLength: 0)
            if entry.watched {
                Image(systemName: "checkmark.circle.fill")
                    .foregroundStyle(Color.auraMuted)
                    .accessibilityLabel("Vu")
            }
        }
        .padding(.horizontal)
        .padding(.vertical, 6)
        .contentShape(Rectangle())
        .accessibilityElement(children: .combine)
    }
}

// MARK: - « Version »

struct VersionSheet: View {
    let entry: VideoEntry
    let versions: [VideoVersion]
    let play: (VideoRequest) -> Void
    @State private var index = 0
    @State private var audio: Int64?
    @State private var subtitle: Int64 = -1

    private var version: VideoVersion { versions[min(index, versions.count - 1)] }

    var body: some View {
        NavigationStack {
            Form {
                Section("Copie") {
                    Picker("Copie", selection: $index) {
                        ForEach(Array(versions.enumerated()), id: \.offset) { i, v in
                            VStack(alignment: .leading) {
                                Text(v.label.isEmpty ? "Fichier \(v.mediaIndex + 1)" : v.label)
                                Text(v.serverName).font(.footnote).foregroundStyle(.secondary)
                            }
                            .tag(i)
                        }
                    }
                    .pickerStyle(.inline)
                    .labelsHidden()
                }
                if !version.audio.isEmpty {
                    Section("Audio") {
                        Picker("Audio", selection: Binding(get: { audio ?? version.audio.first { $0.selected }?.id ?? version.audio[0].id }, set: { audio = $0 })) {
                            ForEach(version.audio, id: \.id) { a in Text(a.label).tag(a.id) }
                        }
                        .pickerStyle(.inline)
                        .labelsHidden()
                    }
                }
                Section("Sous-titres") {
                    Picker("Sous-titres", selection: Binding(get: { subtitle >= 0 ? subtitle : (version.subtitles.first { $0.selected }?.id ?? 0) }, set: { subtitle = $0 })) {
                        Text("Aucun").tag(Int64(0))
                        ForEach(version.subtitles, id: \.id) { s in
                            Text(s.forced ? "\(s.label) (forcés)" : s.label).tag(s.id)
                        }
                    }
                    .pickerStyle(.inline)
                    .labelsHidden()
                }
            }
            .navigationTitle("Version")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button("Lire") {
                        play(VideoRequest(entry: entry, version: version, audio: audio, subtitle: subtitle >= 0 ? subtitle : nil, startMs: entry.resumeMs))
                    }
                    .bold()
                }
            }
            .onChange(of: index) {
                audio = nil
                subtitle = -1
            }
        }
    }
}

/// « 1 h 52 », « 47 min ».
func formatDuration(_ ms: UInt64) -> String {
    let m = Int(ms / 60_000)
    if m >= 60 { return m % 60 == 0 ? "\(m / 60) h" : "\(m / 60) h \(String(format: "%02d", m % 60))" }
    return "\(max(1, m)) min"
}
