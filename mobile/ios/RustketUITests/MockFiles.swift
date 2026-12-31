import Foundation

/// What the mock's server knows of the files that the app asks for.
extension Mock {
    private struct Download: Decodable {
        let file: String
        let count: Int
    }

    private struct AllDownloads: Decodable { let downloads: [Download] }

    /// How often each file or thumbnail was asked for, by its id, also when it was held, broken off or refused.
    func downloads(_ server: Server) async throws -> [String: Int] {
        let all = try JSONDecoder().decode(AllDownloads.self, from: try await ask("GET", "downloads?id=\(server.id)"))
        return Dictionary(uniqueKeysWithValues: all.downloads.map { ($0.file, $0.count) })
    }
}

/// What the app has sent.
extension Mock {
    /// A file that came in whole.
    struct Upload: Decodable {
        let rid: String
        /// Nil: the server did not take it.
        let file: String?
        let tmid: String?
        let size: Int
        /// In characters, as those of the words with it.
        let nameLength: Int
        let textLength: Int
        let captionLength: Int
        let confirms: Int
        let confirmed: Bool
    }

    private struct AllUploads: Decodable { let uploads: [Upload] }

    /// In the order in which they came.
    func uploads(_ server: Server) async throws -> [Upload] {
        try JSONDecoder().decode(AllUploads.self, from: try await ask("GET", "uploads?id=\(server.id)")).uploads
    }

    /// The bytes that the server has of a file.
    func file(_ server: Server, _ id: String) async throws -> Data {
        try await Self.ask(
            "GET", "/file-upload/\(id)/file", at: server.address,
            headers: ["X-User-Id: \(server.user)", "X-Auth-Token: \(server.token)"])
    }
}

/// What the user puts into a room from another device, past the app.
extension Mock {
    private struct Uploaded: Decodable {
        struct File: Decodable {
            let id: String
            private enum CodingKeys: String, CodingKey { case id = "_id" }
        }
        let file: File
    }

    private struct Posted: Decodable { let message: Uploaded.File }

    private static func json(_ body: [String: Any]) throws -> Data { try JSONSerialization.data(withJSONObject: body) }

    private func asUser(
        _ server: Server, _ path: String, _ body: Data = Data(), by method: String = "POST",
        type: String = "application/json"
    ) async throws -> Data {
        try await Self.ask(
            method, "/api/v1/\(path)", at: server.address,
            headers: ["X-User-Id: \(server.user)", "X-Auth-Token: \(server.token)", "Content-Type: \(type)"],
            body: body)
    }

    /// A PNG, or a file of another type, in the two steps of an upload; gives the message's id. `thread`: as a reply to
    /// this message.
    @discardableResult
    func upload(
        _ server: Server, _ file: Data, as name: String, type: String = "image/png", to rid: String,
        thread: String? = nil
    ) async throws -> String {
        let boundary = "the-end-of-a-part"
        let head =
            "--\(boundary)\r\nContent-Disposition: form-data; name=\"file\"; filename=\"\(name)\"\r\n"
            + "Content-Type: \(type)\r\n\r\n"
        let taken = try JSONDecoder().decode(
            Uploaded.self,
            from: try await asUser(
                server, "rooms.media/\(rid)", Data(head.utf8) + file + Data("\r\n--\(boundary)--\r\n".utf8),
                type: "multipart/form-data; boundary=\(boundary)")
        ).file
        var body: [String: Any] = ["msg": "", "description": ""]
        if let thread { body["tmid"] = thread }
        let answer = try await asUser(server, "rooms.mediaConfirm/\(rid)/\(taken.id)", try Self.json(body))
        return try JSONDecoder().decode(Posted.self, from: answer).message.id
    }

    /// A message whose attachments, or whose text's parts, are made here.
    func post(_ server: Server, _ message: [String: Any]) async throws {
        _ = try await asUser(server, "chat.sendMessage", try Self.json(["message": message]))
    }

    /// The user wants to see nothing of somebody in a room.
    func ignore(_ server: Server, _ userID: String, in rid: String) async throws {
        _ = try await asUser(
            server, "chat.ignoreUser?ignore=true\(Self.query(["rid": rid, "userId": userID]))", by: "GET")
    }
}
