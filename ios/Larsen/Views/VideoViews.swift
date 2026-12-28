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
        return q.isEmpty ? all : VideoCatalog.matching(q, in: all)
    }

    var body: some View {
        ScrollView {
            if !all.isEmpty && !catalog.unreachable.isEmpty {
                Label("Serveur injoignable : \(catalog.unreachable.joined(separator: ", "))", systemImage: "wifi.exclamationmark")
                    .font(.aura(.footnote, .semibold))
                    .foregroundStyle(Color.auraMuted)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal)
            }
            LazyVGrid(columns: [GridItem(.adaptive(minimum: 104, maximum: 170), spacing: 12, alignment: .top)], spacing: 24) {
                ForEach(shown, id: \.item.uid) { e in
                    NavigationLink(value: e) { PosterCard(entry: e) }
                        .buttonStyle(AuraPressStyle())
                        .contextMenu { WatchedMenu(entry: e) }
                }
            }
            .scrollTargetLayout()
            .padding(.horizontal)
            .padding(.vertical, 8)
        }
        .modifier(AuraKeepPlace())
        .auraScreen()
        .overlay {
            if !catalog.hasVideo {
                AuraEmptyView(
                    kind == .movie ? "Aucun film" : "Aucune série",
                    systemImage: kind == .movie ? "film" : "tv",
                    message: "Aucune bibliothèque de \(kind == .movie ? "films" : "séries") sur vos serveurs Plex ni sur ceux de vos amis."
                ) { await catalog.load(force: true) }
            } else if all.isEmpty && catalog.loading {
                AuraSkeleton(shape: .posters, count: 12).page()
            } else if all.isEmpty, let e = catalog.errorText {
                AuraErrorView("Connexion impossible", e) { await catalog.load(force: true) }
            } else if all.isEmpty {
                // Des bibliothèques, mais rien dedans (ou pas encore lu par le serveur).
                AuraEmptyView(
                    kind == .movie ? "Aucun film" : "Aucune série",
                    systemImage: kind == .movie ? "film" : "tv",
                    message: catalog.unreachable.isEmpty
                        ? "Vos bibliothèques sont vides pour l'instant."
                        : "Serveur injoignable : \(catalog.unreachable.joined(separator: ", ")).",
                    actionTitle: "Réessayer"
                ) { await catalog.load(force: true) }
            } else if shown.isEmpty {
                AuraEmptyView("Aucun résultat", systemImage: "magnifyingglass", message: "Rien ne correspond à « \(filter) ».")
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
            ArtworkView(key: entry.item.poster, size: 600, cornerRadius: AuraRadius.art, placeholder: entry.item.kind == .movie ? "film" : "tv", aspect: 2 / 3)
                .overlay(alignment: .bottom) { ProgressBar(entry: entry).padding(8) }
                .overlay(alignment: .topTrailing) {
                    if entry.watched {
                        Image(systemName: "checkmark.circle.fill")
                            .symbolRenderingMode(.palette)
                            .foregroundStyle(.white, .black.opacity(0.55))
                            .padding(8)
                            .accessibilityLabel("Vu")
                    }
                }
                .padding(.bottom, 8)
            Text(entry.item.title)
                .font(.aura(.subheadline, .bold))
                .foregroundStyle(Color.auraText)
                .lineLimit(1)
            Text(subtitle)
                .font(.aura(.footnote, .semibold))
                .foregroundStyle(Color.auraMuted)
                .lineLimit(1)
                .padding(.top, 4)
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
                Capsule().fill(.black.opacity(0.65))
                    .overlay(alignment: .leading) {
                        Capsule().fill(Color(hex: 0xf0b23c)).frame(width: g.size.width * min(1, Double(entry.resumeMs) / Double(d)))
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
        VStack(alignment: .leading, spacing: 12) {
            Text(title)
                .auraTitle()
                .padding(.horizontal)
                .accessibilityAddTraits(.isHeader)
            ScrollView(.horizontal, showsIndicators: false) {
                LazyHStack(alignment: .top, spacing: 12) {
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
            .auraShelfClip()
        }
    }
}

/// Rangées vidéo de l'Accueil : à reprendre, séries en cours, ajoutés récemment.
struct VideoHomeShelves: View {
    @Environment(VideoCatalog.self) private var catalog

    var body: some View {
        Group {
            if !catalog.resume.isEmpty { PosterShelf(title: "Reprendre", entries: catalog.resume) }
            if !catalog.ongoing.isEmpty { PosterShelf(title: "Séries en cours", entries: catalog.ongoing) }
            if !catalog.recent.isEmpty { PosterShelf(title: "Ajouts récents", entries: catalog.recent) }
        }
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
    /// Feuille « Version » ouverte, avec les versions chargées. Portées par l'élément présenté : avec
    /// `isPresented`, la feuille pouvait être construite avec la liste d'avant le chargement (vide).
    @State private var choice: VersionChoice?
    @State private var loadingVersions = false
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
            VStack(alignment: .leading, spacing: 24) {
                header
                if !v.summary.isEmpty {
                    Text(v.summary)
                        .font(.aura(.body))
                        .foregroundStyle(Color.auraText.opacity(0.85))
                        .frame(maxWidth: 720, alignment: .leading) // lignes lisibles sur grand écran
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
        .modifier(AuraBackdrop(key: v.backdrop))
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
        .sheet(item: $choice) { c in
            VersionSheet(entry: entry, versions: c.versions) { req in
                choice = nil
                video.play(req)
            }
            .presentationDetents([.medium, .large])
        }
        // Lecture finie (ici ou depuis un épisode) : la fiche reprend l'état des serveurs.
        .onChange(of: catalog.updated[entry.item.uid]) { _, fresh in
            if let fresh { entry = fresh }
        }
        .onChange(of: catalog.updated.count) {
            if v.kind == .show || v.kind == .season { Task { await loadChildren() } }
        }
        .task(id: entry.item.uid) {
            if v.kind == .show || v.kind == .season { await loadChildren() }
        }
    }

    private var header: some View {
        VideoHeader(entry: entry, facts: facts) {
            if playable { actions }
        }
        .padding(.horizontal)
        .padding(.top, 8)
    }

    private var actions: some View {
        AuraButtonRow {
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
            .buttonStyle(AuraPrimaryButtonStyle())
            .disabled(starting)
            if entry.resumeMs > 0 {
                Button {
                    Task { await play(startMs: 0) }
                } label: {
                    Image(systemName: "arrow.counterclockwise")
                }
                .buttonStyle(AuraSecondaryButtonStyle())
                .accessibilityLabel("Depuis le début")
            }
            Button {
                Task {
                    loadingVersions = true
                    defer { loadingVersions = false }
                    await loadVersions()
                    if !versions.isEmpty { choice = VersionChoice(versions: versions) }
                }
            } label: {
                Label("Version", systemImage: "slider.horizontal.3")
            }
            .buttonStyle(AuraSecondaryButtonStyle())
            .disabled(loadingVersions)
        }
    }

    @ViewBuilder private var childrenList: some View {
        if loadingChildren && children.isEmpty {
            AuraSkeleton(shape: v.kind == .show ? .posters : .rows, count: 3).padding(.horizontal)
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
                        .buttonStyle(AuraPressStyle())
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
        video.play(VideoRequest(entry: entry, version: first, audio: nil, subtitle: nil, startMs: startMs, versions: versions))
    }

    /// Bande-annonce : recherche dans le navigateur (Plex ne la sert pas aux applications tierces).
    private func trailer() {
        var c = URLComponents(string: "https://www.youtube.com/results")!
        c.queryItems = [URLQueryItem(name: "search_query", value: "\(v.title) \(v.year > 0 ? String(v.year) : "") bande-annonce")]
        if let url = c.url { openURL(url) }
    }
}

/// En-tête d'une fiche vidéo : affiche, titre, faits, boutons. Les boutons passent sous l'affiche en
/// étroit, à côté d'elle quand la place le permet.
private struct VideoHeader<Actions: View>: View {
    @Environment(\.auraSpace) private var space
    let entry: VideoEntry
    let facts: String
    @ViewBuilder var actions: Actions

    var body: some View {
        let v = entry.item
        VStack(alignment: .leading, spacing: 24) {
            HStack(alignment: .bottom, spacing: space.isWide ? 24 : 16) {
                ArtworkView(key: v.poster, size: 600, cornerRadius: AuraRadius.art, placeholder: v.kind == .movie ? "film" : "tv", aspect: 2 / 3)
                    .frame(width: posterWidth)
                VStack(alignment: .leading, spacing: 8) {
                    Text(v.title)
                        .font(.aura(space.isWide ? .largeTitle : .title2, .heavy))
                        .foregroundStyle(Color.auraText)
                        .lineLimit(3)
                        .minimumScaleFactor(0.8)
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
                    if space.isWide {
                        actions
                            .frame(maxWidth: 460)
                            .padding(.top, 8)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            if !space.isWide { actions }
        }
    }

    /// Part de la largeur, sans prendre toute la hauteur d'un écran bas (plié à l'horizontale).
    private var posterWidth: CGFloat {
        guard space.size.width > 0 else { return 120 }
        return min(200, max(96, space.size.width * 0.3), max(96, space.size.height * 0.4))
    }
}

private struct EpisodeRow: View {
    let entry: VideoEntry

    var body: some View {
        let v = entry.item
        HStack(spacing: 12) {
            ArtworkView(key: v.backdrop ?? v.poster, size: 400, cornerRadius: AuraRadius.art, placeholder: "tv", aspect: 16 / 9)
                .frame(width: 120)
                .overlay(alignment: .bottom) { ProgressBar(entry: entry).padding(4) }
            VStack(alignment: .leading, spacing: 4) {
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
        .padding(.vertical, 8)
        .contentShape(Rectangle())
        .accessibilityElement(children: .combine)
    }
}

// MARK: - « Version »

/// Versions proposées par la feuille.
struct VersionChoice: Identifiable {
    let id = UUID()
    let versions: [VideoVersion]
}

struct VersionSheet: View {
    let entry: VideoEntry
    let versions: [VideoVersion]
    let play: (VideoRequest) -> Void
    @State private var index = 0
    @State private var audio: Int64?
    @State private var subtitle: Int64 = -1

    /// Version choisie ; rien si la liste est vide.
    private var version: VideoVersion? { versions.indices.contains(index) ? versions[index] : versions.first }

    var body: some View {
        NavigationStack {
            Group {
                if let version {
                    form(version)
                } else {
                    AuraEmptyView("Aucune version", systemImage: "film", message: "Aucune version lisible sur les serveurs joignables.")
                }
            }
            .navigationTitle("Version")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button("Lire") {
                        guard let version else { return }
                        play(VideoRequest(entry: entry, version: version, audio: audio, subtitle: subtitle >= 0 ? subtitle : nil, startMs: entry.resumeMs, versions: versions))
                    }
                    .bold()
                    .disabled(version == nil)
                }
            }
            .onChange(of: index) {
                audio = nil
                subtitle = -1
            }
        }
    }

    private func form(_ version: VideoVersion) -> some View {
        Form {
            Section {
                Picker("Copie", selection: $index) {
                    ForEach(Array(versions.enumerated()), id: \.offset) { i, v in
                        VStack(alignment: .leading) {
                            Text(v.label.isEmpty ? "Fichier \(v.mediaIndex + 1)" : v.label)
                            Text(v.serverName).font(.aura(.footnote)).foregroundStyle(Color.auraMuted)
                        }
                        .tag(i)
                    }
                }
                .pickerStyle(.inline)
                .labelsHidden()
            } header: {
                Text("Copie").auraNote()
            }
            if !version.audio.isEmpty {
                Section {
                    Picker("Audio", selection: Binding(get: { audio ?? (version.audio.first { $0.selected } ?? version.audio.first)?.id ?? 0 }, set: { audio = $0 })) {
                        ForEach(version.audio, id: \.id) { a in Text(a.label).tag(a.id) }
                    }
                    .pickerStyle(.inline)
                    .labelsHidden()
                } header: {
                    Text("Audio").auraNote()
                }
            }
            Section {
                Picker("Sous-titres", selection: Binding(get: { subtitle >= 0 ? subtitle : (version.subtitles.first { $0.selected }?.id ?? 0) }, set: { subtitle = $0 })) {
                    Text("Aucun").tag(Int64(0))
                    ForEach(version.subtitles, id: \.id) { s in
                        Text(s.forced ? "\(s.label) (forcés)" : s.label).tag(s.id)
                    }
                }
                .pickerStyle(.inline)
                .labelsHidden()
            } header: {
                Text("Sous-titres").auraNote()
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
