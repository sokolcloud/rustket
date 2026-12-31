import Observation
import RustketCore

/// The list of a room's threads: its filter, the words that are searched for, and the rows, ready to be drawn. It asks
/// the room that is open under it. One list of the core at a time: another filter or other words are another list, and
/// what comes of the one before is dropped.
@MainActor
@Observable
public final class ThreadListModel {
    public let rid: String
    public private(set) var filter: ThreadFilter
    /// As typed, cut where the core takes no more.
    public private(set) var words = ""
    /// Why nobody searches in this room, in place of the field; nil: there is a field.
    public private(set) var block: LocalizedText?
    /// First those of the threads in which a text of the person's waits, then those of the filter, as the core has
    /// them.
    public private(set) var rows: [ThreadListRowValue] = []
    public private(set) var footer = ThreadListFooter.loading
    /// Grows with every change of what stands there and each answer: `endReached` names it.
    public private(set) var number = 0
    /// Another one for each list that the person has asked for, which begins at its top.
    public private(set) var listNumber = 0
    /// How the list has ended, to be said once for each that the person has asked for.
    public private(set) var outcome: SearchOutcome?
    /// Grows with each failure: the same sentence twice is two of them.
    public private(set) var failures = 0

    /// Of the list that was asked for last.
    @ObservationIgnored private var listed: ThreadListQuery
    @ObservationIgnored private var why: SearchBlock?
    @ObservationIgnored private var state = ThreadListState()
    @ObservationIgnored private var version: UInt64 = 0
    @ObservationIgnored private var handle: (any ThreadListCalls)?
    @ObservationIgnored private var feed: ThreadListFeed?
    /// Another one for each list and for the end: the answer to an older one counts no more.
    @ObservationIgnored private var opening = 0
    /// The list is asked for once more, for another handle of the room: the old rows stay until it has something to
    /// show.
    @ObservationIgnored private var isRenewed = false
    @ObservationIgnored private var isOutcomeDue = false
    @ObservationIgnored private var typing: Task<Void, Never>?
    @ObservationIgnored private var isClosed = false

    /// The texts that wait stay as they are while a finger is on the list or it moves: their rows stand over the
    /// others, which would jump.
    @ObservationIgnored private var hold: ListHold<[WaitingText]>
    @ObservationIgnored private var isTouched = false
    @ObservationIgnored private var isMoving = false

    @ObservationIgnored private var room: (any RoomCalls)?
    @ObservationIgnored private var header: RoomHeader?
    @ObservationIgnored private var setting: TimelineSetting?
    @ObservationIgnored private var context: RowContext?
    @ObservationIgnored private var drawn: [String: Drawn] = [:]
    /// Held as long as their rows are here: `MessageChanges.state`.
    @ObservationIgnored private var changeStates: [String: MessageState] = [:]

    @ObservationIgnored private let tracker: CallTracker
    @ObservationIgnored private let clock: ModelClock
    @ObservationIgnored private let changes: MessageChanges
    @ObservationIgnored private let texts: @MainActor () -> [WaitingText]
    @ObservationIgnored private let goesOn: @MainActor () -> Void
    @ObservationIgnored private let onEnd: @MainActor () -> Void
    @ObservationIgnored private let log: @Sendable (String) -> Void

    /// What a row was made of.
    private struct Drawn: Unprinted {
        let row: ThreadListRow?
        let waiting: WaitingText?
        let value: ThreadListRowValue
    }

    /// `room`: the open one, nil until it is there (`roomChanged`); `texts`: of the person's that wait in threads of
    /// it; `goesOn`: the person does something here; `onEnd`: the list has ended by itself, called once.
    init(
        rid: String, room: (any RoomCalls)?, header: RoomHeader?, tracker: CallTracker, clock: ModelClock,
        changes: MessageChanges, texts: @escaping @MainActor () -> [WaitingText],
        goesOn: @escaping @MainActor () -> Void, onEnd: @escaping @MainActor () -> Void,
        log: @escaping @Sendable (String) -> Void
    ) {
        self.rid = rid
        self.room = room
        self.header = header
        self.tracker = tracker
        self.clock = clock
        self.changes = changes
        self.texts = texts
        self.goesOn = goesOn
        self.onEnd = onEnd
        self.log = log
        let filter = ThreadListRules.button(header)?.opens ?? .all
        self.filter = filter
        listed = ThreadListQuery(filter: filter)
        why = header?.encryption.search
        block = why.map(ThreadListRules.sentence)
        hold = ListHold(texts())
        open()
    }

    // The person

    /// Another filter is another list at once, with the words that stand there by then.
    public func choose(_ filter: ThreadFilter) {
        guard !isClosed else { return }
        goesOn()
        if self.filter != filter { self.filter = filter }
        if asked != listed { open() }
    }

