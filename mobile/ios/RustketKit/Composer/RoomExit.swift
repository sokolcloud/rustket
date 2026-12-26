import RustketCore

/// The way out of one handle of a room, in the room's line. It goes with the handle: with a room that is left while
/// something of it is on its way, to `LeftRooms`.
@MainActor
final class RoomExit: RoomOut {
    private let line: OutLine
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
    }
    var page: Page?

    /// Of a room that was left.
    private struct Left {
        /// Of these rows a failure is to be told.
        var rows: Set<String>
        var cameBack: LeftEnd?
        /// True: nobody waits any longer.
        let changed: @MainActor (Bool) -> Void

        mutating func add(_ end: LeftEnd) { cameBack = LeftEnd.worse(cameBack, end) }
    }
    private var left: Left?

    init(_ calls: any RoomCalls, line: OutLine, tracker: CallTracker, log: @escaping @Sendable (String) -> Void) {
        self.calls = calls
        self.line = line
        self.tracker = tracker
        self.log = log
        last = calls.snapshot()
        line.add(self)
        line.saw(last, isFresh: true)
    }

    // For the composer

    var isBusy: Bool { line.isBusy }
    var isSlow: Bool { line.isSlow }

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

    func send(_ text: String, at place: Int) async throws -> String {
        let (id, after) = try await inTurn(place) { try await SendCall.send(text, on: $0) }
        saw(after, with: id)
        page?.sent()
        return id
    }

    func leave(_ place: Int, _ end: OutEnd) {
        switch end {
        case .gone(let row?): left?.rows.insert(row)
        case .gone(nil): break
        case .cameBack(let isCertain): left?.add(isCertain ? .notSent : .maybeSent)
        }
        line.leave(place)
    }

    // The rows

    /// The person's tap on a failed row. It waits for its turn; one for each row.
    func retry(_ id: String) {
        let now = snapshot()
        guard calls != nil, !line.isRetrying(id), now.failed(id) != nil, ComposerLine.of(now.header) == .field else {
            return
        }
        let place = line.takePlace(self, retry: id)
        Task {
            await retry(id, at: place)
            line.leave(place)
        }
    }

    private func retry(_ id: String, at place: Int) async {
        do {
            guard let (before, after) = try await inTurn(place, { try await SendCall.retry(id, on: $0) }) else {
                return
            }
            line.took(id, after: after)
            saw(after, with: id)
            page?.retried(id, before, after)
        } catch {
            left?.rows.insert(id)
            // The line in place of the field says why, or the row stands there as before the tap; and it may have gone
            // out meanwhile, by itself.
            guard !(error is NotWritable), !(error is TooLate), calls != nil, snapshot().failed(id) != nil else {
                return
            }
            log("retry refused: \(ErrorName.of(error))")
            page?.tell(SendFailure.text(error, send: last.header.send, isGone: isGone))
        }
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
    /// one that fails.
    var isWaitedFor: Bool { calls != nil && line.isBusy }

    /// `changed` runs after each change; with true when it was waited for long enough.
    func leaveRoom(_ changed: @escaping @MainActor (Bool) -> Void) {
        page = nil
        left = Left(rows: line.onItsWay, changed: changed)
        line.waitsWithoutPage()
    }

    func onChange(_ isOver: Bool) { left?.changed(isOver) }

    /// Nothing of this handle is on its way or waits.
    var isThrough: Bool {
        !line.holds(self) && !(left?.rows.contains { line.isSending($0) } ?? false)
    }

    /// What of it is to be told now; nil: nothing.
    func end() -> LeftEnd? {
        var end = left?.cameBack
        // Not waited for any longer: at its call it may have gone out, before that it has not.
        if line.holds(self) { end = LeftEnd.worse(end, isCalling ? .maybeSent : .notSent) }
        for row in last.rows where left?.rows.contains(row.id) == true && row.delivery != .sent {
            end = LeftEnd.worse(end, row.isFailed && !row.maybeSent ? .notSent : .maybeSent)
        }
        return end
    }

    /// As `end()`, when the core has just ended the room. The line is not asked: it would call the row settled.
    func endOfRoom() -> (name: String, end: LeftEnd?) {
        if let now = calls?.snapshot(), (last.epoch, last.version) <= (now.epoch, now.version) { last = now }
        return (last.header.name, end())
    }

    /// Of an earlier handle of the same room, which was left as well: it is told once.
    func inherit(_ end: LeftEnd) { left?.add(end) }
}

/// What became of the messages of a room that was left.
enum LeftEnd: Comparable {
    case notSent
    /// Of one of them nobody knows it.
    case maybeSent

    static func worse(_ one: LeftEnd?, _ other: LeftEnd) -> LeftEnd { max(one ?? other, other) }
}

extension RoomExit: CustomReflectable {
    /// `dump` would print the messages.
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
