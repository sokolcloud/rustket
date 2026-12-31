import Foundation
import RustketCore
import XCTest

@testable import RustketKit

/// `mobile/rules/room-list.json`, which holds Android's rules too. A member or a word that is not known
/// here, and one that is missing, fails the reading.
struct RoomListTable: Decodable {
    let content: [ContentCase]
    let strip: [StripCase]
    let time: [TimeCase]
    let link: [LinkCase]
    let typed: [TypedCase]

    static func read() throws -> RoomListTable {
        // <repo>/mobile/ios/RustketKitTests/Support/RuleTable.swift
        var mobile = URL(fileURLWithPath: #filePath)
        for _ in 0..<4 { mobile.deleteLastPathComponent() }
        let folder = KitFiles.folder("rules", root: mobile, bundleOf: RoomListRulesTests.self)
        let data = try Data(contentsOf: folder.appendingPathComponent("room-list.json"))
        return try JSONDecoder().decode(RoomListTable.self, from: data)
    }

    private enum Member: String, CodingKey, CaseIterable { case content, strip, time, link, typed }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        content = try members.decode([ContentCase].self, forKey: .content)
        strip = try members.decode([StripCase].self, forKey: .strip)
        time = try members.decode([TimeCase].self, forKey: .time)
        link = try members.decode([LinkCase].self, forKey: .link)
        typed = try members.decode([TypedCase].self, forKey: .typed)
    }
}

/// The kind of a room, as every table writes it.
enum RoomKindWord: String, Decodable, CaseIterable {
    case channel, `private`, direct, groupDirect, discussion, team, omnichannel

    var kind: RoomKind {
        switch self {
        case .channel: .channel
        case .private: .private
        case .direct: .direct
        case .groupDirect: .groupDirect
        case .discussion: .discussion
        case .team: .team(private: false)
        case .omnichannel: .omnichannel
        }
    }
}

struct ContentCase: Decodable {
    let name: String
    let filter: String
    let revision: UInt64
    let rooms: Int
    let loaded: Bool
    let wanted: String
    let shows: Shows

    enum Shows: String, Decodable { case searching, loading, rooms, nothingFound, noRooms }

    private enum Member: String, CodingKey, CaseIterable { case name, filter, revision, rooms, loaded, wanted, shows }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        name = try members.decode(String.self, forKey: .name)
        filter = try members.decode(String.self, forKey: .filter)
        revision = try members.decode(UInt64.self, forKey: .revision)
        rooms = try members.decode(Int.self, forKey: .rooms)
        loaded = try members.decode(Bool.self, forKey: .loaded)
        wanted = try members.decode(String.self, forKey: .wanted)
        shows = try members.decode(Shows.self, forKey: .shows)
    }
}

struct StripCase: Decodable {
    let name: String
    let phase: AccountPhase
    let connection: Connection
    let sync: SyncStatus
    let saved: SavedLine?
    let elapsedMs: Int64
    let delayMs: Int64
    let lines: [Line]

    struct Line: Decodable, Equatable {
        let key: String
        let detail: String?
        let retry: Bool

        private enum Member: String, CodingKey, CaseIterable { case key, detail, retry }

        init(_ line: StatusLine) {
            key = line.text.key
            detail = line.detail?.key
            retry = line.retry
        }

        init(from decoder: Decoder) throws {
            let members = try decoder.members(Member.self)
            key = try members.decode(String.self, forKey: .key)
            detail = try members.decode(String?.self, forKey: .detail)
            retry = try members.decode(Bool.self, forKey: .retry)
        }
    }

