import Observation
import RustketCore

/// What of an open room is read, and the ways through its unread messages. The room's model tells it of every
/// timeline, the list of every layout.
@MainActor
@Observable
public final class ReadingModel {
    /// Nil: the list goes nowhere. Each number once, and `moved(_:)` when it is there.
    public private(set) var target: ScrollTarget?
    /// Older pages are loaded on the way to the first unread message.
    public private(set) var isJumping = false
    /// A message that a link or a quote names is looked for.
    private(set) var isSeeking = false
    /// The line of that message, for a moment after the list went there.
    public private(set) var lit: String?
    public private(set) var said: RoomSaid?
    /// The newest message is not to be seen to its end, so there is a way to it.
    private var isAway = false
    /// How many messages of others wait below: the number on the button to the newest one.
    public private(set) var below = 0
    /// Nil: no timeline has come.
    private var facts: UnreadBarRules.Facts?
    /// The room is before the person's eyes with what the server has, as far as the room can tell.
    private(set) var showsAll = false

    /// Of the thread whose page it is; nil: a room's.
    @ObservationIgnored private let thread: String?
    @ObservationIgnored let around: RoomSurroundings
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
    /// The person marks the room as unread.
    @ObservationIgnored private var isLeaving = false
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
    /// The bar as it was when the last jump began.
    @ObservationIgnored private var barAtTap: UnreadBar?
    /// A message to go to, once the timeline that has it is drawn.
    @ObservationIgnored private var found: (line: String, epoch: UInt64, version: UInt64)?
    /// What a link or a quote names, until the list has gone there. It outlives the background, and a room that is
    /// not open yet.
    @ObservationIgnored private var sought: Sought? {
        // However the way ends: the list stands there, or it stays where it is.
        didSet { if sought == nil { reporter.resume(.way) } }
    }
    @ObservationIgnored private var seek: MessageSeek?
    /// It is not looked for yet: the room is not open, or it cannot be read before the person has joined.
    @ObservationIgnored private var seekWaits = false
    /// Its line, when the list has gone there: whether it did, the next layout at rest tells.
    @ObservationIgnored private var arrival: String?
    @ObservationIgnored private var litTimer: Task<Void, Never>?
    /// The number of the movement by the app that runs.
    @ObservationIgnored private var movement: Int?
    @ObservationIgnored private var movements = 0
    @ObservationIgnored private var sayings = 0
    @ObservationIgnored private var isMarking = false
    /// A message was sent from an older place while the list was not on screen.
    @ObservationIgnored private var hasSent = false
    @ObservationIgnored private(set) var wishes = ListWishes()

    init(
        thread: String? = nil, around: RoomSurroundings, tracker: CallTracker, log: @escaping @Sendable (String) -> Void
    ) {
        self.thread = thread
        self.around = around
        self.tracker = tracker
        self.log = log
    }

    /// `page` asks for an older page; `jumpChanged`: `isJumping` or `isSeeking` is another one.
    func connect(
        page: @escaping @MainActor (@escaping @MainActor (UnreadJump.Page) -> Void) -> Void,
        jumpChanged: @escaping @MainActor () -> Void
    ) {
        self.page = page
        self.jumpChanged = jumpChanged
    }

    /// The room is before the person's eyes, whatever of it is there. Not before its first timeline.
    var isSeen: Bool { facts?.isVisible == true }

    // For the screen

    /// The bar over the messages; nil: there is none. A thread has none: what is unread there the room's line says.
    public var bar: UnreadBar? {
        guard thread == nil, let facts else { return nil }
        let row = around.row()
        let now = UnreadBarRules.bar(kind: row?.kind, count: row?.indicator.count ?? 0, facts)
        return UnreadBarRules.shown(now, atTap: isJumping ? barAtTap : nil)
    }

    /// The words of the button to the newest message; nil: there is none.
    public var toNewest: LocalizedText? {
        guard isAway else { return nil }
        return below > 0 ? newMessages(below) : L10n.room_timeline_jump_to_latest
    }

    private func newMessages(_ count: Int) -> LocalizedText {
        thread == nil
            ? L10n.room_timeline_new_messages(count: "\(count)") : L10n.room_panel_thread_new_replies(count: "\(count)")
    }

    /// The bar's "jump to the first unread". One at a time, but each tap is a wish.
    public func jumpToFirstUnread() {
        guard thread == nil, isOnScreen else { return }
        wishes.elsewhere()
        guard jump == nil, sought != nil || found == nil else { return }
        stopSeek()
        let jump = UnreadJump(
            clock: around.clock, timeline: { [weak self] in self.flatMap { $0.isHeld ? nil : $0.newest } }, page: page,
            ended: { [weak self] in self?.jumped($0) })
        barAtTap = bar
        self.jump = jump
        jump.start()
        showJump()
    }

    public func goToNewest() {
        guard isOnScreen else { return }
        stopJump()
        stopSeek()
        go(to: .newest)
    }

    /// The tap on "Send". Any way goes on until the message is there: it may be refused.
    func sends() { wishes.sends() }

