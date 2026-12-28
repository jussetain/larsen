// Première connexion et ajout de sources : Plex (page plex.tv dans une vue web intégrée,
// ou code à saisir sur plex.tv/link) et Subsonic / OpenSubsonic (adresse, utilisateur, mot de passe).

import WebKit
import SwiftUI

enum SourceSheet: String, Identifiable {
    case plex, plexManual, subsonic, gregoarr
    var id: String { rawValue }
}

struct OnboardingView: View {
    @State private var sheet: SourceSheet?
    @State private var appeared = false

    var body: some View {
        // Défile si l'écran est trop bas (plié, à l'horizontale) ; sinon occupe toute la hauteur.
        GeometryReader { geo in
            ScrollView {
                VStack(spacing: 24) {
                    Spacer()
                    LarsenMark(size: 84)
                        .scaleEffect(appeared ? 1 : 0.6)
                        .rotationEffect(.degrees(appeared ? 0 : -25))
                        .animation(.spring(response: 0.7, dampingFraction: 0.55), value: appeared)
                    VStack(spacing: 12) {
                        Text("Larsen")
                            .auraTitle(.largeTitle)
                        Text("Musique et films, chez vous.")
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
                        .buttonStyle(AuraPrimaryButtonStyle())
                        Button {
                            sheet = .subsonic
                        } label: {
                            Label("Ajouter un serveur Subsonic", systemImage: "server.rack")
                        }
                        .buttonStyle(AuraSecondaryButtonStyle())
                        Button {
                            sheet = .gregoarr
                        } label: {
                            Label("Se connecter avec gregoarr", systemImage: "person.badge.key")
                        }
                        .buttonStyle(AuraSecondaryButtonStyle())
                        Text("Plex et Subsonic sont facultatifs : vous pouvez en ajouter un, l'autre ou les deux.")
                            .font(.aura(.footnote, .semibold))
                            .foregroundStyle(Color.auraFaint)
                            .padding(.top, 4)
                            .multilineTextAlignment(.center)
                    }
                }
                .padding(24)
                .frame(maxWidth: 520, minHeight: geo.size.height)
                .frame(maxWidth: .infinity)
            }
            .scrollBounceBehavior(.basedOnSize)
        }
        .background(AuraBackground(palette: .rest, intensity: 1.4))
        .onAppear { appeared = true }
        .sheet(item: $sheet) { s in
            NavigationStack {
                switch s {
                case .plex: AddPlexView()
                case .plexManual: AddPlexManualView()
                case .subsonic: AddSubsonicView()
                case .gregoarr: AddGregoarrView()
                }
            }
        }
    }
}

/// Feuille de connexion plex.tv/link dans une vue web intégrée (WKWebView), code PIN affiché en haut.
/// La page d'autorisation app.plex.tv/auth redirige désormais vers watch.plex.tv (même sur ordinateur),
/// que l'app Plex intercepte sur iPhone (lien universel) : on n'arrivait jamais à se connecter.
/// plex.tv/link, lui, sert toujours le formulaire de connexion, et une vue web intégrée n'ouvre
/// jamais d'autre app. Fermée par l'utilisateur, ou par le code dès que le PIN est validé.
@MainActor
final class WebAuth: NSObject, WKNavigationDelegate, WKUIDelegate, UIAdaptivePresentationControllerDelegate {
    /// Identité Safari : sans elle, les connexions Google / Apple de plex.tv refusent la vue web.
    private static let safariUA = "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Mobile/15E148 Safari/604.1"
    private weak var sheet: UIViewController?
    private var finish: (() -> Void)?

    func run(_ url: URL, code: String? = nil) async {
        cancel()
        await withCheckedContinuation { (cont: CheckedContinuation<Void, Never>) in
            finish = { cont.resume() }
            guard let top = Self.topController() else { return done() }
            let web = WKWebView(frame: .zero, configuration: WKWebViewConfiguration())
            web.customUserAgent = Self.safariUA
            web.navigationDelegate = self
            web.uiDelegate = self
            let page = UIViewController()
            page.view = code.map { Self.withCodeBanner(web, code: $0) } ?? web
            page.title = "plex.tv"
            page.navigationItem.leftBarButtonItem = UIBarButtonItem(
                systemItem: .cancel,
                primaryAction: UIAction { [weak self] _ in self?.cancel() }
            )
            let nav = UINavigationController(rootViewController: page)
            nav.presentationController?.delegate = self
            sheet = nav
            top.present(nav, animated: true)
            web.load(URLRequest(url: url))
        }
    }

    /// Ferme la feuille (validation du PIN, Annuler, retour larsen://).
    func cancel() {
        sheet?.dismiss(animated: true)
        sheet = nil
        done()
    }

    private func done() {
        let f = finish
        finish = nil
        f?()
    }

    /// Bandeau « Ton code : ABCD » au-dessus de la page, à saisir une fois connecté.
    private static func withCodeBanner(_ web: WKWebView, code: String) -> UIView {
        let hint = UILabel()
        hint.text = "Connectez-vous, puis saisissez ce code :"
        hint.font = .preferredFont(forTextStyle: .subheadline)
        hint.textColor = .secondaryLabel
        hint.adjustsFontForContentSizeCategory = true
        hint.numberOfLines = 0
        hint.textAlignment = .center
        let value = UILabel()
        value.text = code
        value.font = UIFontMetrics(forTextStyle: .largeTitle)
            .scaledFont(for: .monospacedSystemFont(ofSize: 34, weight: .heavy))
        value.adjustsFontForContentSizeCategory = true
        value.textAlignment = .center
        value.accessibilityLabel = "Code " + code.map(String.init).joined(separator: " ")
        let banner = UIStackView(arrangedSubviews: [hint, value])
        banner.axis = .vertical
        banner.spacing = 2
        banner.isLayoutMarginsRelativeArrangement = true
        banner.directionalLayoutMargins = NSDirectionalEdgeInsets(top: 10, leading: 16, bottom: 10, trailing: 16)
        let stack = UIStackView(arrangedSubviews: [banner, web])
        stack.axis = .vertical
        stack.backgroundColor = .systemBackground
        return stack
    }

