// Commandes ajoutées par-dessus le lecteur du système : épisode précédent et suivant, audio,
// sous-titres et qualité, « Passer l'intro », compte à rebours de l'épisode suivant. En UIKit :
// seules les zones des boutons prennent les touches, le reste va au lecteur.

import UIKit

/// Ce que les commandes affichent.
struct VideoControlsState {
    var audio: [VideoTrackOption] = []
    var subtitles: [VideoTrackOption] = []
    var audioID: Int64?
    /// 0 : sans sous-titres.
    var subtitleID: Int64 = 0
    var kbps: UInt32 = 0
    var canCap = false
    var chapters: [VideoChapter] = []
    var hasPrevious = false
    var hasNext = false
}

@MainActor
final class VideoControlsView: UIView, UIGestureRecognizerDelegate {
    var onPrevious: (() -> Void)?
    var onNext: (() -> Void)?
    var onAudio: ((VideoTrackOption) -> Void)?
    var onSubtitle: ((VideoTrackOption?) -> Void)?
    var onQuality: ((UInt32) -> Void)?
    var onSkip: (() -> Void)?
    var onChapter: ((VideoChapter) -> Void)?
    /// Position lue au moment où le menu s'ouvre.
    var position: () -> UInt64 = { 0 }
    var onNextNow: (() -> Void)?
    var onCancelNext: (() -> Void)?
    /// Toute touche de l'écran (une action remet à zéro l'enchaînement des épisodes).
    var onTouch: (() -> Void)?
    var isPlaying: () -> Bool = { false }

    private let bar = UIStackView()
    private let previousButton = VideoControlsView.round("backward.end.fill", "Épisode précédent")
    private let nextButton = VideoControlsView.round("forward.end.fill", "Épisode suivant")
    private let options = VideoControlsView.round("captions.bubble", "Audio, sous-titres, chapitres et qualité")
    private let skip = VideoControlsView.pill()
    private let card = UIStackView()
    private let cardTitle = UILabel()
    private let note = NoteLabel()
    private var noteTask: Task<Void, Never>?
    private let cardNow = VideoControlsView.pill()
    private let cardCancel = VideoControlsView.pill()
    private var hideTask: Task<Void, Never>?
    private var shown = false

    override init(frame: CGRect) {
        super.init(frame: frame)
        bar.axis = .horizontal
        bar.spacing = 12
        [previousButton, nextButton, options].forEach(bar.addArrangedSubview)
        bar.alpha = 0

        previousButton.addAction(UIAction { [weak self] _ in self?.onPrevious?() }, for: .touchUpInside)
        nextButton.addAction(UIAction { [weak self] _ in self?.onNext?() }, for: .touchUpInside)
        options.showsMenuAsPrimaryAction = true
        skip.addAction(UIAction { [weak self] _ in self?.onSkip?() }, for: .touchUpInside)
        skip.isHidden = true

        cardTitle.font = UIFontMetrics(forTextStyle: .subheadline).scaledFont(for: .systemFont(ofSize: 15, weight: .semibold))
        cardTitle.adjustsFontForContentSizeCategory = true
        cardTitle.textColor = .white
        cardTitle.numberOfLines = 2
        cardNow.configuration?.title = "Lire"
        cardNow.addAction(UIAction { [weak self] _ in self?.onNextNow?() }, for: .touchUpInside)
        cardCancel.configuration?.title = "Annuler"
        cardCancel.configuration?.baseBackgroundColor = .white.withAlphaComponent(0.18)
        cardCancel.configuration?.baseForegroundColor = .white
        cardCancel.addAction(UIAction { [weak self] _ in self?.onCancelNext?() }, for: .touchUpInside)
        let buttons = UIStackView(arrangedSubviews: [cardNow, cardCancel])
        buttons.spacing = 8
        card.axis = .vertical
        card.alignment = .leading
        card.spacing = 12
        card.isLayoutMarginsRelativeArrangement = true
        card.layoutMargins = UIEdgeInsets(top: 16, left: 16, bottom: 16, right: 16)
        card.backgroundColor = UIColor(white: 0.08, alpha: 0.92)
        card.layer.cornerRadius = AuraRadius.card
        card.addArrangedSubview(cardTitle)
        card.addArrangedSubview(buttons)
        card.isHidden = true

        note.font = UIFontMetrics(forTextStyle: .footnote).scaledFont(for: .systemFont(ofSize: 13, weight: .semibold))
        note.adjustsFontForContentSizeCategory = true
        note.textColor = .white
        note.numberOfLines = 0
        note.backgroundColor = UIColor(white: 0.08, alpha: 0.92)
        note.layer.cornerRadius = AuraRadius.card
        note.clipsToBounds = true
        note.isHidden = true

        for v in [bar, skip, card, note] {
            v.translatesAutoresizingMaskIntoConstraints = false
            addSubview(v)
        }
        let g = safeAreaLayoutGuide
        NSLayoutConstraint.activate([
            // Sous la rangée du système (fermer, AirPlay, volume).
            bar.topAnchor.constraint(equalTo: g.topAnchor, constant: 72),
            bar.trailingAnchor.constraint(equalTo: g.trailingAnchor, constant: -16),
            // Au-dessus de la barre de lecture.
            skip.bottomAnchor.constraint(equalTo: g.bottomAnchor, constant: -128),
            skip.trailingAnchor.constraint(equalTo: g.trailingAnchor, constant: -16),
            card.bottomAnchor.constraint(equalTo: g.bottomAnchor, constant: -128),
            card.trailingAnchor.constraint(equalTo: g.trailingAnchor, constant: -16),
            card.widthAnchor.constraint(lessThanOrEqualToConstant: 320),
            note.topAnchor.constraint(equalTo: g.topAnchor, constant: 128),
            note.centerXAnchor.constraint(equalTo: g.centerXAnchor),
            note.widthAnchor.constraint(lessThanOrEqualToConstant: 360),
            note.leadingAnchor.constraint(greaterThanOrEqualTo: g.leadingAnchor, constant: 16),
        ])
    }

