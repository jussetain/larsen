// Fonctions reprises du bureau : playlists modifiables, infos techniques, Explorer (genres,
// décennies, voyage dans le temps), vue Titres, artistes similaires, bibliothèque commune,
// Last.fm et serveur Plex ajouté à la main.

import SwiftUI

// MARK: - Ajouter à une playlist

struct PlaylistPickerSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let request: PlaylistRequest
    @State private var playlists: [Playlist] = []
    @State private var loading = true
    @State private var naming = false
    @State private var newTitle = ""
    @State private var busy = false

    var body: some View {
        NavigationStack {
            List {
                Section {
                    Button {
                        newTitle = ""
                        naming = true
                    } label: {
                        Label("Nouvelle playlist…", systemImage: "plus")
                    }
                }
                Section("Playlists") {
                    ForEach(playlists.filter { !$0.smart }, id: \.uid) { p in
                        Button {
                            Task { await add(to: p) }
                        } label: {
                            PlaylistRow(playlist: p)
                        }
                        .foregroundStyle(Color.auraText)
                    }
                }
            }
            .disabled(busy)
            .overlay {
                if loading { ProgressView() }
            }
            .navigationTitle(request.tracks.count == 1 ? "Ajouter le titre" : "Ajouter \(request.tracks.count) titres")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Annuler") { dismiss() } }
            }
            .alert("Nouvelle playlist", isPresented: $naming) {
                TextField("Nom", text: $newTitle)
                Button("Créer") { Task { await create() } }
                    .disabled(newTitle.trimmingCharacters(in: .whitespaces).isEmpty)
                Button("Annuler", role: .cancel) {}
            }
            .task { await load() }
        }
    }

    private func load() async {
        defer { loading = false }
        guard let lib = model.selectedLibrary else { return }
        playlists = (try? await model.core.playlists(libraryId: lib.id)) ?? []
    }

    private func add(to p: Playlist) async {
        busy = true
        defer { busy = false }
        do {
            try await model.core.addToPlaylist(playlist: p, tracks: request.tracks)
            model.toast("Ajouté à « \(p.title) »")
            dismiss()
        } catch {
            model.toast(describe(error))
        }
    }

    private func create() async {
        guard let lib = model.selectedLibrary else { return }
        let title = newTitle.trimmingCharacters(in: .whitespaces)
        busy = true
        defer { busy = false }
        do {
            _ = try await model.core.createPlaylist(libraryId: lib.id, title: title, tracks: request.tracks)
            model.toast("Playlist « \(title) » créée")
            dismiss()
        } catch {
            model.toast(describe(error))
        }
    }
}

// MARK: - Infos techniques

struct TrackDetailsSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let track: Track
    @State private var details: TrackDetails?
    @State private var errorText: String?

    var body: some View {
        NavigationStack {
            List {
                Section {
                    LabeledContent("Titre", value: track.title)
                    LabeledContent("Artiste", value: track.artist)
                    if !track.album.isEmpty { LabeledContent("Album", value: track.album) }
                    LabeledContent("Durée", value: formatDuration(ms: track.durationMs))
                }
                if let d = details {
                    Section {
                        row("Codec", d.codec?.uppercased())
                        row("Conteneur", d.container?.uppercased())
                        row("Débit", d.bitrate.map { "\($0) kbit/s" })
                        row("Fréquence", d.sampleRate.map { String(format: "%.1f kHz", Double($0) / 1000) })
                        row("Profondeur", d.bitDepth.map { "\($0) bits" })
                        row("Canaux", d.channelLayout ?? d.channels.map { $0 == 2 ? "Stéréo" : $0 == 1 ? "Mono" : "\($0) canaux" })
                        row("Taille", d.sizeBytes.map { ByteCountFormatter.string(fromByteCount: Int64($0), countStyle: .file) })
                    } header: {
                        Text("Fichier").auraNote()
                    }
                    Section {
                        row("Gain du titre", d.gainDb.map { String(format: "%+.1f dB", $0) })
                        row("Gain de l'album", d.albumGainDb.map { String(format: "%+.1f dB", $0) })
                        row("Crête", d.peak.map { String(format: "%.3f", $0) })
                        row("Intensité", d.loudnessLufs.map { String(format: "%.1f LUFS", $0) })
                    } header: {
                        Text("Volume").auraNote()
                    }
                    if let n = d.playCount {
                        Section { LabeledContent("Écoutes", value: "\(n)") }
                    }
                } else if let errorText {
                    Text(errorText).foregroundStyle(Color.auraMuted)
                } else {
                    ProgressView().frame(maxWidth: .infinity)
                }
            }
            .navigationTitle("Infos techniques")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) { Button("OK") { dismiss() } }
            }
            .task {
                do { details = try await model.core.trackDetails(track: track) } catch { errorText = describe(error) }
            }
        }
        .presentationDetents([.medium, .large])
    }

    @ViewBuilder
    private func row(_ label: String, _ value: String?) -> some View {
        if let value, !value.isEmpty { LabeledContent(label, value: value) }
    }
}

