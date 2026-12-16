// Première connexion et ajout de sources : Plex (page plex.tv dans ASWebAuthenticationSession,
// ou code à saisir sur plex.tv/link) et Subsonic / OpenSubsonic (adresse, utilisateur, mot de passe).

import AuthenticationServices
import SwiftUI

enum SourceSheet: String, Identifiable {
    case plex, subsonic
    var id: String { rawValue }
}

struct OnboardingView: View {
    @State private var sheet: SourceSheet?
    @State private var appeared = false

    var body: some View {
        VStack(spacing: 24) {
            Spacer()
            LarsenMark(size: 84)
                .scaleEffect(appeared ? 1 : 0.6)
                .rotationEffect(.degrees(appeared ? 0 : -25))
                .animation(.spring(response: 0.7, dampingFraction: 0.55), value: appeared)
            VStack(spacing: 10) {
                Text("Larsen")
                    .auraTitle(.largeTitle)
                Text("Ta musique, depuis ton serveur Plex ou Subsonic.")
                    .font(.aura(.title3, .semibold))
                    .multilineTextAlignment(.center)
                    .foregroundStyle(Color.auraMuted)
            }
            Spacer()
            VStack(spacing: 12) {
                Button {
                    sheet = .plex
                } label: {
                    Label("Se connecter à Plex", systemImage: "play.square.stack")
                }
                .buttonStyle(AuraPrimaryButtonStyle(palette: .rest))
                Button {
                    sheet = .subsonic
                } label: {
                    Label("Ajouter un serveur Subsonic", systemImage: "server.rack")
                }
                .buttonStyle(AuraSecondaryButtonStyle())
                Text("Plex et Subsonic sont facultatifs : tu peux en ajouter un, l'autre ou les deux.")
                    .font(.aura(.footnote, .semibold))
                    .foregroundStyle(Color.auraFaint)
                    .padding(.top, 4)
                    .multilineTextAlignment(.center)
            }
        }
        .padding(24)
        .background(AuraBackground(palette: .rest, intensity: 1.4))
        .onAppear { appeared = true }
        .sheet(item: $sheet) { s in
            NavigationStack {
                switch s {
                case .plex: AddPlexView()
                case .subsonic: AddSubsonicView()
                }
            }
        }
    }
}

/// Feuille d'authentification web (ASWebAuthenticationSession), fermée au retour sur
/// larsen://plex-auth, par l'utilisateur, ou par le code dès que le PIN est validé.
@MainActor
final class WebAuth: NSObject, ASWebAuthenticationPresentationContextProviding {
    private var session: ASWebAuthenticationSession?

    func run(_ url: URL) async {
        await withCheckedContinuation { (cont: CheckedContinuation<Void, Never>) in
            let s = ASWebAuthenticationSession(url: url, callbackURLScheme: "larsen") { _, _ in
                cont.resume()
            }
            s.presentationContextProvider = self
            s.prefersEphemeralWebBrowserSession = false
            session = s
            if !s.start() { cont.resume() }
        }
        session = nil
    }

    func cancel() {
        session?.cancel()
    }

    nonisolated func presentationAnchor(for session: ASWebAuthenticationSession) -> ASPresentationAnchor {
        MainActor.assumeIsolated {
            let windows = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.flatMap(\.windows)
            return windows.first(where: \.isKeyWindow) ?? windows.first ?? ASPresentationAnchor()
        }
    }
}

