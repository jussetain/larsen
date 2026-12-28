// Réseau en cours : Wi-Fi (ou filaire) d'un côté, données mobiles de l'autre. Les réglages de
// qualité ont une valeur pour chacun.

import Network
import Observation

@MainActor
@Observable
final class NetworkKind {
    static let shared = NetworkKind()
    private(set) var cellular = false
    private(set) var online = true
    @ObservationIgnored private let monitor = NWPathMonitor()

    private init() {
        monitor.pathUpdateHandler = { [weak self] path in
            let (cell, up) = (path.usesInterfaceType(.cellular), path.status == .satisfied)
            Task { @MainActor in
                self?.cellular = cell
                self?.online = up
            }
        }
        monitor.start(queue: .global(qos: .utility))
    }
}
