import Foundation
import XCTest

#if canImport(FoundationNetworking)
    import FoundationNetworking
#endif

/// One server of the mock program, asked through its control server.
final class MockServer: Sendable {
    struct Request: Decodable, Hashable, Sendable {
        let method: String
        let path: String
        let query: String?
    }

    struct Sockets: Decodable, Equatable, Sendable {
        let opened: Int
        let live: Int
    }

    struct Refused: Error { let status: Int }

    private struct Started: Decodable {
        let id: Int
        let url: String
        let user: String
        let token: String
    }

    private struct Nothing: Decodable {}

    private struct Added: Decodable { let rid: String }

    private struct Sent: Decodable { let id: String }

    /// A room that the app has marked as read, or a thread of it.
    struct Read: Decodable, Sendable {
        let rid: String
        /// Nil: the room.
        let tmid: String?
        let readThreads: Bool
        /// The newest message of the room at that time, or the thread's newest reply.
        let newest: String?
    }

    private struct Reads: Decodable { let reads: [Read] }

    let url: String
    /// What a web page of the server would open the app with after a sign-in there. Never printed.
    let link: String
    private let user: String
    private let token: String
    private let id: Int
    private let control: String

    private init(control: String, started: Started) {
        self.control = control
        url = started.url
        link = "rocketchat://auth?host=\(started.url)&userId=\(started.user)&token=\(started.token)"
        (user, token) = (started.user, started.token)
        id = started.id
    }

    /// The control server's address; the test is skipped without one.
    static func controlURL() throws -> String {
        let value = ProcessInfo.processInfo.environment["RUSTKET_MOCK"] ?? ""
        let url = value.trimmingCharacters(in: .whitespacesAndNewlines)
        return try orSkip(url.isEmpty ? nil : url, "RUSTKET_MOCK is not set")
    }

    static func start(scene: String) async throws -> MockServer {
        let control = try controlURL()
        let started: Started = try await ask(control, "POST", "start?scene=\(scene)")
        return MockServer(control: control, started: started)
    }

    /// The REST requests so far, the probe's included. Calls made at once come in either order.
    func requests() async throws -> [Request] { try await ask("GET", "requests") }

    func count(_ method: String, _ path: String) async throws -> Int {
        try await requests().filter { $0.method == method && $0.path == path }.count
    }

    /// Waits for the request, then counts: a sign-out shows on the phone before the server has heard of it.
    func heard(
        _ times: Int, _ method: String, _ path: String, file: StaticString = #filePath, line: UInt = #line
    ) async throws {
        let end = Date().addingTimeInterval(30)
        while try await count(method, path) < times, Date() < end {
            try await Task.sleep(nanoseconds: 50_000_000)
        }
        let all = try await count(method, path)
        XCTAssertEqual(all, times, "\(method) \(path)", file: file, line: line)
    }

    func sockets() async throws -> Sockets { try await ask("GET", "sockets") }

    /// Drops the live sockets; the mock notes their end a moment later.
    func kill() async throws { let _: Nothing = try await ask("POST", "kill") }

    /// New connections are dropped, or accepted again; live sockets stay.
    func refuse(_ on: Bool) async throws { let _: Nothing = try await ask("POST", "refuse", "&on=\(on)") }

    /// A setting of the server, which its clients hear of.
    func set(_ key: String, _ value: String) async throws {
        let _: Nothing = try await ask("POST", "setting", "&key=\(key)&value=\(value)")
    }

    /// The token is no longer valid; a live session notices only after `kill()`.
    func revoke() async throws { let _: Nothing = try await ask("POST", "revoke") }

    /// As `revoke`, and the live sessions are told that the server ended them: only once the app is online.
    func forceLogout() async throws { let _: Nothing = try await ask("POST", "force-logout") }

    enum Asked: String {
        case options, login, code, mail, me, rooms, avatars, history, read, sync, info, message, send, file
        /// All that a message's menu changes, and each by itself.
        case change, react, delete, edit, pin, star, unread, follow
        /// The replies of a thread, and the threads of a room.
        case thread, threads
        /// Of the scene `people`: `member` is all that is done to a person, the rest a part of it.
        case people, roles, member, ignore, block, create, hide, report
        /// The two steps of an upload: the bytes, and the message.
        case media, confirm
        /// Of the encryption keys: the pair is read, the rooms' keys are asked for or handed on.
        case fetchKeys = "fetch-keys"
        /// New ones are sent to the server, or those under another password.
        case saveKeys = "save-keys"
        case roomKeys = "room-keys"
    }
    enum Answer: String {
        case ok, hold, cut, error
        /// The next request only: it is asked to come again after 2 s.
        case limit
        case notFound = "not-found"
        /// Of a send or a change: done, and never answered.
        case lost
        /// Of a send or a change.
        case refused
    }