// MARK: - Explorer : genres, décennies, voyage dans le temps

struct ExploreView: View {
    @Environment(AppModel.self) private var model
    @Environment(Player.self) private var player
    @State private var genres: [Tag] = []
    @State private var decades: [Tag] = []
    @State private var moods: [Tag] = []
    @State private var loading = false
    private var columns: [GridItem] { [GridItem(.adaptive(minimum: Looks.shared.column(140)), spacing: 12)] }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 24) {
                if let lib = model.selectedLibrary {
                    VStack(alignment: .leading, spacing: 12) {
                        Text("Radios").auraTitle().accessibilityAddTraits(.isHeader)
                        Text("Une sélection au hasard qui se prolonge tant que vous l'écoutez.")
                            .font(.aura(.subheadline, .semibold))
                            .foregroundStyle(Color.auraMuted)
                        LazyVGrid(columns: columns, spacing: 12) {
                            Button {
                                Task { await player.startLibraryRadio(lib) }
                            } label: {
                                TagChip(title: model.commonLibraryIDs == nil ? lib.title : "Toutes les bibliothèques", symbol: "dot.radiowaves.left.and.right")
                            }
                            ForEach(moods, id: \.id) { m in
                                Button {
                                    Task { await radio(m, .mood) }
                                } label: {
                                    TagChip(title: m.title, symbol: "sparkles")
                                }
                                .accessibilityHint("Lance la radio de cette ambiance")
                            }
                        }
                    }
                }
                if !decades.isEmpty {
                    VStack(alignment: .leading, spacing: 12) {
                        Text("Voyage dans le temps").auraTitle().accessibilityAddTraits(.isHeader)
                        Text("Un mix au hasard d'une décennie de votre bibliothèque.")
                            .font(.aura(.subheadline, .semibold))
                            .foregroundStyle(Color.auraMuted)
                        LazyVGrid(columns: columns, spacing: 12) {
                            ForEach(decades, id: \.id) { d in
                                Menu {
                                    Button {
                                        Task { await travel(d) }
                                    } label: {
                                        Label("Lancer le mix", systemImage: "play.fill")
                                    }
                                    NavigationLink(value: LibraryRoute.albums(title: d.title, filter: AlbumFilter(genre: nil, decade: d.id, unplayed: false, rated: false))) {
                                        Label("Voir les albums", systemImage: "square.stack")
                                    }
                                } label: {
                                    TagChip(title: d.title, symbol: "clock.arrow.circlepath")
                                }
                            }
                        }
                    }
                }
                if !genres.isEmpty {
                    VStack(alignment: .leading, spacing: 12) {
                        Text("Genres").auraTitle().accessibilityAddTraits(.isHeader)
                        LazyVGrid(columns: columns, spacing: 12) {
                            ForEach(genres, id: \.id) { g in
                                Menu {
                                    Button {
                                        Task { await radio(g, .genre) }
                                    } label: {
                                        Label("Lancer la radio", systemImage: "dot.radiowaves.left.and.right")
                                    }
                                    NavigationLink(value: LibraryRoute.albums(title: g.title, filter: AlbumFilter(genre: g.id, decade: nil, unplayed: false, rated: false))) {
                                        Label("Voir les albums", systemImage: "square.stack")
                                    }
                                } label: {
                                    TagChip(title: g.title, symbol: "guitars")
                                }
                            }
                        }
                    }
                }
            }
            .buttonStyle(AuraPressStyle())
            .padding()
        }
        .auraScreen()
        .overlay {
            if loading && genres.isEmpty && decades.isEmpty {
                AuraSkeleton(shape: .rows).page()
            } else if model.selectedLibrary == nil {
                AuraEmptyView("Rien à explorer", systemImage: "safari", message: "Ajoutez une source dans les Réglages.")
            }
        }
        .navigationTitle("Explorer")
        .task(id: model.libraryTaskID) { await load() }
    }

    private func load() async {
        guard let lib = model.selectedLibrary else { return }
        loading = true
        defer { loading = false }
        async let g = try? model.core.genres(libraryId: lib.id)
        async let d = try? model.core.decades(libraryId: lib.id)
        async let m = try? model.core.radioTags(libraryId: lib.id, kind: .mood)
        genres = await g ?? []
        decades = await d ?? []
        moods = await m ?? []
    }

    private func radio(_ t: Tag, _ kind: RadioKind) async {
        guard let lib = model.selectedLibrary else { return }
        let core = model.core
        await player.startRadio { try await core.radioForTag(libraryId: lib.id, kind: kind, tag: t.id) }
    }

    private func travel(_ d: Tag) async {
        guard let lib = model.selectedLibrary else { return }
        do {
            let t = try await model.core.timeTravel(libraryId: lib.id, decade: d.id, count: 100)
            if t.isEmpty { model.toast("Aucun titre pour \(d.title)") } else { player.play(t, shuffled: true) }
        } catch {
            model.toast(describe(error))
        }
    }
}

