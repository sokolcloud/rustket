import Foundation
import Network
import RustketKit

/// Tells the app model when the default network changes, from its start until it is let go.
final class NetworkWatch: Sendable {
    private let monitor = NWPathMonitor()

    init(app: AppModel, log: @escaping @Sendable (String) -> Void) {
        let reporter = NetworkReporter<[String]> { [weak app] online in
            log("the network changed, online: \(online)")
            app?.networkChanged(online: online)
        }
        monitor.pathUpdateHandler = { path in
            reporter.now(
                NetworkPath.network(
                    satisfied: path.status == .satisfied,
                    interfaces: path.availableInterfaces.map { ($0.name, $0.type == .other) }))
        }
        // One queue: the reports keep their order.
        monitor.start(queue: DispatchQueue(label: "network"))
    }

    deinit { monitor.cancel() }
}
