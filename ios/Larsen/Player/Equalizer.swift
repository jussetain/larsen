// Égaliseur 10 bandes, mêmes fréquences, mêmes préréglages et même pré-ampli que l'ordinateur.
// Il s'applique au son décodé, par un MTAudioProcessingTap posé sur chaque élément du lecteur. iOS
// ne le permet pas sur un flux HLS (la conversion en direct de Plex) : `Player.equalizerState` le dit.

import Accelerate
import AVFoundation
import MediaToolbox
import os

/// Un filtre du second ordre (formules RBJ), forme directe II transposée.
struct Biquad: Equatable {
    var b0: Float = 1, b1: Float = 0, b2: Float = 0, a1: Float = 0, a2: Float = 0

    enum Shape { case low, peak, high }

    static func make(_ shape: Shape, frequency: Double, gain: Double, rate: Double, q: Double = 1.4) -> Biquad {
        guard abs(gain) > 0.01, frequency < rate * 0.49 else { return Biquad() }
        let a = pow(10, gain / 40), w = 2 * Double.pi * frequency / rate
        let c = cos(w), s = sin(w)
        var (b0, b1, b2, a0, a1, a2): (Double, Double, Double, Double, Double, Double)
        switch shape {
        case .peak:
            let al = s / (2 * q)
            (b0, b1, b2) = (1 + al * a, -2 * c, 1 - al * a)
            (a0, a1, a2) = (1 + al / a, -2 * c, 1 - al / a)
        case .low, .high:
            // Pente 1, comme les filtres en plateau de Web Audio sur l'ordinateur.
            let k = 2 * a.squareRoot() * s / 2 * 2.0.squareRoot()
            let m = shape == .low ? 1.0 : -1.0
            b0 = a * ((a + 1) - m * (a - 1) * c + k)
            b1 = m * 2 * a * ((a - 1) - m * (a + 1) * c)
            b2 = a * ((a + 1) - m * (a - 1) * c - k)
            a0 = (a + 1) + m * (a - 1) * c + k
            a1 = -m * 2 * ((a - 1) + m * (a + 1) * c)
            a2 = (a + 1) + m * (a - 1) * c - k
        }
        return Biquad(b0: Float(b0 / a0), b1: Float(b1 / a0), b2: Float(b2 / a0), a1: Float(a1 / a0), a2: Float(a2 / a0))
    }

    /// Gain en dB à une fréquence (tests).
    func response(at f: Double, rate: Double) -> Double {
        let w = 2 * Double.pi * f / rate
        func mag(_ x: Double, _ y: Double, _ z: Double) -> Double {
            let re = x + y * cos(w) + z * cos(2 * w), im = -(y * sin(w) + z * sin(2 * w))
            return (re * re + im * im).squareRoot()
        }
        return 20 * log10(mag(Double(b0), Double(b1), Double(b2)) / mag(1, Double(a1), Double(a2)))
    }
}

enum EqualizerPreset: String, CaseIterable, Identifiable {
    case flat, bass, treble, vocal, rock, electro, acoustic, classical, night
    var id: String { rawValue }

    var label: String {
        switch self {
        case .flat: "Neutre"
        case .bass: "Basses"
        case .treble: "Aigus"
        case .vocal: "Voix"
        case .rock: "Rock"
        case .electro: "Électro"
        case .acoustic: "Acoustique"
        case .classical: "Classique"
        case .night: "Faible volume"
        }
    }

    var gains: [Float] {
        switch self {
        case .flat: [0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
        case .bass: [6, 5, 4, 2, 0.5, 0, 0, 0, 0, 0]
        case .treble: [0, 0, 0, 0, 0, 0.5, 2, 3.5, 5, 6]
        case .vocal: [-2, -2, -1, 0.5, 2.5, 3, 2.5, 1, 0, -1]
        case .rock: [4.5, 3.5, 2, 0, -1, -1, 0.5, 2, 3, 4]
        case .electro: [5, 4.5, 1.5, 0, -1.5, 0.5, 0, 1, 3.5, 4.5]
        case .acoustic: [3, 2.5, 1.5, 1, 1.5, 1.5, 2.5, 3, 2.5, 1.5]
        case .classical: [3, 2.5, 1.5, 0.5, 0, 0, -0.5, -0.5, 1.5, 2.5]
        case .night: [5, 4, 2, 0, -1, 0, 0, 1.5, 3, 4]
        }
    }
}

/// Réglage partagé entre l'écran et le fil audio.
final class EqualizerSettings: Sendable {
    static let bands: [Double] = [31, 62, 125, 250, 500, 1000, 2000, 4000, 8000, 16000]
    static let range: ClosedRange<Float> = -12...12

    /// Gains visés par bande ; à zéro quand l'égaliseur est coupé.
    private let target = OSAllocatedUnfairLock(initialState: [Float](repeating: 0, count: 10))

    func set(_ gains: [Float]) { target.withLock { $0 = gains } }

    /// Lu par le fil audio : jamais d'attente (rien si l'écran écrit à cet instant).
    func read() -> [Float]? { target.withLockIfAvailable { $0 } }
}

/// Amplification d'un titre trop calme, au-dessus de 1 (baisser passe par le volume du lecteur).
/// Partagée entre l'écran et le fil audio.
final class ItemBoost: Sendable {
    private let value = OSAllocatedUnfairLock<Float>(initialState: 1)
    var current: Float {
        get { value.withLock { $0 } }
        set { value.withLock { $0 = max(1, newValue) } }
    }
    /// Lu par le fil audio, sans attente.
    func read() -> Float? { value.withLockIfAvailable { $0 } }
}

/// État d'un traitement (un par élément du lecteur), touché par le seul fil audio.
final class EqualizerTap {
    let settings: EqualizerSettings
    let boost: ItemBoost
    private var gain: Float = 1
    var rate = 44_100.0
    var usable = false
    private var gains = [Float](repeating: 0, count: 10)
    private var filters = [Biquad](repeating: Biquad(), count: 10)
    /// Mémoire des filtres : canal × bande × 2.
    private var z = [Float](repeating: 0, count: 8 * 10 * 2)
    private var pre: Float = 1

