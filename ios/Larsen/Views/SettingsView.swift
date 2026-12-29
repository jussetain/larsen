// Réglages : sources (Plex, Subsonic), bibliothèque, qualité du flux, paroles LRCLIB,
// service musical (gregoarr : recherche et téléchargements, Découvertes, écoutes), à propos.

import SwiftUI

/// Pages ouvertes depuis les réglages.
enum SettingsPage: Hashable {
    case logo, equalizer, home, offline, service, looks, reco
    /// Fonctions d'une source gregoarr.
    case gregoarr(String)

    /// Où rallumer les découvertes : la source gregoarr, l'ancien réglage, ou la liste des sources.
    @MainActor static func recoSetting(_ model: AppModel) -> [SettingsPage] {
        let s = model.core.listensStatus()
        if s.linked, let g = model.sources.first(where: { !model.core.gregoarrSwitches(sourceId: $0.id).isEmpty }) { return [.gregoarr(g.id)] }
        return s.linked || s.url.isEmpty ? [] : [.service]
    }
}

struct SettingsView: View {
    @Environment(VideoCatalog.self) private var catalog
    @Environment(AppModel.self) private var model
    @Environment(Downloads.self) private var downloads
    @Environment(Player.self) private var player
    private static let bitrates: [UInt32] = [0, 320, 256, 192, 128, 96]
    @State private var addSheet: SourceSheet?
    /// « Se reconnecter » : source gregoarr dont la clé a été révoquée (adresse reprise).
    @State private var relink: Relink?
    @State private var pendingRemoval: SourceInfo?
    @State private var confirmSignOut = false
    @AppStorage(AppearanceChoice.key) private var appearance = AppearanceChoice.system.rawValue

