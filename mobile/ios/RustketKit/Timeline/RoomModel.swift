import Observation
import RustketCore

public enum RoomPhase: Equatable, Sendable, Unprinted {
    case opening
    case open
    /// It could not be opened, with the sentence that says why; `retry()` tries again.
    case failed(LocalizedText)
    /// Ended for good, not by the person: the room is gone or nobody is signed in any more. A thread also when it alone
    /// is gone or could not be opened.
    case closed(LocalizedText)
}

/// What the place of the messages shows.
public enum RoomContent: Equatable, Sendable {
    /// Neither a page nor a saved message is there yet.
    case loading
    /// The server says that there is no message.
    case empty
    case lines
}

/// An open room with what brings its timelines, on the way from one model to another.
struct OpenedRoom: Unprinted {
    let calls: any RoomCalls
    let feed: RoomFeed
    /// Of the model that had it.
    var exit: RoomExit?

    var chat: Chat { calls.chat }

    /// Nobody wants it any more.
    @MainActor
    func close() {
        exit?.close()
        calls.detach()
        feed.close()
    }
}

/// One room or thread that is open: its timeline, ready to be drawn. It opens the room when it is made and lets go of
/// it in `close()`; what it showed last stays, for a page that is sliding away. In the background it stays open.
@MainActor
@Observable
public final class RoomModel {
    public let chat: Chat
    /// The room that it belongs to.
    public var rid: String { chat.rid }
    public private(set) var phase: RoomPhase
    // All of one timeline, set together once its rows are made.
    /// Nil until the first timeline: the row of the room list knows the name before.
    public private(set) var header: RoomHeader?
    public private(set) var view = TimelineView.empty
    public private(set) var content = RoomContent.loading
    public private(set) var top = TopState.more
    /// Grows with each failure of the opening or of a page: the same sentence twice is two of them.
    public private(set) var failures = 0
    /// The sentence of the last of them. Not to be read off the page: the answer to "Retry" can be ahead of the
    /// timeline that ends the ring.
    @ObservationIgnored public private(set) var lastFailure: LocalizedText?
    /// The last of them stands on the page.
    public var isFailing: Bool { if case .failed = phase { true } else { top.isFailed || parent?.isFailed == true } }
    /// "Load older messages" stands at the top: the last page showed nothing.
    public private(set) var offersOlder = false
    public private(set) var typing: LocalizedText?
    /// The messages were saved on this device: the server has not answered yet.
    public private(set) var savedRows = false

    /// In place of the messages: why someone who is no member cannot read the room. Nil: it can be read.
    public private(set) var unreadable: LocalizedText?

    /// Of a thread, for its bar. Nil: it is a room, or no timeline has come.
    public private(set) var thread: ThreadFace?
    /// What stands in place of a thread's first message.
    public private(set) var parent: ThreadParent?
    /// The threads of this room in which a text of the person's waits, by their ids.
    @ObservationIgnored private var threadTexts: Set<String> = []
    /// There is one, or a reply that the core has and did not send: the mark of the button.
    private(set) var hasThreadText = false

    /// What of the room is read, and the ways through its unread messages.
    public let reading: ReadingModel

    /// The composer, and what becomes of the person's own messages.
    public let writing: RoomWriting

    /// What was opened over the messages: `over`.
    var laid: OverRoom? {
        didSet { if case .reacted(let old)? = oldValue?.kind, old !== who { old.close() } }
    }
    @ObservationIgnored var overs = 0

    /// The viewer over the messages. It stays when the message of its picture is deleted.
    public internal(set) var viewer: ViewerModel? {
        didSet {
            guard oldValue !== viewer else { return }
            oldValue?.close()
            coverChanged()
        }
    }
    /// What a tap on a file does, and a file that lies over the messages.
    public let files: RoomFiles
    /// The files that are chosen here and not sent yet. It outlives this model.
    public let sheet: SendSheet
    /// Those that are on their way or have failed.
    public let uploads: UploadStrip
    /// The button beside the field that offers to choose files.
    public var mayAttach: Bool { AttachRules.mayAttach(header, isEditing: writing.edit.isOpen) }