    /// The message is there: the list goes to its end, or does so once it is on screen again, unless the person has gone
    /// elsewhere since the tap.
    public func sent() {
        guard wishes.sent() else { return }
        stopJump()
        endSeek()
        guard isAway || movement != nil else { return }
        if isOnScreen { go(to: .newest, isAsked: false) } else { hasSent = true }
    }

    /// The bar's "mark as read". One at a time. The threads stay as they are.
    public func markRead() {
        guard thread == nil, let calls, !isMarking else { return }
        isMarking = true
        // Nothing is unread any more: there is nowhere to go.
        if sought == nil { stopJump() }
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
            if !isAway, layout.isSettled { counter.seen = lastSeen(drawn.rows.lines) }
            if self.isAway != isAway {
                self.isAway = isAway
                countBelow()
            }
        }
        refresh()
        if let drawn, layout.isSettled {
            reporter.report(visible.map(\.id), of: drawn.rows, viewing: layout.viewing)
        }
        if let arrival, let drawn, layout.number == drawn.number, layout.isSettled {
            self.arrival = nil
            // A finger that rests on the list keeps it where it is.
            if visible.contains(where: { $0.id == arrival }) { light(arrival) }
        }
        settle()
    }

    /// Something of it has changed without a layout.
    public func listChanged(_ list: ListOnScreen) {
        self.list = list
        refresh()
        settle()
    }

    /// A sheet or the menu of a row lies over the list.
    var isUnderSomething: Bool { list.isPresentedOver || reporter.isPaused(.menu) }

    /// The list goes off the screen for good.
    public func listGone() { listChanged(.away) }

    /// A finger begins to move the list: it goes nowhere by itself any more.
    public func touched() {
        stopJump()
        stopSeek()
        settle()
    }

    /// The list begins a movement that nobody here asked for: the tap on the status bar. Its number is for
    /// `moved(_:)`.
    public func moves() -> Int {
        stopJump()
        stopSeek()
        let number = move()
        settle()
        return number
    }

    /// The movement of this number has ended, wherever, also when a finger took over and let go, or when there was
    /// nothing to do. An older one than the last says nothing.
    public func moved(_ number: Int) {
        guard number == movement else { return }
        if let sought, isGoing {
            self.sought = nil
            arrival = TimelineLines.id(ofMessage: sought.message)
        }
        movement = nil
        target = nil
        reporter.resume(.movement)
        settle()
    }

    // From the room and the app

    func begin(_ calls: any RoomCalls) {
        self.calls = calls
        reporter.begin(calls)
        startSeek()
    }

    /// Goes to a message of this room, however far back; the newest one counts. `isQuote`: a quote names it, which
    /// may be of any room. The list goes there once the room is before the person's eyes. `since`: the person has asked
    /// for it then; nil: now. `atMs`, `isOfThread`: as for `MessageSeek`.
    func show(
        _ message: String, isQuote: Bool = false, atMs: Int64? = nil, isOfThread: Bool = false,
        since: ListWishes.Moment? = nil
    ) {
        if let since, wishes.areOver(since: since) { return }
        if since == nil { stopSeek() }
        look(for: Sought(message: message, isQuote: isQuote, atMs: atMs, isOfThread: isOfThread))
    }

    private func look(for next: Sought) {
        stopJump()
        endSeek()
        litTimer?.cancel()
        if lit != nil { lit = nil }
        // A thread is read to its newest reply, and that is what the list shows until then.
        if thread != nil { reporter.pause(.way) }
        sought = next
        seekWaits = true
        startSeek()
    }

    /// It has not come there yet.
    var seeks: Bool { sought != nil }

    /// The person went elsewhere: nothing leads to the message any more. `isLeft`: only the app was left; what they have
    /// sent is still shown when they are back.
    func stopSeek(isLeft: Bool = false) {
        if !isLeft {
            hasSent = false
            wishes.elsewhere()
        }
        endSeek()
    }

    private func endSeek() {
        seek?.cancel()
        seek = nil
        if sought != nil { found = nil }
        sought = nil
        seekWaits = false
        arrival = nil
        showSeek()
    }

    /// Nothing is told afterwards. The handle may live on, in another model or until a change is answered, and nobody
    /// sees what comes for it then.
    func end() {
        reporter.show(false)
        reporter.end()
        calls = nil
        stopJump()
        stopSeek()
        movement = nil
        target = nil
        arrivalTimer?.cancel()
        waitTimer?.cancel()
        litTimer?.cancel()
        newest = nil
        first = nil
        isOnScreen = false
        hasPage = false
        seeAll()
        facts = nil
        isAway = false
        said = nil
    }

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
        if isOther { losePage() }
        reporter.take(isPreview: timeline.header.send == .notJoined)
        if isOther { startOver() }
        reporter.take(viewing: timeline.viewing)
        if isOnScreen { arrivals.seen(timeline) }
        countBelow()
        jump?.changed()
        refresh()
        startSeek()
        settle()
    }

    /// The list opens the other timeline at its end by itself.
    private func startOver() {
        // The core's answer can come before the timeline that it speaks of.
        let isPast = found.map { $0.epoch < newest?.epoch ?? 0 } ?? (movement != nil && seek == nil)
        if isPast { found = nil }
        arrival = nil
        let again = isPast ? sought : nil
        if again != nil { sought = nil }
        if let movement { moved(movement) }
        if let again { look(for: again) }
        hasSent = false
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
        isOnScreen =
            !isLeaving && RoomOnScreen.holds(isOpen: reporter.isOpen, isInFront: around.isInFront(), list: list)
        tellVisible()
        guard isOnScreen != wasOnScreen else { return }
        if isOnScreen {
            if let newest { arrivals.seen(newest) }
            goToFound()
            if hasSent {
                hasSent = false
                go(to: .newest, isAsked: false)
            }
        } else {
            if sought == nil { stopJump() }
            movement = nil
            target = nil
            arrivalTimer?.cancel()
            arrivalTimer = nil
            // The list was on its way there: once more when the room is back.
            arrival = nil
            if let sought, isGoing, let newest {
                found = (TimelineLines.id(ofMessage: sought.message), newest.epoch, newest.version)
            }
        }
        settle()
    }

    /// The person marks the room as unread, and its page is about to go: nothing of it is seen any more.
    func leaves() {
        isLeaving = true
        refresh()
    }

    private func losePage() {
        hasPage = false
        tellVisible()
    }

    /// Nothing else tells the core that the room is shown.
    private func tellVisible() {
        seeAll()
        let isVisible = isOnScreen && hasPage
        guard isVisible != reporter.isVisible else { return }
        reporter.show(isVisible)
        // A movement that began before the page came goes on.
        if isVisible, movement != nil { reporter.pause(.movement) }
    }

    private func seeAll() {
        let next = isOnScreen && hasPage && newest.map { $0.reading != .catchingUp } ?? false
        if showsAll != next { showsAll = next }
    }

    /// Brings what the screen reads up to date.
    private func settle() {
        seeAll()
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

    /// The newest message of these lines. The first one of a thread only while the thread has no replies: those that are
    /// still to load are not new.
    private func lastSeen(_ lines: [TimelineLine]) -> String? {
        guard let id = lines.last(where: \.isMessage).map({ TimelineLines.message(ofLine: $0.id) }),
            id != thread || newest.map({ $0.firstPageLoaded && !$0.hasMoreBefore && $0.rows.isEmpty }) == true
        else { return nil }
        return id
    }

    /// Whoever sees the newest message sees what comes; elsewhere it waits below.
    private func countBelow() {
        let below = !isAway ? 0 : counter.count(newest?.messages ?? [])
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
        guard isOnScreen, let found, let drawn, drawn.epoch == found.epoch, drawn.version >= found.version else {
            return
        }
        self.found = nil
        // Deleted after it was found.
        guard sought == nil || drawn.rows.time(found.line) != nil else {
            sought = nil
            return around.tell(L10n.mobile_show_gone)
        }
        go(to: .line(found.line))
    }

    private func go(to place: ScrollTarget.Place, isAsked: Bool = true) {
        target = ScrollTarget(number: move(), place: place, isAsked: isAsked)
        settle()
    }

    private func move() -> Int {
        movements += 1
        movement = movements
        target = nil
        reporter.pause(.movement)
        return movements
    }

    // A message that is named

    /// The list is on its way to it.
    private var isGoing: Bool { sought != nil && !seekWaits && seek == nil && found == nil }

    private func startSeek() {
        guard let calls, let sought, seekWaits, let newest, !newest.isUnreadable else { return }
        seekWaits = false
        let seek = MessageSeek(
            calls: calls, clock: around.clock, tracker: tracker, log: log,
            hasThreads: { [weak self] in self?.newest?.header.threads ?? true },
            ended: { [weak self] in self?.sought($0) })
        self.seek = seek
        seek.start(sought.message, isQuote: sought.isQuote, atMs: sought.atMs, isOfThread: sought.isOfThread)
        showSeek()
    }

    private func sought(_ end: MessageSeek.End) {
        guard let sought else { return }
        seek = nil
        switch end {
        case .shown(let epoch, let version):
            found = (TimelineLines.id(ofMessage: sought.message), epoch, version)
            goToFound()
        case .elsewhere(let found):
            self.sought = nil
            around.elsewhere(found)
        case .none(let sentence):
            self.sought = nil
            if let sentence { around.tell(sentence) }
        case .noPage(let sentence):
            self.sought = nil
            // Else the line at the top says it, before the person's eyes.
            if !showsTop, let sentence { around.tell(sentence) }
        }
        showSeek()
    }

    private func showSeek() {
        let isSeeking = seek != nil
        guard self.isSeeking != isSeeking else { return }
        self.isSeeking = isSeeking
        jumpChanged()
    }

    private func light(_ line: String) {
        lit = line
        litTimer?.cancel()
        litTimer = after(Self.litTime) { $0.lit = nil }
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
            say(newMessages(arrivals.take(clock.now())))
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