/// Pastille de genre ou de décennie.
private struct TagChip: View {
    let title: String
    let symbol: String

    var body: some View {
        HStack(spacing: 8) {
            Image(systemName: symbol)
                .foregroundStyle(.tint)
                .accessibilityHidden(true)
            Text(title)
                .font(.aura(.subheadline, .bold))
                .foregroundStyle(Color.auraText)
                .lineLimit(1)
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 12)
        .frame(minHeight: 48)
        .contentShape(RoundedRectangle(cornerRadius: AuraRadius.card, style: .continuous))
        .auraGlass(RoundedRectangle(cornerRadius: AuraRadius.card, style: .continuous))
    }
}

// MARK: - Titres (toute la bibliothèque, triable)

struct TracksListView: View {
    @Environment(AppModel.self) private var model
    @Environment(Player.self) private var player
    @State private var tracks: [Track] = []
    @State private var sort: TrackSort = .title
    @State private var loading = false
    @State private var exhausted = false
    @State private var errorText: String?
    private let page: UInt32 = 200

    var body: some View {
        List {
            ForEach(Array(tracks.enumerated()), id: \.element.uid) { i, t in
                Button {
                    player.play(tracks, startAt: i)
                } label: {
                    TrackRow(track: t)
                }
                .trackActions(t)
                .auraRow()
                .onAppear {
                    if t.uid == tracks.last?.uid { Task { await loadMore() } }
                }
            }
        }
        .listStyle(.plain)
        .auraScreen()
        .overlay {
            if tracks.isEmpty && loading {
                AuraSkeleton(shape: .rows).page()
            } else if tracks.isEmpty, let errorText {
                AuraErrorView("Titres indisponibles", errorText) { await reload() }
            } else if tracks.isEmpty && !loading {
                AuraEmptyView("Aucun titre", systemImage: "music.note", message: "Ce tri n'est pas proposé par ce serveur.")
            }
        }
        .navigationTitle("Titres")
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                Menu {
                    Picker("Trier par", selection: $sort) {
                        Text("Titre").tag(TrackSort.title)
                        Text("Artiste").tag(TrackSort.artist)
                        Text("Album").tag(TrackSort.album)
                        Text("Ajout récent").tag(TrackSort.recentlyAdded)
                        Text("Écoute récente").tag(TrackSort.recentlyPlayed)
                        Text("Plus écoutés").tag(TrackSort.mostPlayed)
                        Text("Popularité").tag(TrackSort.popularity)
                        Text("Note").tag(TrackSort.rating)
                        Text("Aléatoire").tag(TrackSort.random)
                    }
                } label: {
                    Image(systemName: "arrow.up.arrow.down")
                }
                .accessibilityLabel("Trier")
            }
        }
        .refreshable { await reload() }
        .task(id: "\(model.libraryTaskID)|\(String(describing: sort))") { await reload() }
    }

    private func reload() async {
        tracks = []
        exhausted = false
        await loadMore()
    }

    private func loadMore() async {
        guard !loading, !exhausted, let lib = model.selectedLibrary else { return }
        loading = true
        defer { loading = false }
        do {
            let next = try await model.core.tracks(libraryId: lib.id, sort: sort, offset: UInt32(tracks.count), limit: page)
            let known = Set(tracks.map(\.uid))
            tracks += next.filter { !known.contains($0.uid) }
            exhausted = next.count < Int(page) || sort == .random
            errorText = nil
        } catch {
            errorText = describe(error)
            exhausted = true
        }
    }
}

