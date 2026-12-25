import Observation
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
}

/// Something to be said by VoiceOver, once for each id.
public struct RoomSaid: Equatable, Sendable, Unprinted {
    public let id: Int
    public let text: LocalizedText
}

/// What a room's reading needs of what is around the room.
struct RoomSurroundings {
    var clock = ModelClock.system
    /// Whether the room's page is on top of everything of the app.
    var isInFront: @MainActor () -> Bool = { false }
    /// The room in the list of rooms.
    var row: @MainActor () -> RoomRow? = { nil }
    /// Posts a message.
    var tell: @MainActor (LocalizedText) -> Void = { _ in }
}

/// What of an open room is read, and the ways through its unread messages. The room's model tells it of every
/// timeline, the list of every layout.
@MainActor
@Observable
public final class ReadingModel {
    /// Nil: the list goes nowhere. Each number once, and `moved(_:)` when it is there.
    public private(set) var target: ScrollTarget?
    /// Older pages are loaded on the way to the first unread message.
    public private(set) var isJumping = false
    public private(set) var said: RoomSaid?
    /// The newest message is not to be seen to its end, so there is a way to it.
    private var isAway = false
    /// How many messages of others wait below: the number on the button to the newest one.
    public private(set) var below = 0
    /// Nil: no timeline has come.
    private var facts: UnreadBarRules.Facts?

    @ObservationIgnored private let around: RoomSurroundings
    @ObservationIgnored private let tracker: CallTracker
    @ObservationIgnored private let log: @Sendable (String) -> Void
    @ObservationIgnored private var page: @MainActor (@escaping @MainActor (UnreadJump.Page) -> Void) -> Void = {
        $0(.none)
    }
    @ObservationIgnored private var jumpChanged: @MainActor () -> Void = {}
    @ObservationIgnored let reporter = ShownReporter()
    /// Nil once closed.
    @ObservationIgnored private var calls: (any RoomCalls)?

    @ObservationIgnored private var newest: TimelineSnapshot?
    /// The first unread message of the newest timeline.
    @ObservationIgnored private var first: TimelineLine?
    @ObservationIgnored private var isHeld = false
    @ObservationIgnored private var drawn: Drawn?
    @ObservationIgnored private var list = ListOnScreen.away
    /// The room is before the person's eyes, whatever of it is there.
    @ObservationIgnored private var isOnScreen = false
    /// The first page of the timeline is drawn. Without it the room is not told as shown: the core marks one that
    /// has no last seen time at once, and only an error or a saved message may stand there.
    @ObservationIgnored private var hasPage = false
    /// Of the last layout.
    @ObservationIgnored private var visible: [TimelineLine] = []
    @ObservationIgnored private var showsTop = false

    @ObservationIgnored private var counter = BelowCounter()
    @ObservationIgnored private var arrivals = ArrivalsSaid()
    @ObservationIgnored private var arrivalTimer: Task<Void, Never>?
    @ObservationIgnored private var waitedLong = false
    @ObservationIgnored private var waitTimer: Task<Void, Never>?
    @ObservationIgnored private var jump: UnreadJump?
    /// A message to go to, once the timeline that has it is drawn.
    @ObservationIgnored private var found: (line: String, epoch: UInt64, version: UInt64)?
    /// The number of the movement by the app that runs.
    @ObservationIgnored private var movement: Int?
    @ObservationIgnored private var movements = 0
    @ObservationIgnored private var sayings = 0
    @ObservationIgnored private var isMarking = false

    /// What of a timeline is drawn.
    struct Drawn: Unprinted {
        let number: Int
        let epoch: UInt64
        let version: UInt64
        /// The server's first page is among them.
        let hasPage: Bool
        let rows: LoadedRows
    }

    init(
        around: RoomSurroundings, tracker: CallTracker, log: @escaping @Sendable (String) -> Void
    ) {
        self.around = around
        self.tracker = tracker
        self.log = log
    }

