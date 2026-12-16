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
    private var palettes: [String: AuraPalette] = [:]
    private let dir: URL

    private init() {
        memory.countLimit = 400
        let caches = FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask)[0]
        dir = caches.appendingPathComponent("Artwork", isDirectory: true)
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    }

    private static func cacheKey(_ key: String, _ size: Int) -> String { "\(size)|\(key)" }

    /// Nom de fichier stable (FNV-1a 64 bits) : la clé contient des « / » et des « | ».
    private static func fileName(_ s: String) -> String {
        var h: UInt64 = 0xcbf2_9ce4_8422_2325
        for b in s.utf8 {
            h ^= UInt64(b)
            h = h &* 0x0000_0100_0000_01b3
        }
        return String(h, radix: 16)
    }

    func cached(_ key: String, size: Int) -> UIImage? {
        memory.object(forKey: Self.cacheKey(key, size) as NSString)
    }

    func image(_ key: String, size: Int) async -> UIImage? {
        let k = Self.cacheKey(key, size)
        if let img = memory.object(forKey: k as NSString) { return img }
        if let running = tasks[k] { return await running.value }
        let file = dir.appendingPathComponent(Self.fileName(k))
        let core = self.core
        let task = Task.detached(priority: .utility) { () -> UIImage? in
            if let data = try? Data(contentsOf: file), let img = UIImage(data: data) {
                return img.preparingForDisplay() ?? img
            }
            guard let core, let data = try? await core.artwork(key: key, size: UInt32(size)),
                  let img = UIImage(data: data) else { return nil }
            try? data.write(to: file, options: .atomic)
            return img.preparingForDisplay() ?? img
        }
        tasks[k] = task
        let img = await task.value
        tasks[k] = nil
        if let img { memory.setObject(img, forKey: k as NSString) }
        return img
    }

    /// Palette « Aura » d'une pochette (deux couleurs dominantes → accent et halos), en cache.
    func palette(_ key: String?) async -> AuraPalette? {
        guard let key else { return nil }
        if let p = palettes[key] { return p }
        guard let img = await image(key, size: 300) else { return nil }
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
    var cornerRadius: CGFloat = 8
    var placeholder: String = "music.note"
    @State private var image: UIImage?

    var body: some View {
        Rectangle()
            .fill(Color.white.opacity(0.08))
            .aspectRatio(1, contentMode: .fit)
            .overlay {
                if let image {
                    Image(uiImage: image)
                        .resizable()
                        .scaledToFill()
                        .transition(.opacity)
                } else {
                    Image(systemName: placeholder)
                        .font(.title2)
                        .foregroundStyle(.secondary)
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
