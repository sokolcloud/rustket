import RustketCore
import XCTest

@testable import RustketKit

@MainActor
final class CoreDraftTests: XCTestCase {
    private let clock = ManualClock()
    private let room = FakeRoom("r1", observer: SilentRoom())

    private final class SilentRoom: RoomObserver {
        func onTimeline(timeline: TimelineSnapshot) throws {}
        func onClosed(reason: RoomClosedReason) throws {}
        func onUploads(uploads: [UploadRow]) throws {}
    }

    /// Each one makes the core compute the whole list.
    func testItFollowsAfterAPauseAndAtOnceWhenEmpty() async throws {
        let draft = CoreDraft(clock: clock.model)
        draft.follow("Wal")
        XCTAssertTrue(room.drafts.isEmpty, "no page has the room open")
        draft.open(room)
        XCTAssertTrue(room.drafts == ["Wal"])
        draft.follow("Waln")
        try await waitUntil("waits") { clock.waits.count == 1 }
        clock.advance(by: .milliseconds(400))
        draft.follow("Walnuts")
        // The same text again does not put it off.
        try await waitUntil("waits anew") { clock.waits == [CoreDraft.pause] }
        clock.advance(by: .milliseconds(400))
        draft.follow("Walnuts")
        try await quietWindow(0.05)
        XCTAssertTrue(room.drafts == ["Wal"])
        clock.advance(by: .milliseconds(100))
        try await waitUntil("given") { room.drafts == ["Wal", "Walnuts"] }
        draft.follow(" \n")
        XCTAssertTrue(room.drafts == ["Wal", "Walnuts", ""])
        draft.follow("Pecans")
        draft.close()
        XCTAssertTrue(room.drafts == ["Wal", "Walnuts", "", "Pecans"])
        draft.follow("Almonds")
        draft.give()
        XCTAssertEqual(room.drafts.count, 4, "the room is let go of")
    }
}
