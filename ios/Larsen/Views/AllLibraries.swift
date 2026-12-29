// « Toutes les bibliothèques » : albums, artistes et titres de la bibliothèque commune réunis
// grâce à l'index local (cœur : index.rs), comme sur le bureau. Doublons fusionnés ; la copie
// ouverte est de préférence sur un serveur à soi, et le lecteur bascule sur une autre copie si
// un serveur ne répond pas.

import SwiftUI

/// Tuiles de la page Bibliothèque.
struct AllLibrariesSection: View {
    @Environment(AppModel.self) private var model
    @Environment(Player.self) private var player
    private var columns: [GridItem] { [GridItem(.adaptive(minimum: Looks.shared.column(150)), spacing: 12)] }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Toutes les bibliothèques")
                .auraKicker(player.palette.accent)
            AuraGlassGroup {
                LazyVGrid(columns: columns, spacing: 12) {
                    NavigationLink(value: LibraryRoute.allAlbums) { LibraryTile(title: "Albums", symbol: "square.stack.fill") }
                    NavigationLink(value: LibraryRoute.allArtists) { LibraryTile(title: "Artistes", symbol: "music.mic") }
                    NavigationLink(value: LibraryRoute.allTracks) { LibraryTile(title: "Titres", symbol: "music.note") }
                    Button {
                        Task { await shuffleAll() }
                    } label: {
                        LibraryTile(title: "Lecture aléatoire", symbol: "shuffle")
                    }
                }
                .buttonStyle(AuraPressStyle())
            }
        }
    }

    private func shuffleAll() async {
        do {
            let page = try await model.core.indexTracks(libraryIds: model.indexLibraryIDs, sort: .random, offset: 0, limit: 200)
            if page.items.isEmpty { model.toast("L'index local est vide") } else { player.play(page.items) }
        } catch {
            model.toast(describe(error))
        }
    }
}

/// Liste paginée de l'index, avec saut à une lettre.
@MainActor @Observable
final class IndexPager<Item> {
    var items: [Item] = []
    var total = 0
    var letters: [IndexLetter] = []
    var loading = false
    var errorText: String?
    private var exhausted = false
    private let page: UInt32 = 200
    private let fetch: (UInt32, UInt32) async throws -> (Int, [Item], [IndexLetter])

    init(fetch: @escaping (UInt32, UInt32) async throws -> (Int, [Item], [IndexLetter])) {
        self.fetch = fetch
    }

    func reload() async {
        items = []
        exhausted = false
        await loadMore()
    }

    func loadMore(upTo index: Int = 0) async {
        guard !loading, !exhausted else { return }
        loading = true
        defer { loading = false }
        // Saut à une lettre lointaine : tout l'écart d'un coup plutôt que page par page.
        let want = UInt32(max(Int(page), index + Int(page) - items.count))
        do {
            let (t, next, l) = try await fetch(UInt32(items.count), want)
            if items.isEmpty { letters = l }
            total = t
            items += next
            exhausted = next.count < Int(want) || items.count >= t
            errorText = nil
        } catch {
            errorText = describe(error)
            exhausted = true
        }
    }

    /// Charge jusqu'à l'élément `index` (saut à une lettre).
    func ensure(_ index: Int) async {
        while items.count <= index && !exhausted {
            // Une page est peut-être déjà en route (fin de liste atteinte) : on l'attend.
            if loading {
                try? await Task.sleep(for: .milliseconds(40))
                continue
            }
            let before = items.count
            await loadMore(upTo: index)
            if items.count == before { break }
        }
    }

    /// Position de chaque lettre dans la liste.
    var letterStarts: [(String, Int)] {
        var at = 0
        return letters.map { l in
            defer { at += Int(l.count) }
            return (l.letter, at)
        }
    }
}

/// Index A–Z à droite de la liste.
struct LetterRail: View {
    let starts: [(String, Int)]
    let pick: (Int) -> Void

    var body: some View {
        VStack(spacing: 1) {
            ForEach(starts, id: \.0) { l in
                Button {
                    pick(l.1)
                } label: {
                    Text(l.0)
                        .font(.aura(.caption, .bold))
                        .frame(width: 22, height: 15)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .foregroundStyle(.tint)
                .accessibilityLabel("Lettre \(l.0)")
            }
        }
        .padding(.vertical, 8)
        .padding(.trailing, 2)
        .sensoryFeedback(.selection, trigger: starts.count)
    }
}

private func serversLabel(_ s: [String]) -> String? {
    s.count > 1 ? s.joined(separator: " · ") : s.first
}

struct AllAlbumsView: View {
    @Environment(AppModel.self) private var model
    @State private var sort: IndexSort = .title
    @State private var pager: IndexPager<MergedAlbum>?
    @State private var scrollID: String?
    @State private var loadedKey = ""
    private var columns: [GridItem] { [GridItem(.adaptive(minimum: Looks.shared.column(150)), spacing: 12)] }

