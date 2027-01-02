import Observation
import RustketCore

/// The turn came too long after the tap, as with a phone that was in the pocket meanwhile: no request was made.
struct TooLate: Error {}

/// Hears of the messages of a room by whichever handle.
@MainActor
protocol RoomWatch: AnyObject {
    /// `isFresh`: taken just now with `snapshot()`. True: what it says of the encryption counts only then.
    func saw(_ room: TimelineSnapshot, isFresh: Bool) -> Bool
    func discarded(_ id: String)
    /// False: the last handle is gone.
    func watched(_ on: Bool)
}

/// The one line of a room for all that goes out of it: a send or a retry starts only when the one before it has
/// settled. The core itself puts a new message behind the one before it (`send_queue::ahead_of`), but it lets a retry go
/// beside a new message that is on its way. By the line a tap also acts on what became of the one before, and a room that
/// is left knows what it waits for. It outlives the room's page and is the same for
/// every handle of the room, each of which has a `RoomExit`.
@MainActor
@Observable
final class OutLine {
    /// How long a message is waited for. The longest is a retry of one that may have been sent: 2 s for the disk, twice
    /// 10 s to ask the server for it, 60 s for the request, 10 s to look into a refusal: 92 s, and a little more.
    static let longest = Duration.seconds(95)
    /// Then a person is told what they wait for.
    static let patience = Duration.seconds(2)
    /// From when on the button shows a ring in place of its arrow or tick: one that is over before blinks at nobody.
    static let quick = Duration.milliseconds(600)

    /// A place in the line, from the tap until its row is known.
    private struct Turn {
        let place: Int
        let exit: RoomExit
        /// The message that is tried again.
        let retry: String?
        let tapped: ContinuousClock.Instant
        var go: CheckedContinuation<Void, any Error>?
    }

    /// The first one is at its call, or is the next.
    private var turns: [Turn] = []
    /// On their way in the newest timeline.
    private var sending: Set<String> = []
    /// The retries that the core has taken, with the first timeline that shows it, until one is drawn in which the
    /// message has failed or waits all the same.
    private var taken: [String: FailedSaid.At] = [:]
    /// The room's keys load in the newest timeline: nothing goes out until that has ended, which it does by itself.
    @ObservationIgnored private var keysLoad = false
    /// Rows that failed and of which the core has said at a retry that they were to go out encrypted: it sends them in no
    /// other way.
    @ObservationIgnored private(set) var sealed: Set<String> = []
    /// It has been busy for a while.
    private(set) var isSlow = false
    /// Busy for longer than `quick`.
    private(set) var isLasting = false

    @ObservationIgnored weak var keeper: (any RoomWatch)?
    @ObservationIgnored private var newest: (epoch: UInt64, version: UInt64)?
    /// What a page of the room has drawn last.
    @ObservationIgnored private var drawn: FailedSaid.At?
    @ObservationIgnored private var places = 0
    @ObservationIgnored private var exits: [Weak] = []
    @ObservationIgnored private var isDropped = false
    @ObservationIgnored private var limit: Task<Void, Never>?
    @ObservationIgnored private var slow: Task<Void, Never>?
    @ObservationIgnored private var ring: Task<Void, Never>?
    @ObservationIgnored private var span: Int?
    /// The system wanted its time back: it is not asked again before the next tap or the return to the app.
    @ObservationIgnored private var isTakenBack = false
    /// When a message was let go last.
    @ObservationIgnored private var started: ContinuousClock.Instant?
    @ObservationIgnored private var isInFront: Bool
    @ObservationIgnored private let clock: ModelClock
    @ObservationIgnored private let time: (any SendingTime)?

    private struct Weak { weak var exit: RoomExit? }

    init(clock: ModelClock = .system, time: (any SendingTime)? = nil, isInFront: Bool = true) {
        self.isInFront = isInFront
        self.clock = clock
        self.time = time
    }

    var isBusy: Bool { !turns.isEmpty || !sending.isEmpty }

    /// It waits for its turn, or its call is under way.
    func isRetrying(_ id: String) -> Bool { turns.contains { $0.retry == id } }

    /// Of a row that is drawn with its buttons: a retry of it is under way, or the core has taken one and the row does
    /// not show it yet.
    func hasRing(_ id: String) -> Bool { isRetrying(id) || taken[id] != nil }

    /// The core has taken a retry. `after`: the room once it had.
    func took(_ id: String, after: TimelineSnapshot) {
        let after = FailedSaid.At(after)
        // Where nothing is drawn no row has a ring.
        guard !isDropped, let drawn, !drawn.has(after) else { return }
        taken[id] = after
    }

    func seals(_ id: String) { sealed.insert(id) }

    /// A page shows this timeline now. A message that is on its way in it stays here: a row that is about to be drawn anew
    /// must not have its buttons before that, and nobody asks for the others.
    func drew(_ room: TimelineSnapshot) {
        let now = FailedSaid.At(room)
        drawn = now
        for (id, after) in taken where now.has(after) && room.unsent(id) != nil { taken[id] = nil }
    }

    func isSending(_ id: String) -> Bool { sending.contains(id) }

    var onItsWay: Set<String> { sending }

    // The exits

    func add(_ exit: RoomExit) {
        guard !isDropped else { return }
        exits = exits.filter { $0.exit != nil } + [Weak(exit: exit)]
        keeper?.watched(true)
    }

