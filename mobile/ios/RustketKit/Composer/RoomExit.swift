import RustketCore

/// The way out of one handle of a room, in the room's line. It goes with the handle: with a room that is left while
/// something of it is on its way, to `LeftRooms`.
@MainActor
final class RoomExit: RoomOut {
    private let line: OutLine
    private let tellers: ReplyTellers
    private let tracker: CallTracker
    private let log: @Sendable (String) -> Void
    /// Nil once closed.
    private var calls: (any RoomCalls)?
    private var last: TimelineSnapshot
    private var isCalling = false
    private(set) var isGone = false
    /// A call was told that there is no such room: the core's word of the end is on its way.
    private(set) var knowsOfEnd = false

    /// Of the room's page, while there is one.
    struct Page {
        var tell: @MainActor (LocalizedText) -> Void = { _ in }
        /// The tap on "Send" has taken a message.
        var taken: @MainActor () -> Void = {}
        /// A message has become a row.
        var sent: @MainActor () -> Void = {}
        /// The core took a retry of this row: the room before and after it.
        var retried: @MainActor (String, TimelineSnapshot, TimelineSnapshot) -> Void = { _, _, _ in }
        /// A text of the person's is in the field again, or stays in its row.
        var cameBack: @MainActor (LeftEnd) -> Void = { _ in }
        /// A retry did not go out, since its turn came too late.
        var late: @MainActor (LeftEnd) -> Void = { _ in }
        /// `OutLine.sealed` has another row.
        var sealed: @MainActor () -> Void = {}
        /// Something in the line is another way.
        var changed: @MainActor () -> Void = {}
        /// The older pages for a message that waits for them.
        var older: QuotePages?
    }
    var page: Page? { didSet { if page == nil { oldValue?.older?.stop() } } }

    /// Of the page that goes: what is to be told still.
    var untold: LeftEnd?

    /// Of a room that was left.
    private struct Left {
        /// Of these rows a failure is to be told.
        var rows: Set<String>
        /// Those that the core sends by itself, in the last timeline looked at.
        var waiting: Set<String>
        var cameBack: LeftEnd?
        /// True: nobody waits any longer.
        let changed: @MainActor (Bool) -> Void

        mutating func add(_ end: LeftEnd) { cameBack = LeftEnd.worse(cameBack, end) }
    }
    private var left: Left?

    init(
        _ calls: any RoomCalls, line: OutLine, tellers: ReplyTellers = ReplyTellers(), tracker: CallTracker,
        log: @escaping @Sendable (String) -> Void
    ) {
        self.calls = calls
        self.line = line
        self.tellers = tellers
        self.tracker = tracker
        self.log = log
        last = calls.snapshot()
        line.add(self)
        line.saw(last, isFresh: true)
    }

    // For the composer

    var isBusy: Bool { line.isBusy }
    var isSlow: Bool { line.isSlow }
    var isLasting: Bool { line.isLasting }

    /// The line hears of it too: a timeline can be on its way to the main actor still.
    @discardableResult
    func snapshot() -> TimelineSnapshot {
        if let calls {
            last = calls.snapshot()
            line.saw(last, isFresh: true)
        }
        return last
    }

    func takePlace() -> Int {
        page?.taken()
        return line.takePlace(self)
    }

    func load(_ quotes: [Quote]) async -> QuotePages.End {
        guard let older = page?.older else { return .stopped }
        return await older.load(quotes, since: snapshot())
    }

    func stopLoading() { page?.older?.stop() }

    func send(_ message: Written, as newId: String?, at place: Int) async throws -> String {
        let (id, after) = try await inTurn(place) { try await SendCall.send(message, as: newId, on: $0) }
        saw(after, with: id)
        page?.sent()
        return id
    }

    func leave(_ place: Int, _ end: OutEnd) {
        switch end {
        case .gone(let row?): left?.rows.insert(row)
        case .gone(nil): break
        case .cameBack(let isCertain):
            let end = isCertain ? LeftEnd.notSent : .maybeSent
            left?.add(end)
            page?.cameBack(end)
        }
        line.leave(place)
    }

    // The rows

