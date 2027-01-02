import Foundation

/// What the mock's server knows of the messages that the app sends.
extension Mock {
    /// A send that came in whole.
    struct Sending: Decodable {
        let rid: String
        let id: String
        let text: String
        /// It put the message into the room.
        let stored: Bool
        /// Of a reply: its thread, and whether the room shows it too.
        let tmid: String?
        let tshow: Bool?
        /// It came sealed, and the key of its room opens it: `text` is what was inside.
        let encrypted: Bool?
        let opened: Bool?
    }

    /// When the sockets hear of a message the user sent.
    enum Echo: String { case after, before, never }

    /// Who may write into a room.
    enum State: String {
        case readOnly = "ro"
        case archived, muted, encrypted
        /// Of a direct message: by the partner, and by the user.
        case blocked, blocker
    }

    /// A message as the server gives it.
    struct Kept: Decodable {
        struct Author: Decodable { let username: String }

        let id: String
        let text: String
        let author: Author

        private enum CodingKeys: String, CodingKey {
            case id = "_id"
            case text = "msg"
            case author = "u"
        }
    }

    private struct AllSent: Decodable { let sent: [Sending] }
    private struct History: Decodable { let messages: [Kept] }

    /// In the order in which they came.
    func sent(_ server: Server) async throws -> [Sending] {
        try JSONDecoder().decode(AllSent.self, from: try await ask("GET", "sent?id=\(server.id)")).sent
    }

    func echo(_ server: Server, _ how: Echo) async throws {
        _ = try await ask("POST", "echo?id=\(server.id)&how=\(how.rawValue)")
    }

    /// Closed: no connection can be made, and the live sockets end.
    func port(_ server: Server, open: Bool) async throws {
        _ = try await ask("POST", "port?id=\(server.id)&open=\(open ? 1 : 0)")
    }

    /// The longest message that the server takes, in UTF-16 units.
    func longest(_ server: Server, _ units: Int) async throws {
        _ = try await ask("POST", "setting?id=\(server.id)&key=Message_MaxAllowedSize&value=\(units)")
    }

    func set(_ server: Server, _ rid: String, _ state: State, _ on: Bool) async throws {
        try await rooms(server, "state", ["rid": rid, state.rawValue: on ? "1" : "0"])
    }

    /// The newest 100 messages of a channel, oldest first, asked of the server as a client does.
    func messages(_ server: Server, in rid: String) async throws -> [Kept] {
        let answer = try await Self.ask(
            "GET", "/api/v1/rooms.history?count=100\(Self.query(["roomId": rid]))", at: server.address,
            headers: ["X-User-Id: \(server.user)", "X-Auth-Token: \(server.token)"])
        return try JSONDecoder().decode(History.self, from: answer).messages.reversed()
    }
}