    /// The person chooses files: one of a message that is still loading does not open any more.
    public func goesToAttach() { acts() }
    @ObservationIgnored private var sending: UploadHandle?
    @ObservationIgnored let cover: RoomCover
    /// Of the page: one of the system's lies over it on which files are chosen, or is on its way.
    public var isUnderSystem = false {
        didSet { if oldValue != isUnderSystem { coverChanged() } }
    }
    /// Whatever of this room lies over it.
    @ObservationIgnored let isAppInFront: @MainActor () -> Bool

    /// The last menu that was opened.
    @ObservationIgnored var opening: MenuOpening?
    /// What the core has answered to it, for the next opening: that one's answer may come too late for it.
    @ObservationIgnored var known: KnownActions?

    /// When a tap on a reaction has asked for something last.
    @ObservationIgnored var tappedAt: ContinuousClock.Instant?

    /// How the list stood when it went off the screen, for `view.epoch`; nil: at its end.
    @ObservationIgnored public private(set) var place: TimelineHold?

    @ObservationIgnored let tracker: CallTracker
    @ObservationIgnored let around: RoomSurroundings
    @ObservationIgnored private let onGone: @MainActor () -> Void
    @ObservationIgnored private let onThreadGone: @MainActor (LocalizedText?) -> Void
    /// What names the thread to the core, for the first opening.
    @ObservationIgnored private let opener: String?
    @ObservationIgnored let log: @Sendable (String) -> Void
    /// The account's.
    @ObservationIgnored let changes: MessageChanges
    /// Nil once closed: the core of an account ends only with its last reference.
    @ObservationIgnored private var account: (any AccountCalls)?
    @ObservationIgnored private(set) var calls: (any RoomCalls)? { didSet { threadList?.roomChanged(calls) } }
    /// Of a room: the open list of its threads, which asks by the handle of this one.
    @ObservationIgnored weak var threadList: ThreadListModel?
    @ObservationIgnored private var feed: RoomFeed?
    /// Another one after each opening and each end: the answer to an older one counts no more.
    @ObservationIgnored private var number = 0

    @ObservationIgnored private(set) var setting: TimelineSetting?
    @ObservationIgnored private let builder = RowBuilder()
    /// What the header said of the keys before they were loaded anew.
    @ObservationIgnored private var heldRoom: HeldRoom?
    /// The newest one that is drawn or to be drawn.
    @ObservationIgnored private(set) var newest: TimelineSnapshot?
    /// Another timeline has begun after `newest`: nothing is asked for until it has something to show.
    @ObservationIgnored private(set) var isHeld = false
    /// `newest` has not been given to the builder with this setting yet.
    @ObservationIgnored private var isWaiting = false
    @ObservationIgnored private var isBuilding = false
    @ObservationIgnored private var divider: String?

    // Of the timeline on screen.
    @ObservationIgnored private var built = TimelineLines.empty
    @ObservationIgnored private var drawn: PagePlace?
    @ObservationIgnored private var drawnVersion: UInt64 = 0
    @ObservationIgnored private var drawnHasPage = false
    @ObservationIgnored private var drawnViewing: UInt64 = 0
    /// The failure of the edit that `untoldOfEdit` gave last.
    @ObservationIgnored var toldOfEdit: Int?
    /// Without the ways to a message, whose pages the top line shows as loading.
    @ObservationIgnored private var restingTop = TopState.more
    @ObservationIgnored private var tops = 0
    /// `parent` as the timeline has it, whatever is asked for.
    @ObservationIgnored private var parentHere: ThreadParent?
    @ObservationIgnored private var openSpoilers: Set<String> = []
    @ObservationIgnored private(set) var shownAnyway: Set<String> = []