    /// The person's tap on a row that failed or waits. It waits for its turn; one for each row.
    /// `onlyEncrypted`: it was made under the closed lock.
    func retry(_ id: String, onlyEncrypted: Bool) {
        let now = snapshot()
        guard calls != nil, !line.isRetrying(id), now.unsent(id) != nil, ComposerLine.of(now.header) == .field else {
            return
        }
        tellers.tried(id, in: now)
        let place = line.takePlace(self, retry: id)
        Task {
            await retry(id, onlyEncrypted, at: place)
            line.leave(place)
        }
    }

    private func retry(_ id: String, _ onlyEncrypted: Bool, at place: Int) async {
        do {
            let end = try await inTurn(place) { try await SendCall.retry(id, onlyEncrypted: onlyEncrypted, on: $0) }
            guard let (before, after) = end else { return }
            line.took(id, after: after)
            saw(after, with: id)
            page?.retried(id, before, after)
        } catch {
            left?.rows.insert(id)
            // It may have gone out meanwhile, by itself.
            guard calls != nil, let row = snapshot().unsent(id) else { return }
            let end = row.maybeSent ? LeftEnd.maybeSent : .notSent
            if error is TooLate { return page?.late(end) ?? () }
            // The line in place of the field says why.
            if error is NotWritable { return page?.cameBack(end) ?? () }
            log("retry refused: \(ErrorName.of(error))")
            let why = why(error, onlyEncrypted)
            page?.tell(why)
            if why == L10n.mobile_e2e_only_encrypted {
                line.seals(id)
                page?.sealed()
            }
        }
    }

    private func why(_ error: any Error, _ onlyEncrypted: Bool) -> LocalizedText {
        if let why = SendFailure.lessSecret(error, onlyEncrypted: onlyEncrypted) { return why }
        let header = last.header
        if let info = (error as? FfiError)?.info(), header.send == .allowed,
            SendFailure.isSealed(info, send: header.send, sending: header.encryption.sending)
        {
            return L10n.mobile_e2e_only_encrypted
        }
        return SendFailure.text(error, send: header.send, isGone: isGone)
    }

    /// False: there is no such message that did not go out.
    func discard(_ id: String) -> Bool {
        guard snapshot().rows.contains(where: { $0.id == id && $0.delivery != .sent }), let calls else { return false }
        line.discarded(id)
        calls.discard(id)
        return true
    }

    /// The person's yes to the question. It waits for nothing, and sends nothing.
    func agree(_ why: UnencryptedReason) async throws {
        guard let calls else { throw FfiError.UnknownRoom }
        take(try await tracker.run { try await SendCall.agree(why, on: calls) })
    }

    /// `call` runs once, when the line is free and the room as it is then says so too.
    private func inTurn<T: Sendable>(
        _ place: Int, _ call: @escaping @Sendable (any RoomCalls) async throws -> T
    ) async throws -> T {
        while true {
            try await line.turn(place)
            guard let calls else { throw FfiError.UnknownRoom }
            isCalling = true
            defer { isCalling = false }
            do {
                return try await tracker.run { try await call(calls) }
            } catch let busy as NotYet {
                take(busy.room)
            } catch {
                // Not of a handle that was closed here.
                if self.calls != nil, case .unknownRoom? = (error as? FfiError)?.info().kind { knowsOfEnd = true }
                throw error
            }
        }
    }

    private func saw(_ room: TimelineSnapshot, with id: String) {
        // Before the line hears of it: a room that was left may be through by then.
        left?.rows.insert(id)
        take(room)
    }

    // From whoever listens to the room

    func take(_ room: TimelineSnapshot) {
        // Without a handle nobody would hear of the end of what is on its way there.
        guard calls != nil else { return }
        if (last.epoch, last.version) <= (room.epoch, room.version) { last = room }
        if line.saw(room, isFresh: false) { snapshot() }
        // The line hears only of those that are on their way.
        guard let old = left?.waiting, old != last.waiting else { return }
        left?.waiting = last.waiting
        onChange(false)
    }

    /// The core has ended the room.
    func ended(isGone: Bool) {
        self.isGone = isGone
        close()
    }

    var isClosed: Bool { calls == nil }

    func close() {
        guard calls != nil else { return }
        calls = nil
        page = nil
        left = nil
        line.remove(self)
    }

    // A room that is left

