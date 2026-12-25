import RustketCore

@testable import RustketKit

/// The way out of a room for a composer, over a `FakeRoom`: one call after the other, each through `SendCall`.
@MainActor
final class FakeOut: RoomOut {
    let room: FakeRoom
    let tracker = CallTracker()
    var isGone = false
    /// A retry that waits.
    var isHeld = false

    init(_ timeline: TimelineSnapshot = Records.timeline()) {
        room = FakeRoom("general", observer: Quiet())
        room.set(timeline)
    }

    var isBusy: Bool { isHeld || room.snapshot().rows.contains { $0.delivery == .sending } }

    func snapshot() -> TimelineSnapshot { room.snapshot() }

    var isSlow = false
    /// What became of each text, in order.
    private(set) var ends: [OutEnd] = []

    func takePlace() -> Int { 1 }

    func leave(_ place: Int, _ end: OutEnd) { ends.append(end) }

    func send(_ text: String, at place: Int) async throws -> String {
        let room = room
        return try await tracker.run { try await SendCall.send(text, on: room).id }
    }

    func become(_ header: RoomHeader) throws { try room.publish(Records.changed(room.snapshot(), header: header)) }

    private final class Quiet: RoomObserver {
        func onTimeline(timeline: TimelineSnapshot) throws {}
        func onClosed(reason: RoomClosedReason) throws {}
        func onUploads(uploads: [UploadRow]) throws {}
    }
}
