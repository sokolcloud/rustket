import Foundation
import Network

/// Asks the control server of `crates/rustket-mock-rc` for servers and tells them how to answer. Over
/// `NWConnection`: Apple's transport security would refuse `URLSession` an http address without an
/// exception in this target.
struct Mock {
    struct Server: Decodable {
        let id: Int
        let address: String

        private enum CodingKeys: String, CodingKey {
            case id
            case address = "url"
        }
    }

    /// A way to sign in on a web page.
    struct Service {
        let name: String
        let label: String
    }

    /// Whose answers `answer` sets, and how they come from then on. `ok` also lets go what is held.
    enum Asked: String { case options, login }
    enum How: String { case ok, hold, cut }

    /// The site name of the scene `demo` and of those of the sign-in, and the name of their user.
    static let demoName = "Rustket Demo"
    static let person = "Maya Chen"
    static let userName = "maya"
    /// Of the scenes `services` and `services-only`, in the server's order; `services-modern` has one more.
    /// The app makes the label of `gitlab` from its name.
    static let services = [
        Service(name: "keycloak", label: "Company login"), Service(name: "saml", label: "Company SSO"),
        Service(name: "cas", label: "Library"), Service(name: "gitlab", label: "Gitlab"),
        Service(name: "departments", label: "Sign-in of the Northern Research and Development Departments"),
        Service(name: "unfinished", label: "Unfinished login"),
    ]
    /// What the page of `keycloak` gives as its reason after "Refuse".
    static let refusal = "access_denied"
    /// What the sign-in's scenes refuse and take: any other password is right, any other code wrong.
    static let wrongPassword = "wrong"
    /// Digits: every keyboard has them, and a `SecureField` takes only what its keyboard has.
    static let password = "2718281"
    static let wrongCode = "654321"
    static let code = "123456"

    enum Failed: Error {
        case address, connection
        case answer(status: Int)
    }

    private struct Asking: Decodable { let path: String }

    /// The control server's address.
    let control: String

    /// A new server with the content of `scene`.
    func start(scene: String) async throws -> Server {
        try JSONDecoder().decode(Server.self, from: try await ask("POST", "start?scene=\(scene)"))
    }

    func answer(_ server: Server, on asked: Asked, how: How) async throws {
        _ = try await ask("POST", "answer?id=\(server.id)&on=\(asked.rawValue)&how=\(how.rawValue)")
    }

    /// The server ends the sessions and tells those that are online; one that is not hears nothing.
    func forceLogout(_ server: Server) async throws {
        _ = try await ask("POST", "force-logout?id=\(server.id)")
    }

    /// The paths of the REST requests that `server` got.
    func requests(_ server: Server) async throws -> [String] {
        try JSONDecoder().decode([Asking].self, from: try await ask("GET", "requests?id=\(server.id)")).map(\.path)
    }

    private func ask(_ method: String, _ call: String) async throws -> Data {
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
        let head =
            "\(method) /__mock/\(call) HTTP/1.1\r\nHost: \(host):\(port)\r\nContent-Length: 0\r\n"
            + "Connection: close\r\n\r\n"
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
