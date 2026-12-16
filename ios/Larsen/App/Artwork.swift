// Pochettes : chargées par le cœur Rust (qui seul connaît les jetons des serveurs), gardées en
// mémoire (NSCache) et sur disque (Caches/Artwork), et couleur dominante pour teinter les fonds.

import CoreImage
import SwiftUI
import UIKit

@MainActor
final class ArtworkLoader {
    static let shared = ArtworkLoader()

    var core: LarsenCore?
    private let memory = NSCache<NSString, UIImage>()
    private var tasks: [String: Task<UIImage?, Never>] = [:]
    private var colors: [String: UIColor] = [:]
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

    /// Couleur d'ambiance d'une pochette (moyenne, ravivée et assombrie pour un fond lisible).
    func tint(_ key: String?) async -> Color? {
        guard let key else { return nil }
        if let c = colors[key] { return Color(uiColor: c) }
        guard let img = await image(key, size: 300) else { return nil }
        let c = await Task.detached(priority: .utility) { img.ambientColor() }.value
        guard let c else { return nil }
        colors[key] = c
        return Color(uiColor: c)
    }
}

extension UIImage {
    /// Moyenne de l'image, en couleur d'ambiance : saturation relevée, luminosité bornée.
    func ambientColor() -> UIColor? {
        guard let input = CIImage(image: self) else { return nil }
        let extent = CIVector(cgRect: input.extent)
        guard let filter = CIFilter(name: "CIAreaAverage", parameters: [kCIInputImageKey: input, kCIInputExtentKey: extent]),
              let output = filter.outputImage else { return nil }
        var px = [UInt8](repeating: 0, count: 4)
        let ctx = CIContext(options: [.workingColorSpace: NSNull()])
        ctx.render(output, toBitmap: &px, rowBytes: 4, bounds: CGRect(x: 0, y: 0, width: 1, height: 1), format: .RGBA8, colorSpace: nil)
        let avg = UIColor(red: CGFloat(px[0]) / 255, green: CGFloat(px[1]) / 255, blue: CGFloat(px[2]) / 255, alpha: 1)
        var h: CGFloat = 0, s: CGFloat = 0, b: CGFloat = 0, a: CGFloat = 0
        guard avg.getHue(&h, saturation: &s, brightness: &b, alpha: &a) else { return avg }
        return UIColor(hue: h, saturation: min(0.85, s * 1.35), brightness: max(0.32, min(0.62, b)), alpha: 1)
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

/// Fond d'une page teinté par la pochette.
struct TintBackground: View {
    var color: Color?

    var body: some View {
        LinearGradient(
            colors: [(color ?? Color(white: 0.16)).opacity(0.75), Color.black],
            startPoint: .top,
            endPoint: UnitPoint(x: 0.5, y: 0.6)
        )
        .ignoresSafeArea()
        .animation(.easeInOut(duration: 0.6), value: color)
    }
}
