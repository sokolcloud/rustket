import Foundation
import RustketCore

@testable import RustketKit

/// `mobile/rules/threads.json`, read as strictly as the room list's.
struct ThreadsTable: Decodable {
    let opening: [OpeningCase]
    let follow: [NamedKey]
    let bell: [BellCase]
    let alsoSend: [AlsoSendCase]
    let alsoSendTo: [AlsoSendToCase]
    let button: [ButtonCase]
    let filters: [FilterCase]
    let list: [ListCase]
    let closed: [ClosedCase]

    static func read() throws -> ThreadsTable {
        // <repo>/mobile/ios/RustketKitTests/Support/ThreadsTable.swift
        var mobile = URL(fileURLWithPath: #filePath)
        for _ in 0..<4 { mobile.deleteLastPathComponent() }
        let folder = KitFiles.folder("rules", root: mobile, bundleOf: ThreadsTableTests.self)
        return try read(Data(contentsOf: folder.appendingPathComponent("threads.json")))
    }

    static func read(_ data: Data) throws -> ThreadsTable { try JSONDecoder().decode(ThreadsTable.self, from: data) }

    private enum Member: String, CodingKey, CaseIterable {
        case opening, follow, bell, alsoSend, alsoSendTo, button, filters, list, closed
    }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        opening = try members.decode([OpeningCase].self, forKey: .opening)
        follow = try members.decode([NamedKey].self, forKey: .follow)
        bell = try members.decode([BellCase].self, forKey: .bell)
        alsoSend = try members.decode([AlsoSendCase].self, forKey: .alsoSend)
        alsoSendTo = try members.decode([AlsoSendToCase].self, forKey: .alsoSendTo)
        button = try members.decode([ButtonCase].self, forKey: .button)
        filters = try members.decode([FilterCase].self, forKey: .filters)
        list = try members.decode([ListCase].self, forKey: .list)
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
        /// On "Send", with what goes with the message.
        case tap(Bool)
        case sent(Bool?)

        private enum Member: String, CodingKey { case says, set, tap, sent }

        init(from decoder: Decoder) throws {
            // The library leaves out what it does not know.
            let words = try decoder.singleValueContainer().decode([String: Bool?].self)
            guard words.count == 1, let (word, value) = words.first, let member = Member(rawValue: word)
            else { throw Unknown(what: "step") }
            switch (member, value) {
            case (.says, _): self = .says(value)
            case (.sent, _): self = .sent(value)
            case (.set, let value?): self = .set(value)
            case (.tap, let value?): self = .tap(value)
            case (.set, nil), (.tap, nil): throw Unknown(what: "choice")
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

struct AlsoSendToCase: Decodable {
    let name: String
    let kind: RoomKindWord?
    let key: String

    private enum Member: String, CodingKey, CaseIterable { case name, kind, key }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        name = try members.decode(String.self, forKey: .name)
        kind = try members.decode(RoomKindWord?.self, forKey: .kind)
        key = try members.decode(String.self, forKey: .key)
    }
}

enum FilterWord: String, Decodable {
    case all, following, unread

    var filter: ThreadFilter {
        switch self {
        case .all: .all
        case .following: .following
        case .unread: .unread
        }
    }
}

struct FilterCase: Decodable {
    let name: FilterWord
    let key: String

    private enum Member: String, CodingKey, CaseIterable { case name, key }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        name = try members.decode(FilterWord.self, forKey: .name)
        key = try members.decode(String.self, forKey: .key)
    }
}

struct ButtonCase: Decodable {
    /// The kind of an indicator, and the colour of a mark.
    enum Kind: String, Decodable {
        case mention, groupMention, thread, unread, muted

        var variant: BadgeVariant {
            switch self {
            case .mention: .mention
            case .groupMention: .groupMention
            case .thread: .thread
            case .unread: .unread
            case .muted: .muted
            }
        }

        var tone: BadgeTone {
            switch self {
            case .mention: .mention
            case .groupMention: .groupMention
            case .thread: .thread
            case .unread: .unread
            case .muted: .muted
            }
        }
    }

    struct Mark: Decodable {
        let count: UInt64
        let variant: Kind?
        let dot: Bool

        private enum Member: String, CodingKey, CaseIterable { case count, variant, dot }

        init(from decoder: Decoder) throws {
            let members = try decoder.members(Member.self)
            count = try members.decode(UInt64.self, forKey: .count)
            variant = try members.decode(Kind?.self, forKey: .variant)
            dot = try members.decode(Bool.self, forKey: .dot)
        }

        var indicator: Indicator {
            Indicator(count: count, variant: variant?.variant, dot: dot, highlighted: false, marked: false)
        }
    }

    struct Number: Decodable {
        let count: UInt64
        let tone: Kind

        private enum Member: String, CodingKey, CaseIterable { case count, tone }

        init(from decoder: Decoder) throws {
            let members = try decoder.members(Member.self)
            count = try members.decode(UInt64.self, forKey: .count)
            tone = try members.decode(Kind.self, forKey: .tone)
        }
    }

    struct Shows: Decodable {
        let badge: Number?
        let dot: Kind?
        let opens: FilterWord

        private enum Member: String, CodingKey, CaseIterable { case badge, dot, opens }

        init(from decoder: Decoder) throws {
            let members = try decoder.members(Member.self)
            badge = try members.decode(Number?.self, forKey: .badge)
            dot = try members.decode(Kind?.self, forKey: .dot)
            opens = try members.decode(FilterWord.self, forKey: .opens)
        }
    }

    let name: String
    let threads: Bool
    let unread: Int
    let indicator: Mark?
    let shows: Shows?

    private enum Member: String, CodingKey, CaseIterable { case name, threads, unread, indicator, shows }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        name = try members.decode(String.self, forKey: .name)
        threads = try members.decode(Bool.self, forKey: .threads)
        unread = try members.decode(Int.self, forKey: .unread)
        indicator = try members.decode(Mark?.self, forKey: .indicator)
        shows = try members.decode(Shows?.self, forKey: .shows)
    }
}

struct ListCase: Decodable {
    enum Footer: String, Decodable { case none, loading, error, empty, failed }

