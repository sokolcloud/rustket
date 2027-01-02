import RustketCore

@testable import RustketKit

/// The core's reading rule (`account/reading.rs`, `rooms.rs`) in short, for a room of others' messages
/// on a server that only sets the alert. What the app tells waits in a queue, and what happens in the core meanwhile
/// comes before it.
final class TinyCore: RoomCalls, @unchecked Sendable {
    struct Mark {
        let upto: Int
        let due: Int?
        let serverLs: Int
    }

    var server: [Int] = Array(1...120)
    var loaded: [Int] = Array(71...120)
    var hasMore: Bool { loaded.first != server.first }
    var ls = 0
    var isConnected = true
    var isCatchingUp = false
    var visible = false
    var first: Int?
    var range: ClosedRange<Int>?
    /// What counts as seen until the server knows of it: all that was published when the first unread message was told.
    var counted: Set<Int> = []
    var due: Int?
    var upto = 0
    var flight: Mark?
    var again = false
    var epoch: UInt64 = 1
    var version: UInt64 = 1
    var viewing: UInt64 = 1
    /// The rows of the last snapshot.
    private var published: [Int] = []
    private var commands: [() -> Void] = []
    var publishes: () -> Void = {}
    /// What stood on screen.
    var stood: Set<Int> = []
    /// The same as `counted`, but only with a first unread message that did stand there: a mark of anything else is
    /// wrong.
    private var seen: Set<Int> = []
    var wrong: [Int] = []
    var trace: [String] = []
    var marksFail = false

    var alert: Bool { server.contains { $0 > ls } }
    private var from: Int { max(ls, due ?? 0) }
    var at: Int? { loaded.first { $0 > from && !counted.contains($0) } }
    private var notLoaded: Bool { hasMore && loaded[0] > from }

    enum Row { case read, catchingUp, older, seen, waits, unexplained }

    var row: Row {
        if !(isKnown && alertKnown) { return .read }
        if isCatchingUp { return .catchingUp }
        if notLoaded { return .older }
        guard let at else { return loaded.contains { $0 > from } ? .seen : .unexplained }
        return range?.contains(at) == true ? .seen : .waits
    }
    /// The mark waits for the end of the catch-up, and the person for nothing.
    private var isAllSeen: Bool { at == nil && !notLoaded && (due != nil || loaded.contains { $0 > from }) }
    private var isKnown: Bool { true }
    /// The subscription as the app's core has it: while cut it hears of nothing.
    var alertKnown = true
    /// It has missed that the room became unread, and the server does not say so twice.
    var alertMissed = false
    /// The newest number a message has had.
    var numbers = 120

    func snapshot() -> TimelineSnapshot {
        followFirst()
        published = loaded
        let reading: RoomReading =
            switch row {
            case .read, .seen: .notWaiting
            case .catchingUp: isAllSeen ? .notWaiting : .catchingUp
            case .older: .olderMessages
            case .waits: .firstUnread
            case .unexplained: flight != nil || due != nil ? .notWaiting : .askingServer
            }
        let named = row != .read && !notLoaded ? at : nil
        return Records.timeline(
            loaded.map { Records.message("\($0)", at: Int64($0) * 1000) }, epoch: epoch, more: hasMore,
            reading: reading, first: named.map(String.init), version: version, viewing: viewing)
    }

    func beginViewing() {
        first = at
        range = nil
        viewing += 1
    }

    /// Rows were filled in, wherever they stand and whether anything was told or not. What counts as seen stays.
    func filled() {
        followFirst()
        beginViewing()
    }

    /// The last seen time as set elsewhere. When it goes back, or below what a mark from here covered, it is a "mark
    /// unread": nothing told or seen before counts.
    func seenUpTo(_ last: Int) {
        let goesBack = last < ls || due.map { last < $0 } ?? false || last != ls && counted.contains { $0 > last }
        (ls, upto, due) = (last, last, nil)
        (alertKnown, alertMissed) = (alert, false)
        counted = counted.filter { $0 > last }
        guard goesBack else { return }
        (counted, seen, stood) = ([], [], [])
        beginViewing()
    }

    /// Another first unread message that no report covers: a new number, but not for a page of older ones. A report
    /// from above it can stay.
    private func followFirst() {
        let unread = published.filter { $0 > from }
        if [unread.first, unread.first { !seen.contains($0) }].contains(where: { $0.map(isSeen) ?? false }) {
            seen.formUnion(unread)
        }
        while let at {
            let isPaged = published.first.map { at < $0 } ?? false
            let isOther = at != first && !isPaged
            if at != first, let range, at > range.upperBound || !isPaged && !published.contains(at) {
                self.range = nil
            }
            first = at
            guard range?.contains(at) == true else {
                if isOther { viewing += 1 }
                return
            }
            // The next one has come since.
            counted.formUnion(published.filter { $0 > from } + [at])
        }
        first = nil
    }

    /// Told, and it did stand on screen.
    private func isSeen(_ id: Int) -> Bool { range?.contains(id) == true && stood.contains(id) }

    private func readable() -> Bool { visible && [.seen, .read].contains(row) }