    /// How the server answers these requests from now on; `ok` also lets go what is held.
    func answer(_ asked: Asked, _ how: Answer) async throws {
        let _: Nothing = try await ask("POST", "answer", "&on=\(asked.rawValue)&how=\(how.rawValue)")
    }

    enum Mention: String { case me, all }

    /// A message of `user` in a room, as the server tells of it; its id. The signed-in user's own reads the room.
    @discardableResult
    func message(in rid: String, from user: String, _ text: String, mention: Mention? = nil) async throws -> String {
        let values = ["do": "message", "rid": rid, "from": user, "text": text, "mention": mention?.rawValue]
        let sent: Sent = try await ask("POST", "rooms", Self.query(values))
        return sent.id
    }

    /// Somebody answers in the thread of this message; the id of the reply.
    @discardableResult
    func reply(to message: String, in rid: String, from user: String, _ text: String) async throws -> String {
        let values = ["do": "reply", "rid": rid, "tmid": message, "from": user, "text": text]
        let sent: Sent = try await ask("POST", "rooms", Self.query(values))
        return sent.id
    }

    func edit(_ message: String, in rid: String, _ text: String) async throws {
        try await rooms("edit", ["rid": rid, "id": message, "text": text])
    }

    func delete(_ message: String, in rid: String) async throws {
        try await rooms("delete", ["rid": rid, "id": message])
    }

    func typing(_ user: String, in rid: String, _ on: Bool) async throws {
        try await rooms("typing", ["rid": rid, "from": user, "on": on ? "1" : "0"])
    }

    /// The rooms that the app has marked as read, in order.
    func reads() async throws -> [Read] {
        let list: Reads = try await ask("GET", "reads")
        return list.reads
    }

    /// Read on another device.
    func read(_ rid: String) async throws { try await rooms("read", ["rid": rid]) }

    /// Marked unread on another device, from this message on.
    func markUnread(from message: String, in rid: String) async throws {
        try await rooms("unread", ["rid": rid, "id": message])
    }

    func remove(_ rid: String) async throws { try await rooms("remove", ["rid": rid]) }

    func rename(_ rid: String, to name: String) async throws {
        try await rooms("rename", ["rid": rid, "name": name])
    }

    /// A new channel with a message; its room id.
    func add(_ name: String) async throws -> String {
        let added: Added = try await ask("POST", "rooms", Self.query(["do": "add", "name": name]))
        return added.rid
    }

    /// An `id` among the values is a message's: `ask` puts the server's before it, as the mock wants it.
    private func rooms(_ change: String, _ values: [String: String?]) async throws {
        let query = Self.query(values.merging(["do": change]) { value, _ in value })
        let _: Nothing = try await ask("POST", "rooms", query)
    }

    enum Echo: String { case after, before, never }

    /// When the sockets hear of a message that the app sent.
    func echo(_ how: Echo) async throws { let _: Nothing = try await ask("POST", "echo", "&how=\(how.rawValue)") }

    /// Closed: no connection can be made. Open again it is the same port.
    func port(open: Bool) async throws { let _: Nothing = try await ask("POST", "port", "&open=\(open ? 1 : 0)") }

    /// The longest message, in UTF-16 units.
    func longest(_ units: Int) async throws {
        let _: Nothing = try await ask("POST", "setting", "&key=Message_MaxAllowedSize&value=\(units)")
    }

    /// A file that came in whole, in order of arrival.
    struct Upload: Decodable, Sendable {
        let rid: String
        let tmid: String?
        let size: Int
        let mime: String
        /// Of the words that came with it, in Unicode code points.
        let textLength: Int?
        /// So many requests asked for its message; and it is there.
        let confirms: Int
        let confirmed: Bool
    }

    private struct Uploads: Decodable { let uploads: [Upload] }

    func uploads() async throws -> [Upload] {
        let all: Uploads = try await ask("GET", "uploads")
        return all.uploads
    }

