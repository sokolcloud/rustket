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
        /// Of an edit's text, in UTF-16 units.
        let length: Int?
        /// Of its UTF-8 bytes (`digest`).
        let digest: String?
    }

    /// FNV-1a with 64 bits, in 16 digits: how the server tells an edit's text, which it does not give.
    static func digest(_ text: String) -> String {
        let hash = text.utf8.reduce(0xcbf2_9ce4_8422_2325 as UInt64) { ($0 ^ UInt64($1)) &* 0x100_0000_01b3 }
        let digits = String(hash, radix: 16)
        return String(repeating: "0", count: 16 - digits.count) + digits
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
