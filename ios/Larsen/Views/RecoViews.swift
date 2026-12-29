// « Pour vous » : playlists des sources de recommandations ajoutées à la main (ListenBrainz, ou une
// adresse qui renvoie du JSPF), et leurs réglages. Mêmes sources que l'app de bureau.

import SwiftUI

extension RecoList {
    var playable: [Track] { tracks.compactMap(\.track) }
}

/// Rangée de l'Accueil.
struct RecoShelf: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        if !model.recoLists.isEmpty {
            VStack(alignment: .leading, spacing: 12) {
                Text("Pour vous").auraTitle().padding(.horizontal).accessibilityAddTraits(.isHeader)
                ScrollView(.horizontal, showsIndicators: false) {
                    LazyHStack(alignment: .top, spacing: 12) {
                        ForEach(model.recoLists, id: \.uid) { l in
                            NavigationLink(value: LibraryRoute.recoList(l.uid)) {
                                CoverCard(artwork: l.playable.lazy.compactMap(\.artwork).first, title: l.title, subtitle: "\(l.sourceName) · \(l.playable.count) titres", placeholder: "sparkles")
                                    .frame(width: Looks.shared.column(150))
                            }
                            .buttonStyle(AuraPressStyle())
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
}

struct RecoListView: View {
    @Environment(AppModel.self) private var model
    @Environment(Player.self) private var player
    let uid: String

    var body: some View {
        let list = model.recoLists.first { $0.uid == uid }
        List {
            if let list {
                VStack(spacing: 8) {
                    Text("\(list.sourceName) · \(list.playable.count) titres").auraKicker(player.palette.accent)
                    Text(list.title).auraTitle(.title).multilineTextAlignment(.center)
                    if !list.annotation.isEmpty {
                        Text(list.annotation)
                            .font(.aura(.subheadline, .semibold))
                            .foregroundStyle(Color.auraMuted)
                            .multilineTextAlignment(.center)
                            .lineLimit(6)
                    }
                    AuraButtonRow {
                        Button { player.play(list.playable) } label: { Label("Lire", systemImage: "play.fill") }
                            .buttonStyle(AuraPrimaryButtonStyle())
                        Button { player.play(list.playable, shuffled: true) } label: { Label("Aléatoire", systemImage: "shuffle") }
                            .buttonStyle(AuraSecondaryButtonStyle())
                    }
                    .disabled(list.playable.isEmpty)
                    .padding(.top, 8)
                }
                .frame(maxWidth: .infinity)
                .padding(.vertical, 8)
                .auraRow()
                ForEach(list.tracks, id: \.position) { item in
                    DailyRow(item: item, keep: list.canKeep ? { Task { await model.keepReco(uid, position: item.position, kept: !item.kept) } } : nil) {
                        guard let t = item.track, let i = list.playable.firstIndex(where: { $0.uid == t.uid }) else { return }
                        player.play(list.playable, startAt: i)
                    }
                    .auraRow()
                }
            }
        }
        .listStyle(.plain)
        .auraScreen()
        .overlay {
            if list == nil { AuraEmptyView("Playlist retirée", systemImage: "sparkles", message: "Sa source ne la propose plus.") }
        }
        .toolbar {
            if let list, !list.playable.isEmpty {
                ToolbarItem(placement: .topBarTrailing) {
                    Button { model.playlistRequest = PlaylistRequest(tracks: list.playable) } label: { Image(systemName: "text.badge.plus") }
                        .accessibilityLabel("Enregistrer comme playlist")
                }
            }
        }
        .navigationTitle(list?.title ?? "Pour vous")
        .navigationBarTitleDisplayMode(.inline)
        .refreshable { await model.loadRecoLists(force: true) }
    }
}

/// Réglages › Recommandations.
struct RecoSettingsView: View {
    @Environment(AppModel.self) private var model
    @AppStorage(HomeRow.key) private var hidden = ""
    @State private var sources: [RecoSource] = []
    @State private var editing: RecoSource?

    var body: some View {
        Form {
            Group {
                Section {
                    ForEach(sources, id: \.id) { s in
                        Toggle(isOn: Binding(get: { s.enabled }, set: {
                            model.core.recoEnable(id: s.id, enabled: $0)
                            changed()
                        })) {
                            Button { editing = s } label: {
                                VStack(alignment: .leading, spacing: 4) {
                                    Text(s.name)
                                    Text(model.recoErrors[s.id] ?? (s.kind == "url" ? s.url : "Utilisateur \(s.user)"))
                                        .font(.aura(.footnote))
                                        .foregroundStyle(model.recoErrors[s.id] == nil ? Color.auraMuted : Color.auraDanger)
                                        .lineLimit(2)
                                }
                            }
                            .buttonStyle(.plain)
                        }
                        .swipeActions {
                            Button("Retirer", role: .destructive) {
                                model.core.recoRemove(id: s.id)
                                changed()
                            }
                        }
                    }
                    Button("Ajouter ListenBrainz") { add("listenbrainz") }
                    Button("Ajouter une adresse (JSPF)") { add("url") }
                } footer: {
                    Text("Leurs playlists apparaissent à l'Accueil, dans « Pour vous » ; chaque titre est cherché dans vos bibliothèques. Les Découvertes de gregoarr viennent avec votre serveur gregoarr (Réglages › Sources).").auraNote()
                }
                Section {
                    ForEach(RecoKind.allCases, id: \.self) { k in
                        Toggle(k.title, isOn: Binding(get: { HomeRow.shown(k.rawValue, hidden) }, set: { on in
                            if on != HomeRow.shown(k.rawValue, hidden) { hidden = HomeRow.toggled(k.rawValue, hidden) }
                        }))
                    }
                } header: {
                    Text("À l'accueil").auraNote()
                }
            }
            .auraFormRow()
        }
        .auraScreen()
        .navigationTitle("Recommandations")
        .navigationBarTitleDisplayMode(.inline)
        .onAppear { sources = model.core.recoSources() }
        .sheet(item: Binding(get: { editing.map(Editing.init) }, set: { editing = $0?.source })) { e in
            NavigationStack { RecoSourceForm(source: e.source) { changed() } }
        }
    }

    private struct Editing: Identifiable {
        let source: RecoSource
        var id: String { source.id + source.kind }
    }

    private func add(_ kind: String) {
        editing = RecoSource(id: "", kind: kind, name: "", enabled: true, url: "", user: "", header: "", hasSecret: false)
    }

    private func changed() {
        sources = model.core.recoSources()
        Task { await model.loadRecoLists(force: true) }
    }
}

struct RecoSourceForm: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State var source: RecoSource
    let saved: () -> Void
    @State private var secret = ""
    @State private var forget = false
    @State private var busy = false
    @State private var message: String?

    var body: some View {
        Form {
            Group {
                Section {
                    TextField("Nom (facultatif)", text: $source.name)
                    if source.kind == "url" {
                        TextField("Adresse", text: $source.url).keyboardType(.URL)
                        TextField("En-tête d'authentification (facultatif)", text: $source.header)
                    } else {
                        TextField("Utilisateur ListenBrainz", text: $source.user)
                    }
                    SecureField(source.hasSecret ? "\(secretName) (enregistré)" : "\(secretName) (facultatif)", text: $secret)
                    if source.hasSecret { Toggle("Effacer ce secret", isOn: $forget) }
                } footer: {
                    Text(message ?? "Vérifiée avant d'être enregistrée. Le secret est gardé dans le trousseau de l'iPhone.")
                        .auraNote()
                        .foregroundStyle(message == nil ? Color.auraMuted : Color.auraDanger)
                }
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
            }
            .auraFormRow()
        }
        .auraScreen()
        .navigationTitle(source.kind == "url" ? "Adresse JSPF" : "ListenBrainz")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .cancellationAction) { Button("Annuler") { dismiss() } }
            ToolbarItem(placement: .confirmationAction) {
                if busy { ProgressView() } else { Button("Enregistrer") { save() } }
            }
        }
    }

    private var secretName: String { source.kind == "url" ? "Valeur de l'en-tête" : "Jeton" }

    private func save() {
        busy = true
        Task {
            defer { busy = false }
            do {
                let n = try await model.core.recoSave(source: source, secret: secret.isEmpty ? (forget ? "" : nil) : secret)
                model.toast(n == 0 ? "Source ajoutée : rien à proposer pour l'instant" : n == 1 ? "1 playlist trouvée" : "\(n) playlists trouvées")
                saved()
                dismiss()
            } catch {
                message = describe(error)
            }
        }
    }
}
