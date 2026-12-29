// Films et séries : onglets en grille d'affiches (tris, filtres), rangées de l'Accueil et feuille
// « Version » (copie, audio, sous-titres). La fiche est dans VideoDetailView.swift. Toutes les copies d'une
// œuvre (serveurs à soi et des amis) sont réunies par le cœur.

import SwiftUI

// MARK: - Onglets Films et Séries

struct VideoGridView: View {
    @Environment(VideoCatalog.self) private var catalog
    @Environment(AppModel.self) private var model
    let kind: VideoKind
    @State private var filter = ""
    @AppStorage("larsen.video.sort") private var sort = VideoSort.recent
    @AppStorage("larsen.video.unseen") private var unseenOnly = false
    @State private var genre: String?

    private var title: String { kind == .movie ? "Films" : "Séries" }
    private var all: [VideoEntry] { kind == .movie ? catalog.movies : catalog.shows }
    private var shown: [VideoEntry] {
        let q = filter.trimmingCharacters(in: .whitespaces)
        // Une recherche se classe par pertinence, pas selon le tri.
        let kept = (q.isEmpty ? all : catalog.search(q, kind: kind)).filter { e in
            (!unseenOnly || !e.watched) && (genre == nil || e.copies.contains { $0.genres.contains(genre!) })
        }
        return q.isEmpty ? sort.apply(kept) : kept
    }
    private var genres: [String] {
        Array(Set(all.flatMap { $0.copies.flatMap(\.genres) })).sorted { $0.localizedStandardCompare($1) == .orderedAscending }
    }
    private var filtered: Bool { unseenOnly || genre != nil }

    var body: some View {
        ScrollView {
            if !all.isEmpty && !catalog.unreachable.isEmpty {
                Label("Serveur injoignable : \(catalog.unreachable.joined(separator: ", "))", systemImage: "wifi.exclamationmark")
                    .font(.aura(.footnote, .semibold))
                    .foregroundStyle(Color.auraMuted)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal)
            }
            LazyVGrid(columns: [GridItem(.adaptive(minimum: Looks.shared.column(104), maximum: 170), spacing: 12, alignment: .top)], spacing: 24) {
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
                AuraEmptyView(
                    "Aucun résultat",
                    systemImage: "magnifyingglass",
                    message: filter.isEmpty ? "Rien ne correspond à ces filtres." : "Rien ne correspond à « \(filter) ».",
                    actionTitle: "Retirer les filtres",
                    action: filtered ? { unseenOnly = false; genre = nil } : nil
                )
            }
        }
        .searchable(text: $filter, placement: .navigationBarDrawer(displayMode: .automatic), prompt: "Filtrer les \(title.lowercased())")
        .navigationTitle(title)
        .toolbar {
            if !all.isEmpty {
                ToolbarItem(placement: .topBarTrailing) { arrangeMenu }
            }
        }
        .refreshable { await catalog.load(force: true) }
        .task(id: model.revision) { await catalog.load() }
    }

    private var arrangeMenu: some View {
        Menu {
            Picker("Trier par", selection: $sort) {
                ForEach(VideoSort.allCases, id: \.self) { Text($0.label).tag($0) }
            }
            Section {
                Toggle("Non vus", systemImage: "eye.slash", isOn: $unseenOnly)
                if !genres.isEmpty {
                    Picker(selection: $genre) {
                        Text("Tous les genres").tag(String?.none)
                        ForEach(genres, id: \.self) { Text($0).tag(String?.some($0)) }
                    } label: {
                        Label(genre ?? "Genre", systemImage: "theatermasks")
                    }
                    .pickerStyle(.menu)
                }
            }
            if let page = model.core.gregoarrPage(query: "", kind: kind).flatMap(URL.init) {
                Link(destination: page) { Label("Demander sur gregoarr", systemImage: "plus.circle") }
            }
        } label: {
            Image(systemName: filtered ? "line.3.horizontal.decrease.circle.fill" : "line.3.horizontal.decrease.circle")
        }
        .accessibilityLabel("Trier et filtrer")
    }
}

/// Tris des films et des séries.
enum VideoSort: String, CaseIterable {
    case recent, title, year

    var label: String {
        switch self {
        case .recent: "Ajouts récents"
        case .title: "Titre"
        case .year: "Année"
        }
    }

    /// `list` arrive triée par titre (cœur) : cet ordre départage les égalités.
    func apply(_ list: [VideoEntry]) -> [VideoEntry] {
        func by(_ key: (VideoEntry) -> Int64) -> [VideoEntry] {
            list.enumerated().map { ($0.offset, key($0.element), $0.element) }.sorted { ($1.1, $0.0) < ($0.1, $1.0) }.map(\.2)
        }
        switch self {
        case .title: return list
        case .recent: return by { $0.copies.map(\.addedAt).max() ?? 0 }
        case .year: return by { Int64($0.item.year) }
        }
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

struct ProgressBar: View {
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
                        NavigationLink(value: e) { PosterCard(entry: e).frame(width: Looks.shared.column(120)) }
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
    @AppStorage(HomeRow.key) private var hidden = ""
    @Environment(VideoCatalog.self) private var catalog

    var body: some View {
        Group {
            if !catalog.resume.isEmpty, HomeRow.shown("video-resume", hidden) { PosterShelf(title: "Reprendre", entries: catalog.resume) }
            if !catalog.ongoing.isEmpty, HomeRow.shown("video-ongoing", hidden) { PosterShelf(title: "Séries en cours", entries: catalog.ongoing) }
            if !catalog.recent.isEmpty, HomeRow.shown("video-recent", hidden) { PosterShelf(title: "Ajouts récents", entries: catalog.recent) }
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
                    model.offline.reload()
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
        OfflineButton(target: .video(entry))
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
    /// Pistes voulues par les réglages, version par version.
    var preferred: [VideoTracks] = []
    let play: (VideoRequest) -> Void
    @State private var index = 0
    @State private var audio: Int64?
    @State private var subtitle: Int64 = -1

    private var wanted: VideoTracks { preferred.indices.contains(index) ? preferred[index] : VideoTracks(audio: nil, subtitle: nil) }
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
                        play(VideoRequest(entry: entry, version: version, audio: audio ?? wanted.audio, subtitle: subtitle >= 0 ? subtitle : wanted.subtitle, startMs: entry.resumeMs, versions: versions))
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
                    Picker("Audio", selection: Binding(get: { audio ?? wanted.audio ?? (version.audio.first { $0.selected } ?? version.audio.first)?.id ?? 0 }, set: { audio = $0 })) {
                        ForEach(version.audio, id: \.id) { a in Text(a.label).tag(a.id) }
                    }
                    .pickerStyle(.inline)
                    .labelsHidden()
                } header: {
                    Text("Audio").auraNote()
                }
            }
            Section {
                Picker("Sous-titres", selection: Binding(get: { subtitle >= 0 ? subtitle : (wanted.subtitle ?? version.subtitles.first { $0.selected }?.id ?? 0) }, set: { subtitle = $0 })) {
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