    @ObservationIgnored private var trigger = PagingTrigger()
    @ObservationIgnored private var stalled: PagePlace.Oldest?
    @ObservationIgnored private var isAsking = false
    /// Who wants to know what becomes of the page that is asked for.
    @ObservationIgnored private var pageWaiters: [@MainActor (UnreadJump.Page) -> Void] = []
    /// The timeline that had the last failure of a page asked for here. The answer may be ahead of those before it:
    /// they would say "loading" and the same failure once more.
    @ObservationIgnored private var failed: PageAnswer?
    /// The timeline as the last page was answered: what it says of the parent may not be drawn yet.
    @ObservationIgnored private var answered: PageAnswer?
    /// The messages of the drawn timeline are loaded from this time on, all when nil; the greatest: it is not known.
    @ObservationIgnored private(set) var drawnFromMs: Int64?
    /// The number of the lines whose top was reached while a page was asked for.
    @ObservationIgnored private var waitingTop: Int?

    /// `opener`: as `message` of `AccountCalls.openRoom`. `onGone`: the room is not there any more; `onThreadGone`: only
    /// this thread is not, or could not be opened, with what is to be said of it; one of them is called once, after
    /// `phase` says so. `desk`: the account's for this page.
    init(
        chat: Chat, by opener: String? = nil, account: any AccountCalls, tracker: CallTracker,
        around: RoomSurroundings = RoomSurroundings(),
        desk: Composers.Desk? = nil, changes: MessageChanges? = nil, files: AccountFiles? = nil,
        onGone: @escaping @MainActor () -> Void,
        onThreadGone: @escaping @MainActor (LocalizedText?) -> Void = { _ in },
        log: @escaping @Sendable (String) -> Void
    ) {
        self.opener = opener
        self.onThreadGone = onThreadGone
        self.chat = chat
        self.account = account
        self.tracker = tracker
        let files = RoomFiles(files, or: { .own(account, tracker, around.clock, log) }, log: log)
        self.files = files
        cover = RoomCover()
        isAppInFront = around.isInFront
        let around = around.watched(files, cover)
        self.around = around
        self.onGone = onGone
        self.log = log
        self.changes = changes ?? MessageChanges(tracker: tracker, clock: around.clock, log: log)
        phase = .opening
        reading = ReadingModel(thread: chat.thread, around: around, tracker: tracker, log: log)
        writing = RoomWriting(
            desk ?? Composers(log: log).desk(chat), around: around, tracker: tracker, log: log)
        sheet = files.account.outgoing.sheet(chat)
        uploads = UploadStrip(around: around, tracker: tracker, log: log)
        connect()
        open()
    }

    /// Goes on with a room that is open already: nothing that came for it meanwhile is lost.
    init(
        _ opened: OpenedRoom, account: any AccountCalls, tracker: CallTracker,
        around: RoomSurroundings = RoomSurroundings(), desk: Composers.Desk? = nil, changes: MessageChanges? = nil,
        files: AccountFiles? = nil, onGone: @escaping @MainActor () -> Void,
        onThreadGone: @escaping @MainActor (LocalizedText?) -> Void = { _ in },
        log: @escaping @Sendable (String) -> Void
    ) {
        chat = opened.chat
        opener = nil
        self.onThreadGone = onThreadGone
        self.account = account
        self.tracker = tracker
        let files = RoomFiles(files, or: { .own(account, tracker, around.clock, log) }, log: log)
        self.files = files
        cover = RoomCover()
        isAppInFront = around.isInFront
        let around = around.watched(files, cover)
        self.around = around
        self.onGone = onGone
        self.log = log
        self.changes = changes ?? MessageChanges(tracker: tracker, clock: around.clock, log: log)
        phase = .open
        calls = opened.calls
        feed = opened.feed
        reading = ReadingModel(thread: chat.thread, around: around, tracker: tracker, log: log)
        writing = RoomWriting(
            desk ?? Composers(log: log).desk(chat), around: around, tracker: tracker, log: log)
        sheet = files.account.outgoing.sheet(chat)
        uploads = UploadStrip(around: around, tracker: tracker, log: log)
        connect()
        reading.begin(opened.calls)
        writing.begin(opened.calls, opened.exit)
        joinFiles(opened.calls, opened.feed)
        listen(to: opened.feed)
    }

