import Foundation

/// What the mock's server knows of the encryption keys, in the scene `keys`.
extension Mock {
    /// The password of its user's keys.
    static let keysPassword = "interop pass phrase words here"

    /// What came readable into a room that was encrypted then.
    struct Plain: Decodable, Equatable {
        var (sends, edits, files) = (0, 0, 0)
    }

    func plain(_ server: Server) async throws -> Plain {
        try JSONDecoder().decode(Plain.self, from: try await ask("GET", "plain?id=\(server.id)"))
    }

    /// The keys are fetched like this from now on; `ok` also lets go what is held.
    func fetchKeys(_ server: Server, how: How) async throws {
        _ = try await ask("POST", "answer?id=\(server.id)&on=fetch-keys&how=\(how.rawValue)")
    }

    /// How often the keys were asked for.
    func keyFetches(_ server: Server) async throws -> Int {
        try await asked(server).count { $0.path == "/api/v1/e2e.fetchMyKeys" }
    }

    /// Somebody hands on the key of a room.
    func offerKey(_ server: Server, _ rid: String) async throws {
        _ = try await ask("POST", "roomKey?id=\(server.id)&how=offer&rid=\(rid)")
    }
}
