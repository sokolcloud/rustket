import Foundation
import Network
import os

/// Accepts every connection on a port of 127.0.0.1 and never answers: a request to it stays under
/// way until the app gives up. Runs until `stop()`.
final class SilentServer: Sendable {
    struct Failed: Error {}

    let address: String
    private let listener: NWListener
    private let held: OSAllocatedUnfairLock<[NWConnection]>

    private init(listener: NWListener, held: OSAllocatedUnfairLock<[NWConnection]>, port: UInt16) {
        self.listener = listener
        self.held = held
        address = "http://127.0.0.1:\(port)"
    }

    static func start() async throws -> SilentServer {
        let parameters = NWParameters.tcp
        parameters.requiredLocalEndpoint = .hostPort(host: .ipv4(.loopback), port: .any)
        let listener = try NWListener(using: parameters)
        let queue = DispatchQueue(label: "io.github.sokolcloud.rustket.uitests.silent")
        let held = OSAllocatedUnfairLock(initialState: [NWConnection]())
        listener.newConnectionHandler = { connection in
            held.withLock { $0.append(connection) }
            connection.start(queue: queue)
        }
        let states = AsyncStream<NWListener.State> { states in
            listener.stateUpdateHandler = { states.yield($0) }
        }
        listener.start(queue: queue)
        for await state in states {
            switch state {
            case .ready:
                guard let port = listener.port?.rawValue, port != 0 else { throw Failed() }
                return SilentServer(listener: listener, held: held, port: port)
            case .failed, .cancelled, .waiting:
                listener.cancel()
                throw Failed()
            default:
                break
            }
        }
        throw Failed()
    }

    func stop() {
        listener.cancel()
        held.withLock { connections in
            for connection in connections { connection.cancel() }
            connections.removeAll()
        }
    }
}