    /// `page` asks for an older page; `jumpChanged`: `isJumping` is another one.
    func connect(
        page: @escaping @MainActor (@escaping @MainActor (UnreadJump.Page) -> Void) -> Void,
        jumpChanged: @escaping @MainActor () -> Void
    ) {
        self.page = page
        self.jumpChanged = jumpChanged
    }

    // For the screen

    /// The bar over the messages; nil: there is none.
    public var bar: UnreadBar? {
        guard let facts else { return nil }
        let row = around.row()
        return UnreadBarRules.bar(kind: row?.kind, count: row?.indicator.count ?? 0, facts)
    }

    /// The words of the button to the newest message; nil: there is none.
    public var toNewest: LocalizedText? {
        guard isAway else { return nil }
        return below > 0
            ? L10n.room_timeline_new_messages(count: "\(below)") : L10n.room_timeline_jump_to_latest
    }

    /// The bar's "jump to the first unread". One at a time.
    public func jumpToFirstUnread() {
        guard isOnScreen, jump == nil, found == nil else { return }
        let jump = UnreadJump(
            clock: around.clock, timeline: { [weak self] in self.flatMap { $0.isHeld ? nil : $0.newest } }, page: page,
            ended: { [weak self] in self?.jumped($0) })
        self.jump = jump
        jump.start()
        showJump()
    }

    public func goToNewest() {
        guard isOnScreen else { return }
        stopJump()
        go(to: .newest)
    }

    /// The bar's "mark as read". One at a time. The threads stay as they are.
    public func markRead() {
        guard let calls, !isMarking else { return }
        isMarking = true
        // Nothing is unread any more: there is nowhere to go.
        stopJump()
        Task { [weak self, tracker, log, tell = around.tell] in
            do {
                try await tracker.run { try await calls.markRead(includeThreads: false) }
                self?.say(L10n.mobile_room_marked_read)
            } catch {
                log("room not marked as read: \(ErrorName.of(error))")
                // The bar has gone all the same, and the person may have left the room by now.
                if Sentences.worthTelling(error) {
                    tell(L10n.mobile_room_mark_read_failed(error: Sentences.inRoom(error)))
                }
            }
            self?.isMarking = false
        }
    }

    // From the list

    /// After every layout and every frame in which the lines moved, and once for every `TimelineView`.
    public func laidOut(_ layout: RoomLayout) {
        guard reporter.isOpen else { return }
        list = layout.list
        let drawn = drawn.flatMap { $0.number == layout.number ? $0 : nil }
        if let drawn {
            let newest = drawn.rows.lines.last?.id
            visible = VisibleRows.of(layout.standing)
            showsTop = layout.standing.lines.contains {
                $0.line.id == TimelineLines.top && $0.bottom > layout.standing.free.lowerBound
            }
            let isAway = !FollowRules.showsNewest(layout.standing, newest: newest)
            // What a fling passes was not seen.
            if !isAway, layout.isSettled { counter.seen = newest.map(TimelineLines.message(ofLine:)) }
            if self.isAway != isAway {
                self.isAway = isAway
                countBelow()
            }
        }
        refresh()
        if let drawn, layout.isSettled {
            reporter.report(visible.map(\.id), of: drawn.rows, viewing: layout.viewing)
        }
        settle()
    }

    /// Something of it has changed without a layout.
    public func listChanged(_ list: ListOnScreen) {
        self.list = list
        refresh()
        settle()
    }

    /// The list goes off the screen for good.
    public func listGone() { listChanged(.away) }

    /// A finger begins to move the list: it goes nowhere by itself any more.
    public func touched() {
        stopJump()
        settle()
    }

    /// The list begins a movement that nobody here asked for: the tap on the status bar. Its number is for
    /// `moved(_:)`.
    public func moves() -> Int {
        stopJump()
        let number = move()
        settle()
        return number
    }