    var body: some View {
        ScrollViewReader { proxy in
            ScrollView {
                if let pager {
                    LazyVGrid(columns: columns, spacing: 24) {
                        ForEach(pager.items, id: \.album.uid) { m in
                            NavigationLink(value: m.album) {
                                CoverCard(artwork: m.album.artwork, title: m.album.title, subtitle: m.album.artist,
                                          placeholder: "square.stack", badge: serversLabel(m.servers))
                            }
                            .buttonStyle(AuraPressStyle())
                            .contextMenu { AlbumMenuItems(album: m.album) }
                            .id(m.album.uid)
                            .onAppear {
                                if m.album.uid == pager.items.last?.album.uid { Task { await pager.loadMore() } }
                            }
                        }
                    }
                    .scrollTargetLayout()
                    .padding(.horizontal)
                    .padding(.trailing, sort == .title ? 14 : 0)
                    .padding(.bottom, 24)
                }
            }
            // Grille paresseuse : scrollPosition est plus fiable que scrollTo pour un élément lointain.
            .scrollPosition(id: $scrollID, anchor: .top)
            .overlay(alignment: .trailing) {
                if sort == .title, let pager, !pager.letters.isEmpty {
                    LetterRail(starts: pager.letterStarts) { i in
                        Task {
                            await pager.ensure(i)
                            if i < pager.items.count { scrollID = pager.items[i].album.uid }
                        }
                    }
                }
            }
        }
        .overlay { IndexOverlay(loading: pager?.loading ?? true, empty: pager?.items.isEmpty ?? true, error: pager?.errorText) { await pager?.reload() } }
        .auraScreen()
        .navigationTitle("Albums")
        .navigationSubtitleIfAvailable(pager.map { "\($0.total) albums" })
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                Menu {
                    Picker("Trier par", selection: $sort) {
                        Text("Titre").tag(IndexSort.title)
                        Text("Artiste").tag(IndexSort.artist)
                        Text("Année").tag(IndexSort.year)
                        Text("Ajout récent").tag(IndexSort.recentlyAdded)
                    }
                } label: {
                    Image(systemName: "arrow.up.arrow.down")
                }
                .accessibilityLabel("Trier")
            }
        }
        .task(id: "\(model.revision)|\(String(describing: sort))") {
            // Retour d'un album ou d'un artiste : on garde la liste (et la position).
            let key = "\(model.revision)|\(String(describing: sort))"
            guard key != loadedKey else { return }
            loadedKey = key
            let core = model.core, libs = model.indexLibraryIDs, s = sort
            let p = IndexPager<MergedAlbum> { off, lim in
                let r = try await core.indexAlbums(libraryIds: libs, sort: s, offset: off, limit: lim)
                return (Int(r.total), r.items, r.letters)
            }
            pager = p
            await p.reload()
        }
    }
}

struct AllArtistsView: View {
    @Environment(AppModel.self) private var model
    @State private var sort: IndexSort = .title
    @State private var pager: IndexPager<MergedArtist>?
    @State private var loadedKey = ""