    @available(*, unavailable) required init?(coder: NSCoder) { fatalError() }

    /// Posé dans le lecteur : un toucher montre ou cache la barre, comme celle du système.
    func install(in view: UIView) {
        frame = view.bounds
        autoresizingMask = [.flexibleWidth, .flexibleHeight]
        view.addSubview(self)
        let tap = UITapGestureRecognizer(target: self, action: #selector(tapped))
        tap.cancelsTouchesInView = false
        tap.delegate = self
        view.addGestureRecognizer(tap)
    }

    override func hitTest(_ point: CGPoint, with event: UIEvent?) -> UIView? {
        let hit = super.hitTest(point, with: event)
        return hit === self ? nil : hit
    }

    nonisolated func gestureRecognizer(_ g: UIGestureRecognizer, shouldRecognizeSimultaneouslyWith other: UIGestureRecognizer) -> Bool { true }

    @objc private func tapped(_ g: UITapGestureRecognizer) {
        onTouch?()
        let p = g.location(in: self)
        // Un toucher sur un bouton n'est pas un toucher de l'image.
        if hitTest(p, with: nil) != nil {
            // Barre déjà là : elle reste. Cachée : elle le reste, comme les commandes du système.
            if shown { show(true) }
        } else {
            show(!shown)
        }
    }

    private func show(_ on: Bool) {
        shown = on
        hideTask?.cancel()
        UIView.animate(withDuration: 0.2) { self.bar.alpha = on ? 1 : 0 }
        guard on else { return }
        hideTask = Task { [weak self] in
            try? await Task.sleep(for: .seconds(4))
            // En pause, le système garde ses commandes : la barre aussi.
            guard !Task.isCancelled, let self, self.isPlaying() else { return }
            self.show(false)
        }
    }

    func update(_ s: VideoControlsState) {
        previousButton.isHidden = !s.hasPrevious && !s.hasNext
        nextButton.isHidden = previousButton.isHidden
        previousButton.isEnabled = s.hasPrevious
        nextButton.isEnabled = s.hasNext
        var menus: [UIMenu] = []
        if s.audio.count > 1 {
            menus.append(UIMenu(title: "Audio", image: UIImage(systemName: "waveform"), children: s.audio.map { a in
                UIAction(title: a.label, state: a.id == s.audioID ? .on : .off) { [weak self] _ in self?.onAudio?(a) }
            }))
        }
        if !s.subtitles.isEmpty {
            let none = UIAction(title: "Aucun", state: s.subtitleID == 0 ? .on : .off) { [weak self] _ in self?.onSubtitle?(nil) }
            menus.append(UIMenu(title: "Sous-titres", image: UIImage(systemName: "captions.bubble"), children: [none] + s.subtitles.map { t in
                UIAction(title: t.forced && !t.label.localizedCaseInsensitiveContains("forc") ? "\(t.label) (forcés)" : t.label, state: t.id == s.subtitleID ? .on : .off) { [weak self] _ in self?.onSubtitle?(t) }
            }))
        }
        if !s.chapters.isEmpty {
            let list = s.chapters
            menus.append(UIMenu(title: "Chapitres", image: UIImage(systemName: "list.bullet"), children: [UIDeferredMenuElement.uncached { [weak self] done in
                let at = self?.position() ?? 0
                let now = list.lastIndex { $0.startMs <= at }
                done(list.enumerated().map { i, c in
                    UIAction(title: c.title, subtitle: formatDuration(ms: c.startMs), state: i == now ? .on : .off) { [weak self] _ in self?.onChapter?(c) }
                })
            }]))
        }
        if s.canCap {
            menus.append(UIMenu(title: "Qualité", image: UIImage(systemName: "dial.medium"), children: VideoQuality.choices.map { q in
                UIAction(title: VideoQuality.label(q), state: q == s.kbps ? .on : .off) { [weak self] _ in self?.onQuality?(q) }
            }))
        }
        options.menu = UIMenu(children: menus)
        options.isHidden = menus.isEmpty
    }

    /// « Passer l'intro » ou « Passer le générique » ; nil le retire.
    func offerSkip(_ kind: MarkerKind?) {
        skip.configuration?.title = kind == .credits ? "Passer le générique" : "Passer l'intro"
        skip.isHidden = kind == nil || !card.isHidden
    }

    /// Information affichée quelques secondes sur l'image.
    func notice(_ text: String) {
        note.text = text
        note.isHidden = false
        UIAccessibility.post(notification: .announcement, argument: text)
        noteTask?.cancel()
        noteTask = Task { [weak self] in
            try? await Task.sleep(for: .seconds(8))
            if !Task.isCancelled { self?.note.isHidden = true }
        }
    }

    /// Compte à rebours avant l'épisode suivant ; nil le retire.
    func countdown(_ seconds: Int?, title: String) {
        let appearing = card.isHidden && seconds != nil
        card.isHidden = seconds == nil
        if let seconds {
            skip.isHidden = true
            cardTitle.text = "Épisode suivant dans \(seconds) s\n\(title)"
        }
        if appearing { UIAccessibility.post(notification: .screenChanged, argument: cardTitle) }
    }

    private static func round(_ symbol: String, _ label: String) -> UIButton {
        var c = UIButton.Configuration.filled()
        c.image = UIImage(systemName: symbol)
        c.preferredSymbolConfigurationForImage = UIImage.SymbolConfiguration(pointSize: 16, weight: .semibold)
        c.baseBackgroundColor = UIColor(white: 0.12, alpha: 0.75)
        c.baseForegroundColor = .white
        c.cornerStyle = .capsule
        let b = UIButton(configuration: c)
        b.accessibilityLabel = label
        b.widthAnchor.constraint(equalToConstant: 44).isActive = true
        b.heightAnchor.constraint(equalToConstant: 44).isActive = true
        return b
    }

    private static func pill() -> UIButton {
        var c = UIButton.Configuration.filled()
        c.baseBackgroundColor = .white
        c.baseForegroundColor = .black
        c.cornerStyle = .capsule
        c.contentInsets = NSDirectionalEdgeInsets(top: 12, leading: 16, bottom: 12, trailing: 16)
        c.titleTextAttributesTransformer = UIConfigurationTextAttributesTransformer {
            var a = $0
            a.font = UIFontMetrics(forTextStyle: .subheadline).scaledFont(for: .systemFont(ofSize: 15, weight: .bold))
            return a
        }
        return UIButton(configuration: c)
    }
}

/// Plafonds de débit des vidéos (kbit/s), 0 pour l'original ; réglés à part en Wi-Fi et en mobile.
enum VideoQuality {
    static let choices: [UInt32] = [0, 20000, 12000, 8000, 4000, 2000, 700]
    static let wifiKey = "larsen.video.wifi", cellularKey = "larsen.video.cellular"