    private func joinFiles(_ calls: any RoomCalls, _ feed: RoomFeed) {
        sending = files.account.outgoing.join(calls, feed.uploads, uploads)
        sheet.opened = { [weak self] in
            guard let self else { return }
            if sheet.isOpen { files.goesOn() }
            coverChanged()
        }
        if sheet.isOpen { coverChanged() }
    }

    /// Before the handle is detached.
    private func leaveFiles() {
        if let sending { files.account.outgoing.leave(sending) }
        sending = nil
    }

    private func connect() {
        writing.edit.room = self
        files.begin(self)
        writing.taken = { [weak reading] in reading?.sends() }
        writing.rowsChanged = { [weak self] in
            guard let self, newest != nil else { return }
            isWaiting = true
            build()
        }
        writing.timeline = { [weak self] in self.flatMap { $0.isHeld ? nil : $0.newest } }
        writing.page = { [weak self] in
            guard let self else { return $0(.none) }
            page($0)
        }
        reading.connect(
            page: { [weak self] in self?.page($0) },
            jumpChanged: { [weak self] in
                self?.drawTop()
                self?.draw()
            })
    }

    /// The button in the bar that opens the list of the room's threads, `AppModel.openThreads(of:)`; nil: there is
    /// none, as in a thread.
    public var threadsButton: ThreadsButton? {
        chat.thread == nil ? ThreadListRules.button(header, hasText: hasThreadText) : nil
    }

    /// Nobody has it any more, and nothing has ended it: its page slides away as it was.
    public var isLeft: Bool { calls == nil && phase == .open }

    /// Another page lies over this one.
    public var isUnderPage: Bool { !around.isOnTop() }

    /// The page has an older header than the composer, which knows each timeline before its lines are made.
    public var isHeaderBehind: Bool { newest.map { drawnHeader($0) != header } ?? false }

    /// Nothing is drawn before the first one. To be given again whenever the language, the zone, the form of
    /// times or the day changes.
    public func draw(in setting: TimelineSetting) {
        self.setting = setting
        isWaiting = newest != nil
        build()
    }

    /// After a failed opening.
    public func retry() {
        guard case .failed = phase else { return }
        open()
    }

    /// The top line is on screen in the lines of `number`, a number of `view`. To be told after each layout:
    /// whether a page is asked for is decided here.
    public func topReached(_ number: Int) {
        // The list is about to take newer lines and tells it again then.
        guard number == view.number, let drawn, calls != nil, !isHeld else { return }
        if isAsking {
            waitingTop = number
            return
        }
        if trigger.asks(drawn) { loadOlder() }
    }

    /// "Retry" under a page that failed, and "Load older messages".
    public func loadOlder() {
        guard let calls, let before = newest.map(PagePlace.init), !isAsking, !isHeld else { return }
        isAsking = true
        // The timeline that says so may never be drawn, since a newer one is there before it.
        if restingTop.isFailed || parentHere?.isFailed == true {
            drawTop(restingTop.isFailed ? .loading : nil)
            draw()
        }
        followViewer()
        let number = number
        Task { [weak self, tracker] in
            let older = await Self.older(calls, tracker)
            self?.loaded(before, older, number)
        }
    }

    /// For the jump and the quotes. A page that is asked for already is its page too.
    private func page(_ answered: @escaping @MainActor (UnreadJump.Page) -> Void) {
        loadOlder()
        if isAsking { pageWaiters.append(answered) } else { answered(.none) }
    }

    /// The spoilers of a message, by a tap.
    public func openSpoilers(of id: String) {
        guard openSpoilers.insert(id).inserted else { return }
        draw(tapped: TimelineLines.id(ofMessage: id))
    }

    /// The message of an ignored or blocked author, by a tap.
    public func showAnyway(_ id: String) {
        guard shownAnyway.insert(id).inserted else { return }
        draw(tapped: TimelineLines.id(ofMessage: id))
    }

