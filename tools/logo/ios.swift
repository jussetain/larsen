// Images du logo pour l'app iOS. Usage, depuis la racine du dépôt : swift -O tools/logo/ios.swift
//
// Exécute tools/logo/logo.js (source unique du dessin) dans WebKit, qui respecte les flous et les
// découpes des SVG, puis écrit dans ios/Larsen/Assets.xcassets :
//   AppIcon.appiconset               icône principale (Mire, Plein)
//   Logos/Logo-<couleur>-<trait>     icônes de rechange, 1024 px (allégées)
//   Logos/logo-<couleur>-<trait>-…   aperçus de l'icône dans les réglages, 384 px
//   Logos/symbole-<couleur>-<trait>-…  logo affiché dans l'app, sans fond, 384 px
// Rien de tout cela n'est versionné : ios/scripts/build-core.sh le régénère au besoin.

import AppKit
import WebKit

let root = URL(fileURLWithPath: FileManager.default.currentDirectoryPath)
let catalog = root.appendingPathComponent("ios/Larsen/Assets.xcassets")
let logos = catalog.appendingPathComponent("Logos")
let info = #""info" : { "author" : "xcode", "version" : 1 }"#

func write(_ data: Data, _ name: String, in folder: URL) throws {
    try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
    try data.write(to: folder.appendingPathComponent(name))
}

/// Même image sans couche alpha : l'App Store la refuse sur les icônes.
func opaque(_ png: Data, jpeg: Bool = false) -> Data {
    let image = NSBitmapImageRep(data: png)!.cgImage!
    let context = CGContext(data: nil, width: image.width, height: image.height, bitsPerComponent: 8, bytesPerRow: 0,
                            space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue)!
    context.draw(image, in: CGRect(x: 0, y: 0, width: image.width, height: image.height))
    return NSBitmapImageRep(cgImage: context.makeImage()!)
        .representation(using: jpeg ? .jpeg : .png, properties: jpeg ? [.compressionFactor: 0.92] : [:])!
}

/// Icône de rechange allégée : jamais affichée au-delà de 200 px environ, elle garde un détail réel de
/// 512 px et des niveaux arrondis par pas de 3. Invisible à cette taille, et près de trois fois plus léger.
func light(_ png: Data) -> Data {
    let side = 1024, row = side * 4
    var px = [UInt8](repeating: 255, count: side * row)
    return px.withUnsafeMutableBytes { px in
        let context = CGContext(data: px.baseAddress, width: side, height: side, bitsPerComponent: 8, bytesPerRow: row,
                                space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue)!
        context.draw(NSBitmapImageRep(data: png)!.cgImage!, in: CGRect(x: 0, y: 0, width: side, height: side))
        for y in stride(from: 0, to: side, by: 2) {
            for x in stride(from: 0, to: side, by: 2) {
                for channel in 0..<3 {
                    let i = y * row + x * 4 + channel, block = [i, i + 4, i + row, i + row + 4]
                    let mean = (block.reduce(0) { $0 + Int(px[$1]) } + 2) / 4
                    for j in block { px[j] = UInt8(min(255, (mean + 1) / 3 * 3)) }
                }
            }
        }
        return NSBitmapImageRep(cgImage: context.makeImage()!).representation(using: .png, properties: [:])!
    }
}