    func changed(_ why: String) {
        version += 1
        followFirst()
        if readable(), alertKnown, row != .read { mark(why) }
    }

    private func mark(_ why: String) {
        let unseen = loaded.filter { $0 > from && !seen.contains($0) }
        if !unseen.isEmpty {
            wrong += unseen
            trace.append("WRONG MARK \(why) of \(unseen), told \(String(describing: range)), \(counted.sorted())")
        }
        guard flight == nil else {
            again = true
            return
        }
        let newest = max(upto, loaded.last ?? 0)
        flight = Mark(upto: upto, due: due, serverLs: server.last ?? 0)
        upto = newest
        due = newest
        trace.append("mark \(why) upto \(newest)")
    }

    func answerMark() {
        guard let mark = flight else { return }
        flight = nil
        let isAgain = again
        again = false
        if marksFail {
            upto = mark.upto
            due = mark.due.flatMap { ls < $0 ? $0 : nil }
            trace.append("mark failed")
            version += 1
            return
        }
        ls = max(ls, mark.serverLs)
        alertKnown = loaded.contains { $0 > ls }
        if let due, ls >= due { self.due = nil }
        counted = counted.filter { $0 > ls }
        trace.append("marked: ls \(ls)")
        if isAgain, readable(), alertKnown, row != .read { self.mark("again") }
        changed("change")
    }

    // From the app
    func rid() -> String { "general" }
    func tmid() -> String? { nil }
    func loadOlder() async throws -> Bool { false }
    func setVisible(_ visible: Bool) { commands.append { [unowned self] in show(visible) } }
    func renewViewing() {
        commands.append { [unowned self] in
            guard visible else { return }
            show(false)
            show(true)
        }
    }
    func messageShown(_ messageId: String, viewing: UInt64) {
        commands.append { [unowned self] in report(messageId, viewing) }
    }

    /// The app's oldest calls.
    func work(_ count: Int) {
        guard !commands.isEmpty else { return }
        for _ in 0..<min(count, commands.count) { commands.removeFirst()() }
        publishes()
    }
    var isIdle: Bool { commands.isEmpty }

    private func show(_ visible: Bool) {
        trace.append(visible ? "visible" : "hidden")
        guard visible != self.visible else { return }
        self.visible = visible
        guard visible else { return }
        beginViewing()
        version += 1
        if readable(), alertKnown, row != .read { mark("shown") }
    }
    private func report(_ messageId: String, _ number: UInt64) {
        followFirst()
        guard number == viewing, visible, let id = Int(messageId), loaded.contains(id) else { return }
        let waited = !readable()
        range = range.map { min($0.lowerBound, id)...max($0.upperBound, id) } ?? id...id
        followFirst()
        trace.append("shown \(id)")
        if waited, readable(), alertKnown, row != .read { mark("report") }
        version += 1
    }
    func markRead(includeThreads: Bool) async throws {}
    func locate(_ messageId: String) async throws -> MessagePlace { throw FfiError.UnknownRoom }
    func threadIsGone(_ thread: String) async throws -> Bool { false }
    func reveal(_ messageId: String, atMs: Int64) async throws -> Reveal { .gone }
    func quoteTarget(_ messageId: String, quoted: String) async throws -> LinkTarget? { nil }
    func send(
        _ text: String, quoting: [String], alsoToRoom: Bool, onlyEncrypted: Bool, id: String?
    ) async throws -> String {
        throw FfiError.UnknownRoom
    }
    func retrySend(_ id: String, onlyEncrypted: Bool) async throws {}
    func writeUnencrypted(_ why: UnencryptedReason) async throws {}
    func discard(_ id: String) {}
    func setDraft(_ text: String) {}
    func recoverThread(_ thread: String, draft: String?) async throws -> String? { nil }
    func messageActions(_ messageId: String) async throws -> [MessageAction] { [] }
    func whoReacted(_ messageId: String) async throws -> WhoReacted { WhoReacted(reactions: [], moreReactions: 0) }
    func messageLink(_ messageId: String) async throws -> String { "" }
    func beginChange() {}
    func endChange() {}
    func followThread(_ messageId: String, follow: Bool) async throws {}
    func react(_ messageId: String, reaction: String, on: Bool) async throws {}
    func pinMessage(_ messageId: String, pin: Bool) async throws {}
    func starMessage(_ messageId: String, star: Bool) async throws {}
    func deleteMessage(_ messageId: String) async throws {}
    func editSource(_ messageId: String) async throws -> String { "" }
    func edit(_ messageId: String, text: String, base: String?) async throws {}
    func markUnread(_ messageId: String) async throws {}
    func threadList(
        _ filter: ThreadFilter, words: String, observer: any ThreadListObserver
    ) async throws -> any ThreadListCalls { throw FfiError.UnknownRoom }

    func memberAction(_ userId: String, username: String, _ action: MemberAction) async throws {}

    func reportMessage(_ messageId: String, _ description: String) async throws {}

    func reportAuthor(ofMessage messageId: String, _ description: String) async throws {}

    func detach() {}
}
