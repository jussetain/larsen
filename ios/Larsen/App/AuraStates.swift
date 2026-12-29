// États communs des écrans : erreur avec « Réessayer », et chargement en squelettes.

import SwiftUI

/// Écran vide : icône, titre, une phrase et, quand il y en a une utile, une action.
struct AuraEmptyView: View {
    let title: String
    let systemImage: String
    var message = ""
    var actionTitle = "Actualiser"
    var action: (() async -> Void)?

    init(_ title: String, systemImage: String, message: String = "", actionTitle: String = "Actualiser", action: (() async -> Void)? = nil) {
        self.title = title
        self.systemImage = systemImage
        self.message = message
        self.actionTitle = actionTitle
        self.action = action
    }

    var body: some View {
        ContentUnavailableView {
            Label {
                Text(title).font(.aura(.title2, .heavy)).foregroundStyle(Color.auraText)
            } icon: {
                Image(systemName: systemImage).foregroundStyle(Color.auraMuted)
            }
        } description: {
            if !message.isEmpty {
                Text(message).font(.aura(.subheadline)).foregroundStyle(Color.auraMuted)
            }
        } actions: {
            if let action {
                Button { Task { await action() } } label: {
                    Text(actionTitle)
                        .font(.aura(.subheadline, .bold))
                        .foregroundStyle(Color.auraText)
                        .padding(.horizontal, 16)
                        .frame(minHeight: 44)
                        .background(Color.auraField, in: Capsule())
                        .contentShape(Capsule())
                }
                .buttonStyle(AuraPressStyle())
            }
        }
    }
}

/// Erreur d'un écran entier, avec « Réessayer ».
struct AuraErrorView: View {
    let title: String
    let message: String
    let retry: () async -> Void

    init(_ title: String, _ message: String, retry: @escaping () async -> Void) {
        self.title = title
        self.message = message
        self.retry = retry
    }

    var body: some View {
        AuraEmptyView(title, systemImage: "wifi.exclamationmark", message: message, actionTitle: "Réessayer", action: retry)
    }
}

/// Formes grises à la place du contenu qui arrive. Elles respirent doucement, sauf si les animations
/// sont réduites.
struct AuraSkeleton: View {
    enum Shape {
        case rows, posters, covers
    }

    let shape: Shape
    var count = 8
    @Environment(\.accessibilityReduceMotion) private var systemStill
    private var reduceMotion: Bool { systemStill || Looks.shared.still }
    @State private var dim = false

    var body: some View {
        content
            .opacity(dim ? 0.5 : 1)
            .animation(reduceMotion ? nil : .easeInOut(duration: 0.9).repeatForever(autoreverses: true), value: dim)
            .onAppear { dim = !reduceMotion }
            .accessibilityElement(children: .ignore)
            .accessibilityLabel("Chargement")
    }

    @ViewBuilder private var content: some View {
        switch shape {
        case .rows:
            VStack(spacing: 16) {
                ForEach(0..<count, id: \.self) { i in
                    HStack(spacing: 12) {
                        block(AuraRadius.mini).frame(width: 46, height: 46)
                        VStack(alignment: .leading, spacing: 8) {
                            block(4).frame(width: i % 2 == 0 ? 180 : 140, height: 12)
                            block(4).frame(width: i % 3 == 0 ? 90 : 110, height: 10)
                        }
                        Spacer(minLength: 0)
                    }
                }
            }
        case .posters: grid(minimum: 104, maximum: 170, aspect: 2 / 3)
        case .covers: grid(minimum: 150, maximum: .infinity, aspect: 1)
        }
    }

    private func grid(minimum: CGFloat, maximum: CGFloat, aspect: CGFloat) -> some View {
        LazyVGrid(columns: [GridItem(.adaptive(minimum: minimum, maximum: maximum), spacing: 12, alignment: .top)], spacing: 24) {
            ForEach(0..<count, id: \.self) { _ in
                VStack(alignment: .leading, spacing: 8) {
                    block(AuraRadius.art).aspectRatio(aspect, contentMode: .fit)
                    block(4).frame(height: 12)
                }
            }
        }
    }

    private func block(_ radius: CGFloat) -> some View {
        RoundedRectangle(cornerRadius: radius, style: .continuous).fill(Color.auraField)
    }
}

extension AuraSkeleton {
    /// En superposition d'une liste ou d'une grille vide : en haut, coupé en bas de l'écran.
    func page() -> some View {
        padding(.horizontal, 16)
            .padding(.top, 8)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
            .clipped()
            .allowsHitTesting(false)
    }
}