// MARK: - Artistes similaires

struct SimilarArtistsShelf: View {
    @Environment(AppModel.self) private var model
    let artist: Artist
    @State private var artists: [Artist] = []

    var body: some View {
        Group {
            if !artists.isEmpty {
                VStack(alignment: .leading, spacing: 12) {
                    Text("Artistes similaires")
                        .auraTitle()
                        .accessibilityAddTraits(.isHeader)
                        .padding(.horizontal)
                    ScrollView(.horizontal, showsIndicators: false) {
                        LazyHStack(alignment: .top, spacing: 16) {
                            ForEach(artists, id: \.uid) { a in
                                NavigationLink(value: a) {
                                    VStack(spacing: 8) {
                                        ArtworkView(key: a.artwork, size: 200, cornerRadius: 60, placeholder: "music.mic")
                                            .frame(width: 110, height: 110)
                                        Text(a.name)
                                            .font(.aura(.footnote, .bold))
                                            .foregroundStyle(Color.auraText)
                                            .lineLimit(2)
                                            .multilineTextAlignment(.center)
                                            .frame(width: 110)
                                    }
                                }
                                .buttonStyle(AuraPressStyle())
                            }
                        }
                        .padding(.horizontal)
                    }
                    .auraShelfClip()
                }
            }
        }
        .task(id: artist.uid) {
            artists = (try? await model.core.similarArtists(artist: artist)) ?? []
        }
    }
}

// MARK: - Réglages : bibliothèque commune, normalisation, Last.fm

struct CommonLibrarySection: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        @Bindable var model = model
        Section {
            Toggle("Bibliothèque commune", isOn: $model.commonEnabled)
            if model.commonEnabled {
                ForEach(model.libraries, id: \.id) { lib in
                    Button {
                        if model.commonExcluded.contains(lib.id) {
                            model.commonExcluded.remove(lib.id)
                        } else {
                            model.commonExcluded.insert(lib.id)
                        }
                    } label: {
                        HStack {
                            VStack(alignment: .leading, spacing: 4) {
                                Text(lib.title).foregroundStyle(Color.auraText)
                                Text(lib.serverName).font(.caption).foregroundStyle(Color.auraMuted)
                            }
                            Spacer()
                            if !model.commonExcluded.contains(lib.id) {
                                Image(systemName: "checkmark").foregroundStyle(.tint)
                            }
                        }
                    }
                    .accessibilityAddTraits(model.commonExcluded.contains(lib.id) ? [] : .isSelected)
                }
            }
        } header: {
            Text("Bibliothèque commune").auraNote()
        } footer: {
            Text("La recherche et les mix aléatoires réunissent les bibliothèques cochées (les vôtres, celles de vos amis et vos serveurs Subsonic). Les doublons sont fusionnés, et si un serveur est hors ligne, Larsen lit la copie d'un autre.").auraNote()
        }
        if model.commonEnabled {
            IndexSection()
        }
        Section {
            Toggle("Recherche instantanée", isOn: $model.searchCatalog)
        } header: {
            Text("Recherche").auraNote()
        } footer: {
            Text("Larsen garde sur l'iPhone la liste des titres, albums, artistes et épisodes, jamais les fichiers. La recherche répond à chaque lettre et accepte les fautes de frappe. Mise à jour une fois par jour au plus, en Wi-Fi.").auraNote()
        }
    }
}

