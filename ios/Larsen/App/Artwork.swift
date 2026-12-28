// Pochettes : chargées par le cœur Rust (qui seul connaît les jetons des serveurs), gardées en
// mémoire (NSCache) et sur disque (Caches/Artwork), et palette « Aura » pour éclairer les fonds.

import SwiftUI
import UIKit

@MainActor
final class ArtworkLoader {
    static let shared = ArtworkLoader()

    var core: LarsenCore?
    private let memory = NSCache<NSString, UIImage>()
    private var tasks: [String: Task<UIImage?, Never>] = [:]
    /// Nombre d'écrans qui attendent chaque téléchargement : à zéro, on l'annule (défilement rapide).
    private var waiters: [String: Int] = [:]
    private var palettes: [String: AuraPalette] = [:]
    private let dir: URL

    private init() {
        // Plafond en octets décodés (≈ 80 Mo), pas seulement en nombre d'images.
        memory.totalCostLimit = 80 * 1024 * 1024
        let caches = FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask)[0]
        dir = caches.appendingPathComponent("Artwork", isDirectory: true)
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    }

    /// Trois tailles seulement (vignette, carte, plein écran) : une même pochette n'est pas
    /// téléchargée en quatre tailles voisines.
    static func bucket(_ size: Int) -> Int {
        size <= 200 ? 200 : size <= 600 ? 600 : 1000
    }

    private static func cacheKey(_ key: String, _ size: Int) -> String { "\(bucket(size))|\(key)" }

    /// Nom de fichier stable (FNV-1a 64 bits) : la clé contient des « / » et des « | ».
    private static func fileName(_ s: String) -> String {
        var h: UInt64 = 0xcbf2_9ce4_8422_2325
        for b in s.utf8 {
            h ^= UInt64(b)
            h = h &* 0x0000_0100_0000_01b3
        }
        return String(h, radix: 16)
    }

    private static func cost(_ img: UIImage) -> Int {
        guard let cg = img.cgImage else { return 1 }
        return cg.bytesPerRow * cg.height
    }

    /// Oublie toutes les pochettes, en mémoire et sur disque (déconnexion).
    func purge() {
        for t in tasks.values { t.cancel() }
        tasks = [:]
        waiters = [:]
        palettes = [:]
        memory.removeAllObjects()
        try? FileManager.default.removeItem(at: dir)
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    }

    func cached(_ key: String, size: Int) -> UIImage? {
        memory.object(forKey: Self.cacheKey(key, size) as NSString)
    }

    func image(_ key: String, size: Int) async -> UIImage? {
        let k = Self.cacheKey(key, size)
        if let img = memory.object(forKey: k as NSString) { return img }
        if Task.isCancelled { return nil }
        let task: Task<UIImage?, Never>
        if let running = tasks[k] {
            task = running
        } else {
            let file = dir.appendingPathComponent(Self.fileName(k))
            let core = self.core
            let px = UInt32(Self.bucket(size))
            task = Task.detached(priority: .utility) { () -> UIImage? in
                if let data = try? Data(contentsOf: file), let img = UIImage(data: data) {
                    return img.preparingForDisplay() ?? img
                }
                guard !Task.isCancelled, let core, let data = try? await core.artwork(key: key, size: px),
                      !Task.isCancelled, let img = UIImage(data: data) else { return nil }
                try? data.write(to: file, options: .atomic)
                return img.preparingForDisplay() ?? img
            }
            tasks[k] = task
        }
        waiters[k, default: 0] += 1
        let img = await withTaskCancellationHandler {
            await task.value
        } onCancel: {
            Task { @MainActor in ArtworkLoader.shared.release(k) }
        }
        // Un écran annulé a déjà été décompté par onCancel : on ne le décompte pas deux fois.
        if !Task.isCancelled { release(k) }
        if tasks[k] == task { tasks[k] = nil }
        if let img { memory.setObject(img, forKey: k as NSString, cost: Self.cost(img)) }
        return img
    }

    /// Un écran n'attend plus : sans autre attente, le téléchargement est abandonné.
    private func release(_ k: String) {
        let n = (waiters[k] ?? 1) - 1
        if n > 0 {
            waiters[k] = n
        } else {
            waiters[k] = nil
            if let t = tasks[k] {
                t.cancel()
                tasks[k] = nil
            }
        }
    }

    /// Palette « Aura » d'une pochette (deux couleurs dominantes → accent et halos), en cache.
    /// Calculée sur n'importe quelle taille déjà en mémoire, sinon sur la taille « carte ».
    func palette(_ key: String?) async -> AuraPalette? {
        guard let key else { return nil }
        if let p = palettes[key] { return p }
        let img: UIImage?
        if let c = cached(key, size: 600) ?? cached(key, size: 1000) ?? cached(key, size: 200) {
            img = c
        } else {
            img = await image(key, size: 600)
        }
        guard let img else { return nil }
        let dom = await Task.detached(priority: .utility) { img.dominantColors() }.value
        guard let dom else { return nil }
        let p = AuraPalette(dominant: dom.0, dom.1)
        palettes[key] = p
        return p
    }
}

/// Pochette carrée (placeholder SF Symbol tant qu'elle n'est pas chargée).
struct ArtworkView: View {
    let key: String?
    var size: Int = 400
    var cornerRadius: CGFloat = AuraRadius.mini
    var placeholder: String = "music.note"
    /// Largeur / hauteur du cadre (affiche de film : 2/3, image de fond : 16/9).
    var aspect: CGFloat = 1
    @State private var image: UIImage?

    var body: some View {
        Rectangle()
            .fill(Color.auraField)
            .aspectRatio(aspect, contentMode: .fit)
            .overlay {
                if let image {
                    Image(uiImage: image)
                        .resizable()
                        .scaledToFill()
                        .transition(.opacity)
                } else {
                    Image(systemName: placeholder)
                        .font(.title2)
                        .foregroundStyle(Color.auraMuted)
                }
            }
            .clipShape(RoundedRectangle(cornerRadius: cornerRadius, style: .continuous))
            .accessibilityHidden(true)
            .task(id: key) {
                guard let key else {
                    image = nil
                    return
                }
                if let img = ArtworkLoader.shared.cached(key, size: size) {
                    image = img
                    return
                }
                image = nil
                let img = await ArtworkLoader.shared.image(key, size: size)
                withAnimation(.easeOut(duration: 0.2)) { image = img }
            }
    }
}
