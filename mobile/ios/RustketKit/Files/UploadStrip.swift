import Observation
import RustketCore

/// One file on its way, or that did not get there.
public struct UploadLine: Identifiable, Equatable, Sendable, Unprinted {
    public enum Shows: Hashable, Sendable { case waiting, progress, failed }

    let row: UploadRow
    /// The room's largest file now.
    let limit: UInt64?
    /// "Cancel", "Retry" or "Discard" was tapped, and the core has not answered yet: a ring stands in their place.
    public let isBusy: Bool

    public var id: String { row.id }
    public var name: String { row.name }

    public var shows: Shows {
        switch row.state {
        case .waiting: .waiting
        case .uploading: .progress
        case .failed: .failed
        }
    }

    /// Of `progress`, 0 to 100; nil: it is not known.
    public var percent: Int? { UploadWords.percent(row) }

    /// It waits for the question at the end of the room (`ComposerLine.question`), whose yes starts it again: there is no
    /// "Retry", only "Discard".
    public var asks: Bool { shows == .failed && row.asks }

    /// Under the name.
    public func text(in context: RowContext) -> LocalizedText? {
        switch row.state {
        case .waiting: L10n.mobile_uploads_waiting
        case .uploading: percent.map { L10n.mobile_uploads_progress(percent: "\($0)") }
        case .failed(let error):
            UploadWords.failure(error, asks: row.asks, limit: limit) { AttachmentRules.size($0, context) }
        }
    }

    /// Under that: it may have arrived all the same.
    public var behind: LocalizedText? { row.maybeSent ? L10n.room_composer_upload_maybe_there : nil }

    public func size(in context: RowContext) -> String? { AttachmentRules.size(row.size, context) }

    fileprivate var still: UploadLine {
        UploadLine(
            row: UploadRow(
                id: row.id, name: row.name, size: row.size, sent: 0, state: row.state, asks: row.asks,
                maybeSent: row.maybeSent), limit: limit, isBusy: isBusy)
    }
}

/// What is told by ear of the files of a page, each once.
public struct UploadSaid: Equatable, Sendable, Unprinted {
    public enum What: Hashable, Sendable {
        /// The last that was on its way has left the list, and the room is still there.
        case sent
        case notSent
    }

    /// Another one each time.
    public let number: Int
    public let what: What
    public let count: Int

    public var text: LocalizedText {
        guard what == .notSent else { return L10n.mobile_uploads_sent }
        return count == 1 ? L10n.mobile_notice_upload_failed : L10n.mobile_uploads_not_sent(count: Int64(count))
    }
}

/// How much of one file has gone, by itself: a view that shows this alone is drawn anew for this alone.
@MainActor
@Observable
public final class UploadShare {
    /// `UploadLine.percent`.
    public fileprivate(set) var percent: Int?
}

/// The files of an open room or thread that are on their way or have failed, in the core's order.
@MainActor
@Observable
public final class UploadStrip {
    /// The core empties the list of a room that ends just before it tells of the end.
    static let endRest: Duration = .milliseconds(300)

    public private(set) var lines: [UploadLine] = []
    /// The same without how much has gone (`share(of:)`): others only when a line comes, goes or becomes another.
    public private(set) var still: [UploadLine] = []
    public private(set) var said: UploadSaid?

    @ObservationIgnored private var rows: [UploadRow] = []
    @ObservationIgnored private var shares: [String: UploadShare] = [:]
    @ObservationIgnored private var busy: Set<String> = []
    /// Those that the person has cancelled or thrown away.
    @ObservationIgnored private var dropped: Set<String> = []
    /// Of them those that were thrown away: the core does not answer.
    @ObservationIgnored private var discarded: Set<String> = []
    /// "File sent" is about to be told.
    @ObservationIgnored private var telling: Task<Void, Never>?
    /// Those that have failed on top of the app, but not before the person's eyes.
    @ObservationIgnored private var untold: Set<String> = []
    @ObservationIgnored private var limit: UInt64?
    @ObservationIgnored private var handle: UploadHandle?
    @ObservationIgnored private let around: RoomSurroundings
    @ObservationIgnored private let tracker: CallTracker
    @ObservationIgnored private let log: @Sendable (String) -> Void

    init(around: RoomSurroundings, tracker: CallTracker, log: @escaping @Sendable (String) -> Void) {
        (self.around, self.tracker, self.log) = (around, tracker, log)
    }

    /// Of a line; the same one for as long as it is there.
    public func share(of id: String) -> UploadShare? { shares[id] }

