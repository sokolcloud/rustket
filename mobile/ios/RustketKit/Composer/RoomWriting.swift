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
    /// The button beside the field takes no tap until then: whatever a second tap was meant for is not there any more, or
    /// says why it was not done. Nil: it takes one.
    public private(set) var restsUntil: ContinuousClock.Instant?
    @ObservationIgnored private var rest: Task<Void, Never>?
    /// The person has come here to write, or has chosen a message to answer to: the field is to have the focus once it
    /// can. `fieldHasFocus()` ends it, and so does what stands in the field's place or comes over the messages, another
    /// page and the background.
    public private(set) var wantsField = false

    /// The tap on "Send" has taken a message.
    @ObservationIgnored var taken: @MainActor () -> Void = {}
    /// A row is to be drawn otherwise, without another timeline.
    @ObservationIgnored var rowsChanged: @MainActor () -> Void = {}
    /// Of the room's model, for the older pages: as for `UnreadJump`.
    @ObservationIgnored var timeline: @MainActor () -> TimelineSnapshot? = { nil }
    @ObservationIgnored var page: @MainActor (@escaping @MainActor (UnreadJump.Page) -> Void) -> Void = { $0(.none) }
    /// The older pages for a message whose edit is to be saved. A message that waits for its quotes has its own.
    @ObservationIgnored private(set) lazy var editPages = QuotePages(
        clock: around.clock, timeline: { [weak self] in self?.timeline() },
        page: { [weak self] in
            guard let self else { return $0(.none) }
            page($0)
        })
    @ObservationIgnored private let drawn: DrawnLine
    /// The closed lock stood beside the composer's field when it was there last.
    @ObservationIgnored private var hadClosedLock = false
    /// Since when a row that waits for the room's key is drawn with "Send now".
    @ObservationIgnored private var offered: [String: ContinuousClock.Instant] = [:]
    @ObservationIgnored private let outLine: OutLine
    @ObservationIgnored private let texts: RoomTexts
    @ObservationIgnored private let tellers: ReplyTellers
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
    /// Of the handles of this thread that were left, as it has ended.
    @ObservationIgnored private var lost: LeftEnd?

    init(
        _ desk: Composers.Desk, around: RoomSurroundings, tracker: CallTracker,
        log: @escaping @Sendable (String) -> Void
    ) {
        (composer, edit, outLine, texts) = (desk.composer, desk.edit, desk.line, desk.texts)
        tellers = desk.tellers
        self.around = around
        self.tracker = tracker
        self.log = log
        drawn = DrawnLine(clock: around.clock, isOnline: desk.texts.isOnline)
        drawn.changed = { [weak self] in self?.lineChanged() }
        desk.texts.wentOnline = { [weak self] in self?.drawn.online($0) }
        desk.texts.freed = { [weak self] in self?.edit.field?.forgetsUndo() }
        // The composer outlives this.
        composer.acted = { [weak self] in self?.around.goesOn() }
    }

    /// Of a row that is drawn with its buttons: its "Retry" or "Send now" was tapped, and what became of that is not
    /// drawn yet. A ring stands in their place.
    public func isRetrying(_ id: String) -> Bool { outLine.hasRing(id) }

    public func retry(_ id: String) {
        around.goesOn()
        guard line != .held, !restsNow(id) else { return }
        exit?.retry(id, onlyEncrypted: hasClosedLock)
    }

    /// "Send now" sends a message that waits for the room's key unencrypted. It has come just now, perhaps in place of
    /// another button, or is not drawn yet.
    private func restsNow(_ id: String) -> Bool {
        guard exit?.snapshot().unsent(id)?.delivery == .waiting(reason: .roomKey) else { return false }
        return offered[id].map { around.clock.now() < $0 + FieldTap.rest } ?? true
    }

    private func rowsDrawn(_ room: TimelineSnapshot) {
        let takesNow = SendFailure.takesNow(.roomKey, line: line, sending: drawn.sending)
        let rows = takesNow ? room.rows.filter { $0.delivery == .waiting(reason: .roomKey) } : []
        if rows.isEmpty, offered.isEmpty { return }
        let now = around.clock.now()
        offered = Dictionary(rows.map { ($0.id, offered[$0.id] ?? now) }) { first, _ in first }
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

    /// The person has chosen to answer, in this thread or to a message that they quote.
    func asksForField() { wantsField = true }

    public func fieldHasFocus() { if wantsField { wantsField = false } }

    /// To be asked when the person copies, cuts or drags out of the field, be it the composer's or an edit's: the room
    /// is encrypted, or the text was typed while it was. Then it goes to no other device and into no other app.
    public var textStaysHere: Bool { texts.staysHere }

    /// The same of a message of theirs that the server does not have.
    func staysHere(unsent id: String) -> Bool { texts.staysHere(unsent: id) }

    /// As of `OutLine`.
    var sealed: Set<String> { outLine.sealed }

    // The line

    /// As it is to be drawn now, in place of `ComposerLine.of` the header that is drawn.
    public var line: ComposerLine { drawn.line }

    /// The field is held for so long that it says why.
    var waitsForKeys: Bool { drawn.isLong }

    /// The lock beside the field as it is to be drawn now, be it the composer's or an edit's. Nil: there is none.
    public var mark: FieldMark? {
        EncryptionRules.mark(drawn.sending, isHeld: holdsLock, isEditing: edit.isOpen)
    }

    private var holdsLock: Bool { line == .held && !drawn.isHeldOpen }

    /// What is sent from here now goes out encrypted, by what the person sees: also of a row's "Retry" under an edit.
    private var hasClosedLock: Bool {
        EncryptionRules.mark(drawn.sending, isHeld: holdsLock, isEditing: false)?.isClosed == true
    }

    /// The header that the page shows from now on.
    func draws(_ header: RoomHeader) { drawn.follow(header) }

    private func lineChanged() {
        if case .closed = line { fieldHasFocus() }
        looksAtLock()
    }

    /// A text that was typed under the closed lock stands without it now: the next tap is to be one for that, and who
    /// does not see the lock is told.
    func looksAtLock() {
        guard [.field, .held].contains(line), !edit.isOpen else { return }
        let had = hadClosedLock
        hadClosedLock = hasClosedLock
        guard had, !hadClosedLock, !FieldRules.isBlank(composer.whole.text) else { return }
        buttonRests()
        if let mark {
            say(mark.words)
        } else if let header = drawn.header, EncryptionRules.isReadable(drawn.sending) {
            say(ComposerLine.placeholder(header, isThread: newest?.thread != nil))
        }
    }

    // The button

    /// As it is to be drawn now.
    public var button: FieldTap {
        edit.isOpen
            ? FieldTap(message: edit.message, failures: edit.failures)
            : FieldTap(message: nil, failures: composer.failures, onlyEncrypted: hasClosedLock)
    }

    func buttonRests() {
        let until = around.clock.now() + FieldTap.rest
        restsUntil = until
        rest?.cancel()
        rest = Task { [weak self, clock = around.clock] in
            do { try await clock.wait(until) } catch { return }
            if !Task.isCancelled { self?.restsUntil = nil }
        }
    }

    /// The edit that is open cannot be saved: the room was encrypted under it. Over the field stands that it is so.
    var refusesEdit: Bool { edit.isOpen && drawn.header.map(ComposerLine.refusesEdits) ?? false }

    /// Asked at the tap itself. Nothing is said of one that does not count.
    func takes(_ tap: FieldTap?) -> Bool {
        guard let tap, tap.isSame(as: button), line != .held, !refusesEdit else { return false }
        return restsUntil.map { around.clock.now() >= $0 } ?? true
    }

    // From the room's model

    func begin(_ calls: any RoomCalls, _ opened: RoomExit? = nil) {
        let exit = opened ?? RoomExit(calls, line: outLine, tellers: tellers, tracker: tracker, log: log)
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
            late: { [weak self] in
                guard let self else { return }
                // The row is as before the tap, and nothing else says why.
                if isFieldSeen { around.tell(L10n.room_timeline_not_sent) } else { misses($0) }
            },
            sealed: { [weak self] in self?.rowsChanged() },
            changed: { [weak self] in self?.tellMissed() },
            older: QuotePages(
                clock: around.clock,
                timeline: timeline,
                page: page))
        self.exit = exit
        composer.open(exit)
        texts.open(
            calls, tracker: tracker, cameBack: { [weak self] in self?.cameBack($0) },
            threadGone: { [weak self] in self?.saysThreadGone() },
            room: { [weak exit] in exit?.snapshot() })
    }

    func take(_ room: TimelineSnapshot) {
        newest = room
        lookForMissed()
        exit?.take(room)
        tellMissed()
        texts.look(room)
        composer.saw(room.header)
        composer.thread(room.thread)
        switch ComposerLine.of(room.header) {
        case .unknown, .field, .held: break
        // The field may be back before it closes (`DrawnLine`).
        case .closed where ComposerLine.isClosedByKeys(room.header): break
        case .question, .closed: fieldHasFocus()
        }
        sayFailures()
    }

    /// `timeline` answers with another one now.
    func timelineChanged() {
        exit?.page?.older?.changed()
        editPages.changed()
    }

    /// The page shows this timeline now.
    func drew(_ room: TimelineSnapshot) {
        outLine.drew(room)
        rowsDrawn(room)
    }

    /// Whether the room is before the person's eyes may have changed.
    func refresh() {
        // The keyboard would open late, when they come back.
        if !around.isOnTop() { fieldHasFocus() }
        sayFailures()
        tellMissed()
    }

    /// The thread is gone: what is to be said when something of the person's was not sent there, with the room's name.
    /// Before `ended`.
    func lostWithThread() -> LocalizedText? {
        guard let exit, let end = [exit.unsent(), around.lostByLeft(), lost].compactMap(\.self).max() else {
            return nil
        }
        return end.text(around.named(exit.snapshot().header.name))
    }

    /// A handle of this thread that was left has heard first that it is gone: the page tells of both.
    func losesWithThread(_ end: LeftEnd) { lost = LeftEnd.worse(lost, end) }

    /// Of a thread that has no page, whose texts stand in this room's field now.
    private func saysThreadGone() {
        guard let newest else { return }
        around.tell(L10n.mobile_thread_closed_gone, of: newest.header.name)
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
        editPages.stop()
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

    private func missed(_ end: LeftEnd) { if !isFieldSeen { misses(end) } }

    private func misses(_ end: LeftEnd) { untold = LeftEnd.worse(untold, end) }

    /// The list says it of those that go out by themselves.
    private func lookForMissed() {
        guard let newest else { return }
        for row in unseen.next(newest) where row.isFailed && !isSeen && tellers.tells(row, in: newest) {
            // The thread's page has the row as well.
            if newest.thread == nil, let thread = row.tmid, around.isThreadOnTop(thread) { continue }
            misses(row.maybeSent ? .maybeSent : .notSent)
        }
    }

    /// The person has the failure of this message before their eyes.
    func showsFailure(of id: String) -> Bool {
        isSeen && exit?.snapshot().rows.contains { $0.id == id && $0.isFailed } == true
    }

    private var isSeen: Bool { around.isOnTop() && around.isInFront() }

    /// What comes back stands before the person's eyes, with why: not while the field is an edit's.
    private var isFieldSeen: Bool { isSeen && !edit.isOpen }

    /// As of a room that was left (`LeftRooms`): once nothing of it is on its way, by one message. On top, but in the
    /// background or under a question, it is not known yet whether the person will see it.
    private func tellMissed() {
        if isFieldSeen { untold = nil }
        guard let end = untold, !outLine.isBusy, !around.isOnTop() || edit.isOpen, let newest else { return }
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