struct LastfmSection: View {
    @Environment(AppModel.self) private var model
    @State private var apiKey = ""
    @State private var secret = ""
    @State private var busy = false
    @State private var errorText: String?
    @State private var auth = WebAuth()

    var body: some View {
        Section {
            if let user = model.lastfmUser {
                LabeledContent("Compte", value: user)
                Button("Déconnecter Last.fm", role: .destructive) {
                    model.core.lastfmDisconnect()
                    model.refreshLastfm()
                }
            } else {
                TextField("Clé d'API", text: $apiKey)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                SecureField("Secret partagé", text: $secret)
                Button {
                    Task { await connect() }
                } label: {
                    HStack {
                        Text("Connecter Last.fm")
                        if busy { Spacer(); ProgressView() }
                    }
                }
                .disabled(busy || apiKey.isEmpty || secret.isEmpty)
                if let errorText {
                    Text(errorText).foregroundStyle(Color.auraDanger)
                }
            }
        } header: {
            Text("Last.fm").auraNote()
        } footer: {
            Text("Scrobble à la moitié du titre (ou après 4 minutes). Créez une clé sur last.fm/api/account/create ; clé, secret et session restent dans le trousseau de l'iPhone. Si votre compte Plex est déjà relié à Last.fm, déliez-le pour éviter les doublons.").auraNote()
        }
    }

    private func connect() async {
        busy = true
        errorText = nil
        defer { busy = false }
        do {
            let a = try await model.core.lastfmStart(apiKey: apiKey.trimmingCharacters(in: .whitespaces),
                                                     apiSecret: secret.trimmingCharacters(in: .whitespaces))
            guard let url = URL(string: a.url) else { return }
            await auth.run(url)
            _ = try await model.core.lastfmFinish(token: a.token)
            model.refreshLastfm()
            apiKey = ""
            secret = ""
            model.toast("Last.fm connecté")
        } catch {
            errorText = describe(error)
        }
    }
}

// MARK: - Serveur Plex ajouté à la main (adresse + jeton)

struct AddPlexManualView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var url = ""
    @State private var token = ""
    @State private var busy = false
    @State private var errorText: String?

    var body: some View {
        Form {
            Section {
                TextField("Adresse (https://192.168.1.10:32400)", text: $url)
                    .keyboardType(.URL)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                SecureField("Jeton X-Plex-Token", text: $token)
            } footer: {
                Text("Pour un serveur que la connexion plex.tv ne trouve pas. Le jeton reste dans le trousseau de l'iPhone.").auraNote()
            }
            if let errorText {
                Section { Text(errorText).foregroundStyle(Color.auraDanger) }
            }
        }
        .navigationTitle("Serveur Plex")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .cancellationAction) { Button("Annuler") { dismiss() } }
            ToolbarItem(placement: .confirmationAction) {
                Button("Ajouter") { Task { await add() } }
                    .disabled(busy || url.isEmpty || token.isEmpty)
            }
        }
    }

    private func add() async {
        busy = true
        defer { busy = false }
        do {
            _ = try await model.core.plexAddManual(url: url.trimmingCharacters(in: .whitespaces),
                                                   token: token.trimmingCharacters(in: .whitespaces))
            model.reload()
            model.toast("Serveur ajouté")
            dismiss()
        } catch {
            errorText = describe(error)
        }
    }
}