    /// The movement of this number has ended, wherever, also when a finger took over and let go, or when there was
    /// nothing to do. An older one than the last says nothing.
    public func moved(_ number: Int) {
        guard number == movement else { return }
        movement = nil
        target = nil
        reporter.resume()
        settle()
    }

    // From the room and the app

    func begin(_ calls: any RoomCalls) {
        self.calls = calls
        reporter.begin(calls)
    }

    /// Nothing is told afterwards. `isGivenAway`: the room goes on in another model, whose person has not seen
    /// anything yet.
    func end(isGivenAway: Bool = false) {
        if isGivenAway { reporter.show(false) }
        reporter.end()
        calls = nil
        stopJump()
        movement = nil
        target = nil
        arrivalTimer?.cancel()
        waitTimer?.cancel()
        newest = nil
        first = nil
        isOnScreen = false
        hasPage = false
        facts = nil
        isAway = false
        said = nil
    }

    /// Whether the divider stays where it is drawn, whatever the core names.
    var keepsDivider: Bool { reporter.hasBegunAnew }

    /// Another timeline has begun that shows nothing yet; the old lines stay on screen.
    func hold() {
        isHeld = true
        losePage()
        reporter.hold()
    }

    func take(_ timeline: TimelineSnapshot) {
        let isOther = newest.map { $0.epoch != timeline.epoch } ?? false
        isHeld = false
        // Before the bar's facts change: whether it stands there now counts.
        watchWait(timeline.reading)
        newest = timeline
        let row = timeline.firstUnreadId.flatMap { id in timeline.rows.last { $0.id == id } }
        first = row.map { TimelineLine(id: TimelineLines.id(ofMessage: $0.id), atMs: $0.tsMs) }
        // Before anything can begin a new viewing. The lines of another timeline stay until its own are drawn.
        if isOther {
            losePage()
            startOver()
        }
        reporter.take(timeline.reading, viewing: timeline.viewing)
        if isOnScreen { arrivals.seen(timeline) }
        countBelow()
        jump?.changed()
        refresh()
        settle()
    }

    /// The list opens the other timeline at its end by itself.
    private func startOver() {
        found = nil
        if let movement { moved(movement) }
        counter = BelowCounter()
        arrivals = ArrivalsSaid()
        // Whatever the old lines stood at.
        isAway = false
    }

    func drew(_ next: Drawn) {
        drawn = next
        // An old build may end after another timeline has come. While that shows nothing yet the old lines are drawn
        // again, and `newest` is still theirs; the reporter would tell nothing then either.
        if next.hasPage, !isHeld, newest?.epoch == next.epoch { hasPage = true }
        // The list may stand there already and be at rest.
        refresh()
        goToFound()
        settle()
    }

    /// Whether the room is before the person's eyes may have changed.
    func refresh() {
        let wasOnScreen = isOnScreen
        isOnScreen = RoomOnScreen.holds(isOpen: reporter.isOpen, isInFront: around.isInFront(), list: list)
        tellVisible()
        guard isOnScreen != wasOnScreen else { return }
        if isOnScreen {
            if let newest { arrivals.seen(newest) }
        } else {
            stopJump()
            movement = nil
            target = nil
            arrivalTimer?.cancel()
            arrivalTimer = nil
        }
        settle()
    }

    private func losePage() {
        hasPage = false
        tellVisible()
    }

    /// Nothing else tells the core that the room is shown.
    private func tellVisible() {
        let isVisible = isOnScreen && hasPage
        guard isVisible != reporter.isVisible else { return }
        reporter.show(isVisible)
        // A movement that began before the page came goes on.
        if isVisible, movement != nil { reporter.pause() }
    }

