import Foundation
import RustketCore

@testable import RustketKit

/// `mobile/rules/people.json`, read as strictly as the room list's.
struct PeopleTable: Decodable {
    let rows: [CardCase]
    let roles: [RolesCase]
    let time: [LocalTimeCase]
    let message: [CardMessageCase]
    let actions: [ActionCase]
    let offered: [OfferedCase]
    let question: [QuestionCase]
    let memberEnd: [MemberEndCase]
    let blockEnd: [BlockEndCase]
    let reportEnd: [ReportEndCase]
    let fit: [FitCase]
    let left: [LeftCase]
    let sendable: [SendableCase]

    static func data() throws -> Data {
        // <repo>/mobile/ios/RustketKitTests/Support/PeopleTable.swift
        var mobile = URL(fileURLWithPath: #filePath)
        for _ in 0..<4 { mobile.deleteLastPathComponent() }
        let folder = KitFiles.folder("rules", root: mobile, bundleOf: PeopleTableTests.self)
        return try Data(contentsOf: folder.appendingPathComponent("people.json"))
    }

    static func read(_ data: Data? = nil) throws -> PeopleTable {
        try JSONDecoder().decode(PeopleTable.self, from: try data ?? Self.data())
    }

    private enum Member: String, CodingKey, CaseIterable {
        case rows, roles, time, message, actions, offered, question, memberEnd, blockEnd, reportEnd, fit, left, sendable
    }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        rows = try members.decode([CardCase].self, forKey: .rows)
        roles = try members.decode([RolesCase].self, forKey: .roles)
        time = try members.decode([LocalTimeCase].self, forKey: .time)
        message = try members.decode([CardMessageCase].self, forKey: .message)
        actions = try members.decode([ActionCase].self, forKey: .actions)
        offered = try members.decode([OfferedCase].self, forKey: .offered)
        question = try members.decode([QuestionCase].self, forKey: .question)
        memberEnd = try members.decode([MemberEndCase].self, forKey: .memberEnd)
        blockEnd = try members.decode([BlockEndCase].self, forKey: .blockEnd)
        reportEnd = try members.decode([ReportEndCase].self, forKey: .reportEnd)
        fit = try members.decode([FitCase].self, forKey: .fit)
        left = try members.decode([LeftCase].self, forKey: .left)
        sendable = try members.decode([SendableCase].self, forKey: .sendable)
    }
}

// Words

enum MemberWord: String, Decodable, CaseIterable {
    case setOwner, removeOwner, setModerator, removeModerator, setLeader, removeLeader, mute, unmute, remove
    case ignore, unignore, block, unblock

    var action: MemberAction {
        switch self {
        case .setOwner: .setOwner
        case .removeOwner: .removeOwner
        case .setModerator: .setModerator
        case .removeModerator: .removeModerator
        case .setLeader: .setLeader
        case .removeLeader: .removeLeader
        case .mute: .mute
        case .unmute: .unmute
        case .remove: .remove
        case .ignore: .ignore
        case .unignore: .unignore
        case .block: .block
        case .unblock: .unblock
        }
    }
}

private enum RowWord: String, Decodable {
    case avatar, name, username, status, roles, time, bio, message, actions, report

    var row: CardRow {
        switch self {
        case .avatar: .avatar
        case .name: .name
        case .username: .username
        case .status: .status
        case .roles: .roles
        case .time: .time
        case .bio: .bio
        case .message: .message
        case .actions: .actions
        case .report: .report
        }
    }
}

private enum BlockWord: String, Decodable {
    case notOffered, block, unblock

    var action: BlockAction {
        switch self {
        case .notOffered: .notOffered
        case .block: .block
        case .unblock: .unblock
        }
    }
}

/// An error of the core by the table's word.
struct ErrorCase: Decodable, CustomStringConvertible {
    let error: FfiError
    let word: String
    var description: String { word }

    private enum Refused: String, CodingKey, CaseIterable { case refused }
    private enum Limited: String, CodingKey, CaseIterable { case rateLimited }
    private enum Why: String, Decodable { case notAllowed, noChange, unknownUser, lastOwner, notInRoom, messageGone }