    /// The field has these words. They are searched for once the typing pauses; without any all threads are there at
    /// once.
    public func type(_ words: String) {
        guard !isClosed, block == nil else { return }
        let words = ThreadListRules.cut(words)
        guard words != self.words else { return }
        goesOn()
        self.words = words
        draw()
        stopTyping()
        guard !asked.words.isEmpty else { return search() }
        let until = clock.now() + FilterSender.pause
        typing = Task { [weak self, clock] in
            do { try await clock.wait(until) } catch { return }
            guard !Task.isCancelled else { return }
            self?.search()
        }
    }

    /// "Retry", under a list that could not be opened and under a page that did not come.
    public func retry() {
        guard !isClosed else { return }
        goesOn()
        if state.failed != nil { open() } else { loadMore() }
    }

    /// The end of what stands there is in view, in the lines of `number`. To be told after each layout: whether a page
    /// is asked for is decided here. Not under the rows of the list before: each no would be a change, and asked again.
    public func endReached(_ number: Int) {
        if number == self.number, !isRenewed, ThreadListRules.asksMore(state) { loadMore() }
    }

    /// The bell of a row; nil: there is none.
    public func bell(of row: ThreadListRowValue) -> ThreadBell? {
        ThreadRules.bell(row.following, isBusy: changeState(row.id).isUnderWay(.follow))
    }

    /// What the bell offers, chosen.
    public func ring(_ entry: MenuEntry, of id: String) {
        guard let handle, let room, let row = rows.first(where: { $0.id == id }), let bell = bell(of: row),
            !bell.isBusy, bell.offers.contains(entry)
        else { return }
        goesOn()
        changes.begin(.follow(entry == .follow), of: id, in: room, by: handle, named: header?.name ?? "")
    }

    /// A finger anywhere on the list, from its first touch. Its end is told after what the tap did.
    public func touch(_ down: Bool) {
        isTouched = down
        holdChanged()
    }

    public func scroll(_ moving: Bool) {
        isMoving = moving
        holdChanged()
    }

    /// The list is not in front any more: an end that never comes would hold it for good.
    func letGo() {
        (isTouched, isMoving) = (false, false)
        holdChanged()
    }

    private func holdChanged() {
        let isHeld = isTouched || isMoving
        if isHeld != hold.isHeld, hold.hold(isHeld) { draw() }
    }

    /// Nothing is drawn before the first one: as `RoomModel.draw(in:)`.
    public func draw(in setting: TimelineSetting) {
        self.setting = setting
        contextChanged()
        draw()
    }

    // The room under it

    /// Its handle is another one: the list is asked for once more, and nothing is said. Without one, a list that is
    /// there stays.
    func roomChanged(_ room: (any RoomCalls)?) {
        guard !isClosed, room !== self.room else { return }
        self.room = room
        if room != nil { open(isRenewed: state.failed == nil && !(state.list?.isAsked ?? true)) }
    }

    func headerChanged(_ header: RoomHeader) {
        guard !isClosed, header != self.header else { return }
        self.header = header
        contextChanged()
        let why = header.encryption.search
        if why != self.why {
            self.why = why
            block = why.map(ThreadListRules.sentence)
            stopTyping()
            words = ThreadListRules.kept(words, under: why)
            if asked != listed { open() }
        }
        draw()
    }

    /// A text of the person's may be another one.
    func textsChanged() { if !isClosed, hold.offer(texts()) { draw() } }

    // The list

    /// By what stands there. The words wait while nobody searches.
    private var asked: ThreadListQuery {
        ThreadListQuery(filter: filter, words: why == nil ? FieldRules.trimmed(words) : "")
    }

    private func stopTyping() {
        typing?.cancel()
        typing = nil
    }

    private func search() {
        typing = nil
        if asked != listed || state.failed != nil { open() }
    }

    /// In place of the one before, which ends here.
    private func open(isRenewed: Bool = false) {
        stopTyping()
        letGoOfList()
        listed = asked
        self.isRenewed = isRenewed
        if !isRenewed {
            state = ThreadListState()
            isOutcomeDue = true
            listNumber += 1
        }
        state.isPaging = false
        draw()
        guard let room else { return }
        let feed = ThreadListFeed()
        self.feed = feed
        Task { [weak self, tracker, listed, opening] in
            do {
                let list = try await tracker.run {
                    try await room.threadList(listed.filter, words: listed.words, observer: feed.relay)
                }
                guard let self, self.opening == opening else { return list.detach() }
                handle = list
                feed.listen(
                    onList: { [weak self] in self?.take($0, opening) },
                    onClosed: { [weak self] _ in self?.ended(opening) })
            } catch {
                self?.failed(error, opening)
            }
        }
    }

    private func letGoOfList() {
        opening += 1
        version = 0
        handle?.detach()
        handle = nil
        feed?.close()
        feed = nil
    }