    /// Brings what the screen reads up to date.
    private func settle() {
        var next: UnreadBarRules.Facts?
        if let newest {
            // It may not be drawn yet.
            let isBelow = first.flatMap { first in
                visible.last.map { ($0.atMs, $0.id) < (first.atMs, first.id) }
            }
            next = UnreadBarRules.Facts(
                reading: newest.reading, hasFirst: newest.firstUnreadId != nil, isVisible: isOnScreen,
                loadingBefore: newest.loadingBefore, firstPageLoaded: newest.firstPageLoaded,
                savedRows: newest.savedRows, firstBelow: isBelow ?? false,
                firstShown: visible.contains { $0.id == first?.id }, waitedLong: waitedLong)
        }
        if facts != next { facts = next }
        sayArrivals()
    }

    /// Whoever sees the newest message sees what comes; elsewhere it waits below.
    private func countBelow() {
        let below = !isAway ? 0 : counter.count(newest?.rows ?? [])
        if self.below != below { self.below = below }
    }

    // The jump

    private func showJump() {
        let isJumping = jump != nil
        guard self.isJumping != isJumping else { return }
        self.isJumping = isJumping
        jumpChanged()
    }

    private func stopJump() {
        jump?.cancel()
        jump = nil
        found = nil
        showJump()
    }

    private func jumped(_ end: UnreadJump.End) {
        jump = nil
        switch end {
        case .message(let id): goWhenDrawn(TimelineLines.id(ofMessage: id))
        case .oldest: if let oldest = newest?.rows.first { goWhenDrawn(TimelineLines.id(ofMessage: oldest.id)) }
        case .failed(let wasRefused):
            // Else the line at the top says it, before the person's eyes.
            if !showsTop || !(wasRefused || newest?.historyError != nil) {
                around.tell(L10n.room_timeline_history_failed)
            }
        case .tooFar: around.tell(L10n.room_timeline_jump_not_loaded)
        }
        showJump()
    }

    private func goWhenDrawn(_ line: String) {
        guard let newest else { return }
        found = (line, newest.epoch, newest.version)
        goToFound()
    }

    private func goToFound() {
        guard let found, let drawn, drawn.epoch == found.epoch, drawn.version >= found.version else { return }
        self.found = nil
        go(to: .line(found.line))
    }

    private func go(to place: ScrollTarget.Place) {
        target = ScrollTarget(number: move(), place: place)
        settle()
    }

    private func move() -> Int {
        movements += 1
        movement = movements
        target = nil
        reporter.pause()
        return movements
    }

    // What takes time

    /// A bar that stands there when a short wait begins stays; else it comes only when the wait lasts.
    private func watchWait(_ reading: RoomReading) {
        guard reading != newest?.reading else { return }
        let hadBar = bar != nil
        waitTimer?.cancel()
        guard let wait = UnreadBarRules.wait(reading) else {
            waitedLong = false
            return
        }
        waitedLong = waitedLong || hadBar
        guard !waitedLong else { return }
        waitTimer = after(wait) { model in
            model.waitedLong = true
            model.settle()
        }
    }

    private func sayArrivals() {
        let clock = around.clock
        guard isOnScreen, arrivalTimer == nil, let next = arrivals.next(clock.now()) else { return }
        guard next > clock.now() else {
            say(L10n.room_timeline_new_messages(count: "\(arrivals.take(clock.now()))"))
            return
        }
        arrivalTimer = after(clock.now().duration(to: next)) { model in
            model.arrivalTimer = nil
            model.sayArrivals()
        }
    }

    private func say(_ text: LocalizedText) {
        guard isOnScreen else { return }
        sayings += 1
        said = RoomSaid(id: sayings, text: text)
    }

    private func after(_ time: Duration, _ then: @escaping @MainActor (ReadingModel) -> Void) -> Task<Void, Never> {
        let clock = around.clock
        let until = clock.now() + time
        return Task { [weak self] in
            do { try await clock.wait(until) } catch { return }
            guard let self, !Task.isCancelled, reporter.isOpen else { return }
            then(self)
        }
    }
}

extension ReadingModel: CustomReflectable {
    /// `dump` would print the messages' ids.
    public nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