    /// What came readable into a room that was encrypted then.
    struct Plain: Decodable, Equatable, Sendable {
        var (sends, edits, files) = (0, 0, 0)
    }

    func plain() async throws -> Plain { try await ask("GET", "plain") }

    /// The key of a room that waits for one.
    func offerKey(_ rid: String) async throws {
        let _: Nothing = try await ask("POST", "roomKey", "&how=offer&rid=\(rid)")
    }

    enum RoomState: String { case ro, archived, muted, encrypted }

    func state(_ rid: String, _ state: RoomState, _ on: Bool) async throws {
        try await rooms("state", ["rid": rid, state.rawValue: on ? "1" : "0"])
    }

    /// A request that sends a message, in order of arrival.
    struct Outgoing: Decodable, Sendable {
        let rid: String
        let id: String
        let text: String
        /// Of a reply: its thread, and whether the room is to show it too.
        let tmid: String?
        let tshow: Bool?
        /// It put the message into the room.
        let stored: Bool
        /// It came sealed, and the room's key opens it; `text` is the opened one. Nil in a scene without keys.
        let encrypted: Bool?
        let opened: Bool?
    }

    private struct AllOutgoing: Decodable { let sent: [Outgoing] }

    func sent() async throws -> [Outgoing] {
        let all: AllOutgoing = try await ask("GET", "sent")
        return all.sent
    }

    /// A request that changes a message, in order of arrival.
    struct Changed: Decodable, Sendable {
        /// The last part of its path.
        let what: String
        let rid: String
        let id: String
        /// Of an update: its text, in UTF-16 units.
        let length: Int?
        /// It changed something.
        let done: Bool
    }

    private struct AllChanged: Decodable { let changes: [Changed] }

    func changes() async throws -> [Changed] {
        let all: AllChanged = try await ask("GET", "changes")
        return all.changes
    }

    /// Something that was done to a person, in order of arrival.
    struct Deed: Decodable, Sendable {
        /// The last part of its path.
        let what: String
        let done: Bool
        /// Of an ignore or a block: whether it begins or ends.
        let on: Bool?
        /// Of a direct message that was asked for: it was not there before.
        let made: Bool?
    }

    private struct AllDeeds: Decodable { let members: [Deed] }

    func members() async throws -> [Deed] {
        let all: AllDeeds = try await ask("GET", "members")
        return all.members
    }

    struct Reported: Decodable, Sendable {
        /// "message" or "user".
        let what: String
        let length: Int
        let done: Bool
    }

    private struct AllReported: Decodable { let reports: [Reported] }

    func reports() async throws -> [Reported] {
        let all: AllReported = try await ask("GET", "reports")
        return all.reports
    }

    struct Stored: Decodable, Sendable {
        let id: String
        let msg: String
        private let attachments: [Attachment]?

        private struct Attachment: Decodable {
            let link: String?

            private enum CodingKeys: String, CodingKey { case link = "message_link" }
        }

        /// The ids of the messages that it quotes, in order.
        var quoted: [String] {
            (attachments ?? []).compactMap { one in
                one.link.flatMap { URLComponents(string: $0) }?.queryItems?.first { $0.name == "msg" }?.value
            }
        }

        private enum CodingKeys: String, CodingKey {
            case id = "_id"
            case msg, attachments
        }
    }

    private struct Page: Decodable { let messages: [Stored] }

    /// What the room holds, oldest first, as another client reads it.
    func history(_ rid: String) async throws -> [Stored] {
        let query = Self.query(["roomId": rid, "count": "100"]).dropFirst()
        var request = URLRequest(url: try XCTUnwrap(URL(string: "\(url)/api/v1/rooms.history?\(query)")))
        request.setValue(user, forHTTPHeaderField: "x-user-id")
        request.setValue(token, forHTTPHeaderField: "x-auth-token")
        return try JSONDecoder().decode(Page.self, from: try await Self.data(request)).messages.reversed()
    }

    enum Presence: String { case online, away, busy, offline }

    func presence(_ user: String, _ status: Presence) async throws {
        let _: Nothing = try await ask("POST", "presence", Self.query(["user": user, "status": status.rawValue]))
    }

    enum Avatar: String {
        case letter, png
        case notFound = "not-found"
    }

