import Foundation

/// What was typed and is not on the server, of one person on one workspace, as it stands in the file.
struct KeptTexts: Equatable, Sendable, Unprinted {
    struct Draft: Equatable, Sendable, Unprinted {
        let text: String
        /// When it was changed last, in ms since 1970.
        let at: Int64
    }

    /// A message from the tap on "Send" until the server is known to have it.
    struct Message: Equatable, Sendable, Unprinted {
        /// Of this process; not in the file.
        var number = 0
        let rid: String
        /// Nil: the call has not returned yet. In a file: the process ended within it.
        var id: String?
        let text: String
        let at: Int64
    }

    /// In UTF-8. More than any server takes; a longer text stays in memory only.
    static let longest = 1 << 20

    let user: String
    var drafts: [String: Draft] = [:]
    /// In the order of the taps.
    var messages: [Message] = []

    static func fits(_ text: String) -> Bool { text.utf8.count <= longest }
}

extension KeptTexts {
    private struct File: Codable {
        struct Draft: Codable {
            let text: String
            let at: Int64
        }
        struct Message: Codable {
            let rid: String
            let id: String?
            let text: String
            let at: Int64
        }
        var v = KeptTexts.version
        let user: String
        let drafts: [String: Draft]
        let unsent: [Message]
    }

    private struct Version: Decodable { let v: Int }

    private struct OtherVersion: Error {}

    private static let version = 1

    /// Nil: there is nothing to keep.
    func encoded() throws -> Data? {
        let file = File(
            user: user,
            drafts: drafts.filter { Self.fits($1.text) }.mapValues { File.Draft(text: $0.text, at: $0.at) },
            unsent: messages.filter { Self.fits($0.text) }.map {
                File.Message(rid: $0.rid, id: $0.id, text: $0.text, at: $0.at)
            })
        return file.drafts.isEmpty && file.unsent.isEmpty ? nil : try JSONEncoder().encode(file)
    }

    init(decoding data: Data) throws {
        guard try JSONDecoder().decode(Version.self, from: data).v == Self.version else { throw OtherVersion() }
        let file = try JSONDecoder().decode(File.self, from: data)
        user = file.user
        drafts = file.drafts.mapValues { Draft(text: $0.text, at: $0.at) }
        messages = file.unsent.map { Message(rid: $0.rid, id: $0.id, text: $0.text, at: $0.at) }
    }
}
