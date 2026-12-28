// Réseau en cours : Wi-Fi (ou filaire) d'un côté, données mobiles de l'autre. Les réglages de
// qualité ont une valeur pour chacun.

import Foundation
import Network
import Observation

@MainActor
@Observable
final class NetworkKind {
    static let shared = NetworkKind()
    private(set) var cellular = false
    private(set) var online = true
    /// État du réseau reçu au moins une fois (`online` est vrai par défaut avant).
    private(set) var known = false
    @ObservationIgnored private let monitor = NWPathMonitor()

    private init() {
        monitor.pathUpdateHandler = { [weak self] path in
            #if DEBUG
            // Essais : le simulateur ne sait pas couper son réseau (argument `-larsen.test.horsligne YES`).
            let cut = UserDefaults.standard.bool(forKey: "larsen.test.horsligne")
            #else
            let cut = false
            #endif
            let (cell, up) = (path.usesInterfaceType(.cellular), path.status == .satisfied && !cut)
            Task { @MainActor in
                self?.cellular = cell
                self?.online = up
                self?.known = true
            }
        }
        monitor.start(queue: .global(qos: .utility))
    }
}
