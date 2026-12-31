import Foundation
import Network

/// Asks the control server of `crates/rustket-mock-rc` for servers and tells them how to answer. Over
/// `NWConnection`: Apple's transport security would refuse `URLSession` an http address without an
/// exception in this target.
struct Mock {
    struct Server: Decodable {
        let id: Int
        let address: String
        /// Of its user, and valid without a sign-in: what a walk itself asks the server with.
        let user: String
        let token: String

        private enum CodingKeys: String, CodingKey {
            case id, user, token
            case address = "url"
        }
    }

    /// A way to sign in on a web page.
    struct Service {
        let name: String
        let label: String
    }

    /// Whose answers `answer` sets, and how they come from then on. `ok` also lets go what is held.
    /// `change`: all of those behind it.
    enum Asked: String {
        case options, login, rooms, avatars, history, read, sync, message, send, file
        /// The two steps of a file that is sent.
        case media, confirm
        /// The replies of a thread, and a room's list of threads.
        case thread, threads
        case change, react, edit, delete, pin, star, unread, follow
        /// What a card reads; `member`: all of those behind it.
        case people, member, role, mute, remove, ignore, block, report
    }
    /// `lost` and `refused`: of a send, a change, a card or a report alone. `limit`: of the next request alone.
    enum How: String { case ok, hold, cut, error, lost, refused, limit }

    /// The site name of the scene `demo` and of those of the sign-in, and the name of their user.
    static let demoName = "Rustket Demo"
    /// The site name of the scene `empty`.
    static let emptyName = "Mock Chat"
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
    /// The messages of `demo-blocks` in the scene `reading`, oldest first, by the ends of their ids.
    static let blocks = [
        "text", "headings", "lists", "tasks", "code", "quote", "spoiler", "links", "mentions", "emoji", "rule",
        "time", "table", "image", "audio", "video", "file", "file-removed", "encrypted", "call", "reply",
        "reply-here", "card", "preview", "many", "reactions", "reactions-many", "thread", "in-thread",
        "in-thread-far", "edited", "alias", "system", "removed", "long", "line", "rtl", "tall", "spoiler-link",
        "ignored",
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

    /// The WebSockets of a server: all so far, and those that are open.
    struct Sockets: Decodable, Equatable {
        let opened: Int
        let live: Int
    }

    enum Mention: String { case me, all }
    enum Presence: String { case online, away, busy, offline }
    /// What the server has as somebody's avatar.
    enum Look: String {
        case letter, png
        case notFound = "not-found"
    }

    /// A REST request.
    struct Asking: Decodable {
        let path: String
        let query: String?
    }

    /// The app told the server that a room is read.
    struct Read: Decodable {
        let rid: String
        /// The thread that is read, and not its room.
        let tmid: String?
        let readThreads: Bool
        /// When it came, by the Mac's clock, in milliseconds.
        let atMs: Double
    }

    private struct Reads: Decodable { let reads: [Read] }

    private struct Sent: Decodable { let id: String }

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
        try await asked(server).map(\.path)
    }

    func asked(_ server: Server) async throws -> [Asking] {
        try JSONDecoder().decode([Asking].self, from: try await ask("GET", "requests?id=\(server.id)"))
    }

    /// What the server marked as read because the app asked for it, in this order; not what it refused.
    func reads(_ server: Server) async throws -> [Read] {
        try JSONDecoder().decode(Reads.self, from: try await ask("GET", "reads?id=\(server.id)")).reads
    }

    func sockets(_ server: Server) async throws -> Sockets {
        try JSONDecoder().decode(Sockets.self, from: try await ask("GET", "sockets?id=\(server.id)"))
    }

    /// Drops the live sockets.
    func kill(_ server: Server) async throws { _ = try await ask("POST", "kill?id=\(server.id)") }

    /// New connections are dropped, or accepted again; live sockets stay.
    func refuse(_ server: Server, _ on: Bool) async throws {
        _ = try await ask("POST", "refuse?id=\(server.id)&on=\(on)")
    }