    /// Where the quote of `quoted` in the message leads. Nil: to this room, if anywhere.
    func quoteTarget(_ message: String, quoted: String) async -> LinkTarget? {
        guard let calls else { return nil }
        do {
            return try await tracker.run { try await calls.quoteTarget(message, quoted: quoted) }
        } catch {
            log("quote not followed: \(ErrorName.of(error))")
            return nil
        }
    }

    /// How the list stands, before it goes off the screen. That of another timeline is forgotten.
    public func keep(_ place: TimelineHold?, epoch: UInt64) {
        if epoch == view.epoch { self.place = place }
    }

    func close() {
        reading.end()
        writing.end()
        leaveFiles()
        calls?.detach()
        end()
    }

    /// Gives the open room away instead of closing it, and is closed itself. Nil: it is not open.
    func handOver() -> OpenedRoom? {
        guard let calls, let feed else { return nil }
        reading.end()
        let exit = writing.handOver()
        leaveFiles()
        feed.pause()
        self.feed = nil
        end()
        return OpenedRoom(calls: calls, feed: feed, exit: exit)
    }

    private func end() {
        number += 1
        writing.edit.leave(self)
        calls = nil
        account = nil
        feed?.close()
        feed = nil
        newest = nil
        laid = nil
        viewer = nil
        files.end()
        opening?.end()
        opening = nil
        known = nil
        isHeld = false
        isWaiting = false
        pageWaiters = []
    }

    // Opening

    private func open() {
        guard let account else { return }
        number += 1
        phase = .opening
        let feed = RoomFeed()
        self.feed = feed
        Task { [weak self, tracker, chat, opener, number] in
            do {
                let room = try await tracker.run {
                    try await account.openRoom(chat, by: opener, observer: feed.relay)
                }
                guard let self, self.number == number else { return room.detach() }
                calls = room
                phase = .open
                reading.begin(room)
                writing.begin(room)
                joinFiles(room, feed)
                listen(to: feed)
            } catch {
                self?.failed(error, number)
            }
        }
    }

    private func failed(_ error: any Error, _ number: Int) {
        guard number == self.number else { return }
        log("\(chat.thread == nil ? "room" : "thread") not opened: \(ErrorName.of(error))")
        feed?.close()
        feed = nil
        let kind = (error as? FfiError)?.info().kind
        // Of a thread there is nothing to be tried again: its room lies under it, and hears by itself that it is gone or
        // that nobody is signed in.
        guard chat.thread == nil else {
            let isOfRoom = kind == .unknownRoom || kind == .notSignedIn || !Sentences.worthTelling(error)
            leaves(saying: isOfRoom ? nil : Sentences.inRoom(error))
            // Asked by a reply, that one alone may be gone.
            if kind == .refused(refusal: .messageGone), opener ?? chat.thread == chat.thread { around.threadIsGone() }
            return
        }
        switch kind {
        case .unknownRoom: closed(.gone)
        case .notSignedIn: closed(.signedOut)
        default:
            let sentence = L10n.mobile_room_open_failed(error: Sentences.inRoom(error))
            phase = .failed(sentence)
            count(sentence)
        }
    }

    private func listen(to feed: RoomFeed) {
        feed.listen(onTimeline: { [weak self] in self?.take($0) }, onClosed: { [weak self] in self?.closed($0) })
    }

    /// The core has ended the room, or never had it.
    private func closed(_ reason: RoomClosedReason) {
        // What was sent there and did not get out has no row any more.
        let lost = reason == .threadGone ? writing.lostWithThread() : nil
        if lost != nil { around.saidLost() }
        writing.ended(isGone: reason != .signedOut)
        close()
        if reason == .threadGone { around.threadIsGone() }
        let (closed, isOfRoom) = ThreadRules.closed(reason)
        let sentence = lost ?? closed
        phase = .closed(sentence)
        guard reason != .signedOut else { return }
        if isOfRoom { onGone() } else { onThreadGone(lost ?? around.said(closed, of: header?.name)) }
    }

