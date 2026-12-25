import RustketCore

/// The loaded messages of a timeline as lines.
struct LoadedRows: Unprinted {
    static let none = LoadedRows([])

    let lines: [TimelineLine]
    private let places: [String: Int]
    private let unsent: Set<String>

    init(_ rows: [MessageRow]) {
        lines = rows.map { TimelineLine(id: TimelineLines.id(ofMessage: $0.id), atMs: $0.tsMs) }
        places = Dictionary(lines.enumerated().map { ($1.id, $0) }) { first, _ in first }
        unsent = Set(rows.lazy.filter { $0.delivery != .sent }.map { TimelineLines.id(ofMessage: $0.id) })
    }

    func time(_ line: String) -> Int64? { places[line].map { lines[$0].atMs } }

    /// The server has it.
    func isSent(_ line: String) -> Bool { places[line] != nil && !unsent.contains(line) }
}

/// Tells the core what stood before the person's eyes. Nothing else in the app calls `setVisible` or
/// `messageShown`: the server marks the room as read by them. Without calls, after `end()`, it tells nothing.
@MainActor
final class ShownReporter {
    private var calls: (any RoomCalls)?
    private(set) var isVisible = false
    /// Since the room came on screen a new viewing was begun while the person never left.
    private(set) var hasBegunAnew = false
    /// The person is no member of the room: nothing of it can be read, and nothing is told.
    private var isPreview = false
    /// Nil: no timeline has come, or another one has begun that shows nothing yet.
    private var reading: RoomReading?
    /// `TimelineSnapshot.viewing` of the newest timeline.
    private var newest: UInt64?
    /// The same, once one has come since the last `setVisible(true)`. The core drops what is told with another
    /// number, so only the lines of this one count.
    private(set) var viewing: UInt64?

    /// What stood on screen since the last `setVisible(true)`, each with the turn in which it did so last. It is kept
    /// when the number changes: the core can keep its own then (another handle of the room, another first unread
    /// message) or drop it (a "mark unread" elsewhere). So what was seen in an earlier turn hides no gap in a later one.
    private var seen: [String: ReportGap.Told] = [:]
    /// Grows with each number since the last `setVisible(true)`.
    private var turn = 0
    /// Of what is on screen, the lines that were told with this number.
    private var told: Set<String> = []
    /// The app moves the list.
    private var isMoving = false
    /// A new viewing has to begin before anything is told.
    private var isDue = false

    var isOpen: Bool { calls != nil }

    /// Whether a new viewing may begin: hiding the room would end the core's question to the server. Where nothing
    /// waits there is no need of one, nor of a report.
    private var mayBegin: Bool {
        switch reading {
        case .firstUnread, .olderMessages, .catchingUp: true
        case .askingServer, .notWaiting, nil: false
        }
    }

    func begin(_ calls: any RoomCalls) { self.calls = calls }

    /// The room is closed or given away.
    func end() {
        calls = nil
        forget()
        isVisible = false
    }

    /// Hiding is always told. The room is not shown before it has a timeline.
    func show(_ visible: Bool) {
        guard let calls, visible != isVisible, reading != nil || !visible else { return }
        isVisible = visible
        forget()
        if !isPreview { calls.setVisible(visible) }
    }

    /// Of each timeline, before `take(_:viewing:)`.
    func take(isPreview: Bool) {
        guard isPreview != self.isPreview else { return }
        self.isPreview = isPreview
        guard isVisible else { return }
        // A movement goes on.
        let isMoving = isMoving
        forget()
        self.isMoving = isMoving
        calls?.setVisible(!isPreview)
    }

    private func forget() {
        viewing = nil
        seen = [:]
        turn = 0
        told = []
        isMoving = false
        isDue = false
        hasBegunAnew = false
    }

    /// A timeline has come. It need not be drawn yet.
    func take(_ reading: RoomReading, viewing number: UInt64) {
        self.reading = reading
        if number != newest {
            newest = number
            told = []
            if isVisible {
                viewing = number
                turn += 1
            }
        }
        if isDue, !isMoving, mayBegin { beginAnew() }
    }

    /// Another timeline has begun that shows nothing yet.
    func hold() { reading = nil }

    /// The app begins to move the list: what passes by is not read.
    func pause() { isMoving = true }

    /// It has moved it: what was seen before and what is seen now are two viewings, nothing between them is.
    func resume() {
        guard isMoving else { return }
        isMoving = false
        guard isVisible else { return }
        isDue = true
        if mayBegin { beginAnew() }
    }

    /// The core answers with a timeline of another number, and what stands on screen then is told.
    private func beginAnew() {
        guard let calls else { return }
        forget()
        hasBegunAnew = true
        guard !isPreview else { return }
        calls.setVisible(false)
        calls.setVisible(true)
    }

    /// `shown`: the messages on screen in a settled layout of `rows`; `number`: the `viewing` of their timeline.
    func report(_ shown: [String], of rows: LoadedRows, viewing number: UInt64) {
        guard let calls, isVisible, !isPreview, number == viewing, !isMoving, !isDue, reading != nil else { return }
        let present = Set(shown)
        told.formIntersection(present)
        guard present.contains(where: { rows.isSent($0) && !told.contains($0) }) else { return }
        if ReportGap.starts(reported: seen, shown: present, turn: turn, lines: rows.lines) {
            isDue = true
            if mayBegin { beginAnew() }
            return
        }
        for line in shown {
            seen[line] = rows.time(line).map { ReportGap.Told(atMs: $0, turn: turn) }
            // One that is still being sent was seen, but the core knows it only once it is sent.
            guard rows.isSent(line), told.insert(line).inserted else { continue }
            calls.messageShown(TimelineLines.message(ofLine: line), viewing: number)
        }
    }
}

extension ShownReporter: CustomReflectable {
    /// `dump` would print the messages' ids.
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