    private func failed(_ error: any Error, _ opening: Int) {
        guard opening == self.opening else { return }
        log("thread list not opened: \(ErrorName.of(error))")
        if Self.isOfRoom(error) { return ended(opening) }
        feed?.close()
        feed = nil
        isRenewed = false
        state = ThreadListState(failed: Sentences.inRoom(error))
        draw()
    }

    /// The room hears by itself that it is gone or that nobody is signed in.
    private static func isOfRoom(_ error: any Error) -> Bool {
        switch (error as? FfiError)?.info().kind {
        case .unknownRoom, .notSignedIn: return true
        default: return !Sentences.worthTelling(error)
        }
    }

    private func ended(_ opening: Int) {
        guard opening == self.opening, !isClosed else { return }
        close()
        onEnd()
    }

    /// The answer to a page can be ahead of those that came before it.
    private func take(_ list: ThreadListSnapshot, _ opening: Int) {
        guard opening == self.opening, list.version >= version, !(isRenewed && list.isAsked) else { return }
        isRenewed = false
        version = list.version
        // A page that is asked for ends with its answer, which may still be on its way here.
        if list.error != nil || list.loading { state.pageFailed = nil }
        state.list = list
        draw(isAnswer: true)
    }

    private func loadMore() {
        guard let handle, !state.isPaging else { return }
        state.isPaging = true
        state.pageFailed = nil
        draw()
        Task { [weak self, tracker, log, opening] in
            var failure: (any Error)?
            do { _ = try await tracker.run { try await handle.loadMore() } } catch { failure = error }
            if let failure { log("threads not loaded: \(ErrorName.of(failure))") }
            guard let self, self.opening == opening else { return }
            if let failure, Self.isOfRoom(failure) { return ended(opening) }
            state.isPaging = false
            if let list = handle.snapshot() { take(list, opening) }
            // Without a word in the list the next look at its end would ask at once, and so on.
            if let failure, state.list?.error == nil { state.pageFailed = Sentences.inRoom(failure) }
            draw(isAnswer: true)
        }
    }

    /// The page has gone, or the list has. What it showed last stays, for a page that is sliding away.
    func close() {
        guard !isClosed else { return }
        isClosed = true
        stopTyping()
        letGoOfList()
        room = nil
        state = ThreadListState()
        changeStates = [:]
    }

    // What is drawn

    private func changeState(_ id: String) -> MessageState {
        if let state = changeStates[id] { return state }
        let state = changes.state(rid, id)
        if !isClosed { changeStates[id] = state }
        return state
    }

    private func contextChanged() {
        guard let setting, let header else { return }
        let context = setting.rows(header)
        guard context != self.context else { return }
        self.context = context
        drawn = [:]
    }

    /// `isAnswer`: also when nothing looks different, for the end may still be in view.
    private func draw(isAnswer: Bool = false) {
        guard !isClosed else { return }
        let rows = values()
        let footer = ThreadListRules.footer(state, shown: rows.count)
        guard isAnswer || rows != self.rows || footer != self.footer else { return }
        if footer.isFailure, !self.footer.isFailure { failures += 1 }
        if self.rows != rows { self.rows = rows }
        if self.footer != footer { self.footer = footer }
        number += 1
        if isOutcomeDue, let text = ThreadListRules.outcome(state, shown: rows.count) {
            isOutcomeDue = false
            outcome = SearchOutcome(id: listNumber, text: text)
        }
    }

    private func values() -> [ThreadListRowValue] {
        guard let context else { return [] }
        let list = ThreadListRules.showsRows(state) ? state.list?.rows ?? [] : []
        let known = Dictionary(list.map { ($0.id, $0) }) { first, _ in first }
        let waiting = Dictionary(hold.shown.map { ($0.thread, $0) }) { first, _ in first }
        // Whoever searches wants what is found.
        let isFirst = FieldRules.trimmed(words).isEmpty || why != nil
        let first = isFirst ? hold.shown.map(\.thread) : []
        let rest = list.map(\.id).filter { !isFirst || waiting[$0] == nil }
        var drawn: [String: Drawn] = [:]
        for id in first + rest where drawn[id] == nil {
            let (row, text) = (known[id], waiting[id])
            if let old = self.drawn[id], old.row == row, old.waiting == text {
                drawn[id] = old
            } else {
                let value = ThreadListRowValue(id, row, waiting: text, in: context)
                drawn[id] = Drawn(row: row, waiting: text, value: value)
            }
        }
        self.drawn = drawn
        changeStates = changeStates.filter { drawn[$0.key] != nil }
        return (first + rest).compactMap { drawn[$0]?.value }
    }
}

extension ThreadListSnapshot {
    /// Its first page has not come.
    fileprivate var isAsked: Bool { loading && rows.isEmpty }
}

extension ThreadListModel: CustomReflectable {
    /// `dump` would print the messages.
    public nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
