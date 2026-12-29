// Égaliseur : la réponse des filtres correspond au réglage. Écoute à plusieurs : horloge et textes reçus.

import AVFoundation
import XCTest
@testable import Larsen

final class EqualizerTests: XCTestCase {
    func testReponseDesFiltres() {
        for gain in [-12.0, -4, 6, 12] {
            let peak = Biquad.make(.peak, frequency: 1000, gain: gain, rate: 48_000)
            XCTAssertEqual(peak.response(at: 1000, rate: 48_000), gain, accuracy: 0.05)
            XCTAssertEqual(peak.response(at: 60, rate: 48_000), 0, accuracy: 0.2)
            // Plateaux : tout le gain d'un côté, rien de l'autre, la moitié à la fréquence du réglage.
            let low = Biquad.make(.low, frequency: 100, gain: gain, rate: 48_000)
            XCTAssertEqual(low.response(at: 5, rate: 48_000), gain, accuracy: 0.1)
            XCTAssertEqual(low.response(at: 100, rate: 48_000), gain / 2, accuracy: 0.1)
            XCTAssertEqual(low.response(at: 8000, rate: 48_000), 0, accuracy: 0.1)
            let high = Biquad.make(.high, frequency: 8000, gain: gain, rate: 48_000)
            XCTAssertEqual(high.response(at: 20, rate: 48_000), 0, accuracy: 0.1)
            XCTAssertEqual(high.response(at: 8000, rate: 48_000), gain / 2, accuracy: 0.1)
            XCTAssertEqual(high.response(at: 23_500, rate: 48_000), gain, accuracy: 0.2)
        }
        XCTAssertEqual(Biquad.make(.peak, frequency: 16_000, gain: 6, rate: 22_050), Biquad(), "au-delà du son : sans effet")
        XCTAssertTrue(EqualizerPreset.allCases.allSatisfy { $0.gains.count == EqualizerSettings.bands.count })
    }

    /// Le traitement branché sur un vrai fichier change bien le son, dans la bonne bande.
    func testSonTraite() async throws {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent("eq-\(UUID().uuidString).wav")
        defer { try? FileManager.default.removeItem(at: url) }
        try Self.sine(to: url, frequency: 1000)
        var gains = EqualizerPreset.flat.gains
        let settings = EqualizerSettings()
        let flat = try await Self.level(url, settings)
        gains[5] = -12
        settings.set(gains)
        let cut = try await Self.level(url, settings)
        XCTAssertEqual(cut - flat, -12, accuracy: 0.5)
        gains[5] = 0
        gains[0] = -12
        settings.set(gains)
        let bass = try await Self.level(url, settings)
        XCTAssertEqual(bass - flat, 0, accuracy: 0.3)
    }

