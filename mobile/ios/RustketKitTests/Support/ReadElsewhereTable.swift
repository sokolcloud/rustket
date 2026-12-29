import Foundation
import RustketCore

@testable import RustketKit

/// `mobile/rules/read-elsewhere.json`, which holds Android's rule too, read as strictly as `RoomListTable`.
struct ReadElsewhereTable: Decodable {
    let goes: [ReadElsewhereCase]

    static func read() throws -> ReadElsewhereTable {
        // <repo>/mobile/ios/RustketKitTests/Support/ReadElsewhereTable.swift
        var mobile = URL(fileURLWithPath: #filePath)
        for _ in 0..<4 { mobile.deleteLastPathComponent() }
        let folder = KitFiles.folder("rules", root: mobile, bundleOf: ReadElsewhereTableTests.self)
        return try JSONDecoder().decode(
            ReadElsewhereTable.self, from: Data(contentsOf: folder.appendingPathComponent("read-elsewhere.json")))
    }

    private enum Member: String, CodingKey, CaseIterable { case goes }

    init(from decoder: Decoder) throws {
        goes = try decoder.members(Member.self).decode([ReadElsewhereCase].self, forKey: .goes)
    }
}

struct ReadElsewhereCase: Decodable {
    struct Row: Decodable {
        let read: Bool
        let lastSeen, lastMessage: Int64?
        let own: Bool

        private enum Member: String, CodingKey, CaseIterable { case read, lastSeen, lastMessage, own }

        init(from decoder: Decoder) throws {
            let members = try decoder.members(Member.self)
            read = try members.decode(Bool.self, forKey: .read)
            lastSeen = try milliseconds(members.decode(String?.self, forKey: .lastSeen))
            lastMessage = try milliseconds(members.decode(String?.self, forKey: .lastMessage))
            own = try members.decode(Bool.self, forKey: .own)
        }
    }

    struct Push: Decodable {
        enum Kind: String, Decodable, CaseIterable { case message, thread, threadUnknown, call, idOnly }

        let sent: Int64?
        let kind: Kind

        private enum Member: String, CodingKey, CaseIterable { case sent, kind }

        init(from decoder: Decoder) throws {
            let members = try decoder.members(Member.self)
            sent = try milliseconds(members.decode(String?.self, forKey: .sent))
            kind = try members.decode(Kind.self, forKey: .kind)
        }
    }

    let name: String
    let caughtUp: Bool
    let filter: String
    /// Nil: the list has no row of the room.
    let row: Row?
    let pushes: [Push]
    let goes: Bool

    private enum Member: String, CodingKey, CaseIterable { case name, caughtUp, filter, row, pushes, goes }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        name = try members.decode(String.self, forKey: .name)
        caughtUp = try members.decode(Bool.self, forKey: .caughtUp)
        filter = try members.decode(String.self, forKey: .filter)
        row = try members.decode(Row?.self, forKey: .row)
        pushes = try members.decode([Push].self, forKey: .pushes)
        goes = try members.decode(Bool.self, forKey: .goes)
    }
}

private func milliseconds(_ text: String?) throws -> Int64? {
    try text.map { Int64(try moment($0).timeIntervalSince1970 * 1000) }
}
