// « Se connecter avec gregoarr » : comme le code plex.tv/link. On ne demande que l'adresse ;
// gregoarr affiche un code, l'utilisateur le valide dans son navigateur, et l'app reçoit une
// clé propre à cet iPhone (rangée dans le trousseau par le cœur). Révocable dans gregoarr ›
// Compte › Appareils connectés.

import SafariServices
import SwiftUI

struct AddGregoarrView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var url: String
    @State private var link: GregoarrLink?
    @State private var busy = false
    @State private var errorText: String?
    @State private var page: PageURL?
    @State private var task: Task<Void, Never>?

    /// `prefill` : adresse d'une source révoquée, pour « Se reconnecter ».
    init(prefill: String = "") {
        _url = State(initialValue: prefill)
    }

    var body: some View {
        Form {
            Section {
                TextField("Adresse (https://gregoarr.exemple.fr)", text: $url)
                    .keyboardType(.URL)
                    .textContentType(.URL)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                    .disabled(link != nil)
                Button {
                    start()
                } label: {
                    Label(link == nil ? "Se connecter" : "Recommencer", systemImage: "person.badge.key")
                }
                .disabled(url.trimmingCharacters(in: .whitespaces).isEmpty || (busy && link == nil))
            } header: {
                Text("Serveur gregoarr").auraNote()
            } footer: {
                Text("Pas de mot de passe à recopier : vous validez cet iPhone dans gregoarr, qui lui donne sa propre clé. Vous pourrez la révoquer dans gregoarr › Compte › Appareils connectés.").auraNote()
            }
            if let link {
                Section {
                    Text(link.userCode)
                        .font(.system(.largeTitle, design: .monospaced).bold())
                        .frame(maxWidth: .infinity)
                        .textSelection(.enabled)
                        .accessibilityLabel("Code " + link.userCode.map(String.init).joined(separator: " "))
                    if let u = URL(string: link.verificationUrl) {
                        Button {
                            page = PageURL(url: u)
                        } label: {
                            Label("Ouvrir la page de connexion", systemImage: "safari")
                        }
                    }
                    Text("Ou ouvrir \(link.manualUrl) et saisir le code.")
                        .font(.aura(.footnote))
                        .foregroundStyle(Color.auraMuted)
                        .textSelection(.enabled)
                    HStack(spacing: 12) {
                        ProgressView()
                        Text("En attente de validation…").foregroundStyle(Color.auraMuted)
                    }
                } header: {
                    Text("Code à valider").auraNote()
                }
            } else if busy {
                Section {
                    HStack(spacing: 12) {
                        ProgressView()
                        Text("Connexion à gregoarr…").foregroundStyle(Color.auraMuted)
                    }
                }
            }
            if let errorText {
                Section {
                    Text(errorText).foregroundStyle(Color.auraDanger)
                }
            }
        }
        .navigationTitle("gregoarr")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .cancellationAction) {
                Button("Annuler") {
                    stop()
                    dismiss()
                }
            }
        }
        .sheet(item: $page) { p in
            SafariPage(url: p.url).ignoresSafeArea()
        }
        .onDisappear { stop() }
    }

    private func stop() {
        task?.cancel()
        task = nil
        model.core.gregoarrLinkCancel()
    }

    private func start() {
        task?.cancel()
        errorText = nil
        link = nil
        busy = true
        let address = url
        task = Task {
            defer { busy = false }
            do {
                let l = try await model.core.gregoarrLinkStart(url: address, device: UIDevice.current.name)
                link = l
                page = URL(string: l.verificationUrl).map(PageURL.init)
                try await wait(every: l.interval)
            } catch is CancellationError {
            } catch {
                link = nil
                errorText = describe(error)
            }
        }
    }

    /// Vérifie la liaison jusqu'à validation, refus ou expiration (quelques erreurs réseau
    /// passagères sont tolérées).
    private func wait(every first: UInt32) async throws {
        var interval = first
        var failures = 0
        while true {
            try await Task.sleep(for: .seconds(Double(max(1, interval))))
            let state: GregoarrLinkState
            do {
                state = try await model.core.gregoarrLinkPoll()
                failures = 0
            } catch {
                failures += 1
                if failures >= 4 { throw error }
                continue
            }
            switch state {
            case .pending(let next):
                interval = next
            case .denied:
                finish(error: "Accès refusé dans gregoarr.")
                return
            case .expired:
                finish(error: "Le code a expiré : recommencez.")
                return
            case .linked(let source):
                page = nil
                model.reload()
                Task { // films, séries et découvertes de gregoarr
                    await model.refreshLibraries(quiet: true)
                    await model.loadDaily(force: true)
                }
                if let lib = model.libraries.first(where: { $0.sourceId == source.id }), model.libraries.count == 1 {
                    model.selectLibrary(id: lib.id)
                }
                model.toast("Connecté à gregoarr : « \(source.name) »")
                dismiss()
                return
            }
        }
    }

    private func finish(error: String) {
        page = nil
        link = nil
        errorText = error
    }
}

/// Page de connexion dans Safari (aucun retour attendu : l'app vérifie de son côté).
struct SafariPage: UIViewControllerRepresentable {
    let url: URL

    func makeUIViewController(context: Context) -> SFSafariViewController {
        SFSafariViewController(url: url)
    }

    func updateUIViewController(_ controller: SFSafariViewController, context: Context) {}
}

struct PageURL: Identifiable {
    let url: URL
    var id: String { url.absoluteString }
}