    var body: some View {
        ScrollViewReader { proxy in
            List {
                if let pager {
                    ForEach(pager.items, id: \.artist.uid) { m in
                        NavigationLink(value: m.artist) {
                            HStack {
                                ArtistRow(artist: m.artist)
                                Spacer(minLength: 8)
                                if let s = serversLabel(m.servers) {
                                    Text(s)
                                        .font(.aura(.caption, .semibold))
                                        .foregroundStyle(Color.auraFaint)
                                        .lineLimit(1)
                                }
                            }
                        }
                        .auraRow()
                        .onAppear {
                            if m.artist.uid == pager.items.last?.artist.uid { Task { await pager.loadMore() } }
                        }
                    }
                }
            }
            .listStyle(.plain)
            .contentMargins(.trailing, sort == .title ? 18 : 0, for: .scrollContent)
            .overlay(alignment: .trailing) {
                if sort == .title, let pager, !pager.letters.isEmpty {
                    LetterRail(starts: pager.letterStarts) { i in
                        Task {
                            await pager.ensure(i)
                            // Laisser la liste afficher les pages ajoutées avant d'y défiler.
                            try? await Task.sleep(for: .milliseconds(80))
                            if i < pager.items.count { proxy.scrollTo(pager.items[i].artist.uid, anchor: .top) }
                        }
                    }
                }
            }
        }
        .overlay { IndexOverlay(loading: pager?.loading ?? true, empty: pager?.items.isEmpty ?? true, error: pager?.errorText) { await pager?.reload() } }
        .auraScreen()
        .navigationTitle("Artistes")
        .navigationSubtitleIfAvailable(pager.map { "\($0.total) artistes" })
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                Menu {
                    Picker("Trier par", selection: $sort) {
                        Text("Nom").tag(IndexSort.title)
                        Text("Ajout récent").tag(IndexSort.recentlyAdded)
                    }
                } label: {
                    Image(systemName: "arrow.up.arrow.down")
                }
                .accessibilityLabel("Trier")
            }
        }
        .task(id: "\(model.revision)|\(String(describing: sort))") {
            // Retour d'un album ou d'un artiste : on garde la liste (et la position).
            let key = "\(model.revision)|\(String(describing: sort))"
            guard key != loadedKey else { return }
            loadedKey = key
            let core = model.core, libs = model.indexLibraryIDs, s = sort
            let p = IndexPager<MergedArtist> { off, lim in
                let r = try await core.indexArtists(libraryIds: libs, sort: s, offset: off, limit: lim)
                return (Int(r.total), r.items, r.letters)
            }
            pager = p
            await p.reload()
        }
    }
}

struct AllTracksView: View {
    @Environment(AppModel.self) private var model
    @Environment(Player.self) private var player
    @State private var sort: IndexSort = .title
    @State private var pager: IndexPager<Track>?
    @State private var loadedKey = ""

    var body: some View {
        ScrollViewReader { proxy in
            List {
                if let pager {
                    ForEach(Array(pager.items.enumerated()), id: \.element.uid) { i, t in
                        Button {
                            player.play(pager.items, startAt: i)
                        } label: {
                            TrackRow(track: t)
                        }
                        .trackActions(t)
                        .auraRow()
                        .onAppear {
                            if t.uid == pager.items.last?.uid { Task { await pager.loadMore() } }
                        }
                    }
                }
            }
            .listStyle(.plain)
            .contentMargins(.trailing, sort == .title ? 18 : 0, for: .scrollContent)
            .overlay(alignment: .trailing) {
                if sort == .title, let pager, !pager.letters.isEmpty {
                    LetterRail(starts: pager.letterStarts) { i in
                        Task {
                            await pager.ensure(i)
                            // Laisser la liste afficher les pages ajoutées avant d'y défiler.
                            try? await Task.sleep(for: .milliseconds(80))
                            if i < pager.items.count { proxy.scrollTo(pager.items[i].uid, anchor: .top) }
                        }
                    }
                }
            }
        }
        .overlay { IndexOverlay(loading: pager?.loading ?? true, empty: pager?.items.isEmpty ?? true, error: pager?.errorText) { await pager?.reload() } }
        .auraScreen()
        .navigationTitle("Titres")
        .navigationSubtitleIfAvailable(pager.map { "\($0.total) titres" })
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                Menu {
                    Picker("Trier par", selection: $sort) {
                        Text("Titre").tag(IndexSort.title)
                        Text("Artiste").tag(IndexSort.artist)
                        Text("Album").tag(IndexSort.album)
                        Text("Ajout récent").tag(IndexSort.recentlyAdded)
                    }
                } label: {
                    Image(systemName: "arrow.up.arrow.down")
                }
                .accessibilityLabel("Trier")
            }
        }
        .task(id: "\(model.revision)|\(String(describing: sort))") {
            // Retour d'un album ou d'un artiste : on garde la liste (et la position).
            let key = "\(model.revision)|\(String(describing: sort))"
            guard key != loadedKey else { return }
            loadedKey = key
            let core = model.core, libs = model.indexLibraryIDs, s = sort
            let p = IndexPager<Track> { off, lim in
                let r = try await core.indexTracks(libraryIds: libs, sort: s, offset: off, limit: lim)
                return (Int(r.total), r.items, r.letters)
            }
            pager = p
            await p.reload()
        }
    }
}

