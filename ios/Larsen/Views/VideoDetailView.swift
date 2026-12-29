// Fiche d'un film, d'une série, d'une saison ou d'un épisode : données de Plex, complétées par
// gregoarr quand il est lié (cœur, video_info.rs).

import SwiftUI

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
    @State private var chosen: VideoRequest?
    @State private var loadingVersions = false
    @State private var starting = false
    @State private var details: VideoDetails?
    /// Série ou saison : épisode que « Lire » doit lancer.
    @State private var next: VideoEntry?

    private var v: VideoItem { entry.item }
    private var playable: Bool { v.kind == .movie || v.kind == .episode }

    private var facts: String {
        var parts: [String] = []
        if v.kind == .episode { parts.append("\(v.showTitle) · Saison \(v.season), épisode \(v.episode)") }
        if let r = details?.contentRating, !r.isEmpty { parts.append(r) }
        if v.year > 0 && v.kind != .episode { parts.append(String(v.year)) }
        if v.durationMs > 0 && playable { parts.append(formatDuration(v.durationMs)) }
        if v.kind == .show || v.kind == .season {
            let n = entry.copies.map(\.leafCount).max() ?? 0
            if n > 0 { parts.append("\(n) épisode\(n > 1 ? "s" : "")") }
        }
        return parts.joined(separator: " · ")
    }

    private var servers: String {
        let names = Set(entry.copies.map { c in model.core.videoLibraries().first { $0.sourceId == c.sourceId }?.serverName ?? (c.sourceId.hasPrefix("plex:") ? "Plex" : "gregoarr") })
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
                if let details { VideoFacts(details: details) }
                if v.kind == .show || v.kind == .season { childrenList }
                if let details { VideoPeople(details: details) }
                if let related, !related.isEmpty { PosterShelf(title: "Titres associés", entries: related) }
                Label("Sur \(servers)", systemImage: entry.copies.count > 1 ? "square.stack.3d.up" : "server.rack")
                    .font(.aura(.footnote, .semibold))
                    .foregroundStyle(Color.auraFaint)
                    .padding(.horizontal)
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
        .sheet(item: $choice, onDismiss: {
            // Le lecteur s'ouvre une fois la feuille fermée, sinon elle l'emporterait avec elle.
            if let req = chosen { video.play(req) }
            chosen = nil
        }) { c in
            VersionSheet(entry: entry, versions: c.versions, preferred: c.versions.map { model.core.videoTracks(version: $0) }) { req in
                chosen = req
                choice = nil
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
            async let d: Void = loadDetails()
            if v.kind == .show || v.kind == .season { await loadChildren() }
            await d
        }
    }

    /// Titres associés tels que les grilles les connaissent (toutes leurs copies), sinon tels quels.
    private var related: [VideoEntry]? {
        details?.related.map { r in
            let uids = Set(r.copies.map(\.uid))
            return (catalog.movies + catalog.shows).first { $0.copies.contains { uids.contains($0.uid) } } ?? r
        }
    }

    private func loadDetails() async {
        guard let d = try? await model.core.videoDetails(copies: entry.copies) else { return }
        details = d
        entry = d.entry
    }

    private var header: some View {
        VideoHeader(entry: entry, facts: facts) {
            if playable || next != nil { actions }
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
                } else if let next, !playable {
                    Label("\(next.resumeMs > 0 ? "Reprendre" : "Lire") S\(next.item.season) É\(next.item.episode)", systemImage: "play.fill")
                } else if entry.resumeMs > 0 {
                    Label("Reprendre à \(formatDuration(entry.resumeMs))", systemImage: "play.fill")
                } else {
                    Label("Lire", systemImage: "play.fill")
                }
            }
            .buttonStyle(AuraPrimaryButtonStyle())
            .disabled(starting)
            if playable && entry.resumeMs > 0 {
                Button {
                    Task { await play(startMs: 0) }
                } label: {
                    Image(systemName: "arrow.counterclockwise")
                }
                .buttonStyle(AuraSecondaryButtonStyle())
                .accessibilityLabel("Depuis le début")
            }
            if playable {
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
        next = try? await VideoPlayback.next(of: entry, core: model.core).0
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

    /// Film ou épisode ; pour une série ou une saison, l'épisode à voir.
    private func play(startMs: UInt64) async {
        starting = true
        defer { starting = false }
        if playable {
            await video.play(entry, startMs: startMs)
        } else if let next {
            await video.play(next, startMs: next.resumeMs)
        }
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

/// Genres, notes, studio et accroche.
private struct VideoFacts: View {
    let details: VideoDetails

    var body: some View {
        let lines = [details.genres.joined(separator: " · "), details.studio].filter { !$0.isEmpty }
        if !lines.isEmpty || !details.ratings.isEmpty {
            VStack(alignment: .leading, spacing: 8) {
                ForEach(Array(details.ratings.enumerated()), id: \.offset) { _, r in
                    HStack(spacing: 8) {
                        Image(systemName: "star.fill").foregroundStyle(Color.auraAccent).accessibilityHidden(true)
                        Text(r.value).foregroundStyle(Color.auraText)
                        Text(r.source).foregroundStyle(Color.auraMuted)
                    }
                    .accessibilityElement(children: .combine)
                }
                ForEach(lines, id: \.self) { Text($0).foregroundStyle(Color.auraMuted) }
            }
            .font(.aura(.subheadline, .semibold))
            .padding(.horizontal)
        }
    }
}

/// Réalisation et distribution.
private struct VideoPeople: View {
    let details: VideoDetails
    @ScaledMetric(relativeTo: .footnote) private var width = 88.0

    var body: some View {
        if !details.directors.isEmpty {
            VStack(alignment: .leading, spacing: 4) {
                Text("Réalisation").auraKicker(.auraFaint)
                Text(details.directors.map(\.name).joined(separator: ", "))
                    .font(.aura(.body, .semibold))
                    .foregroundStyle(Color.auraText)
            }
            .padding(.horizontal)
            .accessibilityElement(children: .combine)
        }
        if !details.cast.isEmpty {
            VStack(alignment: .leading, spacing: 12) {
                Text("Distribution")
                    .auraTitle()
                    .padding(.horizontal)
                    .accessibilityAddTraits(.isHeader)
                ScrollView(.horizontal, showsIndicators: false) {
                    LazyHStack(alignment: .top, spacing: 12) {
                        ForEach(Array(details.cast.prefix(30).enumerated()), id: \.offset) { _, p in
                            VStack(spacing: 4) {
                                ArtworkView(key: p.photo, size: 200, cornerRadius: 100, placeholder: "person.fill")
                                    .frame(width: 72)
                                Text(p.name)
                                    .font(.aura(.footnote, .bold))
                                    .foregroundStyle(Color.auraText)
                                if !p.role.isEmpty {
                                    Text(p.role)
                                        .font(.aura(.caption, .semibold))
                                        .foregroundStyle(Color.auraMuted)
                                }
                            }
                            .lineLimit(2)
                            .multilineTextAlignment(.center)
                            .frame(width: width)
                            .accessibilityElement(children: .combine)
                        }
                    }
                }
                .contentMargins(.horizontal, 16, for: .scrollContent)
                .auraShelfClip()
            }
        }
    }
}
