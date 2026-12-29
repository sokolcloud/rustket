import RustketCore
import XCTest

@testable import RustketKit

/// What goes by the page, and what by its room.
@MainActor
final class ChatRulesTests: WritingAppTestCase {
    private let general = Chat(rid: "general")
    private let thread = Chat(rid: "general", thread: "t")

    /// The room's page is open: what did not go out in the thread is told all the same.
    func testAnOpenRoomDoesNotSwallowWhatFailedInItsThread() async throws {
        let one = try await open(thread: "t")
        one.model.writing.composer.send("hello", base: one.model.writing.composer.version)
        leave()
        try await waitUntil("a row") { one.room.snapshot().onItsWay.count == 1 }
        _ = try await open()
        try one.room.settle("own-1", Self.failure)
        try await waitUntil("told") { app.messages.current != nil }
        XCTAssertEqual(try said(), L10n.mobile_room_left_not_sent(room: "Lounge (Server a)"))
    }

    func testAThreadThatIsHeardIsOfItsRoom() async {
        let store = TextStore(clock: clock.model, log: { _ in })
        let composers = Composers(clock: clock.model, store: store, log: { _ in })
        XCTAssertFalse(store.isHeard("general"))
        composers.desk(thread).texts.watched(true)
        XCTAssertTrue(store.isHeard("general"))
    }

    func testSeenIsOfAChat() async {
        let (one, other) = (
            SeenRoom(server: "a", chat: general, showsAll: true), SeenRoom(server: "a", chat: thread, showsAll: true)
        )
        XCTAssertFalse(one.isSame(as: other))
    }

    func testARequestKeepsItsThread() async {
        let request = RoomRequest(server: "a", rid: "general", thread: "t", path: nil)
        XCTAssertTrue(request.chat(in: "general") == thread)
    }

    func testAThreadThatALinkOpenedAlone() async {
        let rooms = OpenRooms()
        let feed = RoomFeed()
        let opened = OpenedRoom(calls: FakeRoom("general", thread: "t", observer: feed.relay), feed: feed)
        rooms.bring(opened) { XCTAssertNotNil(rooms.takeEarly(thread)) }
        XCTAssertTrue(rooms.isUnlisted("general"))
    }

    /// The other page of the room comes and goes meanwhile: the message is on its way still, and no text left behind.
    func testAPageThatGoesLeavesTheMessagesOfTheOther() async throws {
        let one = try await open(thread: "t")
        one.model.writing.composer.send("hello", base: one.model.writing.composer.version)
        leave()
        try await waitUntil("a row") { one.room.snapshot().onItsWay.count == 1 }
        _ = try await open()
        leave()
        try await quietWindow(0.05)
        let isMarked = app.accounts[0].rooms.shown.row("general")?.hasDraft == true
        XCTAssertFalse(isMarked, "the message counts as left behind")
        try one.room.settle("own-1")
        try await waitUntil("let go of") { one.room.count("detach") == 1 }
    }
}

@MainActor
final class ChatDeletionTests: EditTestCase {
    func testADeletionInAThreadEndsItsEdit() async throws {
        try await enter(thread: "t")
        try await begin()
        change("new")
        XCTAssertTrue(model.change("m", .delete))
        try await waitUntil("deleted") { account.changes.count == 0 }
        try await waitUntil("the edit has ended") { !edit.isOpen }
    }
}