private struct IndexOverlay: View {
    let loading: Bool
    let empty: Bool
    let error: String?
    let retry: () async -> Void

    var body: some View {
        if empty && loading {
            AuraSkeleton(shape: .rows).page()
        } else if empty, let error {
            AuraEmptyView("Index indisponible", systemImage: "exclamationmark.triangle", message: error, actionTitle: "Réessayer", action: retry)
        } else if empty {
            AuraEmptyView("Index vide", systemImage: "tray",
                                   message: "Lancez une synchronisation dans Réglages › Bibliothèque commune.")
        }
    }
}

extension View {
    /// Sous-titre de navigation (iOS 26), sinon rien.
    @ViewBuilder
    func navigationSubtitleIfAvailable(_ text: String?) -> some View {
        if #available(iOS 26, *), let text {
            self.navigationSubtitle(text)
        } else {
            self
        }
    }
}

/// Réglages › Bibliothèque commune › Index local.
struct IndexSection: View {
    @Environment(AppModel.self) private var model
    @State private var confirmDelete = false

    var body: some View {
        @Bindable var model = model
        let st = model.indexStatus
        Section {
            Toggle("Index local", isOn: $model.indexEnabled)
            if model.indexEnabled {
                if let st, st.exists {
                    LabeledContent("Contenu", value: "\(st.albums.formatted()) albums · \(st.artists.formatted()) artistes · \(st.tracks.formatted()) titres")
                    LabeledContent("Taille", value: ByteCountFormatter.string(fromByteCount: Int64(st.sizeBytes), countStyle: .file))
                    if let last = st.lastSync {
                        LabeledContent("Dernière synchro", value: Date(timeIntervalSince1970: TimeInterval(last)).formatted(.relative(presentation: .named)))
                    }
                }
                if let st, !st.progress.isEmpty {
                    ForEach(st.progress, id: \.sourceId) { p in
                        IndexProgressRow(progress: p)
                    }
                }
                if st?.running == true {
                    Button("Annuler la synchronisation", role: .destructive) { model.core.indexCancel() }
                } else {
                    Button("Synchroniser maintenant") { model.startIndexSync() }
                }
                Toggle("Mettre à jour au lancement", isOn: $model.indexAuto)
                if st?.exists == true, st?.running == false {
                    Button("Supprimer l'index", role: .destructive) { confirmDelete = true }
                }
            }
        } header: {
            Text("Index local").auraNote()
        } footer: {
            Text("Pour parcourir toutes les bibliothèques cochées comme une seule (Bibliothèque › Toutes les bibliothèques). Larsen recopie sur l'iPhone leurs titres, artistes et albums — jamais l'audio — en restant doux avec les serveurs de vos amis.").auraNote()
        }
        .confirmationDialog("Supprimer l'index local ?", isPresented: $confirmDelete, titleVisibility: .visible) {
            Button("Supprimer", role: .destructive) {
                do {
                    try model.core.indexDelete()
                    model.indexEnabled = false
                } catch {
                    model.toast(describe(error))
                }
                model.refreshIndexStatus()
            }
        }
        .task(id: st?.running == true) {
            model.refreshIndexStatus()
            // Pendant une synchro : progression relue deux fois par seconde.
            while model.indexStatus?.running == true, !Task.isCancelled {
                try? await Task.sleep(for: .milliseconds(500))
                model.refreshIndexStatus()
            }
        }
    }
}

private struct IndexProgressRow: View {
    let progress: IndexProgress

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text(progress.name).foregroundStyle(Color.auraText)
                Spacer()
                Text(label)
                    .font(.aura(.caption, .semibold))
                    .foregroundStyle(progress.phase == "erreur" ? Color.auraDanger : Color.auraMuted)
            }
            if ["artistes", "albums", "titres"].contains(progress.phase), progress.total > 0 {
                ProgressView(value: Double(min(progress.done, progress.total)), total: Double(progress.total))
            }
            if !progress.error.isEmpty {
                Text(progress.error)
                    .font(.aura(.caption))
                    .foregroundStyle(Color.auraMuted)
                    .lineLimit(2)
            }
        }
        .accessibilityElement(children: .combine)
    }

    private var label: String {
        switch progress.phase {
        case "attente": "En attente"
        case "ok": "À jour"
        case "erreur": "Hors ligne"
        case "annulé": "Annulé"
        default: "\(progress.phase.capitalized) · \(progress.done.formatted())/\(progress.total.formatted())"
        }
    }
}
