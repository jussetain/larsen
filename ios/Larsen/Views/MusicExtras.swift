// Musique, écrans d'appoint : égaliseur, rangées de l'accueil, biographie, import d'une playlist,
// écoute à plusieurs.

import SwiftUI
import UniformTypeIdentifiers

// MARK: - Égaliseur

struct EqualizerView: View {
    @Environment(Player.self) private var player

    private var preset: EqualizerPreset? { EqualizerPreset.allCases.first { $0.gains == player.equalizerGains } }

    var body: some View {
        @Bindable var player = player
        Form {
            Group {
                Section {
                    Toggle("Égaliseur", isOn: $player.equalizerOn)
                    Picker("Préréglage", selection: Binding(get: { preset }, set: { p in
                        guard let p else { return }
                        player.equalizerGains = p.gains
                        player.equalizerOn = true
                    })) {
                        if preset == nil { Text("Personnalisé").tag(EqualizerPreset?.none) }
                        ForEach(EqualizerPreset.allCases) { Text($0.label).tag(EqualizerPreset?.some($0)) }
                    }
                } footer: {
                    if player.equalizerOn, player.current != nil, player.equalizable == false {
                        Label("Sans effet sur le titre en cours : Plex le convertit en direct, et iOS ne permet pas d'égaliser ce type de flux. Les titres préchargés, eux, le sont.", systemImage: "exclamationmark.triangle")
                            .foregroundStyle(Color.auraWaiting)
                    } else {
                        Text("S'applique aux fichiers lus tels quels et aux titres préchargés, pas à ceux que Plex convertit en direct. Pour en profiter partout, gardez « Précharger » activé.").auraNote()
                    }
                }
                Section {
                    ForEach(Array(EqualizerSettings.bands.enumerated()), id: \.offset) { i, f in
                        let name = f < 1000 ? "\(Int(f)) Hz" : "\(Int(f / 1000)) kHz"
                        HStack(spacing: 12) {
                            Text(name)
                                .font(.aura(.footnote, .bold).monospacedDigit())
                                .frame(width: 60, alignment: .leading)
                            Slider(value: Binding(get: { player.equalizerGains[i] }, set: { player.equalizerGains[i] = $0 }), in: EqualizerSettings.range, step: 0.5)
                                .accessibilityLabel(name)
                                .accessibilityValue(Self.decibels(player.equalizerGains[i]))
                            Text(Self.decibels(player.equalizerGains[i]))
                                .font(.aura(.footnote, .semibold).monospacedDigit())
                                .foregroundStyle(Color.auraMuted)
                                .frame(width: 64, alignment: .trailing)
                        }
                    }
                    .disabled(!player.equalizerOn)
                }
            }
            .auraFormRow()
        }
        .auraScreen()
        .navigationTitle("Égaliseur")
        .navigationBarTitleDisplayMode(.inline)
    }

    private static func decibels(_ g: Float) -> String {
        "\(Double(g).formatted(.number.precision(.fractionLength(0...1)).sign(strategy: .always(includingZero: false)))) dB"
    }
}

// MARK: - Rangées de l'accueil

/// Rangées que l'on peut masquer ; les masquées sont gardées dans les préférences.
struct HomeRow: Identifiable {
    static let key = "larsen.home.hidden"
    let id: String
    let title: String

    static let video = [HomeRow(id: "video-resume", title: "Reprendre"), HomeRow(id: "video-ongoing", title: "Séries en cours"), HomeRow(id: "video-recent", title: "Ajouts récents")]
    static let music = [
        HomeRow(id: "daily", title: "Découvertes du jour"), HomeRow(id: "weekly", title: "Découvertes de la semaine"), HomeRow(id: "for-you", title: "Pour vous"), HomeRow(id: "recent-added", title: "Ajouts récents"), HomeRow(id: "recent-played", title: "Écoutés récemment"),
        HomeRow(id: "most-played", title: "Les plus écoutés"), HomeRow(id: "liked", title: "Albums aimés"), HomeRow(id: "top-rated", title: "Les mieux notés"),
        HomeRow(id: "random", title: "À découvrir"), HomeRow(id: "playlists", title: "Playlists"),
    ]

    static func shown(_ id: String, _ hidden: String) -> Bool { !hidden.split(separator: ",").contains { $0 == id } }

    static func toggled(_ id: String, _ hidden: String) -> String {
        let list = hidden.split(separator: ",").map(String.init)
        return (list.contains(id) ? list.filter { $0 != id } : list + [id]).joined(separator: ",")
    }
}

struct HomeSettingsView: View {
    @Environment(VideoCatalog.self) private var catalog
    @AppStorage(HomeRow.key) private var hidden = ""

    var body: some View {
        Form {
            Group {
                if catalog.hasVideo { section("Films et séries", HomeRow.video) }
                section("Musique", HomeRow.music)
            }
            .auraFormRow()
        }
        .auraScreen()
        .navigationTitle("Rangées de l'accueil")
        .navigationBarTitleDisplayMode(.inline)
    }