    /// `at`: the time the message shows. Pictures need a fixed one, or the row shows another in each run. A scene
    /// with a history has a clock of its own and takes none. Gives the message's id.
    @discardableResult
    func message(
        _ server: Server, in rid: String, from user: String, _ text: String, at: String? = nil,
        mention: Mention? = nil
    ) async throws -> String {
        let answer = try await rooms(
            server, "message", ["rid": rid, "from": user, "text": text, "at": at, "mention": mention?.rawValue])
        return try JSONDecoder().decode(Sent.self, from: answer).id
    }

    /// The author gives the message another text.
    func edit(_ server: Server, _ id: String, in rid: String, _ text: String) async throws {
        try await rooms(server, "edit", ["rid": rid, "id": id, "text": text])
    }

    func delete(_ server: Server, _ id: String, in rid: String) async throws {
        try await rooms(server, "delete", ["rid": rid, "id": id])
    }

    /// The app forgets it by itself after 15 seconds.
    func typing(_ server: Server, in rid: String, _ user: String, _ on: Bool) async throws {
        try await rooms(server, "typing", ["rid": rid, "from": user, "on": on ? "1" : "0"])
    }

    /// Read on another device.
    func read(_ server: Server, _ rid: String) async throws { try await rooms(server, "read", ["rid": rid]) }

    /// The user is removed from the room.
    func remove(_ server: Server, _ rid: String) async throws { try await rooms(server, "remove", ["rid": rid]) }

    func presence(_ server: Server, _ user: String, _ status: Presence) async throws {
        let query = Self.query(["user": user, "status": status.rawValue])
        _ = try await ask("POST", "presence?id=\(server.id)\(query)")
    }

    func avatar(_ server: Server, of user: String, _ look: Look) async throws {
        _ = try await ask("POST", "avatar?id=\(server.id)\(Self.query(["user": user, "how": look.rawValue]))")
    }

    /// An `id` of `values` comes after the server's.
    @discardableResult
    func rooms(_ server: Server, _ change: String, _ values: [String: String?]) async throws -> Data {
        try await ask("POST", "rooms?id=\(server.id)&do=\(change)\(Self.query(values))")
    }

    /// Each value escaped whole.
    static func query(_ values: [String: String?]) -> String {
        values.compactMap { name, value in
            value?.addingPercentEncoding(withAllowedCharacters: .alphanumerics).map { "&\(name)=\($0)" }
        }.joined()
    }

    func ask(_ method: String, _ call: String) async throws -> Data {
        try await Self.ask(method, "/__mock/\(call)", at: control)
    }

    /// `headers`: whole lines.
    static func ask(
        _ method: String, _ path: String, at address: String, headers: [String] = [], body: Data = Data()
    ) async throws -> Data {
        guard let parts = URLComponents(string: address), let host = parts.host,
            let port = parts.port.flatMap(UInt16.init(exactly:)).flatMap(NWEndpoint.Port.init(rawValue:))
        else { throw Failed.address }
        let connection = NWConnection(host: NWEndpoint.Host(host), port: port, using: .tcp)
        // Ends the waiting calls below with an error.
        let limit = Task {
            do { try await Task.sleep(nanoseconds: 20_000_000_000) } catch { return }
            connection.cancel()
        }
        defer {
            limit.cancel()
            connection.cancel()
        }
        try await Self.open(connection)
        let head =
            "\(method) \(path) HTTP/1.1\r\nHost: \(host):\(port)\r\nContent-Length: \(body.count)\r\n"
            + headers.map { "\($0)\r\n" }.joined() + "Connection: close\r\n\r\n"
        try await Self.send(Data(head.utf8) + body, on: connection)
        var answer = Data()
        var isWhole = false
        while !isWhole {
            let part = try await Self.receive(on: connection)
            answer.append(part.data)
            isWhole = part.isLast
        }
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

    /// The last part may come together with the end of the answer: to ask once more is an error then.
    private static func receive(on connection: NWConnection) async throws -> (data: Data, isLast: Bool) {
        try await withCheckedThrowingContinuation { done in
            connection.receive(minimumIncompleteLength: 1, maximumLength: 65_536) { data, _, isComplete, error in
                if let data, !data.isEmpty {
                    done.resume(returning: (data, isComplete))
                } else if let error {
                    done.resume(throwing: error)
                } else {
                    done.resume(returning: (Data(), true))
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