    func avatar(_ user: String, _ how: Avatar) async throws {
        let _: Nothing = try await ask("POST", "avatar", Self.query(["user": user, "how": how.rawValue]))
    }

    /// A phone's address for notifications that the server holds.
    struct PushRecord: Decodable, Equatable, Sendable {
        let user, app, kind: String
        /// Its first eight digits.
        let token: String
    }

    private struct PushRecords: Decodable { let tokens: [PushRecord] }

    /// The oldest registration first. One goes with its login.
    func pushRecords() async throws -> [PushRecord] {
        let records: PushRecords = try await ask("GET", "pushTokens")
        return records.tokens
    }

    enum PushServer: String { case on, off, official, broken }

    /// How the server sends notifications from now on. The app hears of all but `off` at its next session.
    func pushServer(_ state: PushServer) async throws {
        let _: Nothing = try await ask("POST", "pushServer", "&state=\(state.rawValue)")
    }

    enum Push: String { case message, thread, encrypted, idOnly, call, test }

    /// Something happens in a room, and this is the notification that the phone gets of it: its `userInfo` as JSON.
    func push(
        _ kind: Push, in rid: String? = nil, thread: String? = nil, from user: String? = nil, _ text: String? = nil,
        byGateway: Bool = false
    ) async throws -> String {
        let values = [
            "kind": kind.rawValue, "room": rid, "tmid": thread, "from": user, "text": text,
            "by": byGateway ? "gateway" : nil,
        ]
        let url = try XCTUnwrap(URL(string: "\(control)/__mock/push?id=\(id)\(Self.query(values))"))
        var request = URLRequest(url: url)
        request.httpMethod = "POST"
        return String(decoding: try await Self.data(request), as: UTF8.self)
    }

    /// Each value escaped whole: a text may hold "&", "+" and "#".
    private static func query(_ values: [String: String?]) -> String {
        values.compactMap { name, value in
            value?.addingPercentEncoding(withAllowedCharacters: .alphanumerics).map { "&\(name)=\($0)" }
        }.joined()
    }

    /// "Sign in" on the CAS page at `address`: its link leads back to the service with a ticket.
    static func signInAtCas(_ address: String) async throws {
        let service = URLComponents(string: address)?.queryItems?.first { $0.name == "service" }?.value
        guard let service, var back = URLComponents(string: service) else { throw Refused(status: 0) }
        back.queryItems = [URLQueryItem(name: "ticket", value: "ST-1")]
        guard let url = back.url else { throw Refused(status: 0) }
        _ = try await data(URLRequest(url: url))
    }

    @MainActor
    func waitForSockets(_ what: String, _ holds: (Sockets) -> Bool) async throws {
        let end = Date().addingTimeInterval(30)
        while true {
            let sockets = try await sockets()
            if holds(sockets) { return }
            guard Date() < end else { throw TimedOut(what: "\(what): \(sockets)") }
            try await Task.sleep(nanoseconds: 10_000_000)
        }
    }

    private func ask<T: Decodable>(_ method: String, _ name: String, _ more: String = "") async throws -> T {
        try await Self.ask(control, method, "\(name)?id=\(id)\(more)")
    }

    private static let session: URLSession = {
        let configuration = URLSessionConfiguration.ephemeral
        // A proxy of the system's settings would take the requests to 127.0.0.1 away.
        configuration.connectionProxyDictionary = [:]
        return URLSession(configuration: configuration)
    }()

    private static func ask<T: Decodable>(_ control: String, _ method: String, _ call: String) async throws -> T {
        var request = URLRequest(url: try XCTUnwrap(URL(string: "\(control)/__mock/\(call)")))
        request.httpMethod = method
        return try JSONDecoder().decode(T.self, from: try await data(request))
    }

    private static func data(_ request: URLRequest) async throws -> Data {
        try await withCheckedThrowingContinuation { continuation in
            session.dataTask(with: request) { data, response, error in
                let status = (response as? HTTPURLResponse)?.statusCode ?? 0
                if let error {
                    continuation.resume(throwing: error)
                } else if status == 200 {
                    continuation.resume(returning: data ?? Data())
                } else {
                    continuation.resume(throwing: Refused(status: status))
                }
            }.resume()
        }
    }
}

/// The value, or the test is skipped.
func orSkip<T>(_ value: T?, _ why: String) throws -> T {
    guard let value else { throw XCTSkip(why) }
    return value
}
