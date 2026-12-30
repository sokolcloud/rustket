import Foundation
import RustketCore

/// What `FakeAccount` and `FakeRoom` answer about people. No name, id or text of it is printed.
final class FakePeople: @unchecked Sendable {
    enum Call: Equatable, Sendable {
        case card(UserRef, String?)
        case block(String, String, String?, Bool)
        case member(String, String, MemberAction)
        case reportUser(String)
        case reportMessage(String)
        case reportAuthor(String)
        case open(String)
    }

    private let lock = NSLock()
    private var made: [Call] = []
    private var given: [String] = []
    private var cardAnswer: (@Sendable (_ who: UserRef) async throws -> UserCard)?
    private var blockAnswer: (@Sendable (_ on: Bool) async throws -> BlockOutcome)?
    private var memberAnswer: (@Sendable (_ action: MemberAction) async throws -> Void)?
    private var reportAnswer: (@Sendable () async throws -> Void)?
    private var openAnswer: (@Sendable (_ username: String) async throws -> TimelineSnapshot)?

    var calls: [Call] { lock.withLock { made } }
    var cards: Int { calls.filter { if case .card = $0 { true } else { false } }.count }
    /// What was asked for beside the cards.
    var deeds: [Call] { calls.filter { if case .card = $0 { false } else { true } } }
    /// The texts of the reports, also of those that were refused.
    var texts: [String] { lock.withLock { given } }

    /// Without an answer nobody is known.
    func onCard(_ answer: @escaping @Sendable (_ who: UserRef) async throws -> UserCard) {
        lock.withLock { cardAnswer = answer }
    }

    func shows(_ card: UserCard) { onCard { _ in card } }

    /// Without an answer all is done, and nothing was ignored.
    func onBlock(_ answer: @escaping @Sendable (_ on: Bool) async throws -> BlockOutcome) {
        lock.withLock { blockAnswer = answer }
    }

    func onMember(_ answer: @escaping @Sendable (_ action: MemberAction) async throws -> Void) {
        lock.withLock { memberAnswer = answer }
    }

    func onReport(_ answer: @escaping @Sendable () async throws -> Void) { lock.withLock { reportAnswer = answer } }

    /// Without an answer nobody has this user name.
    func onOpen(_ answer: @escaping @Sendable (_ username: String) async throws -> TimelineSnapshot) {
        lock.withLock { openAnswer = answer }
    }

    private func note<T>(_ call: Call, _ text: String? = nil, _ answer: () -> T) -> T {
        lock.withLock {
            made.append(call)
            if let text { given.append(text) }
            return answer()
        }
    }

    func card(_ who: UserRef, _ rid: String?) async throws -> UserCard {
        guard let answer = note(.card(who, rid), nil, { cardAnswer }) else {
            throw FfiError.Refused(refusal: .unknownUser)
        }
        return try await answer(who)
    }

    func block(_ id: String, _ username: String, _ rid: String?, _ on: Bool) async throws -> BlockOutcome {
        try await note(.block(id, username, rid, on), nil, { blockAnswer })?(on)
            ?? BlockOutcome(ignore: .notAsked, failed: nil)
    }

    func member(_ id: String, _ username: String, _ action: MemberAction) async throws {
        try await note(.member(id, username, action), nil, { memberAnswer })?(action)
    }

    func report(_ call: Call, _ text: String) async throws { try await note(call, text, { reportAnswer })?() }

    func open(_ username: String) async throws -> TimelineSnapshot {
        guard let answer = note(.open(username), nil, { openAnswer }) else { throw FfiError.Refused(refusal: .other) }
        return try await answer(username)
    }
}

extension FakePeople: CustomReflectable {
    var customMirror: Mirror { Mirror(self, children: [:]) }
}

extension FakePeople.Call: CustomStringConvertible {
    var description: String {
        switch self {
        case .card: "a card"
        case .block(_, _, _, let on): on ? "a block" : "an unblock"
        case .member(_, _, let action): "\(action)"
        case .reportUser: "a report of a person"
        case .reportMessage: "a report of a message"
        case .reportAuthor: "a report of an author"
        case .open: "a direct message"
        }
    }
}

enum PeopleRecords {
    static let none = MemberActions(
        owner: .notOffered, moderator: .notOffered, leader: .notOffered, mute: .notOffered, remove: false,
        ignore: .notOffered)
    static let everything = member(
        owner: .set, moderator: .remove, leader: .set, mute: .mute, remove: true, ignore: .ignore)

    static func member(
        owner: RoleAction = .notOffered, moderator: RoleAction = .notOffered, leader: RoleAction = .notOffered,
        mute: MuteAction = .notOffered, remove: Bool = false, ignore: IgnoreAction = .notOffered
    ) -> MemberActions {
        MemberActions(owner: owner, moderator: moderator, leader: leader, mute: mute, remove: remove, ignore: ignore)
    }

    static func card(
        _ id: String = "u-bob", username: String = "bob", name: String = "Bob", statusText: String? = nil,
        roles: [String] = [], roomRoles: [String]? = nil, bio: String? = nil, offsetMin: Int32? = nil,
        member: MemberActions? = nil, isMe: Bool = false, direct: String? = nil, canMessage: Bool = true,
        block: BlockAction = .notOffered, canReport: Bool = false, blocking: BlockAction = .notOffered,
        ignores: Bool = false
    ) -> UserCard {
        UserCard(
            userId: id, username: username, name: name, avatarUrl: "https://a.example.com/avatar/\(username)",
            status: .online, statusText: statusText, roles: roles, roomRoles: roomRoles, bio: bio,
            utcOffsetMin: offsetMin, member: member, isMe: isMe, directRid: direct, canMessage: canMessage,
            block: block, canReport: canReport, blocking: Blocking(action: blocking, ignores: ignores))
    }
}