struct AddPlexView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var busy = false
    @State private var code: String?
    @State private var errorText: String?
    @State private var task: Task<Void, Never>?
    @State private var auth = WebAuth()

    var body: some View {
        Form {
            Section {
                Text("Connecte ton compte Plex : Larsen trouve tes serveurs et ceux que tes amis partagent avec toi.")
                    .foregroundStyle(.secondary)
            }
            Section {
                Button {
                    start(strong: true)
                } label: {
                    Label("Se connecter avec plex.tv", systemImage: "person.badge.key")
                }
                Button {
                    start(strong: false)
                } label: {
                    Label("Utiliser un code sur plex.tv/link", systemImage: "number")
                }
            }
            .disabled(busy)
            if let code {
                Section("Code à saisir") {
                    Text(code)
                        .font(.system(.largeTitle, design: .monospaced).bold())
                        .frame(maxWidth: .infinity)
                        .textSelection(.enabled)
                        .accessibilityLabel("Code \(code.map(String.init).joined(separator: " "))")
                    if let url = URL(string: "https://plex.tv/link") {
                        Link(destination: url) {
                            Label("Ouvrir plex.tv/link", systemImage: "safari")
                        }
                    }
                    HStack(spacing: 10) {
                        ProgressView()
                        Text("En attente de validation…").foregroundStyle(.secondary)
                    }
                }
            } else if busy {
                Section {
                    HStack(spacing: 10) {
                        ProgressView()
                        Text("Connexion à Plex…").foregroundStyle(.secondary)
                    }
                }
            }
            if let errorText {
                Section {
                    Text(errorText).foregroundStyle(.red)
                }
            }
        }
        .navigationTitle("Plex")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .cancellationAction) {
                Button("Annuler") {
                    task?.cancel()
                    auth.cancel()
                    dismiss()
                }
            }
        }
        .onDisappear { task?.cancel() }
    }

    private func start(strong: Bool) {
        task?.cancel()
        errorText = nil
        code = nil
        busy = true
        task = Task {
            defer { busy = false }
            do {
                let pin = try await model.core.plexStartLogin(strong: strong)
                var ok = false
                if strong, let url = URL(string: pin.authUrl) {
                    // Vérification en parallèle : la feuille se ferme dès que le PIN est validé.
                    let poller = Task { () -> Bool in
                        let done = (try? await poll(pin.id, tries: 150, every: 2)) ?? false
                        if done { auth.cancel() }
                        return done
                    }
                    await auth.run(url)
                    poller.cancel()
                    ok = (try? await poll(pin.id, tries: 6, every: 1)) ?? false
                } else {
                    code = pin.code
                    ok = try await poll(pin.id, tries: 300, every: 2)
                }
                guard !Task.isCancelled else { return }
                if ok {
                    model.reload()
                    model.toast("Connecté à Plex")
                    dismiss()
                } else {
                    code = nil
                    errorText = "Connexion non confirmée. Réessaie."
                }
            } catch is CancellationError {
            } catch {
                errorText = describe(error)
            }
        }
    }

    private func poll(_ id: UInt64, tries: Int, every: Double) async throws -> Bool {
        for _ in 0..<tries {
            try Task.checkCancellation()
            if try await model.core.plexCheckLogin(pinId: id) { return true }
            try await Task.sleep(for: .seconds(every))
        }
        return false
    }
}

struct AddSubsonicView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var url = ""
    @State private var username = ""
    @State private var password = ""
    @State private var name = ""
    @State private var busy = false
    @State private var errorText: String?

    var body: some View {
        Form {
            Section {
                TextField("Adresse (https://musique.exemple.fr)", text: $url)
                    .keyboardType(.URL)
                    .textContentType(.URL)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                TextField("Nom d'utilisateur", text: $username)
                    .textContentType(.username)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                SecureField("Mot de passe", text: $password)
                    .textContentType(.password)
            } header: {
                Text("Serveur")
            } footer: {
                Text("Navidrome, Gonic, Airsonic… Le mot de passe est gardé dans le trousseau de l'iPhone ; il n'est jamais envoyé en clair (jeton salé).")
            }
            Section("Nom affiché (facultatif)") {
                TextField("Salon", text: $name)
            }
            if let errorText {
                Section {
                    Text(errorText).foregroundStyle(.red)
                }
            }
        }
        .navigationTitle("Subsonic")
        .navigationBarTitleDisplayMode(.inline)
        .disabled(busy)
        .toolbar {
            ToolbarItem(placement: .cancellationAction) {
                Button("Annuler") { dismiss() }
            }
            ToolbarItem(placement: .confirmationAction) {
                if busy {
                    ProgressView()
                } else {
                    Button("Ajouter") { add() }
                        .disabled(url.isEmpty || username.isEmpty || password.isEmpty)
                }
            }
        }
    }

    private func add() {
        busy = true
        errorText = nil
        Task {
            defer { busy = false }
            do {
                let s = try await model.core.subsonicAdd(url: url, username: username, password: password, name: name)
                model.reload()
                if let lib = model.libraries.first(where: { $0.sourceId == s.id }), model.libraries.count == 1 {
                    model.selectLibrary(id: lib.id)
                }
                model.toast("Source « \(s.name) » ajoutée")
                dismiss()
            } catch {
                errorText = describe(error)
            }
        }
    }
}