    private enum Member: String, CodingKey, CaseIterable {
        case name, phase, connection, sync, saved, elapsedMs, delayMs, lines
    }
    private enum Phase: String, Decodable { case signedIn, suspended }
    private enum SavedMember: String, CodingKey, CaseIterable { case time }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        name = try members.decode(String.self, forKey: .name)
        switch try members.decode(Phase.self, forKey: .phase) {
        case .signedIn: phase = .signedIn
        case .suspended: phase = .suspended
        }
        connection = try Self.connection(members.superDecoder(forKey: .connection))
        sync = try Self.sync(members.superDecoder(forKey: .sync))
        if try members.decodeNil(forKey: .saved) {
            saved = nil
        } else {
            let line = try members.superDecoder(forKey: .saved).members(SavedMember.self)
            saved = SavedLine(time: try line.decode(String?.self, forKey: .time))
        }
        elapsedMs = try members.decode(Int64.self, forKey: .elapsedMs)
        delayMs = try members.decode(Int64.self, forKey: .delayMs)
        lines = try members.decode([Line].self, forKey: .lines)
    }

    private enum Reason: String, Decodable {
        case network, timeout, tls

        var info: ErrorInfo {
            switch self {
            case .network: ErrorInfo(kind: .network, reason: nil)
            case .timeout: ErrorInfo(kind: .timeout, reason: nil)
            case .tls: ErrorInfo(kind: .tls, reason: nil)
            }
        }
    }

    private enum Attempt: String, CodingKey, CaseIterable { case attempt, retryInMs, reason }

    private static func connection(_ decoder: Decoder) throws -> Connection {
        enum Word: String, Decodable { case offline, connecting, online }
        enum Failed: String, CodingKey, CaseIterable { case failed }
        enum Reconnecting: String, CodingKey, CaseIterable { case reconnecting }
        if let word = try decoder.word(Word.self) {
            switch word {
            case .offline: return .offline
            case .connecting: return .connecting
            case .online: return .online
            }
        }
        if let failed = try? decoder.members(Failed.self) {
            return .failed(error: try failed.decode(Reason.self, forKey: .failed).info)
        }
        let value = try decoder.members(Reconnecting.self).superDecoder(forKey: .reconnecting).members(Attempt.self)
        return .reconnecting(
            attempt: try value.decode(UInt32.self, forKey: .attempt),
            retryInMs: try value.decode(UInt64?.self, forKey: .retryInMs),
            reason: try value.decode(Reason?.self, forKey: .reason)?.info)
    }

    private static func sync(_ decoder: Decoder) throws -> SyncStatus {
        enum Word: String, Decodable { case idle, loading }
        enum Retrying: String, CodingKey, CaseIterable { case retrying }
        if let word = try decoder.word(Word.self) {
            switch word {
            case .idle: return .idle
            case .loading: return .loading
            }
        }
        let value = try decoder.members(Retrying.self).superDecoder(forKey: .retrying).members(Attempt.self)
        return .retrying(
            attempt: try value.decode(UInt32.self, forKey: .attempt),
            retryInMs: try value.decode(UInt64.self, forKey: .retryInMs),
            error: try value.decode(Reason.self, forKey: .reason).info)
    }
}

struct TimeCase: Decodable {
    let name: String
    let at: Date
    let now: Date
    let zone: TimeZone
    let shows: String

    private static let words = Set(
        ["time", "yesterday", "dayMonth", "full"] + (0...6).map { "weekday_\($0)" })

    private enum Member: String, CodingKey, CaseIterable { case name, at, now, zone, shows }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        name = try members.decode(String.self, forKey: .name)
        at = try moment(members.decode(String.self, forKey: .at))
        now = try moment(members.decode(String.self, forKey: .now))
        guard let zone = TimeZone(identifier: try members.decode(String.self, forKey: .zone)) else {
            throw Unknown(what: "zone")
        }
        self.zone = zone
        shows = try members.decode(String.self, forKey: .shows)
        guard Self.words.contains(shows) else { throw Unknown(what: "form of a time") }
    }
}

struct LinkCase: Decodable {
    let name: String
    let rid, path: String?
    let signedIn: Bool
    let filter: String
    let loaded: Bool
    let rows: [Row]
    let then: Then