    private static func sine(to url: URL, frequency: Double) throws {
        let format = AVAudioFormat(standardFormatWithSampleRate: 44_100, channels: 2)!
        let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: 88_200)!
        buffer.frameLength = 88_200
        for c in 0..<2 {
            for i in 0..<88_200 { buffer.floatChannelData![c][i] = Float(0.4 * sin(2 * .pi * frequency * Double(i) / 44_100)) }
        }
        try AVAudioFile(forWriting: url, settings: format.settings).write(from: buffer)
    }

    /// Niveau de la seconde moitié du fichier, en dB.
    private static func level(_ url: URL, _ settings: EqualizerSettings, boost: ItemBoost = ItemBoost()) async throws -> Double {
        let asset = AVURLAsset(url: url)
        let tracks = try await asset.loadTracks(withMediaType: .audio)
        let mix = await EqualizerMix.make(for: asset, settings: settings, boost: boost)
        let reader = try AVAssetReader(asset: asset)
        let output = AVAssetReaderAudioMixOutput(audioTracks: tracks, audioSettings: [
            AVFormatIDKey: kAudioFormatLinearPCM, AVLinearPCMIsFloatKey: true, AVLinearPCMBitDepthKey: 32, AVLinearPCMIsNonInterleaved: false,
        ])
        output.audioMix = try XCTUnwrap(mix)
        reader.add(output)
        reader.startReading()
        var samples: [Float] = []
        while let b = output.copyNextSampleBuffer(), let block = CMSampleBufferGetDataBuffer(b) {
            var part = [Float](repeating: 0, count: CMBlockBufferGetDataLength(block) / 4)
            CMBlockBufferCopyDataBytes(block, atOffset: 0, dataLength: part.count * 4, destination: &part)
            samples += part
        }
        let half = samples.suffix(samples.count / 2)
        return 10 * log10(half.reduce(0.0) { $0 + Double($1 * $1) } / Double(max(1, half.count)))
    }

    func testHorloge() {
        var c = JamClock()
        XCTAssertEqual(c.offset, 0)
        c.add(sent: 1000, host: 6500, now: 2000) // aller-retour lent
        c.add(sent: 3000, host: 8020, now: 3040) // le plus rapide l'emporte
        c.add(sent: 5000, host: 1, now: 4000) // horloge reculée : ignoré
        XCTAssertEqual(c.offset, 5000)
    }

    @MainActor
    func testTitreRecu() {
        XCTAssertNil(Jam.track(["artist": "Air"]))
        XCTAssertNil(Jam.track("texte"))
        let t = Jam.track(["title": String(repeating: "a", count: 900), "durationMs": -5, "rk": 12])
        XCTAssertEqual(t?.title.count, 200)
        XCTAssertEqual(t?.durationMs, 0)
        XCTAssertEqual(t?.rk, "")
    }

    func testRangeesMasquees() {
        let h = HomeRow.toggled("daily", HomeRow.toggled("random", ""))
        XCTAssertFalse(HomeRow.shown("daily", h))
        XCTAssertTrue(HomeRow.shown("random", HomeRow.toggled("random", h)))
    }

    /// Un titre calme est remonté par le même traitement, égaliseur coupé, et rejoint sa valeur en douceur.
    func testAmplification() {
        let boost = ItemBoost(), tap = EqualizerTap(settings: EqualizerSettings(), boost: boost)
        boost.current = 2
        tap.prepare(AudioStreamBasicDescription(
            mSampleRate: 48_000, mFormatID: kAudioFormatLinearPCM, mFormatFlags: kAudioFormatFlagIsFloat | kAudioFormatFlagIsNonInterleaved,
            mBytesPerPacket: 4, mFramesPerPacket: 1, mBytesPerFrame: 4, mChannelsPerFrame: 2, mBitsPerChannel: 32, mReserved: 0))
        let list = AudioBufferList.allocate(maximumBuffers: 2)
        var channels = [[Float](repeating: 0.25, count: 64), [Float](repeating: -0.25, count: 64)]
        func run() {
            for c in 0..<2 {
                channels[c] = [Float](repeating: c == 0 ? 0.25 : -0.25, count: 64)
                channels[c].withUnsafeMutableBufferPointer { p in
                    list[c] = AudioBuffer(mNumberChannels: 1, mDataByteSize: 256, mData: UnsafeMutableRawPointer(p.baseAddress!))
                }
            }
            tap.process(list.unsafeMutablePointer, frames: 64)
        }
        run()
        XCTAssertEqual(channels[0][10], 0.5, accuracy: 0.001)
        XCTAssertEqual(channels[1][63], -0.5, accuracy: 0.001)
        boost.current = 0.5 // baisser passe par le volume du lecteur : ici, rien
        run()
        XCTAssertGreaterThan(channels[0][0], 0.25)
        for _ in 0..<40 { run() }
        XCTAssertEqual(channels[0][0], 0.25, accuracy: 0.001)
        free(list.unsafeMutablePointer)
    }

    /// Hôte : chaque titre de la file garde son identifiant quand elle change.
    @MainActor func testIdentifiantsDeLaSession() {
        var n = 0
        func ids(_ old: [String], _ ids: [String], _ new: [String]) -> [String] {
            JamHost.match(old: old, ids: ids, new: new) { _ in n += 1; return "n\(n)" }
        }
        XCTAssertEqual(ids([], [], ["a", "b"]), ["n1", "n2"])
        XCTAssertEqual(ids(["a", "b", "c"], ["1", "2", "3"], ["c", "a"]), ["3", "1"], "réordonné, retiré")
        XCTAssertEqual(ids(["a", "a"], ["1", "2"], ["a", "x", "a"]), ["1", "n3", "2"], "doublons")
        XCTAssertEqual(ids(["a", "b"], ["1", "2"], ["a", "b2"]), ["1", "2"], "autre copie au même endroit")
        XCTAssertEqual(ids(["a", "b"], ["1", "2"], ["b", "x"]), ["2", "n4"], "place dont l'identifiant sert déjà ailleurs")
        XCTAssertEqual(Jam.clean("  Zoé\n "), "Zoé")
        XCTAssertEqual(Jam.clean(nil), "Invité")
    }

    /// Gros travaux retenus : téléphone chaud, ou économie d'énergie sans être branché.
    func testEnergyStrain() {
        XCTAssertNil(Energy.strain(heat: .fair, saving: false, battery: .unplugged))
        XCTAssertEqual(Energy.strain(heat: .serious, saving: false, battery: .charging), .hot)
        XCTAssertEqual(Energy.strain(heat: .nominal, saving: true, battery: .unplugged), .saving)
        XCTAssertNil(Energy.strain(heat: .nominal, saving: true, battery: .charging))
    }

    /// Dérive des halos : aller-retour sans à-coup, à l'arrêt aux deux bouts.
    func testHaloDrift() {
        XCTAssertEqual(HaloLook.drift(0, 28), 0, accuracy: 0.001)
        XCTAssertEqual(HaloLook.drift(28, 28), 1, accuracy: 0.001)
        XCTAssertEqual(HaloLook.drift(56, 28), 0, accuracy: 0.001)
    }
}