    /// Something of it is on its way or waits: without a handle a message would not go out, and nobody would hear of
    /// one that fails. One that the core sends by itself needs none, but its text is kept until the server has it. The
    /// room is asked: its last timeline can be on its way to the main actor still.
    func isWaitedFor() -> Bool { calls != nil && (snapshot().rows.contains(where: \.isWaiting) || line.isBusy) }

    /// `changed` runs after each change; with true when it was waited for long enough.
    func leaveRoom(_ changed: @escaping @MainActor (Bool) -> Void) {
        page = nil
        let others = last.rows.lazy.filter { !self.tellers.tells($0, in: self.last) }.map(\.id)
        left = Left(
            rows: line.onItsWay.union(last.waiting).subtracting(others), waiting: last.waiting, cameBack: untold,
            changed: changed)
        line.waitsWithoutPage()
    }

    /// Of an earlier handle of the same room, of which nothing is on its way any more: it can be let go of then.
    func takeOver(_ other: RoomExit) -> Bool {
        guard let old = other.left, !line.isBusy else { return false }
        left?.rows.formUnion(old.rows)
        if let end = old.cameBack { left?.add(end) }
        return true
    }

    func onChange(_ isOver: Bool) {
        left?.changed(isOver)
        page?.changed()
    }

    /// Nothing of this handle is on its way or waits.
    var isThrough: Bool { isSettled && !hasWaiting }

    /// Nothing of it is on its way or in the line. What the core sends by itself may still wait.
    var isSettled: Bool { !line.holds(self) && !(left?.rows.contains { line.isSending($0) } ?? false) }

    var hasCameBack: Bool { left?.cameBack != nil }

    /// What came back, for whoever tells it now: it is told once.
    func takeCameBack() -> LeftEnd? {
        defer { left?.cameBack = nil }
        return left?.cameBack
    }

    /// The core sends something of it by itself. That may take hours, as without a network.
    var hasWaiting: Bool { left.map { !$0.rows.isDisjoint(with: last.waiting) } ?? false }

    /// What of it is to be told now; nil: nothing. `isGone`: the room is, and what waited there with it. `isShown`: the
    /// person sees that this message has failed.
    func end(isGone: Bool = false, isShown: (String) -> Bool = { _ in false }) -> LeftEnd? {
        var end = left?.cameBack
        // Not waited for any longer: at its call it may have gone out, before that it has not.
        if line.holds(self) { end = LeftEnd.worse(end, isCalling ? .maybeSent : .notSent) }
        for row in last.rows where left?.rows.contains(row.id) == true && row.delivery != .sent {
            // The list says it of the room.
            if row.isWaiting, !isGone { continue }
            if row.isFailed, isShown(row.id) { continue }
            end = LeftEnd.worse(end, row.isUnsent && !row.maybeSent ? .notSent : .maybeSent)
        }
        return end
    }

    /// As `end()`, when the core has just ended the room. The line is not asked: it would call the row settled.
    func endOfRoom() -> (name: String, end: LeftEnd?) {
        if let now = calls?.snapshot(), (last.epoch, last.version) <= (now.epoch, now.version) { last = now }
        return (last.header.name, end(isGone: true))
    }

    /// Of an open page: what of the person's has not reached the server. As in `end()`.
    func unsent() -> LeftEnd? {
        var end = line.holds(self) ? isCalling ? LeftEnd.maybeSent : .notSent : nil
        for row in snapshot().rows where row.delivery != .sent {
            end = LeftEnd.worse(end, row.isUnsent && !row.maybeSent ? .notSent : .maybeSent)
        }
        return end
    }

    /// Of an earlier handle of the same room, which was left as well: it is told once.
    func inherit(_ end: LeftEnd) { left?.add(end) }
}

/// What became of the messages of a room that was left.
enum LeftEnd: Comparable {
    case notSent
    /// Of one of them nobody knows it.
    case maybeSent

    func text(_ room: String) -> LocalizedText {
        switch self {
        case .notSent: L10n.mobile_room_left_not_sent(room: room)
        case .maybeSent: L10n.mobile_room_left_maybe_sent(room: room)
        }
    }

    static func worse(_ one: LeftEnd?, _ other: LeftEnd) -> LeftEnd { max(one ?? other, other) }
}

extension RoomExit: CustomReflectable {
    /// `dump` would print the messages.
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