    /// Every kind without a value.
    static let words: [String: FfiError] = [
        "internal": .Internal(reason: "x"), "invalidArgument": .InvalidArgument(reason: "x"),
        "unsupported": .Unsupported(reason: "x"), "notInitialized": .NotInitialized(reason: "x"),
        "invalidUrl": .InvalidUrl(reason: "x"), "network": .Network(reason: "x"), "timeout": .Timeout,
        "tls": .Tls(reason: "x"), "notRocketChat": .NotRocketChat, "twoFactorInvalid": .TwoFactorInvalid,
        "server": .Server(reason: "x"), "noLoginInProgress": .NoLoginInProgress, "notSignedIn": .NotSignedIn,
        "notConnected": .NotConnected, "unknownServer": .UnknownServer, "unknownRoom": .UnknownRoom,
        "encryptionRequired": .EncryptionRequired, "cancelled": .Cancelled, "accountStopped": .AccountStopped,
        "cleartextNotAllowed": .CleartextNotAllowed(reason: "x"),
    ]

    init(from decoder: Decoder) throws {
        if let word = try decoder.word(String.self) {
            guard let error = Self.words[word] else { throw Unknown(what: "error") }
            (self.error, self.word) = (error, word)
        } else if let refused = try? decoder.members(Refused.self) {
            word = "refused"
            switch try refused.decode(Why.self, forKey: .refused) {
            case .notAllowed: error = .Refused(refusal: .notAllowed)
            case .noChange: error = .Refused(refusal: .noChange)
            case .unknownUser: error = .Refused(refusal: .unknownUser)
            case .lastOwner: error = .Refused(refusal: .lastOwner)
            case .notInRoom: error = .Refused(refusal: .notInRoom)
            case .messageGone: error = .Refused(refusal: .messageGone)
            }
        } else {
            word = "rateLimited"
            let wait = try decoder.members(Limited.self).decode(UInt64?.self, forKey: .rateLimited)
            error = .RateLimited(retryAfterMs: wait)
        }
    }
}

// Cases

struct CardCase: Decodable {
    let name: String
    let card: UserCard
    let actions: Bool
    let shows: [CardRow]

    private enum Member: String, CodingKey, CaseIterable { case name, card, message, actions, report, shows }
    private enum Part: String, CodingKey, CaseIterable {
        case name, username, statusText, roles, roomRoles, offsetMin, bio
    }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        name = try members.decode(String.self, forKey: .name)
        actions = try members.decode(Bool.self, forKey: .actions)
        shows = try members.decode([RowWord].self, forKey: .shows).map(\.row)
        let part = try members.superDecoder(forKey: .card).members(Part.self)
        card = PeopleRecords.card(
            username: try part.decode(String.self, forKey: .username),
            name: try part.decode(String.self, forKey: .name),
            statusText: try part.decode(String?.self, forKey: .statusText),
            roles: try part.decode([String].self, forKey: .roles),
            roomRoles: try part.decode([String]?.self, forKey: .roomRoles),
            bio: try part.decode(String?.self, forKey: .bio),
            offsetMin: try part.decode(Int32?.self, forKey: .offsetMin),
            member: actions ? PeopleRecords.member(remove: true) : nil,
            canMessage: try members.decode(Bool.self, forKey: .message),
            canReport: try members.decode(Bool.self, forKey: .report))
    }
}

struct RolesCase: Decodable {
    let name: String
    let card: UserCard
    let shows: [Shown]

    struct Shown: Decodable, Equatable {
        let id: String
        let key: String?

        private enum Member: String, CodingKey, CaseIterable { case id, key }

        init(_ chip: RoleChip) { (id, key) = (chip.id, chip.word?.key) }

        init(from decoder: Decoder) throws {
            let members = try decoder.members(Member.self)
            id = try members.decode(String.self, forKey: .id)
            key = try members.decode(String?.self, forKey: .key)
        }
    }

    private enum Member: String, CodingKey, CaseIterable { case name, roomRoles, roles, shows }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        name = try members.decode(String.self, forKey: .name)
        card = PeopleRecords.card(
            roles: try members.decode([String].self, forKey: .roles),
            roomRoles: try members.decode([String]?.self, forKey: .roomRoles))
        shows = try members.decode([Shown].self, forKey: .shows)
    }
}

struct LocalTimeCase: Decodable {
    let name: String
    let nowMs: Int64
    let offsetMin: Int32?
    let shows: String?

    private enum Member: String, CodingKey, CaseIterable { case name, now, offsetMin, shows }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        name = try members.decode(String.self, forKey: .name)
        nowMs = Int64(try moment(members.decode(String.self, forKey: .now)).timeIntervalSince1970 * 1000)
        offsetMin = try members.decode(Int32?.self, forKey: .offsetMin)
        shows = try members.decode(String?.self, forKey: .shows)
    }
}

struct CardMessageCase: Decodable {
    let name: String
    let card: UserCard
    let opens: CardMessage?

