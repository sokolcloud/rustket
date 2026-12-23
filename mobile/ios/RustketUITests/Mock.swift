import Foundation
import Network

/// Asks the control server of `crates/rustket-mock-rc` for servers. Over `NWConnection`: Apple's
/// transport security would refuse `URLSession` an http address without an exception in this target.
struct Mock {
    /// The site name of the scene `demo`.
    static let demoName = "Rustket Demo"

    enum Failed: Error {
        case address, connection
        case answer(status: Int)
    }

    private struct Started: Decodable { let url: String }

    /// The control server's address.
    let control: String

    /// The address of a new server with the content of `scene`.
    func start(scene: String) async throws -> String {
        let body = try await post("/__mock/start?scene=\(scene)")
        return try JSONDecoder().decode(Started.self, from: body).url
    }

    private func post(_ target: String) async throws -> Data {
        guard let parts = URLComponents(string: control), let host = parts.host,
            let port = parts.port.flatMap(UInt16.init(exactly:)).flatMap(NWEndpoint.Port.init(rawValue:))
        else { throw Failed.address }
        let connection = NWConnection(host: NWEndpoint.Host(host), port: port, using: .tcp)
        // Ends the waiting calls below with an error.
        let limit = Task {
            try await Task.sleep(nanoseconds: 20_000_000_000)
            connection.cancel()
        }
        defer {
            limit.cancel()
            connection.cancel()
        }
        try await Self.open(connection)
        let head = "POST \(target) HTTP/1.1\r\nHost: \(host):\(port)\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        try await Self.send(Data(head.utf8), on: connection)
        var answer = Data()
        while let part = try await Self.receive(on: connection) { answer.append(part) }
        return try Self.body(of: answer)
    }

    private static func open(_ connection: NWConnection) async throws {
        let states = AsyncStream<NWConnection.State> { states in
            connection.stateUpdateHandler = { states.yield($0) }
        }
        connection.start(queue: DispatchQueue(label: "io.github.sokolcloud.rustket.uitests.mock"))
        for await state in states {
            switch state {
            case .ready: return
            // Refused: Network.framework would wait for a better moment.
            case .waiting, .failed, .cancelled: throw Failed.connection
            default: break
            }
        }
        throw Failed.connection
    }

    private static func send(_ data: Data, on connection: NWConnection) async throws {
        try await withCheckedThrowingContinuation { (done: CheckedContinuation<Void, any Error>) in
            connection.send(
                content: data,
                completion: .contentProcessed { error in
                    if let error { done.resume(throwing: error) } else { done.resume() }
                })
        }
    }

    /// Nil at the end of the answer.
    private static func receive(on connection: NWConnection) async throws -> Data? {
        try await withCheckedThrowingContinuation { done in
            connection.receive(minimumIncompleteLength: 1, maximumLength: 65_536) { data, _, _, error in
                if let data, !data.isEmpty {
                    done.resume(returning: data)
                } else if let error {
                    done.resume(throwing: error)
                } else {
                    done.resume(returning: nil)
                }
            }
        }
    }

    private static func body(of answer: Data) throws -> Data {
        guard let end = answer.range(of: Data("\r\n\r\n".utf8)) else { throw Failed.connection }
        let head = String(decoding: answer[..<end.lowerBound], as: UTF8.self)
        let words = head.prefix { $0 != "\r\n" }.split(separator: " ")
        let status = words.count > 1 ? Int(words[1]) ?? 0 : 0
        guard status == 200 else { throw Failed.answer(status: status) }
        return Data(answer[end.upperBound...])
    }
}