    private func section(_ title: String, _ rows: [HomeRow]) -> some View {
        Section {
            ForEach(rows) { r in
                Toggle(r.title, isOn: Binding(get: { HomeRow.shown(r.id, hidden) }, set: { on in
                    if on != HomeRow.shown(r.id, hidden) { hidden = HomeRow.toggled(r.id, hidden) }
                }))
            }
        } header: {
            Text(title).auraNote()
        }
    }
}

// MARK: - Biographie

struct BiographyView: View {
    let text: String
    @State private var open = false

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Biographie").auraTitle().accessibilityAddTraits(.isHeader)
            Text(text)
                .font(.aura(.body, .semibold))
                .foregroundStyle(Color.auraSoft)
                .lineLimit(open ? nil : 5)
                .textSelection(.enabled)
            if text.count > 220 {
                Button(open ? "Réduire" : "Lire la suite") { withAnimation { open.toggle() } }
                    .font(.aura(.footnote, .bold))
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

// MARK: - Import d'une playlist

struct PlaylistImportView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var picking = false
    @State private var list: ImportedPlaylist?
    @State private var matches: [Track?] = []
    @State private var title = ""
    @State private var searching = false
    @State private var creating = false
    @State private var errorText: String?

    private static let types: [UTType] = ["jspf", "xspf", "m3u", "m3u8", "csv"].compactMap { UTType(filenameExtension: $0) } + [.json, .commaSeparatedText, .plainText, .m3uPlaylist]
    private var found: [Track] { matches.compactMap { $0 } }

    var body: some View {
        List {
            if let list {
                Section {
                    TextField("Nom de la playlist", text: $title)
                    LabeledContent("Titres trouvés", value: searching ? "Recherche…" : "\(found.count) sur \(list.tracks.count)")
                } footer: {
                    Text("Les titres sont cherchés dans vos bibliothèques. Rien n'est créé avant « Créer ».").auraNote()
                }
                .auraFormRow()
                Section {
                    ForEach(Array(list.tracks.enumerated()), id: \.offset) { i, t in
                        HStack(spacing: 12) {
                            VStack(alignment: .leading, spacing: 4) {
                                Text(t.title).font(.aura(.body, .bold)).lineLimit(1)
                                Text(t.artist).font(.aura(.footnote, .semibold)).foregroundStyle(Color.auraMuted).lineLimit(1)
                            }
                            Spacer()
                            if matches.indices.contains(i) {
                                let ok = matches[i] != nil
                                Image(systemName: ok ? "checkmark.circle.fill" : "questionmark.circle")
                                    .foregroundStyle(ok ? Color.auraOK : Color.auraFaint)
                                    .accessibilityLabel(ok ? "Trouvé" : "Introuvable")
                            }
                        }
                        .accessibilityElement(children: .combine)
                    }
                }
                .auraFormRow()
            }
        }
        .overlay {
            if list == nil {
                AuraEmptyView("Importer une playlist", systemImage: "square.and.arrow.down",
                              message: errorText ?? "Fichiers JSPF, XSPF, M3U et CSV (artiste, titre, album).", actionTitle: "Choisir un fichier") { picking = true }
            }
        }
        .auraScreen()
        .navigationTitle("Importer")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .cancellationAction) { Button("Annuler") { dismiss() } }
            if list != nil {
                ToolbarItem(placement: .confirmationAction) {
                    Button("Créer") { Task { await create() } }
                        .disabled(searching || creating || found.isEmpty || title.trimmingCharacters(in: .whitespaces).isEmpty)
                }
            }
        }
        .fileImporter(isPresented: $picking, allowedContentTypes: Self.types) { r in
            do {
                try read(try r.get())
            } catch {
                errorText = describe(error)
            }
        }
        .task(id: list) { await search() }
    }

    private func read(_ url: URL) throws {
        let scoped = url.startAccessingSecurityScopedResource()
        defer { if scoped { url.stopAccessingSecurityScopedResource() } }
        let size = try url.resourceValues(forKeys: [.fileSizeKey]).fileSize ?? 0
        guard size < 10_000_000 else { throw CoreError.Failure(message: "Fichier trop volumineux pour une playlist.") }
        let data = try Data(contentsOf: url)
        // Les vieux M3U sont souvent en Latin-1.
        let text = String(data: data, encoding: .utf8) ?? String(data: data, encoding: .isoLatin1) ?? ""
        let p = try model.core.parsePlaylistFile(name: url.lastPathComponent, content: text)
        title = p.title
        list = p
        errorText = nil
    }

    /// Par paquets, pour voir la recherche avancer.
    private func search() async {
        guard let list, let lib = model.selectedLibrary else { return }
        searching = true
        defer { searching = false }
        matches = []
        var i = 0
        while i < list.tracks.count, !Task.isCancelled {
            let part = Array(list.tracks[i..<min(i + 12, list.tracks.count)])
            // La bibliothèque choisie d'abord : la playlist y sera créée.
            let r = try? await model.core.matchImport(libraryIds: [lib.id], tracks: part)
            matches += r ?? part.map { _ in nil }
            i += part.count
        }
    }

    private func create() async {
        guard let lib = model.selectedLibrary else { return }
        creating = true
        defer { creating = false }
        do {
            let p = try await model.core.createPlaylist(libraryId: lib.id, title: title, tracks: found)
            model.toast("Playlist « \(p.title) » créée")
            dismiss()
        } catch {
            model.toast(describe(error))
        }
    }
}

