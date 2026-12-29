// Téléphone chaud, ou en économie d'énergie sans être branché : les gros travaux qui peuvent attendre
// (téléchargements hors ligne, relecture automatique de la bibliothèque) attendent. Ce qui est
// demandé à l'instant (lecture, synchronisation lancée à la main) n'est jamais retenu.

import Observation
import UIKit

@MainActor
@Observable
final class Energy {
    static let shared = Energy()
    enum Strain { case hot, saving }
    private(set) var strain: Strain?

    private init() {
        UIDevice.current.isBatteryMonitoringEnabled = true
        for n in [ProcessInfo.thermalStateDidChangeNotification, .NSProcessInfoPowerStateDidChange, UIDevice.batteryStateDidChangeNotification] {
            NotificationCenter.default.addObserver(forName: n, object: nil, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated { self?.update() }
            }
        }
        update()
    }

    private func update() {
        let p = ProcessInfo.processInfo
        let s = Self.strain(heat: p.thermalState, saving: p.isLowPowerModeEnabled, battery: UIDevice.current.batteryState)
        if s != strain { strain = s }
    }

    nonisolated static func strain(heat: ProcessInfo.ThermalState, saving: Bool, battery: UIDevice.BatteryState) -> Strain? {
        if heat == .serious || heat == .critical { return .hot }
        return saving && battery != .charging && battery != .full ? .saving : nil
    }
}