    private enum Member: String, CodingKey, CaseIterable { case name, isMe, canMessage, directRid, username, opens }
    private enum Room: String, CodingKey, CaseIterable { case room }
    private enum User: String, CodingKey, CaseIterable { case user }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        name = try members.decode(String.self, forKey: .name)
        card = PeopleRecords.card(
            username: try members.decode(String.self, forKey: .username),
            isMe: try members.decode(Bool.self, forKey: .isMe),
            direct: try members.decode(String?.self, forKey: .directRid),
            canMessage: try members.decode(Bool.self, forKey: .canMessage))
        if try members.decodeNil(forKey: .opens) {
            opens = nil
            return
        }
        let to = try members.superDecoder(forKey: .opens)
        if let room = try? to.members(Room.self) {
            opens = .room(try room.decode(String.self, forKey: .room))
        } else {
            opens = .person(try to.members(User.self).decode(String.self, forKey: .user))
        }
    }
}

struct ActionCase: Decodable {
    let action: MemberWord
    let label, inTeam, done: String
    let destructive: Bool

    private enum Member: String, CodingKey, CaseIterable { case name, label, inTeam, destructive, done }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        action = try members.decode(MemberWord.self, forKey: .name)
        label = try members.decode(String.self, forKey: .label)
        inTeam = try members.decode(String.self, forKey: .inTeam)
        destructive = try members.decode(Bool.self, forKey: .destructive)
        done = try members.decode(String.self, forKey: .done)
    }
}

struct OfferedCase: Decodable {
    let name: String
    let room, gone: Bool
    let card: UserCard
    let actions: [MemberWord]

    private enum Member: String, CodingKey, CaseIterable { case name, room, gone, member, block, blocking, actions }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        name = try members.decode(String.self, forKey: .name)
        room = try members.decode(Bool.self, forKey: .room)
        gone = try members.decode(Bool.self, forKey: .gone)
        card = PeopleRecords.card(
            member: try members.decode(Offers?.self, forKey: .member)?.member,
            block: try members.decode(BlockWord.self, forKey: .block).action,
            blocking: try members.decode(BlockWord.self, forKey: .blocking).action)
        actions = try members.decode([MemberWord].self, forKey: .actions)
    }

    private struct Offers: Decodable {
        let member: MemberActions

        private enum Member: String, CodingKey, CaseIterable { case owner, moderator, leader, mute, remove, ignore }
        private enum Role: String, Decodable {
            case notOffered, set, remove

            var action: RoleAction {
                switch self {
                case .notOffered: .notOffered
                case .set: .set
                case .remove: .remove
                }
            }
        }
        private enum Mute: String, Decodable { case notOffered, mute, unmute, either }
        private enum Ignore: String, Decodable { case notOffered, ignore, unignore }

        init(from decoder: Decoder) throws {
            let members = try decoder.members(Member.self)
            let mute: MuteAction =
                switch try members.decode(Mute.self, forKey: .mute) {
                case .notOffered: .notOffered
                case .mute: .mute
                case .unmute: .unmute
                case .either: .either
                }
            let ignore: IgnoreAction =
                switch try members.decode(Ignore.self, forKey: .ignore) {
                case .notOffered: .notOffered
                case .ignore: .ignore
                case .unignore: .unignore
                }
            member = PeopleRecords.member(
                owner: try members.decode(Role.self, forKey: .owner).action,
                moderator: try members.decode(Role.self, forKey: .moderator).action,
                leader: try members.decode(Role.self, forKey: .leader).action, mute: mute,
                remove: try members.decode(Bool.self, forKey: .remove), ignore: ignore)
        }
    }
}

struct QuestionCase: Decodable {
    let name: String
    let action: MemberWord
    let direct, ignores: Bool
    let asks, noName: String?

    private enum Member: String, CodingKey, CaseIterable { case name, action, direct, ignores, asks, noName }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        name = try members.decode(String.self, forKey: .name)
        action = try members.decode(MemberWord.self, forKey: .action)
        direct = try members.decode(Bool.self, forKey: .direct)
        ignores = try members.decode(Bool.self, forKey: .ignores)
        asks = try members.decode(String?.self, forKey: .asks)
        noName = try members.decode(String?.self, forKey: .noName)
    }
}

struct MemberEndCase: Decodable {
    let name: String
    let action: MemberWord
    let errors: [ErrorCase]
    let says: String
    let error, readAgain, actionsGone, membersChanged: Bool