func iconContents(_ files: [String]) -> Data {
    let looks = ["", #""appearances" : [ { "appearance" : "luminosity", "value" : "dark" } ], "#,
                 #""appearances" : [ { "appearance" : "luminosity", "value" : "tinted" } ], "#]
    let images = zip(files, looks).map { file, look in
        #"    { \#(look)"filename" : "\#(file)", "idiom" : "universal", "platform" : "ios", "size" : "1024x1024" }"#
    }
    return Data("{\n  \"images\" : [\n\(images.joined(separator: ",\n"))\n  ],\n  \(info)\n}\n".utf8)
}

@MainActor
func generate() async throws {
    let script = try String(contentsOf: root.appendingPathComponent("tools/logo/logo.js"), encoding: .utf8)
        .split(separator: "\n", omittingEmptySubsequences: false).dropFirst().joined(separator: "\n")
    let web = WKWebView(frame: NSRect(x: 0, y: 0, width: 100, height: 100))
    // Module Node minimal : logo.js n'est pas modifié.
    _ = try await web.callAsyncJavaScript("""
        const module = {exports: {}}, require = () => null; require.main = undefined;
        \(script)
        window.logo = module.exports; return 1;
        """, contentWorld: .page)
    let list = try await web.callAsyncJavaScript(
        "return Object.keys(logo.PX).flatMap(p => Object.keys(logo.TR).map(t => p + '-' + t))", contentWorld: .page) as! [String]

    func png(_ name: String, _ mode: String, _ size: Int) async throws -> Data {
        let url = try await web.callAsyncJavaScript("""
            const [p, t] = name.split('-'), img = new Image();
            img.src = 'data:image/svg+xml;charset=utf-8,' + encodeURIComponent(logo.svg(p, t, mode));
            await img.decode();
            const c = document.createElement('canvas'); c.width = c.height = 1024;
            c.getContext('2d', {alpha: false}).drawImage(img, 0, 0, 1024, 1024);
            if (size == 1024) return c.toDataURL('image/png');
            const d = document.createElement('canvas'); d.width = d.height = size;
            const x = d.getContext('2d', {alpha: false}); x.imageSmoothingQuality = 'high';
            x.drawImage(c, 0, 0, size, size);
            return d.toDataURL('image/png');
            """, arguments: ["name": name, "mode": mode, "size": size], contentWorld: .page) as! String
        return opaque(Data(base64Encoded: String(url.split(separator: ",")[1]))!)
    }

    /// Ruban seul, fond transparent.
    func symbol(_ name: String, _ mode: String) async throws -> Data {
        let url = try await web.callAsyncJavaScript("""
            const [p, t] = name.split('-'), img = new Image();
            img.src = 'data:image/svg+xml;charset=utf-8,' + encodeURIComponent(logo.symbole(p, t, mode));
            await img.decode();
            const c = document.createElement('canvas'); c.width = c.height = 384;
            const x = c.getContext('2d'); x.imageSmoothingQuality = 'high';
            x.drawImage(img, 0, 0, 384, 384);
            return c.toDataURL('image/png');
            """, arguments: ["name": name, "mode": mode], contentWorld: .page) as! String
        return Data(base64Encoded: String(url.split(separator: ",")[1]))!
    }

    try? FileManager.default.removeItem(at: logos)
    for name in list {
        let set = logos.appendingPathComponent("Logo-\(name).appiconset")
        let main = catalog.appendingPathComponent("AppIcon.appiconset")
        var files: [String] = []
        for mode in ["clair", "sombre", "teinte"] {
            let icon = try await png(name, mode, 1024)
            files.append("\(mode).png")
            try write(light(icon), "\(mode).png", in: set)
            if name == "mire-plein" { try write(icon, "\(mode).png", in: main) }
            // Teinté : niveaux de gris, donc une seule image par trait.
            if mode == "teinte" && !name.hasPrefix("mire-") { continue }
            let label = mode == "teinte" ? name.replacingOccurrences(of: "mire-", with: "") : name
            let image = logos.appendingPathComponent("logo-\(label)-\(mode).imageset")
            try write(opaque(try await png(name, mode, 384), jpeg: true), "logo.jpg", in: image)
            try write(Data("""
                {
                  "images" : [ { "filename" : "logo.jpg", "idiom" : "universal" } ],
                  \(info)
                }

                """.utf8), "Contents.json", in: image)
            let bare = logos.appendingPathComponent("symbole-\(label)-\(mode).imageset")
            try write(try await symbol(name, mode), "symbole.png", in: bare)
            try write(Data("""
                {
                  "images" : [ { "filename" : "symbole.png", "idiom" : "universal" } ],
                  \(info),
                  "properties" : { "compression-type" : "lossy" }
                }

                """.utf8), "Contents.json", in: bare)
        }
        try write(iconContents(files), "Contents.json", in: set)
        if name == "mire-plein" { try write(iconContents(files), "Contents.json", in: main) }
        print(name)
    }
    // Écrit en dernier : sa présence dit à build-core.sh que tout est complet.
    try write(Data("{\n  \(info)\n}\n".utf8), "Contents.json", in: logos)
}

Task { @MainActor in
    do { try await generate(); exit(0) } catch { print("Échec : \(error)"); exit(1) }
}
NSApplication.shared.run()
