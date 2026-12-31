import Foundation
import RustketCore

/// A role of a person as a small mark.
public struct RoleChip: Equatable, Sendable, Unprinted {
    public let id: String
    /// Nil: the app has no word for it.
    let word: LocalizedText?

    public var label: TextLabel { word.map { .localized(text: $0) } ?? .verbatim(text: id) }
}

enum RoleRules {
    static func word(_ id: String) -> LocalizedText? {
        switch id {
        case "owner": return L10n.room_panel_role_owner
        case "moderator": return L10n.room_panel_role_moderator
        case "leader": return L10n.room_panel_role_leader
        case "admin": return L10n.room_panel_role_admin
        case "bot": return L10n.room_panel_role_bot
        case "user": return L10n.room_panel_role_user
        default: return nil
        }
    }

    /// Each once, in this order.
    static func chips(_ first: [String], then: [String] = []) -> [RoleChip] {
        var seen: Set<String> = []
        return (first + then).filter { !FieldRules.trimmed($0).isEmpty && seen.insert($0).inserted }
            .map { RoleChip(id: $0, word: word($0)) }
    }
}

/// The parts of a card, in their order.
public enum CardRow: Hashable, CaseIterable, Sendable {
    case avatar, name, username, status, roles, time, bio, message, actions, report
}

/// What "Message" opens.
enum CardMessage: Equatable, Sendable, Unprinted {
    case room(String)
    /// There is no direct message yet.
    case person(String)
}

/// Why a card was not read.
public struct CardFailure: Equatable, Sendable, Unprinted {
    public let text: LocalizedText
    /// "Retry" stands below it.
    public let offersRetry: Bool
}

enum CardRules {
    private static let minute: Int64 = 60_000

    /// The way of a message's author: their user name is cut for showing.
    static func ofAuthor(_ author: Author) -> String? { author.userId.isEmpty ? nil : author.userId }

    /// Nil: a tap on it opens no card.
    static func ofMention(_ mention: MentionRef, me: String?) -> String? {
        guard mention.kind == .user, !mention.target.isEmpty, !isMe(mention.target, me) else { return nil }
        return mention.target
    }

    static func isMe(_ username: String, _ me: String?) -> Bool {
        me.map { username.caseInsensitiveCompare($0) == .orderedSame } ?? false
    }

    static func message(_ card: UserCard) -> CardMessage? {
        guard !card.isMe, card.canMessage else { return nil }
        if let rid = card.directRid, !rid.isEmpty { return .room(rid) }
        return card.username.isEmpty ? nil : .person(card.username)
    }

    /// Those of the room come first.
    static func roles(_ card: UserCard) -> [RoleChip] { RoleRules.chips(card.roomRoles ?? [], then: card.roles) }

    /// `offers`: something can be done to the person.
    static func rows(_ card: UserCard, offers: Bool) -> [CardRow] {
        CardRow.allCases.filter { row in
            switch row {
            case .avatar, .name, .status: return true
            case .username: return !card.username.isEmpty
            case .roles: return !roles(card).isEmpty
            case .time: return card.utcOffsetMin != nil
            case .bio: return !FieldRules.trimmed(card.bio ?? "").isEmpty
            case .message: return message(card) != nil
            case .actions: return offers
            case .report: return card.canReport
            }
        }
    }

    /// The time of day where the person is, in the form of the phone's times.
    static func localTime(_ nowMs: Int64, offsetMin: Int32?, _ formats: RowFormats) -> String? {
        offsetMin.flatMap { formats.time(nowMs, offsetMs: Int64($0) * minute) }
    }

    /// When it is another one.
    static func nextMinute(_ nowMs: Int64) -> Int64 { nowMs - ((nowMs % minute) + minute) % minute + minute }

    static func failure(_ error: any Error) -> CardFailure {
        switch (error as? FfiError)?.info().kind {
        // A name or an id that the core does not take is nobody's.
        case .refused(.unknownUser), .invalidArgument:
            return CardFailure(text: L10n.mobile_card_unknown_user, offersRetry: false)
        case .refused(.notAllowed): return CardFailure(text: Sentences.inRoom(error), offersRetry: false)
        default: return CardFailure(text: Sentences.inRoom(error), offersRetry: true)
        }
    }

    /// Why no direct message with the person was opened; nil: nothing is to be said.
    static func unopened(_ error: any Error) -> LocalizedText? {
        guard Sentences.worthTelling(error) else { return nil }
        switch (error as? FfiError)?.info().kind {
        case .unknownRoom: return L10n.mobile_find_unknown_room
        case .refused(.other): return L10n.mobile_find_unknown_user
        case .invalidArgument: return L10n.directory_open_failed
        default: return Sentences.inRoom(error)
        }
    }
}

/// A person as their card shows them.
public struct PersonCard: Equatable, Sendable, Unprinted {
    let core: UserCard

    /// Their user name where they have no name.
    public var name: String { core.name.isEmpty ? core.username : core.name }
    /// Without the "@".
    public var username: String { core.username }
    public var handle: String { "@" + core.username }
    public var avatarUrl: String { core.avatarUrl }
    public var letter: String? { AvatarRules.letter(name) }
    public var ground: UInt32 { AvatarRules.ground(name) }
    public var status: PresenceStatus { core.status }
    /// Stands behind the presence.
    public var statusText: String? { core.statusText }
    public var roles: [RoleChip] { CardRules.roles(core) }
    public var bio: String? { core.bio }
    public var isMe: Bool { core.isMe }

    /// "Local time 14:05". It is another one from `nextMinute` on.
    public func localTime(_ now: Date, _ formats: RowFormats) -> LocalizedText? {
        CardRules.localTime(Self.ms(now), offsetMin: core.utcOffsetMin, formats).map {
            L10n.mobile_card_local_time(time: $0)
        }
    }

    public static func nextMinute(after now: Date) -> Date {
        Date(timeIntervalSince1970: Double(CardRules.nextMinute(ms(now))) / 1000)
    }

    private static func ms(_ date: Date) -> Int64 { Int64((date.timeIntervalSince1970 * 1000).rounded(.down)) }
}