    /// Of one on its way or that waits. It can arrive all the same.
    public func cancel(_ id: String) {
        guard let row = free(id), !row.isFailed else { return }
        ask(id, "cancel") { try await $0.cancelUpload(id) }
    }

    /// Asks nothing, also of one that may have arrived: the core looks for that first.
    public func retry(_ id: String) {
        guard let row = free(id), row.isFailed, !row.asks else { return }
        ask(id, "retry") { try await $0.retryUpload(id) }
    }

    /// Of one that has failed.
    public func discard(_ id: String) {
        guard let row = free(id), row.isFailed, let calls = handle?.calls else { return }
        around.goesOn()
        dropped.insert(id)
        discarded.insert(id)
        busy.insert(id)
        draw()
        calls.discardUpload(id)
    }

    /// Nil: it is gone, or something is asked for it already.
    private func free(_ id: String) -> UploadRow? { busy.contains(id) ? nil : rows.first { $0.id == id } }

    private func ask(_ id: String, _ name: String, _ call: @escaping @Sendable (any RoomCalls) async throws -> Void) {
        guard let handle, let calls = handle.calls else { return }
        around.goesOn()
        busy.insert(id)
        if name == "cancel" { dropped.insert(id) } else { handle.retry(.begun, id) }
        draw()
        handle.begins()
        Task {
            do {
                try await tracker.run { try await call(calls) }
                handle.retry(.taken, id)
            } catch {
                // The row says what holds now.
                log("\(name) of a file refused: \(ErrorName.of(error))")
                dropped.remove(id)
                handle.retry(.refused, id)
            }
            busy.remove(id)
            handle.ends()
            draw()
        }
    }

    // From the page

    func begin(_ handle: UploadHandle) { self.handle = handle }

    /// What it showed last stays, for a page that slides away.
    func end() {
        handle = nil
        untold = []
        roomEnds()
    }

    /// Its files have not arrived, they went with it.
    func roomEnds() { telling?.cancel() }

    func saw(_ header: RoomHeader) {
        guard limit != header.uploadMaxBytes else { return }
        limit = header.uploadMaxBytes
        draw()
    }

    /// `failed`: those that have failed since the last time.
    func show(_ rows: [UploadRow], failed: Set<String>) {
        let there = Set(rows.map(\.id))
        let ended = self.rows.filter { !there.contains($0.id) && !dropped.contains($0.id) && !$0.isFailed }.count
        // It had begun again by then, with the yes to the room's question, and the core has left it alone.
        for row in rows where !row.isFailed && discarded.contains(row.id) {
            dropped.remove(row.id)
            busy.remove(row.id)
            discarded.remove(row.id)
        }
        dropped.formIntersection(there)
        discarded.formIntersection(there)
        self.rows = rows
        // A row that is gone takes its ring along.
        busy.formIntersection(there)
        draw()
        // Of a room under another page a message tells it (`AppModel.uploadFailed`).
        if around.isOnTop() { untold.formUnion(failed) }
        refresh()
        if !failed.isEmpty || !rows.allSatisfy(\.isFailed) { telling?.cancel() } else if ended > 0 { saySent(ended) }
    }

    private var untoldRows: Int { rows.count { $0.isFailed && untold.contains($0.id) } }

    /// Files have failed, and nobody has heard it.
    var hasUntold: Bool { untoldRows > 0 }

    /// Whether the messages are seen may have changed: what has failed meanwhile, and still has, is told now.
    func refresh() {
        guard !untold.isEmpty, around.isInFront() else { return }
        let count = untoldRows
        untold = []
        if count > 0 { say(.notSent, count) }
    }

    private func saySent(_ count: Int) {
        telling?.cancel()
        telling = Task { [weak self] in
            do { try await Task.sleep(for: Self.endRest) } catch { return }
            self?.say(.sent, count)
        }
    }

    private func say(_ what: UploadSaid.What, _ count: Int) {
        guard around.isInFront() else { return }
        said = UploadSaid(number: (said?.number ?? 0) + 1, what: what, count: count)
    }

    private func draw() {
        let next = rows.map { UploadLine(row: $0, limit: limit, isBusy: busy.contains($0.id)) }
        guard next != lines else { return }
        let ids = Set(next.map(\.id))
        shares = shares.filter { ids.contains($0.key) }
        for line in next {
            let share = shares[line.id] ?? UploadShare()
            shares[line.id] = share
            if share.percent != line.percent { share.percent = line.percent }
        }
        let still = next.map(\.still)
        if still != self.still { self.still = still }
        lines = next
    }
}

extension UploadStrip: CustomReflectable {
    /// `dump` would print names.
    public nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}

extension UploadRow {
    var isFailed: Bool { if case .failed = state { true } else { false } }
}
