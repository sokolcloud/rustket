import RustketCore

/// How the lines of a room stand on screen, told by the list.
public struct RoomLayout: Sendable, Unprinted {
    let number: Int
    let viewing: UInt64
    let standing: TimelineStanding
    let isSettled: Bool
    let list: ListOnScreen

    /// `number` and `viewing`: of the `TimelineView` whose lines are laid out; `isSettled`: by `SettledRule`.
    public init(number: Int, viewing: UInt64, standing: TimelineStanding, isSettled: Bool, list: ListOnScreen) {
        self.number = number
        self.viewing = viewing
        self.standing = standing
        self.isSettled = isSettled
        self.list = list
    }
}

/// Where the list has to go, once for each number.
public struct ScrollTarget: Equatable, Sendable, Unprinted {
    public enum Place: Equatable, Sendable, Unprinted {
        case newest
        /// To the line of this id, by `RevealPlace`; VoiceOver goes there too.
        case line(String)
    }

    public let number: Int
    public let place: Place
    /// The person wants to stand there: VoiceOver goes along. Not after a message of their own: they are still writing.
    public var isAsked = true
}

/// Something to be said by VoiceOver, once for each id.
public struct RoomSaid: Equatable, Sendable, Unprinted {
    public let id: Int
    public let text: LocalizedText
}

/// Where a message is shown that was looked for in its room or in a thread of it.
struct FoundElsewhere: Equatable, Sendable, Unprinted {
    let message: String
    let atMs: Int64
    /// Nil: in the room itself.
    let thread: String?
    /// A reply that has no page of its thread, since threads are off.
    var isOfThread = false
}

/// What a room's reading needs of what is around the room.
struct RoomSurroundings {
    var clock = ModelClock.system
    /// Whether the room's page is on top of everything of the app.
    var isInFront: @MainActor () -> Bool = { false }
    /// No other page lies over the room's.
    var isOnTop: @MainActor () -> Bool = { true }
    /// The room in the list of rooms.
    var row: @MainActor () -> RoomRow? = { nil }
    /// The room's name for a sentence that can stand over another workspace.
    var named: @MainActor (String) -> String = { $0 }
    /// Whether the room is seen has changed, and what follows from it cannot wait.
    var unseen: @MainActor () -> Void = {}
    /// Posts a message.
    var tell: @MainActor (LocalizedText) -> Void = { _ in }
    /// The person writes in the room, or does something with one of its messages. To scroll is not that.
    var goesOn: @MainActor () -> Void = {}
    /// The person has said yes to the deletion of a message, whose edit can be open on another page of the room as well.
    var deletes: @MainActor (String) -> Void = { _ in }
    /// The page has said that its thread is gone, and something of the person's with it.
    var saidLost: @MainActor () -> Void = {}
    /// The thread of this page is gone: what the handles of it that were left would tell of it.
    var lostByLeft: @MainActor () -> LeftEnd? = { nil }
    /// The page of this thread of the room lies over the room's, with nothing over it.
    var isThreadOnTop: @MainActor (String) -> Bool = { _ in false }
    /// The thread is not there any more, and the page is closed: what was typed needs another place.
    var threadIsGone: @MainActor () -> Void = {}
    /// A message that was looked for on this page stands on another one of the same room.
    var elsewhere: @MainActor (FoundElsewhere) -> Void = { _ in }
    /// A person's card, a report or the page for the encryption password lies over the page.
    var isUnderPerson: @MainActor () -> Bool = { false }
    /// How the encryption keys of the account stand.
    var keys: @MainActor () -> KeysNow = { KeysNow(settled: .off) }

    /// For the parts of a room: they are not in front under what lies over it, and what the person does ends what was to
    /// be opened.
    @MainActor
    func watched(_ files: RoomFiles, _ cover: RoomCover) -> RoomSurroundings {
        var around = self
        around.isInFront = { [isInFront] in !cover.isOver && isInFront() }
        around.goesOn = { [goesOn, weak files] in
            files?.goesOn()
            goesOn()
        }
        return around
    }

    /// The room's name stands before the sentence wherever its page is not on top.
    @MainActor
    func tell(_ sentence: LocalizedText, of room: String) { tell(said(sentence, of: room)) }

    /// Nil: no name is known.
    @MainActor
    func said(_ sentence: LocalizedText, of room: String?) -> LocalizedText {
        guard let room, !isOnTop() else { return sentence }
        return L10n.mobile_notice_in_room(room: named(room), text: sentence)
    }
}
