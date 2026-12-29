// Réglages › Logo : couleurs, traits et apparence, avec un aperçu. L'icône ne change qu'au bouton
// « Utiliser ce logo » : iOS affiche son propre message à chaque changement.

import SwiftUI

/// Aperçu de l'icône, coins arrondis comme sur l'écran d'accueil (réglages seulement).
struct LogoImage: View {
    var choice: LogoChoice
    var appearance: LogoAppearance = .system
    var size: CGFloat
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        Image(decorative: choice.imageName(appearance.variant(scheme)))
            .resizable()
            .interpolation(.high)
            .frame(width: size, height: size)
            .clipShape(RoundedRectangle(cornerRadius: size * 0.225, style: .continuous))
    }
}

/// Logo tel qu'il apparaît dans l'app : le ruban, sans fond.
struct LogoSymbol: View {
    var choice: LogoChoice
    var appearance: LogoAppearance = .system
    var size: CGFloat
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        Image(decorative: choice.symbolName(appearance.variant(scheme)))
            .resizable()
            .interpolation(.high)
            .frame(width: size, height: size)
    }
}

/// Logo choisi dans les réglages.
struct LarsenMark: View {
    var size: CGFloat = 64
    @Environment(LogoModel.self) private var logo
    @AppStorage(LogoAppearance.key) private var appearance = LogoAppearance.system.rawValue

    var body: some View {
        LogoSymbol(choice: logo.choice, appearance: LogoAppearance(rawValue: appearance) ?? .system, size: size)
    }
}

struct LogoSettingsView: View {
    @Environment(LogoModel.self) private var logo
    @AppStorage(LogoAppearance.key) private var appearanceRaw = LogoAppearance.system.rawValue
    /// Largeur d'une vignette : suit la taille du texte, pour ne pas couper les noms.
    @ScaledMetric(relativeTo: .footnote) private var column: CGFloat = 84

    private var wanted: LogoChoice { logo.draft ?? logo.choice }
    private var appearance: LogoAppearance { LogoAppearance(rawValue: appearanceRaw) ?? .system }
    /// Les vignettes restent en couleur : en teinté, toutes les palettes seraient identiques.
    private var thumbnails: LogoAppearance { appearance == .tinted ? .system : appearance }

    var body: some View {
        Form {
            Group {
                Section {
                    AuraHeaderLayout(spacing: 16) {
                        HStack(alignment: .top, spacing: 16) {
                            preview("Icône") { LogoImage(choice: wanted, size: 96) }
                            preview("Dans l'app") { LogoSymbol(choice: wanted, appearance: appearance, size: 96) }
                        }
                        .accessibilityElement()
                        .accessibilityAddTraits(.isImage)
                        .accessibilityLabel("Aperçu de l'icône et du logo dans l'app : \(wanted.label), apparence \(appearance.label)")
                    } info: {
                        actions
                    }
                    .frame(maxWidth: .infinity)
                    .padding(.vertical, 8)
                }

                Section {
                    grid(LogoPalette.allCases, selected: wanted.palette, label: \.label) {
                        LogoChoice(palette: $0, stroke: wanted.stroke)
                    }
                } header: {
                    Text("Couleurs").auraNote()
                }

                Section {
                    grid(LogoStroke.allCases, selected: wanted.stroke, label: \.label) {
                        LogoChoice(palette: wanted.palette, stroke: $0)
                    }
                } header: {
                    Text("Traits").auraNote()
                }

                Section {
                    Picker("Apparence", selection: $appearanceRaw) {
                        ForEach(LogoAppearance.allCases) { Text($0.label).tag($0.rawValue) }
                    }
                } footer: {
                    Text("Ce choix ne concerne que le logo dans l'app : sur l'écran d'accueil, iOS décide seul. « Teinté » affiche le logo en niveaux de gris.").auraNote()
                }
            }
            .auraFormRow()
        }
        .auraScreen()
        .navigationTitle("Logo")
        .navigationBarTitleDisplayMode(.inline)
        .onAppear { logo.refresh() }
        .alert("Icône inchangée", isPresented: Binding(get: { logo.failure != nil }, set: { if !$0 { logo.failure = nil } })) {
            Button("OK", role: .cancel) {}
        } message: {
            Text(logo.failure ?? "")
        }
    }

    private func preview<V: View>(_ title: String, @ViewBuilder image: () -> V) -> some View {
        VStack(spacing: 8) {
            image()
            Text(title).auraNote()
        }
    }

    private var actions: some View {
        VStack(spacing: 12) {
            Text(wanted.label)
                .font(.aura(.headline, .bold))
                .accessibilityHidden(true)
            Button {
                apply(wanted)
            } label: {
                if logo.applying {
                    ProgressView()
                } else {
                    Text(wanted == logo.choice ? "Logo actuel" : "Utiliser ce logo")
                }
            }
            .buttonStyle(AuraPrimaryButtonStyle())
            .disabled(logo.applying || wanted == logo.choice)
            if logo.choice != .standard {
                Button("Revenir au logo d'origine") { apply(.standard) }
                    .buttonStyle(.borderless)
                    .disabled(logo.applying)
            }
        }
    }

    private func apply(_ choice: LogoChoice) {
        Task { await logo.apply(choice) }
    }

    /// Vignettes à choisir : autant par ligne que la place le permet.
    private func grid<T: Identifiable & Equatable>(
        _ values: [T], selected: T, label: @escaping (T) -> String, choice: @escaping (T) -> LogoChoice
    ) -> some View {
        LazyVGrid(columns: [GridItem(.adaptive(minimum: column), spacing: 12, alignment: .top)], spacing: 16) {
            ForEach(values) { value in
                let on = value == selected
                Button {
                    logo.draft = choice(value)
                } label: {
                    VStack(spacing: 8) {
                        LogoImage(choice: choice(value), appearance: thumbnails, size: 64)
                            .padding(4)
                            .overlay {
                                RoundedRectangle(cornerRadius: 18, style: .continuous)
                                    .strokeBorder(on ? AnyShapeStyle(.tint) : AnyShapeStyle(.clear), lineWidth: 2.5)
                            }
                        Text(label(value))
                            .font(.aura(.footnote, on ? .bold : .semibold))
                            .foregroundStyle(on ? Color.auraText : Color.auraMuted)
                            .multilineTextAlignment(.center)
                    }
                    .frame(maxWidth: .infinity)
                    .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .accessibilityLabel(label(value))
                .accessibilityAddTraits(on ? .isSelected : [])
            }
        }
        .padding(.vertical, 8)
    }
}