    var body: some View {
        Form {
            Group {
                Section {
                    ForEach(model.sources, id: \.id) { s in
                        HStack(spacing: 12) {
                            Image(systemName: s.kind == .plex ? "play.square.stack" : "server.rack")
                                .foregroundStyle(.tint)
                                .frame(width: 28)
                                .accessibilityHidden(true)
                            VStack(alignment: .leading, spacing: 4) {
                                Text(s.name)
                                Text(s.detail)
                                    .font(.caption)
                                    .foregroundStyle(s.relinkUrl == nil ? Color.auraMuted : Color.auraDanger)
                                    .lineLimit(2)
                                if let address = s.relinkUrl {
                                    Button("Se reconnecter") {
                                        relink = Relink(url: address)
                                    }
                                    .font(.aura(.caption, .bold))
                                    .buttonStyle(.borderless)
                                }
                            }
                        }
                        .swipeActions {
                            Button(role: .destructive) {
                                pendingRemoval = s
                            } label: {
                                Label(s.kind == .plex ? "Déconnecter" : "Retirer", systemImage: "trash")
                            }
                        }
                        .contextMenu {
                            Button(role: .destructive) {
                                pendingRemoval = s
                            } label: {
                                Label(s.kind == .plex ? "Déconnecter" : "Retirer", systemImage: "trash")
                            }
                        }
                        if !model.core.gregoarrSwitches(sourceId: s.id).isEmpty {
                            NavigationLink(value: SettingsPage.gregoarr(s.id)) { Label("Fonctions de ce serveur", systemImage: "switch.2") }
                        }
                    }
                    Menu {
                        // Un serveur Plex ajouté à la main n'empêche pas de lier un compte.
                        if !model.hasPlexAccount {
                            Button {
                                addSheet = .plex
                            } label: {
                                Label("Compte Plex", systemImage: "play.square.stack")
                            }
                        }
                        Button {
                            addSheet = .plexManual
                        } label: {
                            Label("Serveur Plex (adresse et jeton)", systemImage: "link")
                        }
                        Button {
                            addSheet = .gregoarr
                        } label: {
                            Label("Se connecter avec gregoarr", systemImage: "person.badge.key")
                        }
                        Button {
                            addSheet = .subsonic
                        } label: {
                            Label("Serveur Subsonic", systemImage: "server.rack")
                        }
                    } label: {
                        Label("Ajouter une source", systemImage: "plus")
                    }
                    Button(role: .destructive) {
                        confirmSignOut = true
                    } label: {
                        Label("Se déconnecter de tous les serveurs", systemImage: "rectangle.portrait.and.arrow.right")
                    }
                } header: {
                    Text("Sources").auraNote()
                } footer: {
                    Text("Balayez une source vers la gauche pour la retirer seule. Les jetons et mots de passe sont rangés dans le trousseau de l'iPhone.").auraNote()
                }

                Section {
                    if !model.libraries.isEmpty {
                        Picker("Bibliothèque", selection: Binding(
                            get: { model.selectedLibrary?.id ?? "" },
                            set: { model.selectLibrary(id: $0) }
                        )) {
                            ForEach(model.libraries, id: \.id) { lib in
                                Text("\(lib.title) · \(lib.serverName)").tag(lib.id)
                            }
                        }
                    }
                    Button {
                        Task { await model.refreshLibraries() }
                    } label: {
                        HStack {
                            Label("Actualiser les serveurs", systemImage: "arrow.clockwise")
                            if model.refreshing {
                                Spacer()
                                ProgressView()
                            }
                        }
                    }
                    .disabled(model.refreshing)
                    if let lib = model.selectedLibrary, lib.owned {
                        Button {
                            Task { await model.scan(lib) }
                        } label: {
                            Label("Analyser « \(lib.title) »", systemImage: "waveform.badge.magnifyingglass")
                        }
                    }
                    if model.libraries.count > 1 {
                        Picker("Au lancement", selection: Binding(get: { Looks.shared.library }, set: { Looks.shared.library = $0 })) {
                            Text("La dernière ouverte").tag("")
                            ForEach(model.libraries, id: \.id) { Text("\($0.title) · \($0.serverName)").tag($0.id) }
                        }
                    }
                    Picker("Tri des albums", selection: Binding(get: { Looks.shared.albumSort }, set: { Looks.shared.albumSort = $0 })) {
                        Text("Le dernier choisi").tag("")
                        ForEach(AlbumSort.choices, id: \.1) { Text($0.2).tag($0.1) }
                    }
                } header: {
                    Text("Bibliothèque").auraNote()
                } footer: {
                    if model.hasPlex {
                        Text("Les bibliothèques musicales que vos amis partagent avec vous sur Plex apparaissent aussi.").auraNote()
                    }
                }

                Section {
                    Picker("Thème", selection: $appearance) {
                        ForEach(AppearanceChoice.allCases) { Text($0.label).tag($0.rawValue) }
                    }
                    NavigationLink("Affichage", value: SettingsPage.looks)
                    NavigationLink("Logo", value: SettingsPage.logo)
                    NavigationLink("Rangées de l'accueil", value: SettingsPage.home)
                } header: {
                    Text("Apparence").auraNote()
                } footer: {
                    Text("« En lecture » reste sombre, pour laisser toute la place à la pochette.").auraNote()
                }

                Section {
                    Picker("Qualité en Wi-Fi", selection: Binding(
                        get: { model.preferences.maxBitrate },
                        set: { model.setMaxBitrate($0) }
                    )) {
                        ForEach(Self.bitrates, id: \.self) { Text($0 == 0 ? "Originale" : "\($0) kbit/s").tag($0) }
                    }
                    Picker("Qualité en données mobiles", selection: Binding(
                        get: { model.preferences.maxBitrateCellular },
                        set: { model.setMaxBitrateCellular($0) }
                    )) {
                        Text("Comme en Wi-Fi").tag(UInt32?.none)
                        ForEach(Self.bitrates, id: \.self) { Text($0 == 0 ? "Originale" : "\($0) kbit/s").tag(UInt32?.some($0)) }
                    }
                    Picker("Normaliser le volume", selection: Binding(get: { model.volumeMode }, set: {
                        model.volumeMode = $0
                        player.updateNeighbours()
                    })) {
                        Text("Désactivé").tag(VolumeMode.off)
                        Text("Auto").tag(VolumeMode.auto)
                        Text("Titre").tag(VolumeMode.track)
                        Text("Album").tag(VolumeMode.album)
                    }
                    if model.volumeMode != .off { PreampRow() }
                    Picker("Fondu enchaîné", selection: Binding(get: { player.fadeSeconds }, set: { player.fadeSeconds = $0 })) {
                        Text("Aucun").tag(0.0)
                        ForEach([2.0, 4.0, 6.0, 8.0, 10.0, 12.0], id: \.self) { Text("\(Int($0)) s").tag($0) }
                    }
                    NavigationLink(value: SettingsPage.equalizer) {
                        LabeledContent("Égaliseur", value: player.equalizerOn ? "Activé" : "Désactivé")
                    }
                    Picker("Précharger", selection: Binding(get: { player.prefetch.count }, set: { player.prefetch.count = $0 })) {
                        ForEach(Prefetcher.choices, id: \.self) { n in
                            Text(n == 0 ? "Désactivé" : "\(n) titres").tag(n)
                        }
                    }
                    Toggle("Reprendre la file au lancement", isOn: Binding(get: { Looks.shared.resume }, set: { Looks.shared.resume = $0 }))
                    if Looks.shared.resume {
                        Toggle("Relancer la lecture au lancement", isOn: Binding(get: { Looks.shared.autoplay }, set: { Looks.shared.autoplay = $0 }))
                    }
                } header: {
                    Text("Lecture").auraNote()
                } footer: {
                    Text("« Originale » lit le fichier tel quel (FLAC, ALAC…) ; les formats que l'iPhone ne lit pas sont convertis par le serveur. Un titre préchargé en Wi-Fi garde sa qualité en déplacement. « Auto » garde les écarts de volume d'un album lu dans l'ordre et égalise les titres sinon. La pré-amplification s'y ajoute, sans jamais dépasser le pic du titre. Un titre converti en direct par Plex peut être baissé, mais pas remonté. Le fondu enchaîné superpose la fin d'un titre et le début du suivant, sauf entre deux titres d'un même album. « Précharger » télécharge à l'avance les prochains titres de la file : ils se lisent même sans réseau.").auraNote()
                }

                if catalog.hasVideo { OfflineSettingsSection()
                VideoSettingsSection() }

                Section {
                    Toggle("Compléter avec LRCLIB", isOn: Binding(
                        get: { model.preferences.lrclib },
                        set: { model.setLrclib($0) }
                    ))
                } header: {
                    Text("Paroles").auraNote()
                } footer: {
                    Text("Quand le serveur n'a pas de paroles synchronisées, Larsen peut demander à LRCLIB (lrclib.net) ; le service reçoit l'artiste, le titre, l'album et la durée du morceau. Désactivé par défaut.").auraNote()
                }

                CommonLibrarySection()

                LastfmSection()

                // Une source gregoarr apporte tout : ce réglage n'a plus lieu d'être.
                if !model.core.listensStatus().linked { ListensSection() }

                Section { NavigationLink("Recommandations", value: SettingsPage.reco) }

                Section {
                    NavigationLink("Journal de lecture") { PlaybackLogView() }
                    Button("Vider les caches") {
                        ArtworkLoader.shared.purge()
                        URLCache.shared.removeAllCachedResponses()
                        player.prefetch.purge()
                        model.toast("Caches vidés")
                    }
                } header: {
                    Text("Diagnostic").auraNote()
                } footer: {
                    Text("Ce que fait le lecteur (chargements, états, erreurs), pour comprendre un blocage. Reste sur l'iPhone ; « Copier » pour le transmettre. « Vider les caches » efface les pochettes et les titres préchargés ; les fichiers hors ligne restent.").auraNote()
                }

                Section {
                    HStack(spacing: 12) {
                        LarsenMark(size: 48)
                        Text("Larsen").font(.aura(.headline, .bold))
                    }
                    LabeledContent("Version", value: appVersion)
                    LabeledContent("Cœur", value: model.core.version())
                } header: {
                    Text("À propos").auraNote()
                }
            }
            .auraFormRow()
        }
        .auraScreen()
        .navigationTitle("Réglages")
        .navigationDestination(for: SettingsPage.self) { page in
            switch page {
            case .logo: LogoSettingsView()
            case .looks: LooksSettingsView()
            case .reco: RecoSettingsView()
            case .equalizer: EqualizerView()
            case .home: HomeSettingsView()
            case .offline: OfflineView()
            case .service: ServiceSettingsView()
            case .gregoarr(let id): GregoarrSettingsView(id: id)
            }
        }
        .onAppear { model.refreshSources() }
        .sheet(item: $addSheet) { s in
            NavigationStack {
                switch s {
                case .plex: AddPlexView()
                case .plexManual: AddPlexManualView()
                case .subsonic: AddSubsonicView()
                case .gregoarr: AddGregoarrView()
                }
            }
        }
        .sheet(item: $relink) { r in
            NavigationStack { AddGregoarrView(prefill: r.url) }
        }
        .confirmationDialog("Se déconnecter de tous les serveurs ?", isPresented: $confirmSignOut, titleVisibility: .visible) {
            if model.offline.entries.contains(where: { !$0.file.isEmpty }) {
                Button("Se déconnecter et supprimer les fichiers hors ligne", role: .destructive) { signOut(deleteFiles: true) }
                Button("Se déconnecter et garder les fichiers", role: .destructive) { signOut(deleteFiles: false) }
            } else {
                Button("Se déconnecter", role: .destructive) { signOut(deleteFiles: false) }
            }
        } message: {
            Text("La lecture s'arrête, les identifiants sont effacés du trousseau et l'index local est supprimé. Rien n'est supprimé sur les serveurs."
                 + (model.offline.entries.contains { !$0.file.isEmpty } ? " Les fichiers gardés occupent \(formatBytes(model.offline.used)) ; vous les retrouverez après avoir ajouté une source." : ""))
        }
        .confirmationDialog(
            pendingRemoval?.kind == .plex ? "Déconnecter le compte Plex ?" : "Retirer cette source ?",
            isPresented: Binding(get: { pendingRemoval != nil }, set: { if !$0 { pendingRemoval = nil } }),
            titleVisibility: .visible,
            presenting: pendingRemoval
        ) { s in
            let verb = s.kind == .plex ? "Déconnecter" : "Retirer"
            if model.offline.kept(from: s.id).isEmpty {
                Button(verb, role: .destructive) { remove(s, deleteFiles: false) }
            } else {
                Button("\(verb) et supprimer ses fichiers hors ligne", role: .destructive) { remove(s, deleteFiles: true) }
                Button("\(verb) et garder les fichiers", role: .destructive) { remove(s, deleteFiles: false) }
            }
        } message: { s in
            let kept = model.offline.kept(from: s.id)
            Text((kept.isEmpty ? "" : "Hors ligne, cette source a \(kept.count) élément\(kept.count > 1 ? "s" : "") sur l'iPhone (\(formatBytes(kept.reduce(0) { $0 + $1.bytes }))). ") + (s.kind == .plex
                 ? "Les jetons Plex seront effacés du trousseau. Vous pourrez vous reconnecter plus tard."
                 : "« \(s.name) » et son mot de passe seront retirés de cet iPhone (rien n'est supprimé sur le serveur)."))
        }
    }

