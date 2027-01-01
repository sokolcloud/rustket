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

    let clock = ManualClock()
    private(set) var loads: [[String]] = []
    private var pages: QuotePages!

    init(_ timeline: TimelineSnapshot = Records.timeline()) {
        room = FakeRoom("general", observer: Quiet())
        room.set(timeline)
        pages = QuotePages(
            clock: clock.model, timeline: { [room] in room.snapshot() },
            page: { [weak self] answered in Task { await self?.page(answered) } })
    }

    /// As a room's model asks for one.
    private func page(_ answered: @escaping @MainActor (UnreadJump.Page) -> Void) async {
        let room = room
        do {
            _ = try await tracker.run { try await room.loadOlder() }
            let now = room.snapshot()
            answered(.came(epoch: now.epoch, version: now.version))
        } catch let error as FfiError {
            guard case .rateLimited(let after) = error.info().kind else { return answered(.failed) }
            answered(.limited(retryAfterMs: after))
        } catch {
            answered(.failed)
        }
    }

    func load(_ quotes: [Quote]) async -> QuotePages.End {
        loads.append(quotes.map(\.id))
        return await pages.load(quotes, since: snapshot())
    }

    func stopLoading() { pages.stop() }

    var isBusy: Bool { isHeld || room.snapshot().rows.contains { $0.delivery == .sending } }

    func snapshot() -> TimelineSnapshot { room.snapshot() }

    var isSlow = false
    var isLasting = false
    /// What became of each text, in order.
    private(set) var ends: [OutEnd] = []

    func takePlace() -> Int { 1 }

    func leave(_ place: Int, _ end: OutEnd) { ends.append(end) }

    func send(_ message: Written, as newId: String?, at place: Int) async throws -> String {
        let room = room
        return try await tracker.run { try await SendCall.send(message, as: newId, on: room).id }
    }

    func become(_ header: RoomHeader) throws { try room.publish(Records.changed(room.snapshot(), header: header)) }

    private final class Quiet: RoomObserver {
        func onTimeline(timeline: TimelineSnapshot) throws {}
        func onClosed(reason: RoomClosedReason) throws {}
        func onUploads(uploads: [UploadRow]) throws {}
    }
}