    struct List: Decodable {
        let rows: Int
        let total: UInt64
        let hasMore, loading, error: Bool

        private enum Member: String, CodingKey, CaseIterable { case rows, total, hasMore, loading, error }

        init(from decoder: Decoder) throws {
            let members = try decoder.members(Member.self)
            rows = try members.decode(Int.self, forKey: .rows)
            total = try members.decode(UInt64.self, forKey: .total)
            hasMore = try members.decode(Bool.self, forKey: .hasMore)
            loading = try members.decode(Bool.self, forKey: .loading)
            error = try members.decode(Bool.self, forKey: .error)
        }

        var snapshot: ThreadListSnapshot {
            ThreadListSnapshot(
                rid: "general", filter: .all, version: 1, rows: (0..<rows).map { Records.threadRow("p\($0)") },
                total: total, hasMore: hasMore, loading: loading,
                error: error ? ErrorInfo(kind: .network, reason: nil) : nil)
        }
    }

    struct Spoken: Decodable {
        let key: String
        let count: Int64?

        private enum Member: String, CodingKey, CaseIterable { case key, count }

        init(from decoder: Decoder) throws {
            let members = try decoder.members(Member.self)
            key = try members.decode(String.self, forKey: .key)
            count = try members.decode(Int64?.self, forKey: .count)
        }
    }

    let name: String
    let state: ThreadListState
    let rows, asksMore: Bool
    let footer: Footer
    let spoken: Spoken?

    private enum Member: String, CodingKey, CaseIterable {
        case name, failed, paging, list, rows, footer, asksMore, spoken
    }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        name = try members.decode(String.self, forKey: .name)
        state = ThreadListState(
            list: try members.decode(List?.self, forKey: .list)?.snapshot,
            failed: try members.decode(Bool.self, forKey: .failed) ? L10n.mobile_error_internal : nil,
            isPaging: try members.decode(Bool.self, forKey: .paging))
        rows = try members.decode(Bool.self, forKey: .rows)
        footer = try members.decode(Footer.self, forKey: .footer)
        asksMore = try members.decode(Bool.self, forKey: .asksMore)
        spoken = try members.decode(Spoken?.self, forKey: .spoken)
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
