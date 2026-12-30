import Foundation
import RustketCore

@testable import RustketKit

/// `mobile/rules/threads.json`, read as strictly as the room list's.
struct ThreadsTable: Decodable {
    let opening: [OpeningCase]
    let follow: [NamedKey]
    let bell: [BellCase]
    let alsoSend: [AlsoSendCase]
    let closed: [ClosedCase]

    static func read() throws -> ThreadsTable {
        // <repo>/mobile/ios/RustketKitTests/Support/ThreadsTable.swift
        var mobile = URL(fileURLWithPath: #filePath)
        for _ in 0..<4 { mobile.deleteLastPathComponent() }
        let folder = KitFiles.folder("rules", root: mobile, bundleOf: ThreadsTableTests.self)
        return try read(Data(contentsOf: folder.appendingPathComponent("threads.json")))
    }

    static func read(_ data: Data) throws -> ThreadsTable { try JSONDecoder().decode(ThreadsTable.self, from: data) }

    /// `button`, `filters` and `list` are of the list of threads, which this app does not have yet.
    private enum Member: String, CodingKey, CaseIterable {
        case opening, follow, bell, alsoSend, button, filters, list, closed
    }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        opening = try members.decode([OpeningCase].self, forKey: .opening)
        follow = try members.decode([NamedKey].self, forKey: .follow)
        bell = try members.decode([BellCase].self, forKey: .bell)
        alsoSend = try members.decode([AlsoSendCase].self, forKey: .alsoSend)
        closed = try members.decode([ClosedCase].self, forKey: .closed)
    }
}

struct OpeningCase: Decodable {
    let name, id: String
    let tmid: String?
    let delivery: Delivery
    let opens: ThreadOpening

    private enum Member: String, CodingKey, CaseIterable { case name, id, tmid, delivery, opens }

    private enum Word: String, Decodable { case sent, sending, waiting, failed }

    private struct Opens: Decodable {
        let id, thread: String

        private enum Member: String, CodingKey, CaseIterable { case id, thread }

        init(from decoder: Decoder) throws {
            let members = try decoder.members(Member.self)
            id = try members.decode(String.self, forKey: .id)
            thread = try members.decode(String.self, forKey: .thread)
        }
    }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        name = try members.decode(String.self, forKey: .name)
        id = try members.decode(String.self, forKey: .id)
        tmid = try members.decode(String?.self, forKey: .tmid)
        delivery =
            switch try members.decode(Word.self, forKey: .delivery) {
            case .sent: .sent
            case .sending: .sending
            case .waiting: .waiting(reason: .connection)
            case .failed: .failed(error: ErrorInfo(kind: .network, reason: nil))
            }
        let opens = try members.decode(Opens.self, forKey: .opens)
        self.opens = ThreadOpening(message: opens.id, thread: opens.thread)
    }
}

/// "follow" and "unfollow" of a bell and of a menu.
enum FollowWord: String, Decodable, CaseIterable {
    case follow, unfollow

    var entry: MenuEntry { self == .follow ? .follow : .unfollow }
}

struct NamedKey: Decodable {
    let name: FollowWord
    let key: String

    private enum Member: String, CodingKey, CaseIterable { case name, key }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        name = try members.decode(FollowWord.self, forKey: .name)
        key = try members.decode(String.self, forKey: .key)
    }
}

struct BellCase: Decodable {
    struct Shows: Decodable {
        let label: String?
        let busy: Bool
        let offers: [FollowWord]

        private enum Member: String, CodingKey, CaseIterable { case label, busy, offers }

        init(from decoder: Decoder) throws {
            let members = try decoder.members(Member.self)
            label = try members.decode(String?.self, forKey: .label)
            busy = try members.decode(Bool.self, forKey: .busy)
            offers = try members.decode([FollowWord].self, forKey: .offers)
        }
    }

    let name: String
    let following: FollowState?
    /// The threads with a call that is out. The bell is of "p1".
    let busy: [String]
    let shows: Shows?

    private enum Member: String, CodingKey, CaseIterable { case name, following, busy, shows }

    private enum Word: String, Decodable { case following, notFollowing, unknown }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        name = try members.decode(String.self, forKey: .name)
        following =
            switch try members.decode(Word?.self, forKey: .following) {
            case .following?: .following
            case .notFollowing?: .notFollowing
            case .unknown?: .unknown
            case nil: nil
            }
        busy = try members.decode([String].self, forKey: .busy)
        shows = try members.decode(Shows?.self, forKey: .shows)
    }
}

struct AlsoSendCase: Decodable {
    enum Step: Decodable {
        case says(Bool?)
        case set(Bool)
        case sent(Bool?)

        private enum Member: String, CodingKey { case says, set, sent }

        init(from decoder: Decoder) throws {
            // The library leaves out what it does not know.
            let words = try decoder.singleValueContainer().decode([String: Bool?].self)
            guard words.count == 1, let (word, value) = words.first, let member = Member(rawValue: word)
            else { throw Unknown(what: "step") }
            switch (member, value) {
            case (.says, _): self = .says(value)
            case (.sent, _): self = .sent(value)
            case (.set, let value?): self = .set(value)
            case (.set, nil): throw Unknown(what: "choice")
            }
        }
    }

    let name: String
    let steps: [Step]
    /// After each of them.
    let checked: [Bool]

    private enum Member: String, CodingKey, CaseIterable { case name, steps, checked }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        name = try members.decode(String.self, forKey: .name)
        steps = try members.decode([Step].self, forKey: .steps)
        checked = try members.decode([Bool].self, forKey: .checked)
        guard steps.count == checked.count else { throw Unknown(what: "number of steps") }
    }
}

struct ClosedCase: Decodable {
    enum Word: String, Decodable, CaseIterable {
        case threadGone, gone, signedOut

        var reason: RoomClosedReason {
            switch self {
            case .threadGone: .threadGone
            case .gone: .gone
            case .signedOut: .signedOut
            }
        }
    }

    let name: Word
    let key: String
    let room: Bool

    private enum Member: String, CodingKey, CaseIterable { case name, key, room }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        name = try members.decode(Word.self, forKey: .name)
        key = try members.decode(String.self, forKey: .key)
        room = try members.decode(Bool.self, forKey: .room)
    }
}