    init(settings: EqualizerSettings, boost: ItemBoost) { (self.settings, self.boost) = (settings, boost) }

    func prepare(_ f: AudioStreamBasicDescription) {
        rate = f.mSampleRate
        usable = f.mFormatID == kAudioFormatLinearPCM && f.mFormatFlags & kAudioFormatFlagIsFloat != 0 && f.mBitsPerChannel == 32
        z = z.map { _ in 0 }
        gains = settings.read() ?? gains
        gain = boost.read() ?? gain
        rebuild()
    }

    private func rebuild() {
        for i in 0..<10 {
            let shape: Biquad.Shape = i == 0 ? .low : i == 9 ? .high : .peak
            filters[i] = Biquad.make(shape, frequency: EqualizerSettings.bands[i], gain: Double(gains[i]), rate: rate)
        }
        // Pré-ampli négatif = plus forte bande amplifiée : évite la saturation.
        pre = pow(10, -max(0, gains.max() ?? 0) / 20)
    }

    func process(_ list: UnsafeMutablePointer<AudioBufferList>, frames: Int) {
        guard usable else { return }
        // Le réglage est rejoint en quelques blocs, sans claquement.
        if let want = settings.read(), want != gains {
            for i in 0..<10 {
                let d = want[i] - gains[i]
                gains[i] = abs(d) < 0.05 ? want[i] : gains[i] + d * 0.3
            }
            rebuild()
        }
        if let want = boost.read(), want != gain {
            let d = want - gain
            gain = abs(d) < 0.01 ? want : gain + d * 0.3
        }
        let filtered = gains.contains(where: { $0 != 0 })
        guard filtered || gain != 1 else { return }
        var channel = 0
        for b in UnsafeMutableAudioBufferListPointer(list) {
            guard let data = b.mData?.assumingMemoryBound(to: Float.self) else { continue }
            let stride = Int(b.mNumberChannels)
            let n = min(frames, Int(b.mDataByteSize) / (4 * max(1, stride)))
            for c in 0..<stride where channel < 8 {
                if filtered {
                    run(data + c, stride: stride, count: n, channel: channel)
                } else {
                    vDSP_vsmul(data + c, stride, &gain, data + c, stride, vDSP_Length(n))
                }
                channel += 1
            }
        }
    }

    private func run(_ p: UnsafeMutablePointer<Float>, stride: Int, count: Int, channel: Int) {
        z.withUnsafeMutableBufferPointer { z in
            var k = pre * gain
            vDSP_vsmul(p, stride, &k, p, stride, vDSP_Length(count))
            for i in 0..<10 {
                let f = filters[i]
                if f == Biquad() { continue }
                let at = (channel * 10 + i) * 2
                var z1 = z[at], z2 = z[at + 1]
                for n in 0..<count {
                    let x = p[n * stride], y = f.b0 * x + z1
                    z1 = f.b1 * x - f.a1 * y + z2
                    z2 = f.b2 * x - f.a2 * y
                    p[n * stride] = y
                }
                z[at] = z1
                z[at + 1] = z2
            }
        }
    }
}

enum EqualizerMix {
    /// Traitement à poser sur un élément (`audioMix`) ; nil si le média ne montre pas sa piste audio
    /// (HLS).
    static func make(for asset: AVAsset, settings: EqualizerSettings, boost: ItemBoost) async -> sending AVAudioMix? {
        guard let track = try? await asset.loadTracks(withMediaType: .audio).first else { return nil }
        var callbacks = MTAudioProcessingTapCallbacks(
            version: kMTAudioProcessingTapCallbacksVersion_0,
            clientInfo: Unmanaged.passRetained(EqualizerTap(settings: settings, boost: boost)).toOpaque(),
            init: { _, info, storage in storage.pointee = info },
            finalize: { tap in Unmanaged<EqualizerTap>.fromOpaque(MTAudioProcessingTapGetStorage(tap)).release() },
            prepare: { tap, _, format in
                Unmanaged<EqualizerTap>.fromOpaque(MTAudioProcessingTapGetStorage(tap)).takeUnretainedValue().prepare(format.pointee)
            },
            unprepare: nil,
            process: { tap, frames, _, list, count, flags in
                guard MTAudioProcessingTapGetSourceAudio(tap, frames, list, flags, nil, count) == noErr else { return }
                Unmanaged<EqualizerTap>.fromOpaque(MTAudioProcessingTapGetStorage(tap)).takeUnretainedValue().process(list, frames: count.pointee)
            }
        )
        var tap: MTAudioProcessingTap?
        guard MTAudioProcessingTapCreate(kCFAllocatorDefault, &callbacks, kMTAudioProcessingTapCreationFlag_PostEffects, &tap) == noErr, let tap else { return nil }
        let input = AVMutableAudioMixInputParameters(track: track)
        input.audioTapProcessor = tap
        let mix = AVMutableAudioMix()
        mix.inputParameters = [input]
        return mix
    }
}