    /// The thread did not open.
    private func leaves(saying sentence: LocalizedText?) {
        close()
        phase = .closed(sentence ?? L10n.mobile_thread_closed_gone)
        onThreadGone(sentence.map { around.said($0, of: around.row()?.name) })
    }

    /// The threads in which a text of the person's waits are others, or `hasAny`: `hasThreadText`.
    func texts(in threads: Set<String>, hasAny: Bool) {
        guard chat.thread == nil else { return }
        if hasThreadText != hasAny { hasThreadText = hasAny }
        guard threads != threadTexts else { return }
        threadTexts = threads
        draw()
    }

    // The timeline

    private func take(_ snapshot: TimelineSnapshot) {
        writing.take(snapshot)
        sheet.saw(snapshot.header)
        uploads.saw(snapshot.header)
        isHeld = newest.map { ResetRules.keeps($0, over: snapshot) } ?? false
        guard !isHeld else {
            reading.hold()
            return hold()
        }
        // Also of one that is never drawn, since a newer one is there before it.
        divider = DividerRules.drawn(
            snapshot.unreadDividerId, before: divider, sameEpoch: snapshot.epoch == newest?.epoch)
        newest = snapshot
        heldRoom = HeldRoom(snapshot.header, around.keys()) ?? heldRoom
        threadList?.headerChanged(snapshot.header)
        dropOver()
        files.rowsChanged()
        followWho()
        if let id = writing.edit.message, isDeleted(id, atMs: writing.edit.atMs) { writing.edit.messageIsGone() }
        reading.take(snapshot)
        writing.timelineChanged()
        isWaiting = true
        build()
    }

    /// The old lines stay, but of the old timeline nobody types and no page can be asked for.
    private func hold() {
        if typing != nil { typing = nil }
        drawTop(.loading)
        draw()
    }

    /// One at a time; of those that come meanwhile only the newest.
    private func build() {
        guard isWaiting, !isBuilding, let newest, let setting else { return }
        isWaiting = false
        isBuilding = true
        let (header, keys, sealed) = (drawnHeader(newest), around.keys().settled, writing.sealed)
        Task { [weak self, builder, divider, number] in
            let lines = await builder.build(
                newest, header: header, keys: keys, sealed: sealed, divider: divider, in: setting)
            self?.finished(lines, of: newest, header, number)
        }
    }

    /// While the account's keys load, what they had decided before stands.
    private func drawnHeader(_ snapshot: TimelineSnapshot) -> RoomHeader {
        heldRoom?.header(snapshot.header, around.keys()) ?? snapshot.header
    }

    /// The account's keys stand otherwise than before.
    func keysChanged() {
        guard let newest else { return }
        heldRoom = HeldRoom(newest.header, around.keys()) ?? heldRoom
        isWaiting = true
        build()
    }

    private func finished(
        _ lines: TimelineLines, of snapshot: TimelineSnapshot, _ header: RoomHeader, _ number: Int
    ) {
        isBuilding = false
        guard number == self.number else { return }
        if snapshot.epoch != view.epoch {
            openSpoilers = []
            shownAnyway = []
            place = nil
        }
        built = lines
        let page = PagePlace(snapshot)
        drawn = page
        drawnVersion = snapshot.version
        drawnHasPage = snapshot.firstPageLoaded && !snapshot.savedRows
        drawnViewing = snapshot.viewing
        drawnFromMs = snapshot.loadedFromMs ?? (snapshot.hasMoreBefore ? .max : nil)
        if self.header != header { self.header = header }
        writing.draws(header)
        let typing = isHeld ? nil : snapshot.typing
        if self.typing != typing { self.typing = typing }
        if savedRows != snapshot.savedRows { savedRows = snapshot.savedRows }
        let unreadable = Self.unreadable(snapshot)
        if self.unreadable != unreadable { self.unreadable = unreadable }
        let thread = snapshot.thread.map(ThreadFace.init)
        if self.thread != thread {
            // The line of the replies has their number.
            if self.thread?.replies != thread?.replies { tops += 1 }
            self.thread = thread
        }
        parentHere = ThreadParent.of(snapshot)
        let content = Self.content(snapshot)
        if self.content != content { self.content = content }
        drawTop(top(of: snapshot))
        draw(epoch: snapshot.epoch)
        writing.drew(snapshot)
        build()
    }

