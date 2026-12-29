import Observation
import RustketCore

/// What an open room needs for writing: the composer, which outlives it, and what the person does with the messages
/// of theirs that did not go out.
@MainActor
@Observable
public final class RoomWriting {
    public let composer: ComposerModel
    /// The edit of a message. While it is open the field, the note over it and the button are its own (`RoomField`).
    public let edit: MessageEdit
    public private(set) var said: WritingSaid?
    /// The yes to the question is under way: its button waits.
    public private(set) var isAgreeing = false

    /// The tap on "Send" has taken a message.
    @ObservationIgnored var taken: @MainActor () -> Void = {}
    /// Of the room's model, for the older pages: as for `UnreadJump`.
    @ObservationIgnored var timeline: @MainActor () -> TimelineSnapshot? = { nil }
    @ObservationIgnored var page: @MainActor (@escaping @MainActor (UnreadJump.Page) -> Void) -> Void = { $0(.none) }
    @ObservationIgnored private let line: OutLine
    @ObservationIgnored private let texts: RoomTexts
    @ObservationIgnored private let around: RoomSurroundings
    @ObservationIgnored private let tracker: CallTracker
    @ObservationIgnored private let log: @Sendable (String) -> Void
    /// Nil until the room is open and once it is not.
    @ObservationIgnored private var exit: RoomExit?
    @ObservationIgnored private var newest: TimelineSnapshot?
    /// Of the room when the core ended it.
    @ObservationIgnored private var lastHeader: RoomHeader?
    @ObservationIgnored private var failures = FailedSaid()
    @ObservationIgnored private var sayings = 0
    /// The rows are looked at also while nobody sees them; what is to be told of that then.
    @ObservationIgnored private var unseen = FailedSaid()
    @ObservationIgnored private var untold: LeftEnd?

    init(
        _ desk: Composers.Desk, around: RoomSurroundings, tracker: CallTracker,
        log: @escaping @Sendable (String) -> Void
    ) {
        (composer, edit, line, texts) = (desk.composer, desk.edit, desk.line, desk.texts)
        self.around = around
        self.tracker = tracker
        self.log = log
        // The composer outlives this.
        composer.acted = { [weak self] in self?.around.goesOn() }
    }

    /// Of a row that is drawn with its buttons: its "Retry" or "Send now" was tapped, and what became of that is not
    /// drawn yet. A ring stands in their place.
    public func isRetrying(_ id: String) -> Bool { line.hasRing(id) }

    public func retry(_ id: String) {
        around.goesOn()
        exit?.retry(id)
    }

    /// Asks nothing. One that is on its way may still arrive.
    public func discard(_ id: String) {
        around.goesOn()
        if exit?.discard(id) == true { say(L10n.mobile_room_discarded) }
    }

    /// The yes to the question of `ComposerLine.question(why)`. It sends nothing: what was typed stays, and goes out by
    /// the next tap.
    public func agree(_ why: UnencryptedReason) {
        around.goesOn()
        guard let exit, !isAgreeing else { return }
        isAgreeing = true
        Task {
            do {
                try await exit.agree(why)
            } catch {
                refused(error, exit)
            }
            isAgreeing = false
        }
    }

    private func refused(_ error: any Error, _ exit: RoomExit) {
        // The header says what holds now; and whoever has left is not told of it.
        guard !(error is NotAsked), self.exit === exit, !exit.isClosed else { return }
        switch (error as? FfiError)?.info().kind {
        // The page is about to close and says it itself.
        case .unknownRoom, .notSignedIn, .accountStopped, .cancelled: return
        default: break
        }
        log("unencrypted writing refused: \(ErrorName.of(error))")
        around.tell(Sentences.inRoom(error))
    }

    // From the room's model