// MARK: - Écoute à plusieurs

struct JamView: View {
    @Environment(Jam.self) private var jam
    @Environment(\.dismiss) private var dismiss
    @State private var code = ""
    @State private var control = false
    @State private var edit = false
    @State private var ending = false

    var body: some View {
        @Bindable var jam = jam
        Form {
            Group {
                if jam.active {
                    Section {
                        LabeledContent("Code", value: jam.code)
                        LabeledContent("État", value: state)
                        if let host = jam.host {
                            ShareLink("Inviter", item: URL(string: "larsen://jam/\(jam.code)")!)
                            Toggle("Tout le monde commande la lecture", isOn: $control)
                                .onChange(of: control) { _, on in host.control = on }
                            Toggle("Tout le monde réorganise la file", isOn: $edit)
                                .onChange(of: edit) { _, on in host.edit = on }
                        } else {
                            LabeledContent("Lecture", value: jam.canControl ? "Tout le monde commande" : "L'hôte commande")
                        }
                    }
                    if !jam.members.isEmpty {
                        Section {
                            ForEach(jam.members) { m in
                                LabeledContent(m.name, value: m.host ? "Hôte" : m.away ? "Absent" : "")
                            }
                        } header: {
                            Text("Participants").auraNote()
                        }
                    }
                    Section {
                        Button(jam.host == nil ? "Quitter la session" : "Terminer la session", role: .destructive) {
                            if jam.host?.guests.isEmpty == false { ending = true } else { jam.leave() }
                        }
                        .confirmationDialog("Terminer la session ?", isPresented: $ending, titleVisibility: .visible) {
                            Button("Terminer pour tout le monde", role: .destructive) { jam.leave() }
                        }
                    } footer: {
                        Text(jam.host == nil ? "Vous retrouverez votre file d'avant, en pause."
                             : "Donnez le code ou le lien à vos amis. Votre file est celle de tous : un titre ajouté n'y entre que si chacun l'a dans ses bibliothèques. Gardez la lecture en cours : en pause, si vous éteignez l'écran ou quittez l'app, iOS peut couper la session de vos invités.").auraNote()
                    }
                } else {
                    Section {
                        Button("Lancer une session") {
                            (control, edit) = (false, false)
                            jam.start()
                        }
                        .bold()
                    } footer: {
                        Text("Votre file, à partir du titre en cours, devient celle de tous.").auraNote()
                    }
                    Section {
                        TextField("Code ou lien d'invitation", text: $code)
                            .textInputAutocapitalization(.characters)
                            .autocorrectionDisabled()
                        TextField("Votre nom", text: $jam.name)
                        Button("Rejoindre") { jam.join(code) }
                            .bold()
                            .disabled(code.trimmingCharacters(in: .whitespaces).isEmpty)
                        if let note = jam.note {
                            Text(note).font(.aura(.footnote, .semibold)).foregroundStyle(Color.auraDanger)
                        }
                    } footer: {
                        Text("Rejoignez une session lancée dans un autre Larsen : même file, au même moment, chacun avec ses propres serveurs. Les titres absents de vos bibliothèques restent muets chez vous. Les participants se connectent directement entre eux : chacun peut voir l'adresse IP des autres.").auraNote()
                    }
                }
            }
            .auraFormRow()
        }
        .auraScreen()
        .navigationTitle("Écoute à plusieurs")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar { ToolbarItem(placement: .confirmationAction) { Button("OK") { dismiss() } } }
        .modifier(JamQuestion())
        .onAppear {
            (control, edit) = (jam.host?.control ?? false, jam.host?.edit ?? false)
            jam.panel = true
        }
        .onDisappear { jam.panel = false }
    }

    private var state: String {
        switch jam.phase {
        case .idle: ""
        case .connecting: "Connexion…"
        case .joined: "Connecté"
        case .reconnecting: "Reconnexion…"
        }
    }
}

/// Un invité arrive sans avoir certains titres à suivre : l'hôte choisit de les retirer ou non.
struct JamQuestion: ViewModifier {
    @Environment(Jam.self) private var jam
    var active = true

    func body(content: Content) -> some View {
        content.alert(
            "Titres absents chez \(jam.missing?.name ?? "")",
            isPresented: Binding(get: { active && jam.missing != nil }, set: { if !$0 { jam.missing = nil } }),
            presenting: jam.missing
        ) { m in
            Button("Retirer pour tout le monde", role: .destructive) { jam.host?.drop(m.items) }
            Button("Garder", role: .cancel) {}
        } message: { m in
            let names = m.titles.prefix(3).map { "« \($0) »" }.joined(separator: ", ")
            Text("\(names)\(m.titles.count > 3 ? " et \(m.titles.count - 3) autre\(m.titles.count > 4 ? "s" : "")" : ""). Ces titres à suivre ne sont pas dans ses bibliothèques.")
        }
    }
}