    private func remove(_ s: SourceInfo, deleteFiles: Bool) {
        model.offline.leaving(s.id, deleteFiles: deleteFiles)
        model.removeSource(s)
        pendingRemoval = nil
    }

    private func signOut(deleteFiles: Bool) {
        for s in model.sources { model.offline.leaving(s.id, deleteFiles: deleteFiles) }
        if deleteFiles { model.offline.removeAll() }
        player.stopAndClear()
        downloads.clear()
        model.signOutAll()
    }
}

/// « 1.1 (21.3) ».
var appVersion: String {
    let v = Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "?"
    let b = Bundle.main.object(forInfoDictionaryKey: "CFBundleVersion") as? String ?? "?"
    return "\(v) (\(b))"
}

/// Service musical branché (gregoarr ou équivalent) : une adresse et une clé, puis des options
/// indépendantes (écoutes, Découvertes du jour, recherche et téléchargements).
struct ListensSection: View {
    @Environment(AppModel.self) private var model
    @State private var kind = "gregoarr"
    @State private var enabled = false
    @State private var daily = true
    @State private var acquire = true
    @State private var url = ""
    @State private var key = ""
    @State private var status: ListensStatus?
    @State private var message: String?
    @State private var busy = false

    var body: some View {
        Section {
            Picker("Logiciel", selection: $kind) {
                ForEach(model.core.serviceKinds(), id: \.self) { k in
                    Text(k.prefix(1).uppercased() + k.dropFirst()).tag(k)
                }
            }
            TextField("Adresse du service", text: $url)
                .keyboardType(.URL)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
            SecureField(status?.hasKey == true ? "Clé d'API (enregistrée)" : "Clé d'API", text: $key)
            Toggle("Recherche et téléchargements", isOn: $acquire)
            Toggle("Découvertes du jour et de la semaine", isOn: $daily)
            Toggle("Envoyer mes écoutes", isOn: $enabled)
            HStack {
                Button("Tester") { test() }
                Spacer()
                if busy { ProgressView() }
                Spacer()
                Button("Enregistrer") { save() }
                    .bold()
            }
            .buttonStyle(.borderless)
            .disabled(busy)
            if let message {
                Text(message)
                    .font(.aura(.footnote))
                    .foregroundStyle(Color.auraMuted)
            }
            if let s = status, s.enabled {
                LabeledContent("Écoutes en attente d'envoi", value: "\(s.pending)")
                LabeledContent("Écoutes envoyées", value: "\(s.sentTotal)")
                if !s.lastError.isEmpty {
                    Text(s.lastError)
                        .font(.aura(.footnote))
                        .foregroundStyle(Color.auraDanger)
                }
            }
        } header: {
            Text("Service musical").auraNote()
        } footer: {
            Text("Réglage avancé : si votre gregoarr est déjà dans vos sources, tout ceci est automatique et ce réglage disparaît. Il relie Larsen à un logiciel qui trouve et télécharge de la musique (Gregoarr). Recherche et téléchargements : la recherche propose aussi ce qui manque à votre bibliothèque, à télécharger puis écouter. Découvertes : une playlist par jour et une par semaine, sur l'Accueil et parmi les playlists. Envoyer mes écoutes : chaque écoute (artiste, titre, album, durée écoutée) est transmise au service. La clé d'API est gardée dans le trousseau de l'iPhone.").auraNote()
        }
        .onAppear { refresh(fill: true) }
    }

