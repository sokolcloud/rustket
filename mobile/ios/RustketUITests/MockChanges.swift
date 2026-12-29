import Foundation

/// What the mock's server knows of the changes that the app asks for.
extension Mock {
    /// A request for a change that came in whole.
    struct Change: Decodable {
        /// The end of the endpoint's name.
        enum What: String, Decodable {
            case react, delete, pinMessage, unPinMessage, starMessage, unStarMessage, unread
            case update, followMessage, unfollowMessage
        }

        let what: What
        /// Nil: the server does not know the message.
        let rid: String?
        let id: String?
        /// It changed something.
        let done: Bool
        /// Of a reaction: set, or taken back.
        let on: Bool?
    }

    private struct AllChanges: Decodable { let changes: [Change] }

    /// In the order in which they came.
    func changes(_ server: Server) async throws -> [Change] {
        try JSONDecoder().decode(AllChanges.self, from: try await ask("GET", "changes?id=\(server.id)")).changes
    }

    /// Somebody else reacts to a message, or takes it back. `emoji`: its name without colons.
    func react(_ server: Server, _ id: String, in rid: String, _ user: String, _ emoji: String, on: Bool = true)
        async throws
    {
        try await rooms(server, "react", ["rid": rid, "id": id, "from": user, "emoji": emoji, "on": on ? "1" : "0"])
    }
}
