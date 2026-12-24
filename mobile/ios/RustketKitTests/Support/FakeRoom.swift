import Foundation
import RustketCore

@testable import RustketKit

/// An open room whose calls the test answers. As in the facade, `snapshot()` shows what was published last.
final class FakeRoom: RoomCalls, @unchecked Sendable {
    private let id: String
    private let lock = NSLock()
    private let observer: any RoomObserver
    private var shown: TimelineSnapshot
    private var made: [String] = []
    private var olderAnswer: (@Sendable () async throws -> Bool)?

    init(_ rid: String, observer: any RoomObserver) {
        id = rid
        self.observer = observer
        shown = Records.timeline(rid: rid, loading: true, loaded: false)
    }

    /// "older", "detach", in order.
    var calls: [String] { lock.withLock { made } }

    func count(_ call: String) -> Int { calls.filter { $0 == call }.count }

    /// Without an answer a page moves nothing.
    func onOlder(_ answer: @escaping @Sendable () async throws -> Bool) { lock.withLock { olderAnswer = answer } }

    /// What `snapshot()` shows, without the observer.
    func set(_ timeline: TimelineSnapshot) { lock.withLock { shown = timeline } }

    /// As the facade: after `detach()` nobody is told.
    func publish(_ timeline: TimelineSnapshot) throws {
        set(timeline)
        if count("detach") == 0 { try observer.onTimeline(timeline: timeline) }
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

    func detach() { lock.withLock { made.append("detach") } }
}
