import Foundation

/// The threads at the mock's server.
extension Mock {
    /// Somebody else answers in a thread, by its first message or another reply. Gives the reply's id.
    @discardableResult
    func reply(
        _ server: Server, to message: String, in rid: String, from user: String, _ text: String,
        mention: Mention? = nil, shown: Bool = false
    ) async throws -> String {
        struct Sent: Decodable { let id: String }
        let answer = try await rooms(
            server, "reply",
            [
                "rid": rid, "tmid": message, "from": user, "text": text, "mention": mention?.rawValue,
                "shown": shown ? "1" : nil,
            ])
        return try JSONDecoder().decode(Sent.self, from: answer).id
    }

    /// For the whole server, as the administrator sets it.
    func threads(_ server: Server, on: Bool) async throws {
        _ = try await ask("POST", "setting?id=\(server.id)&key=Threads_enabled&value=\(on)")
    }

    /// The pages of the lists of threads that were asked for: filter, words and place.
    func threadPages(_ server: Server) async throws -> [String] {
        try await asked(server).filter { $0.path.hasSuffix("chat.getThreadsList") }.map { $0.query ?? "" }
    }
}