    private static func content(_ snapshot: TimelineSnapshot) -> RoomContent {
        // A thread begins with a message, or with what stands for it.
        if let thread = snapshot.thread {
            return snapshot.firstPageLoaded || thread.parent != nil || thread.parentError != nil ? .lines : .loading
        }
        if snapshot.firstPageLoaded {
            return snapshot.rows.isEmpty && TopState.of(snapshot) == .start ? .empty : .lines
        }
        // Live messages alone are not the room.
        return snapshot.loadingBefore && !snapshot.savedRows ? .loading : .lines
    }

    private static func unreadable(_ snapshot: TimelineSnapshot) -> LocalizedText? {
        guard snapshot.isUnreadable else { return nil }
        return snapshot.header.join == nil ? L10n.mobile_join_cannot_read : L10n.mobile_join_to_read
    }

    /// The conversation begins only where the server's page says so.
    fileprivate nonisolated static func top(_ snapshot: TimelineSnapshot) -> TopState {
        let top = TopState.of(snapshot)
        return top == .start && !snapshot.firstPageLoaded ? .more : top
    }

    private func top(of snapshot: TimelineSnapshot) -> TopState {
        if isHeld { return .loading }
        let top = Self.top(snapshot)
        // While a page is asked for a failure is the last one's, or is said with the answer.
        if isAsking { return top.isFailed ? .loading : top }
        return failed?.isAhead(of: snapshot) == true ? restingTop : top
    }

    /// Without a state: as it rests, with the jump or without.
    private func drawTop(_ state: TopState? = nil) {
        if let state { restingTop = state }
        let state = reading.isJumping || reading.isSeeking ? .loading : restingTop
        let offers = !isHeld && drawn.map { LoadMoreRules.offers($0, stalled: stalled) } ?? false
        guard state != top || offers != offersOlder else { return }
        tops += 1
        if case .failed(let sentence) = state, !top.isFailed { count(sentence) }
        if top != state { top = state }
        if offersOlder != offers { offersOlder = offers }
    }

    private func drawParent() {
        // As for the top: a failure is the last one's while it is tried again.
        let isTried = isAsking || answered?.isAhead(of: drawn, drawnVersion) == true
        let state = parentHere?.isFailed == true && isTried ? .loading : parentHere
        guard state != parent else { return }
        tops += 1
        if case .failed(let sentence)? = state { count(sentence) }
        parent = state
    }

    private func count(_ failure: LocalizedText) {
        lastFailure = failure
        failures += 1
    }

    /// Without an epoch: the same timeline looks different.
    private func draw(epoch: UInt64? = nil, tapped: String? = nil) {
        guard drawn != nil else { return }
        defer {
            reading.drew(
                ReadingModel.Drawn(
                    number: view.number, epoch: view.epoch, version: drawnVersion, hasPage: drawnHasPage,
                    rows: built.loaded))
            nameQuotes()
            followViewer()
        }
        let epoch = epoch ?? view.epoch
        drawParent()
        var lines = built.lines
        for index in lines.indices.prefix(2) where [TimelineLines.top, TimelineLines.parent].contains(lines[index].id) {
            let old = lines[index]
            lines[index] = TimelineLine(
                id: old.id, revision: UInt64(tops), look: old.look, atMs: old.atMs, isMessage: false)
        }
        if !openSpoilers.isEmpty || !shownAnyway.isEmpty || !threadTexts.isEmpty {
            let spoilers = Set(openSpoilers.map(TimelineLines.id(ofMessage:)))
            let anyway = Set(shownAnyway.map(TimelineLines.id(ofMessage:)))
            let texts = Set(threadTexts.map(TimelineLines.id(ofMessage:)))
            lines = lines.map { line in
                let id = line.id
                return line.opened(
                    spoilers: spoilers.contains(id), anyway: anyway.contains(id), text: texts.contains(id))
            }
        }
        guard
            view.number == 0 || epoch != view.epoch || drawnViewing != view.viewing || lines != view.lines
        else { return }
        view = TimelineView(
            epoch: epoch, number: view.number + 1, viewing: drawnViewing, lines: lines, items: built.items,
            top: (top, offersOlder), replies: thread?.replies, parent: parent, tapped: tapped)
    }