    func begin(_ calls: any RoomCalls, _ opened: RoomExit? = nil) {
        let exit = opened ?? RoomExit(calls, line: line, tracker: tracker, log: log)
        exit.page = RoomExit.Page(
            tell: around.tell,
            taken: { [weak self] in self?.taken() },
            sent: { [weak self] in self?.say(L10n.mobile_room_sending) },
            retried: { [weak self] in
                self?.failures.retried($0, before: $1, after: $2)
                self?.unseen.retried($0, before: $1, after: $2)
                self?.lookForMissed()
                self?.sayFailures()
            },
            cameBack: { [weak self] in self?.missed($0) },
            changed: { [weak self] in self?.tellMissed() },
            older: QuotePages(
                clock: around.clock,
                timeline: timeline,
                page: page))
        self.exit = exit
        composer.open(exit)
        texts.open(
            calls, tracker: tracker, cameBack: { [weak self] in self?.cameBack($0) },
            room: { [weak exit] in exit?.snapshot() })
    }

    func take(_ room: TimelineSnapshot) {
        newest = room
        lookForMissed()
        exit?.take(room)
        tellMissed()
        texts.look(room)
        composer.saw(room.header)
        sayFailures()
    }

    /// `timeline` answers with another one now.
    func timelineChanged() { exit?.page?.older?.changed() }

    /// The page shows this timeline now.
    func drew(_ room: TimelineSnapshot) { line.drew(room) }

    /// Whether the room is before the person's eyes may have changed.
    func refresh() {
        sayFailures()
        tellMissed()
    }

    /// The core has ended the room. A message that has arrived by its last timeline does not go with it.
    func ended(isGone: Bool) {
        if isGone { lastHeader = exit?.snapshot().header }
        exit?.ended(isGone: isGone)
    }

    /// As the core has it now, or had it when it ended the room; nil: the room was not open.
    func headerNow() -> RoomHeader? { exit?.snapshot().header ?? lastHeader }

    /// Or something is to be told still.
    func isWaitedFor() -> Bool { untold != nil || exit?.isWaitedFor() ?? false }

    /// Gives the way out away with the room.
    func handOver() -> RoomExit? {
        guard let exit else { return nil }
        // While the handle still takes the draft.
        texts.close()
        composer.leave(exit)
        self.exit = nil
        exit.untold = untold
        (newest, untold) = (nil, nil)
        exit.page = nil
        return exit
    }

    func end() { handOver()?.close() }

    // While nobody sees the room

    /// A text of the room is in the field again, of an earlier handle or from before.
    func cameBack(_ end: LeftEnd) {
        missed(end)
        tellMissed()
    }

    private func missed(_ end: LeftEnd) { if !isSeen { untold = LeftEnd.worse(untold, end) } }

    /// The list says it of those that go out by themselves.
    private func lookForMissed() {
        guard let newest else { return }
        for row in unseen.next(newest) where row.isFailed { missed(row.maybeSent ? .maybeSent : .notSent) }
    }

    private var isSeen: Bool { around.isOnTop() && around.isInFront() }

    /// As of a room that was left (`LeftRooms`): once nothing of it is on its way, by one message. On top, but in the
    /// background or under a question, it is not known yet whether the person will see it.
    private func tellMissed() {
        if isSeen { untold = nil }
        guard let end = untold, !line.isBusy, !around.isOnTop(), let newest else { return }
        untold = nil
        around.tell(end.text(around.named(newest.header.name)))
    }

    // By ear

    /// While nobody looks they wait, but for those that were there from the start.
    private func sayFailures() {
        guard let newest, !failures.hasBegun || around.isInFront() else { return }
        let unsent = failures.next(newest)
        guard let next = WritingSaid(id: sayings + 1, unsent: unsent, in: newest.header) else { return }
        sayings += 1
        said = next
    }

    /// The person has chosen a message to be quoted.
    func quoted(_ text: LocalizedText) { say(text) }

    private func say(_ text: LocalizedText) {
        guard around.isInFront() else { return }
        sayings += 1
        said = WritingSaid(id: sayings, text)
    }
}

extension RoomWriting: CustomReflectable {
    /// `dump` would print the messages.
    public nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
