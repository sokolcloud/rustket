import Foundation
import RustketCore

@testable import RustketKit

// What of `mobile/rules/reading.json` is about unread messages.

struct VisibleCase: Decodable {
    let name: String
    let top, bottom: CGFloat
    let lines: [Line]
    let shown: [String]

    struct Line: Decodable {
        /// Nil: no message.
        let id: String?
        let y, height: CGFloat

        private enum Member: String, CodingKey, CaseIterable { case id, y, height }

        init(from decoder: Decoder) throws {
            let members = try decoder.members(Member.self)
            id = try members.decode(String?.self, forKey: .id)
            y = try members.decode(CGFloat.self, forKey: .y)
            height = try members.decode(CGFloat.self, forKey: .height)
        }
    }

    private enum Member: String, CodingKey, CaseIterable { case name, top, bottom, lines, shown }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        name = try members.decode(String.self, forKey: .name)
        top = try members.decode(CGFloat.self, forKey: .top)
        bottom = try members.decode(CGFloat.self, forKey: .bottom)
        lines = try members.decode([Line].self, forKey: .lines)
        shown = try members.decode([String].self, forKey: .shown)
    }
}

private enum ReadingWord: String, Decodable {
    case notWaiting, firstUnread, olderMessages, catchingUp, askingServer

    var value: RoomReading {
        switch self {
        case .notWaiting: .notWaiting
        case .firstUnread: .firstUnread
        case .olderMessages: .olderMessages
        case .catchingUp: .catchingUp
        case .askingServer: .askingServer
        }
    }
}

struct BarCase: Decodable {
    let name: String
    let kind: RoomKind?
    let count: UInt64
    let facts: UnreadBarRules.Facts
    let shows: Shows?

    struct Shows: Decodable, Equatable {
        let count: Int64?
        let canJump: Bool

        private enum Member: String, CodingKey, CaseIterable { case count, canJump }

        init(_ bar: UnreadBar) {
            count = bar.count
            canJump = bar.canJump
        }

        init(from decoder: Decoder) throws {
            let members = try decoder.members(Member.self)
            count = try members.decode(Int64?.self, forKey: .count)
            canJump = try members.decode(Bool.self, forKey: .canJump)
        }
    }

    private enum Kind: String, Decodable {
        case channel, `private`, direct, groupDirect, discussion, team, omnichannel

        var value: RoomKind {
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

    private enum Member: String, CodingKey, CaseIterable {
        case name, kind, count, reading, hasFirst, visible, loadingBefore, firstPageLoaded, savedRows, firstBelow
        case firstShown, waitedLong, shows
    }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        func flag(_ member: Member) throws -> Bool { try members.decode(Bool.self, forKey: member) }
        name = try members.decode(String.self, forKey: .name)
        kind = try members.decode(Kind?.self, forKey: .kind)?.value
        count = try members.decode(UInt64.self, forKey: .count)
        facts = UnreadBarRules.Facts(
            reading: try members.decode(ReadingWord.self, forKey: .reading).value, hasFirst: try flag(.hasFirst),
            isVisible: try flag(.visible), loadingBefore: try flag(.loadingBefore),
            firstPageLoaded: try flag(.firstPageLoaded), savedRows: try flag(.savedRows),
            firstBelow: try flag(.firstBelow), firstShown: try flag(.firstShown), waitedLong: try flag(.waitedLong))
        shows = try members.decode(Shows?.self, forKey: .shows)
    }
}

struct JumpCase: Decodable {
    let name: String
    let timeline: TimelineSnapshot
    let then: JumpRules.Step

    private enum Member: String, CodingKey, CaseIterable { case name, reading, hasMoreBefore, rows, first, then }
    private enum Word: String, Decodable { case loadOlder, oldest }
    private enum Scroll: String, CodingKey, CaseIterable { case scrollTo }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        name = try members.decode(String.self, forKey: .name)
        timeline = Records.timeline(
            try members.decode([String].self, forKey: .rows).map { Records.message($0) },
            more: try members.decode(Bool.self, forKey: .hasMoreBefore),
            reading: try members.decode(ReadingWord.self, forKey: .reading).value,
            first: try members.decode(String?.self, forKey: .first))
        let then = try members.superDecoder(forKey: .then)
        switch try then.word(Word.self) {
        case .loadOlder?: self.then = .loadOlder
        case .oldest?: self.then = .oldest
        case nil: self.then = .scroll(to: try then.members(Scroll.self).decode(String.self, forKey: .scrollTo))
        }
    }
}

struct BelowCase: Decodable {
    let name: String
    let rows: [MessageRow]
    let seen: String?
    let count: Int

    private struct Row: Decodable {
        let row: MessageRow

        private enum Member: String, CodingKey, CaseIterable { case id, mine, delivery }
        private enum Word: String, Decodable { case sent, sending, failed }

        init(from decoder: Decoder) throws {
            let members = try decoder.members(Member.self)
            let delivery: Delivery
            switch try members.decode(Word.self, forKey: .delivery) {
            case .sent: delivery = .sent
            case .sending: delivery = .sending
            case .failed: delivery = .failed(error: ErrorInfo(kind: .notConnected, reason: nil))
            }
            row = Records.message(
                try members.decode(String.self, forKey: .id), mine: try members.decode(Bool.self, forKey: .mine),
                delivery: delivery)
        }
    }

    private enum Member: String, CodingKey, CaseIterable { case name, rows, seen, count }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        name = try members.decode(String.self, forKey: .name)
        rows = try members.decode([Row].self, forKey: .rows).map(\.row)
        seen = try members.decode(String?.self, forKey: .seen)
        count = try members.decode(Int.self, forKey: .count)
    }
}