    private func refresh(fill: Bool) {
        let s = model.core.listensStatus()
        status = s
        if fill {
            kind = s.kind
            enabled = s.enabled
            daily = s.daily
            acquire = s.acquire
            url = s.url
        }
    }

    private func test() {
        busy = true
        message = nil
        Task {
            defer { busy = false }
            do {
                try await model.core.listensTest(url: url, apiKey: key.isEmpty ? nil : key)
                message = "Connexion réussie."
            } catch {
                message = describe(error)
            }
        }
    }

    private func save() {
        busy = true
        message = nil
        Task {
            defer { busy = false }
            do {
                try await model.core.listensConfigure(kind: kind, enabled: enabled, daily: daily, acquire: acquire, url: url, apiKey: key.isEmpty ? nil : key)
                key = ""
                message = url.trimmingCharacters(in: .whitespaces).isEmpty ? "Enregistré, mais sans adresse : le service n'est pas branché." : "Enregistré."
                await model.loadDaily(force: true)
            } catch {
                message = describe(error)
            }
            refresh(fill: false)
        }
    }
}

/// Ce qu'apporte une source gregoarr, une fonction par ligne ; ce que le serveur ne propose pas à ce
/// compte n'est pas montré. Mêmes libellés que l'ordinateur.
struct GregoarrSettingsView: View {
    @Environment(AppModel.self) private var model
    let id: String
    @State private var switches: [GregoarrSwitch] = []
    @State private var status: ListensStatus?

