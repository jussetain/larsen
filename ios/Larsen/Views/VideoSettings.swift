// Réglages › Films et séries : langues préférées, qualité, enchaînement des épisodes.

import SwiftUI

struct VideoSettingsSection: View {
    @Environment(AppModel.self) private var model
    @State private var languages = VideoLanguages(audio: "", subtitles: "")
    @State private var size: UInt32 = 0
    @AppStorage(VideoQuality.wifiKey) private var wifi = 0
    @AppStorage(VideoQuality.cellularKey) private var cellular = 0
    @AppStorage(VideoOptions.autoNextKey) private var autoNext = true
    @AppStorage(VideoOptions.autoSkipKey) private var autoSkip = false

    /// Langues proposées ; le cœur accepte les codes à deux ou trois lettres.
    static let choices = ["fr", "en", "es", "de", "it", "pt", "nl", "ja", "ko", "zh", "ar", "ru"]
    static func name(_ code: String) -> String {
        (Locale(identifier: "fr").localizedString(forLanguageCode: code) ?? code).capitalized(with: Locale(identifier: "fr"))
    }

    var body: some View {
        Section {
            Picker("Langue audio", selection: bind(\.audio)) {
                Text("Choix du serveur").tag("")
                ForEach(Self.choices, id: \.self) { Text(Self.name($0)).tag($0) }
            }
            Picker("Sous-titres", selection: bind(\.subtitles)) {
                Text("Choix du serveur").tag("")
                Text("Aucun").tag("off")
                Text("Forcés seulement").tag("forced")
                ForEach(Self.choices, id: \.self) { Text(Self.name($0)).tag($0) }
            }
            Picker("Taille des sous-titres", selection: Binding(get: { size }, set: {
                size = $0
                model.core.setSubtitleSize(percent: $0)
            })) {
                Text("Choix du serveur").tag(UInt32(0))
                ForEach([75, 100, 125, 150, 200] as [UInt32], id: \.self) { Text("\($0) %").tag($0) }
            }
        } header: {
            Text("Films et séries").auraNote()
        } footer: {
            Text("Quand l'audio est déjà dans la langue des sous-titres, seuls les sous-titres forcés s'affichent. Une langue choisie pendant un épisode est retenue pour toute la série.").auraNote()
        }
        Section {
            quality("Qualité en Wi-Fi", $wifi)
            quality("Qualité en données mobiles", $cellular)
            Toggle("Épisode suivant automatique", isOn: $autoNext)
            Toggle("Passer intro et générique", isOn: $autoSkip)
        } footer: {
            Text("Originale : le fichier tel quel, sans perte. Un plafond demande au serveur Plex de réduire les fichiers qui le dépassent. L'enchaînement s'arrête après 3 épisodes sans action de votre part. Sans le dernier réglage, un bouton propose de passer l'intro ou le générique quand le serveur les a repérés.").auraNote()
        }
        .onAppear {
            languages = model.core.videoLanguages()
            size = model.core.subtitleSize()
        }
    }

    private func quality(_ title: String, _ value: Binding<Int>) -> some View {
        Picker(title, selection: value) {
            ForEach(VideoQuality.choices, id: \.self) { Text(VideoQuality.label($0)).tag(Int($0)) }
        }
    }

    private func bind(_ key: WritableKeyPath<VideoLanguages, String>) -> Binding<String> {
        Binding(get: { languages[keyPath: key] }, set: {
            languages[keyPath: key] = $0
            model.core.setVideoLanguages(languages: languages)
        })
    }
}