    enum Then: Equatable {
        case wait, notFound
        case open(String)
    }

    struct Row: Decodable {
        let rid: String
        let kind: RoomKind
        let roomName, name: String

        private enum Member: String, CodingKey, CaseIterable { case rid, kind, roomName, name }

        init(from decoder: Decoder) throws {
            let members = try decoder.members(Member.self)
            rid = try members.decode(String.self, forKey: .rid)
            kind = try members.decode(RoomKindWord.self, forKey: .kind).kind
            roomName = try members.decode(String.self, forKey: .roomName)
            name = try members.decode(String.self, forKey: .name)
        }
    }

    private enum Member: String, CodingKey, CaseIterable {
        case name, rid, path, signedIn, filter, loaded, rows, then
    }
    private enum Word: String, Decodable { case wait, notFound }
    private enum Open: String, CodingKey, CaseIterable { case open }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        name = try members.decode(String.self, forKey: .name)
        rid = try members.decode(String?.self, forKey: .rid)
        path = try members.decode(String?.self, forKey: .path)
        signedIn = try members.decode(Bool.self, forKey: .signedIn)
        filter = try members.decode(String.self, forKey: .filter)
        loaded = try members.decode(Bool.self, forKey: .loaded)
        rows = try members.decode([Row].self, forKey: .rows)
        let then = try members.superDecoder(forKey: .then)
        switch try then.word(Word.self) {
        case .wait?: self.then = .wait
        case .notFound?: self.then = .notFound
        case nil: self.then = .open(try then.members(Open.self).decode(String.self, forKey: .open))
        }
    }
}

struct TypedCase: Decodable {
    let name: String
    let unsent: UnsentMark?
    let draft: Bool
    let shows: RowMark?

    private enum Member: String, CodingKey, CaseIterable { case name, unsent, draft, shows }
    private enum Unsent: String, Decodable { case waiting, failed }
    private enum Mark: String, Decodable { case notSent, waiting, draft }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        name = try members.decode(String.self, forKey: .name)
        switch try members.decode(Unsent?.self, forKey: .unsent) {
        case .waiting?: unsent = .waiting
        case .failed?: unsent = .failed
        case nil: unsent = nil
        }
        draft = try members.decode(Bool.self, forKey: .draft)
        switch try members.decode(Mark?.self, forKey: .shows) {
        case .notSent?: shows = .notSent
        case .waiting?: shows = .waiting
        case .draft?: shows = .draft
        case nil: shows = nil
        }
    }
}

struct Unknown: Error { let what: String }

/// A time as the tables write it.
func moment(_ text: String) throws -> Date {
    let pattern = #"^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d[+-]\d\d:\d\d$"#
    guard text.range(of: pattern, options: .regularExpression) != nil,
        let date = ISO8601DateFormatter().date(from: text)
    else { throw Unknown(what: "time") }
    return date
}

private struct AnyMember: CodingKey {
    let stringValue: String
    var intValue: Int? { nil }

    init(stringValue: String) { self.stringValue = stringValue }
    init?(intValue: Int) { nil }
}

extension Decoder {
    /// An object with exactly these members.
    func members<Key: CodingKey & CaseIterable>(_ keys: Key.Type) throws -> KeyedDecodingContainer<Key> {
        let given = Set(try container(keyedBy: AnyMember.self).allKeys.map(\.stringValue))
        guard given == Set(Key.allCases.map(\.stringValue)) else {
            throw Unknown(what: "members of \(codingPath.map(\.stringValue)): \(given.sorted())")
        }
        return try container(keyedBy: keys)
    }

    /// Nil: an object stands there.
    func word<Word: Decodable>(_ type: Word.Type) throws -> Word? {
        if (try? container(keyedBy: AnyMember.self)) != nil { return nil }
        return try singleValueContainer().decode(type)
    }
}
