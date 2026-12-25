import Foundation
import RustketCore

@testable import RustketKit

/// An open room whose calls the test answers. As in the facade, `snapshot()` shows what was published last, and what
/// is published has the number of the viewing, which grows with each `setVisible(true)`.
final class FakeRoom: RoomCalls, @unchecked Sendable {
    private let id: String
    private let lock = NSLock()
    private let observer: any RoomObserver
    private var shown: TimelineSnapshot
    private var made: [String] = []
    private var isVisible = false
    private var told: [[String]] = [[]]
    private var olderAnswer: (@Sendable () async throws -> Bool)?
    private var left: [TimelineSnapshot] = []
    private var readAnswer: (@Sendable () async throws -> Void)?

    init(_ rid: String, observer: any RoomObserver) {
        id = rid
        self.observer = observer
        shown = Records.timeline(rid: rid, loading: true, loaded: false)
    }

    /// "older", "visible", "hidden", "shown <id>", "markRead", "detach", in order. What the core would drop is "late
    /// <id>".
    var calls: [String] { lock.withLock { made } }

    var isShown: Bool { lock.withLock { isVisible } }

    var viewing: UInt64 { lock.withLock { UInt64(told.count) } }

    /// What the core was told of in each viewing.
    var viewings: [[String]] { lock.withLock { told } }

    /// What was told so far counts no more. With the next timeline.
    func beginViewing() { lock.withLock { told.append([]) } }

    func count(_ call: String) -> Int { calls.filter { $0 == call }.count }

    /// Without an answer a page moves nothing.
    func onOlder(_ answer: @escaping @Sendable () async throws -> Bool) { lock.withLock { olderAnswer = answer } }

    /// The next of these comes with each call, once the gate is open.
    func onOlder(_ pages: [TimelineSnapshot], at gate: Gate) {
        lock.withLock { left = pages }
        onOlder { [weak self] in
            await gate.pass()
            guard let self, let next = takeOlder() else { return false }
            try publish(next)
            return true
        }
    }

    private func takeOlder() -> TimelineSnapshot? { lock.withLock { left.isEmpty ? nil : left.removeFirst() } }

    /// Without an answer the room is marked at once.
    func onRead(_ answer: @escaping @Sendable () async throws -> Void) { lock.withLock { readAnswer = answer } }

    /// What `snapshot()` shows, without the observer.
    func set(_ timeline: TimelineSnapshot) {
        lock.withLock { shown = Records.numbered(timeline, UInt64(told.count)) }
    }

    /// As the facade: after `detach()` nobody is told.
    func publish(_ timeline: TimelineSnapshot) throws {
        set(timeline)
        if count("detach") == 0 { try observer.onTimeline(timeline: snapshot()) }
    }

    func end(_ reason: RoomClosedReason) throws {
        if count("detach") == 0 { try observer.onClosed(reason: reason) }
    }

    func rid() -> String { id }

    func snapshot() -> TimelineSnapshot { lock.withLock { shown } }

    func loadOlder() async throws -> Bool {
        let answer = lock.withLock {
            made.append("older")
            return olderAnswer
        }
        return try await answer?() ?? true
    }

    func setVisible(_ visible: Bool) {
        let isNew = lock.withLock {
            made.append(visible ? "visible" : "hidden")
            defer { isVisible = visible }
            return visible && !isVisible
        }
        guard isNew else { return }
        beginViewing()
        try? publish(snapshot())
    }

    func messageShown(_ messageId: String, viewing: UInt64) {
        lock.withLock {
            let counts = isVisible && viewing == UInt64(told.count)
            made.append((counts ? "shown " : "late ") + messageId)
            if counts { told[told.count - 1].append(messageId) }
        }
    }

    func markRead(includeThreads: Bool) async throws {
        let answer = lock.withLock {
            made.append(includeThreads ? "markReadWithThreads" : "markRead")
            return readAnswer
        }
        try await answer?()
    }

    func detach() { lock.withLock { made.append("detach") } }
}