    // Older messages

    /// For the viewer: a page is under way until its lines are drawn.
    var olderPictures: OlderPictures {
        let isComing =
            answered.map { !$0.top.isFailed && $0.place.oldest.epoch == view.epoch && $0.version > drawnVersion }
            ?? false
        if isAsking || isHeld || isComing { return .loading }
        switch restingTop {
        case .start: return .nothing
        case .more: return .more
        case .loading: return .loading
        case .failed: return .failed
        }
    }

    private struct Older: Sendable, Unprinted {
        /// What counts is how the timeline stands afterwards, whatever the call says: it answers false also while
        /// another page is loading.
        let after: PageAnswer?
        let page: UnreadJump.Page
        let error: (any Error)?
    }

    /// Read off the main actor, since it copies every row.
    private static func older(_ calls: any RoomCalls, _ tracker: CallTracker) async -> Older {
        let answer = try? await tracker.run { () -> Older in
            do {
                let came = try await calls.loadOlder()
                let after = calls.snapshot()
                return Older(
                    after: PageAnswer(after),
                    page: came ? .came(epoch: after.epoch, version: after.version) : .none, error: nil)
            } catch {
                var page = UnreadJump.Page.failed
                if case .rateLimited(let retryAfterMs)? = (error as? FfiError)?.info().kind {
                    page = .limited(retryAfterMs: retryAfterMs)
                }
                return Older(after: PageAnswer(calls.snapshot()), page: page, error: error)
            }
        }
        return answer ?? Older(after: nil, page: .failed, error: nil)
    }

    private func loaded(_ before: PagePlace, _ older: Older, _ number: Int) {
        guard number == self.number else { return }
        isAsking = false
        answered = older.after
        // The top line says it.
        if let error = older.error { log("older messages not loaded: \(ErrorName.of(error))") }
        let waiters = pageWaiters
        pageWaiters = []
        // The jump may ask for the next page here.
        for answered in waiters { answered(older.page) }
        stalled = older.after.flatMap { LoadMoreRules.stalled(before: before, after: $0.place) }
        if let after = older.after, after.top.isFailed, after.place.oldest.epoch == view.epoch, !isHeld, !isAsking {
            failed = after
            drawTop(after.top)
        } else {
            // A timeline on its way says it itself.
            drawTop(isBuilding || isWaiting ? restingTop : newest.map(top(of:)) ?? restingTop)
        }
        draw()
        // Of lines that are gone it says nothing: the list tells it again.
        if let waitingTop {
            self.waitingTop = nil
            topReached(waitingTop)
        }
    }
}

extension TimelineSnapshot {
    /// The core asks for no page of a preview that the server does not show.
    var isUnreadable: Bool {
        header.send == .notJoined && !firstPageLoaded && !loadingBefore && historyError == nil
    }
}

/// The timeline as it stood when a page was answered.
private struct PageAnswer: Sendable, Unprinted {
    let place: PagePlace
    let top: TopState
    let version: UInt64

    init(_ snapshot: TimelineSnapshot) {
        place = PagePlace(snapshot)
        top = RoomModel.top(snapshot)
        version = snapshot.version
    }

    func isAhead(of drawn: PagePlace?, _ number: UInt64) -> Bool {
        place.oldest.epoch == drawn?.oldest.epoch && version > number
    }

    func isAhead(of snapshot: TimelineSnapshot) -> Bool {
        place.oldest.epoch == snapshot.epoch && version > snapshot.version
    }
}

extension RoomModel: CustomReflectable {
    /// `dump` would print the messages.
    public nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