    private static let labels = [
        "library": ("Musique", "Ses albums, artistes et playlists dans votre bibliothèque."),
        "video": ("Films et séries", "Sa bibliothèque vidéo, avec la reprise de lecture."),
        "plays": ("Envoyer mes écoutes", "Chaque titre écouté dans Larsen, quelle que soit sa source, rejoint votre historique."),
        "daily": ("Découvertes du jour", "La playlist préparée chaque matin, à l'accueil."),
        "weekly": ("Découvertes de la semaine", "La playlist préparée chaque lundi, à l'accueil."),
        "acquire": ("Recherche et téléchargements", "La recherche propose aussi ce qui manque à vos serveurs ; gregoarr peut le télécharger."),
    ]

    var body: some View {
        Form {
            Group {
                Section {
                    ForEach(switches, id: \.key) { s in
                        if let l = Self.labels[s.key] {
                            Toggle(isOn: Binding(get: { s.on }, set: { model.gregoarrSwitch(id, s.key, on: $0); refresh() })) {
                                VStack(alignment: .leading, spacing: 4) {
                                    Text(l.0)
                                    Text(l.1).font(.aura(.footnote)).foregroundStyle(Color.auraMuted)
                                }
                            }
                        }
                    }
                } header: {
                    Text("Tout ce que ce serveur apporte arrive avec cette connexion. Chaque fonction se coupe séparément.").auraNote()
                }
                if let s = status, s.enabled, switches.contains(where: { $0.key == "plays" }) {
                    Section {
                        LabeledContent("Écoutes en attente d'envoi", value: "\(s.pending)")
                        LabeledContent("Écoutes envoyées", value: "\(s.sentTotal)")
                        if !s.lastError.isEmpty {
                            Text(s.lastError).font(.aura(.footnote)).foregroundStyle(Color.auraDanger)
                        }
                    }
                }
            }
            .auraFormRow()
        }
        .auraScreen()
        .navigationTitle(model.sources.first { $0.id == id }?.name ?? "gregoarr")
        .navigationBarTitleDisplayMode(.inline)
        .onAppear { refresh() }
    }