    /// What waits there does not go out any more.
    func remove(_ exit: RoomExit) {
        let gone = turns.filter { $0.exit === exit }
        if !gone.isEmpty { turns.removeAll { $0.exit === exit } }
        exits.removeAll { $0.exit == nil || $0.exit === exit }
        // Nobody would hear of their end.
        if exits.isEmpty {
            if !sending.isEmpty { sending = [] }
            if !taken.isEmpty { taken = [:] }
            drawn = nil
            keeper?.watched(false)
        }
        for turn in gone { turn.go?.resume(throwing: FfiError.UnknownRoom) }
        changed()
    }

    /// Whether something of it waits or is at its call.
    func holds(_ exit: RoomExit) -> Bool { turns.contains { $0.exit === exit } }

    /// A timeline of the room, by whichever exit. An older one than the newest says nothing. True: the room has to be
    /// looked at afresh.
    @discardableResult
    func saw(_ room: TimelineSnapshot, isFresh: Bool) -> Bool {
        guard !isDropped, newest.map({ $0 <= (room.epoch, room.version) }) ?? true else { return false }
        newest = (room.epoch, room.version)
        let isDoubted = keeper?.saw(room, isFresh: isFresh) ?? false
        let (next, isHeld) = (room.onItsWay, ComposerLine.of(room.header) == .held)
        guard next != sending || isHeld != keysLoad else { return isDoubted }
        if next != sending { sending = next }
        keysLoad = isHeld
        changed()
        return isDoubted
    }

    // The turns

    /// At the tap: the taps go out in their order.
    func takePlace(_ exit: RoomExit, retry: String? = nil) -> Int {
        places += 1
        guard !isDropped else { return places }
        turns.append(Turn(place: places, exit: exit, retry: retry, tapped: clock.now()))
        isTakenBack = false
        startTime()
        startLimit()
        changed()
        return places
    }

    /// Returns when it is this one's turn, which it stays until `leave`. Throws when its exit has been closed, and
    /// `TooLate`.
    func turn(_ place: Int) async throws {
        try await withCheckedThrowingContinuation { (go: CheckedContinuation<Void, any Error>) in
            guard let index = turns.firstIndex(where: { $0.place == place }) else {
                return go.resume(throwing: FfiError.UnknownRoom)
            }
            turns[index].go = go
            next()
        }
    }

    func leave(_ place: Int) {
        guard let index = turns.firstIndex(where: { $0.place == place }) else { return }
        turns.remove(at: index).go?.resume(throwing: FfiError.UnknownRoom)
        changed()
    }

    /// The person has thrown the message away.
    func discarded(_ id: String) {
        keeper?.discarded(id)
        if let turn = turns.first(where: { $0.retry == id }) { leave(turn.place) }
    }

    private func next() {
        guard !isDropped, sending.isEmpty, let go = turns.first?.go else { return }
        // Asked now, of the clock: a timer may fire later, and nothing goes out hours after its tap.
        let (now, tapped) = (clock.now(), turns[0].tapped)
        let end = max(started ?? tapped, tapped) + Self.longest
        // Keys that stay away let nothing go, but what waits for them has its time, too.
        if keysLoad, now < end { return }
        turns[0].go = nil
        guard !keysLoad, now <= end else { return go.resume(throwing: TooLate()) }
        started = now
        startTime()
        startLimit()
        go.resume()
    }

    private func changed() {
        if isBusy {
            watch()
        } else {
            limit?.cancel()
            limit = nil
            slow?.cancel()
            slow = nil
            if isSlow { isSlow = false }
            ring?.cancel()
            ring = nil
            if isLasting { isLasting = false }
            endTime()
        }
        next()
        for exit in exits.compactMap(\.exit) { exit.onChange(false) }
    }

    // How long

    /// The room is left while it is busy: it is not waited for without an end.
    func waitsWithoutPage() { if isBusy, limit == nil { startLimit() } }

    /// Back in front the messages on their way get their time anew: the core has been asleep, and the clock has not.
    /// A tap that waits gets no younger by it.
    func scene(inFront: Bool) {
        guard inFront != isInFront, !isDropped else { return }
        isInFront = inFront
        guard inFront else { return }
        isTakenBack = false
        guard isBusy else { return }
        startTime()
        startLimit()
        next()
    }

    private func startLimit() {
        limit?.cancel()
        limit = after(Self.longest) { line in
            line.limit = nil
            line.endTime()
            guard line.isInFront else { return }
            for exit in line.exits.compactMap(\.exit) { exit.onChange(true) }
            line.next()
        }
    }

    private func watch() {
        guard slow == nil else { return }
        slow = after(Self.patience) { $0.isSlow = true }
        ring = after(Self.quick) { $0.isLasting = true }
    }

    private func after(_ time: Duration, _ then: @escaping @MainActor (OutLine) -> Void) -> Task<Void, Never> {
        let until = clock.now() + time
        return Task { [weak self, clock] in
            do { try await clock.wait(until) } catch { return }
            guard let self, !Task.isCancelled else { return }
            then(self)
        }
    }

    private func startTime() {
        guard span == nil, !isTakenBack, let time else { return }
        span = time.start { [weak self] in
            self?.isTakenBack = true
            self?.endTime()
        }
    }

    private func endTime() {
        guard let span else { return }
        self.span = nil
        time?.end(span)
    }

    /// Whoever wrote here is not signed in any more, or the account ends: nothing goes out from now on.
    func drop() {
        isDropped = true
        for exit in exits.compactMap(\.exit) { exit.close() }
        exits = []
        let left = turns
        turns = []
        sending = []
        taken = [:]
        for turn in left { turn.go?.resume(throwing: FfiError.UnknownRoom) }
        changed()
    }
}

extension OutLine: CustomReflectable {
    /// `dump` would print ids of messages.
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