    private enum Member: String, CodingKey, CaseIterable {
        case name, action, errors, says, error, readAgain, actionsGone, membersChanged
    }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        name = try members.decode(String.self, forKey: .name)
        action = try members.decode(MemberWord.self, forKey: .action)
        errors = try members.decode([ErrorCase].self, forKey: .errors)
        says = try members.decode(String.self, forKey: .says)
        error = try members.decode(Bool.self, forKey: .error)
        readAgain = try members.decode(Bool.self, forKey: .readAgain)
        actionsGone = try members.decode(Bool.self, forKey: .actionsGone)
        membersChanged = try members.decode(Bool.self, forKey: .membersChanged)
    }
}

struct BlockEndCase: Decodable {
    let name: String
    let action: MemberWord
    let outcome: Outcome?
    let errors: [ErrorCase]
    let says: String
    let why, shown: String?
    let error, readAgain, tell: Bool

    struct Outcome: Decodable {
        let ignore: BlockIgnore
        let failed: [ErrorCase]

        private enum Member: String, CodingKey, CaseIterable { case ignore, failed }
        private enum Ignore: String, Decodable { case notAsked, ignored, refused }

        init(from decoder: Decoder) throws {
            let members = try decoder.members(Member.self)
            switch try members.decode(Ignore.self, forKey: .ignore) {
            case .notAsked: ignore = .notAsked
            case .ignored: ignore = .ignored
            case .refused: ignore = .refused
            }
            failed = try members.decode([ErrorCase].self, forKey: .failed)
        }
    }

    private enum Member: String, CodingKey, CaseIterable {
        case name, action, outcome, errors, says, why, shown, error, readAgain, tell
    }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        name = try members.decode(String.self, forKey: .name)
        action = try members.decode(MemberWord.self, forKey: .action)
        outcome = try members.decode(Outcome?.self, forKey: .outcome)
        errors = try members.decode([ErrorCase].self, forKey: .errors)
        says = try members.decode(String.self, forKey: .says)
        why = try members.decode(String?.self, forKey: .why)
        shown = try members.decode(String?.self, forKey: .shown)
        error = try members.decode(Bool.self, forKey: .error)
        readAgain = try members.decode(Bool.self, forKey: .readAgain)
        tell = try members.decode(Bool.self, forKey: .tell)
        guard outcome == nil || errors.isEmpty else { throw Unknown(what: "end of a block") }
    }
}

struct ReportEndCase: Decodable {
    let name: String
    let about: About
    let errors: [ErrorCase]
    let says, later: String
    let failed, why: String?
    let sendable, closes, unsure: Bool

    enum About: String, Decodable { case message, author, user }

    private enum Member: String, CodingKey, CaseIterable {
        case name, about, errors, sendable, says, failed, why, closes, unsure, later
    }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        name = try members.decode(String.self, forKey: .name)
        about = try members.decode(About.self, forKey: .about)
        errors = try members.decode([ErrorCase].self, forKey: .errors)
        sendable = try members.decode(Bool.self, forKey: .sendable)
        says = try members.decode(String.self, forKey: .says)
        failed = try members.decode(String?.self, forKey: .failed)
        why = try members.decode(String?.self, forKey: .why)
        closes = try members.decode(Bool.self, forKey: .closes)
        unsure = try members.decode(Bool.self, forKey: .unsure)
        later = try members.decode(String.self, forKey: .later)
    }
}

struct FitCase: Decodable {
    let name, old, new, text: String
    let max: Int
    let cursor: String?

    private enum Member: String, CodingKey, CaseIterable { case name, old, new, max, text, cursor }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        name = try members.decode(String.self, forKey: .name)
        old = try members.decode(String.self, forKey: .old)
        new = try members.decode(String.self, forKey: .new)
        max = try members.decode(Int.self, forKey: .max)
        text = try members.decode(String.self, forKey: .text)
        cursor = try members.decode(String?.self, forKey: .cursor)
    }
}

struct LeftCase: Decodable {
    let name, text: String
    let max: Int
    let left: Int?

    private enum Member: String, CodingKey, CaseIterable { case name, text, times, max, left }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        name = try members.decode(String.self, forKey: .name)
        text = String(
            repeating: try members.decode(String.self, forKey: .text),
            count: try members.decode(Int.self, forKey: .times))
        max = try members.decode(Int.self, forKey: .max)
        left = try members.decode(Int?.self, forKey: .left)
    }
}

struct SendableCase: Decodable {
    let name, text: String
    let max: Int
    let takes: Bool

    private enum Member: String, CodingKey, CaseIterable { case name, text, max, takes }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        name = try members.decode(String.self, forKey: .name)
        text = try members.decode(String.self, forKey: .text)
        max = try members.decode(Int.self, forKey: .max)
        takes = try members.decode(Bool.self, forKey: .takes)
    }
}