    private func refresh() {
        switches = model.core.gregoarrSwitches(sourceId: id)
        status = model.core.listensStatus()
    }
}

/// Le même réglage, seul sur sa page : ouvert depuis la carte « Découvertes » de l'Accueil.
struct ServiceSettingsView: View {
    var body: some View {
        Form {
            Group { ListensSection() }.auraFormRow()
        }
        .auraScreen()
        .navigationTitle("Service musical")
        .navigationBarTitleDisplayMode(.inline)
    }
}

/// Journal de lecture : derniers événements du lecteur, du plus récent au plus ancien.
struct PlaybackLogView: View {
    @Environment(Player.self) private var player
    @Environment(AppModel.self) private var model

    var body: some View {
        List {
            if player.events.isEmpty {
                Text("Rien pour l'instant : lancez un titre.")
                    .foregroundStyle(Color.auraMuted)
            }
            ForEach(Array(player.events.enumerated().reversed()), id: \.offset) { _, line in
                Text(line)
                    .font(.system(.caption, design: .monospaced))
                    .textSelection(.enabled)
            }
        }
        .navigationTitle("Journal de lecture")
        .toolbar {
            Button("Copier") {
                UIPasteboard.general.string = (["Larsen \(appVersion)"] + player.events).joined(separator: "\n")
                model.toast("Journal copié")
            }
            .disabled(player.events.isEmpty)
        }
    }
}

/// Adresse d'une source à reconnecter (feuille « Se connecter avec gregoarr » pré-remplie).
private struct Relink: Identifiable {
    let url: String
    var id: String { url }
}

/// Pré-amplification : ajoutée au gain de normalisation (mêmes bornes que l'ordinateur).
private struct PreampRow: View {
    @Environment(AppModel.self) private var model
    @Environment(Player.self) private var player

    private var text: String {
        model.preampDb.formatted(.number.precision(.fractionLength(0...1)).sign(strategy: .always(includingZero: false))) + " dB"
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            LabeledContent("Pré-amplification", value: text)
            Slider(value: Binding(get: { model.preampDb }, set: {
                model.preampDb = $0
                player.updateNeighbours()
            }), in: -12...12, step: 0.5)
            .accessibilityLabel("Pré-amplification")
            .accessibilityValue(text)
        }
        .onTapGesture(count: 2) {
            model.preampDb = 0
            player.updateNeighbours()
        }
    }
}
