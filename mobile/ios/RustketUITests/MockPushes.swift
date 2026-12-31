import Foundation

/// Notifications at the mock's server. It sends nothing: the Mac hands them to the simulator (`Pushes`).
extension Mock {
    enum PushServer: String { case on, off, official, broken }

    enum Push: String { case message, thread, encrypted, idOnly, test }

    /// A phone that the server knows.
    struct PushRecord: Decodable {
        let kind: String
        /// Its first eight digits.
        let token: String
    }

    private struct PushRecords: Decodable { let tokens: [PushRecord] }

    func pushRecords(_ server: Server) async throws -> [PushRecord] {
        try JSONDecoder().decode(PushRecords.self, from: try await ask("GET", "pushTokens?id=\(server.id)")).tokens
    }

    /// How the server sends notifications from now on. The app hears of all but `off` at its next session.
    func pushServer(_ server: Server, _ state: PushServer) async throws {
        _ = try await ask("POST", "pushServer?id=\(server.id)&state=\(state.rawValue)")
    }

    /// Something happens in a room, and this is the notification that the phone gets of it, as Apple is given it.
    /// `thread`: the one that a reply goes to.
    func push(
        _ server: Server, _ kind: Push, in rid: String? = nil, from user: String? = nil, _ text: String? = nil,
        thread: String? = nil, byGateway: Bool = false
    ) async throws -> Data {
        let query = Self.query([
            "kind": kind.rawValue, "room": rid, "from": user, "text": text, "tmid": thread,
            "by": byGateway ? "gateway" : nil,
        ])
        return try await ask("POST", "push?id=\(server.id)\(query)")
    }
}