    private static func topController() -> UIViewController? {
        let windows = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.flatMap(\.windows)
        var top = (windows.first(where: \.isKeyWindow) ?? windows.first)?.rootViewController
        while let next = top?.presentedViewController { top = next }
        return top
    }

    // Retour larsen://plex-auth : la connexion est faite, on ferme.
    func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction) async -> WKNavigationActionPolicy {
        if let scheme = action.request.url?.scheme, scheme != "https", scheme != "http", scheme != "about" {
            cancel()
            return .cancel
        }
        return .allow
    }

    // Fenêtres surgissantes (connexion Google / Apple) : ouvertes dans la même vue.
    func webView(_ webView: WKWebView, createWebViewWith configuration: WKWebViewConfiguration,
                 for action: WKNavigationAction, windowFeatures: WKWindowFeatures) -> WKWebView? {
        if action.targetFrame == nil { webView.load(action.request) }
        return nil
    }

    // Feuille balayée vers le bas.
    func presentationControllerDidDismiss(_ presentationController: UIPresentationController) {
        sheet = nil
        done()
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
                Text("Connectez votre compte Plex : Larsen trouve vos serveurs et ceux que vos amis partagent avec vous.")
                    .foregroundStyle(Color.auraMuted)
            }
            Section {
                Button {
                    start(openPage: true)
                } label: {
                    Label("Se connecter avec plex.tv", systemImage: "person.badge.key")
                }
                Button {
                    start(openPage: false)
                } label: {
                    Label("Saisir un code sur un autre appareil", systemImage: "number")
                }
            }
            .disabled(busy)
            if let code {
                Section {
                    Text(code)
                        .font(.system(.largeTitle, design: .monospaced).bold())
                        .frame(maxWidth: .infinity)
                        .textSelection(.enabled)
                        .accessibilityLabel("Code \(code.map(String.init).joined(separator: " "))")
                    if let url = URL(string: "https://plex.tv/link") {
                        Button {
                            Task { await auth.run(url, code: code) }
                        } label: {
                            Label("Ouvrir plex.tv/link", systemImage: "safari")
                        }
                    }
                    HStack(spacing: 12) {
                        ProgressView()
                        Text("En attente de validation…").foregroundStyle(Color.auraMuted)
                    }
                } header: {
                    Text("Code à saisir").auraNote()
                }
            } else if busy {
                Section {
                    HStack(spacing: 12) {
                        ProgressView()
                        Text("Connexion à Plex…").foregroundStyle(Color.auraMuted)
                    }
                }
            }
            if let errorText {
                Section {
                    Text(errorText).foregroundStyle(Color.auraDanger)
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

    private func start(openPage: Bool) {
        task?.cancel()
        errorText = nil
        code = nil
        busy = true
        task = Task {
            defer { busy = false }
            do {
                // Code court (4 caractères) à saisir sur plex.tv/link.
                let pin = try await model.core.plexStartLogin(strong: false)
                code = pin.code
                var ok = false
                if openPage, let url = URL(string: "https://plex.tv/link") {
                    // Vérification en parallèle : la feuille se ferme dès que le PIN est validé.
                    let poller = Task { () -> Bool in
                        let done = (try? await poll(pin.id, tries: 300, every: 2)) ?? false
                        if done { auth.cancel() }
                        return done
                    }
                    await auth.run(url, code: pin.code)
                    // Feuille fermée par la validation, ou à la main : on continue d'attendre le code
                    // (il reste affiché, et « Ouvrir plex.tv/link » rouvre la page).
                    ok = await poller.value
                } else {
                    ok = try await poll(pin.id, tries: 300, every: 2)
                }
                guard !Task.isCancelled else { return }
                if ok {
                    model.reload()
                    model.toast("Connecté à Plex")
                    dismiss()
                } else {
                    code = nil
                    errorText = "Connexion non confirmée. Réessayez."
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
    @State private var apiKey = ""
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
                // Pas un second SecureField : iOS prendrait le couple pour une création de compte
                // et proposerait un « mot de passe fort » dans le champ mot de passe.
                TextField("Clé d'API OpenSubsonic (facultatif)", text: $apiKey)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                    .privacySensitive()
            } header: {
                Text("Serveur").auraNote()
            } footer: {
                Text("Navidrome, Gonic, Airsonic… Le mot de passe est gardé dans le trousseau de l'iPhone ; il n'est jamais envoyé en clair (jeton salé).").auraNote()
            }
            Section {
                TextField("Salon", text: $name)
            } header: {
                Text("Nom affiché (facultatif)").auraNote()
            }
            if let errorText {
                Section {
                    Text(errorText).foregroundStyle(Color.auraDanger)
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
                        .disabled(url.isEmpty || (apiKey.isEmpty && (username.isEmpty || password.isEmpty)))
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
                let key = apiKey.trimmingCharacters(in: .whitespaces)
                let s = try await model.core.subsonicAdd(url: url, username: username, password: password, name: name,
                                                         apiKey: key.isEmpty ? nil : key)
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