    static func label(_ kbps: UInt32) -> String {
        switch kbps {
        case 0: "Originale"
        case 20000: "1080p, 20 Mbit/s"
        case 12000: "1080p, 12 Mbit/s"
        case 8000: "1080p, 8 Mbit/s"
        case 4000: "720p, 4 Mbit/s"
        case 2000: "720p, 2 Mbit/s"
        default: "360p, 0,7 Mbit/s"
        }
    }

    /// Réglage du réseau en cours.
    @MainActor static var current: UInt32 {
        UInt32(clamping: UserDefaults.standard.integer(forKey: NetworkKind.shared.cellular ? cellularKey : wifiKey))
    }
}

/// Texte avec une marge ; laisse passer les touches.
private final class NoteLabel: UILabel {
    private let inset = UIEdgeInsets(top: 10, left: 14, bottom: 10, right: 14)

    override func drawText(in rect: CGRect) { super.drawText(in: rect.inset(by: inset)) }

    override func textRect(forBounds bounds: CGRect, limitedToNumberOfLines n: Int) -> CGRect {
        let r = super.textRect(forBounds: bounds.inset(by: inset), limitedToNumberOfLines: n)
        return CGRect(x: r.minX - inset.left, y: r.minY - inset.top, width: r.width + inset.left + inset.right, height: r.height + inset.top + inset.bottom)
    }
}
