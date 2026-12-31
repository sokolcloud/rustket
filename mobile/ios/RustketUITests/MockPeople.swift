import Foundation

/// What the mock's server knows of what was done to people, and of the reports.
extension Mock {
    /// A request that does something to a person and came in whole.
    struct Deed: Decodable {
        /// The end of the endpoint's name.
        enum What: String, Decodable {
            case addOwner, removeOwner, addModerator, removeModerator, addLeader, removeLeader
            case muteUser, unmuteUser, kick, removeMember, ignoreUser, blockUser, unblockUser, create, hide
        }

        let what: What
        /// Nil: the direct message was not made.
        let rid: String?
        /// The person's id; nil for `hide`.
        let user: String?
        /// It changed something.
        let done: Bool
        /// Of `ignoreUser`, `blockUser` and `unblockUser`.
        let on: Bool?
    }

    /// A report that came in whole.
    struct Report: Decodable {
        enum What: String, Decodable { case message, user }

        let what: What
        /// The message; nil for a person.
        let id: String?
        /// The person; nil for a message.
        let user: String?
        /// Of its words, in Unicode code points.
        let length: Int
        /// The server took it.
        let done: Bool
    }

    private struct AllDeeds: Decodable { let members: [Deed] }
    private struct AllReports: Decodable { let reports: [Report] }

    /// In the order in which they came.
    func deeds(_ server: Server) async throws -> [Deed] {
        try JSONDecoder().decode(AllDeeds.self, from: try await ask("GET", "members?id=\(server.id)")).members
    }

    /// In the order in which they came.
    func reports(_ server: Server) async throws -> [Report] {
        try JSONDecoder().decode(AllReports.self, from: try await ask("GET", "reports?id=\(server.id)")).reports
    }
}
