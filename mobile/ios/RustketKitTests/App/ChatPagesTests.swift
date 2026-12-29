import RustketCore
import XCTest

@testable import RustketKit

/// A room and a thread of it, as two pages of the app.
@MainActor
final class ChatPagesTests: WritingAppTestCase {
    private let general = Chat(rid: "general")
    private let thread = Chat(rid: "general", thread: "t")

    /// The room, and its thread over it.
    private func openBoth() async throws -> (room: FakeRoom, thread: FakeRoom) {
        let (_, room) = try await open()
        app.navigator.path = HomePath(server: "a", places: [.chat(general), .chat(thread)])
        let model = try XCTUnwrap(app.room(thread))
        try await waitUntil("open") { model.phase == .open }
        return (room, try XCTUnwrap(a.opened.last))
    }

    private func send(_ model: RoomModel) { model.writing.composer.send("hello", base: model.writing.composer.version) }

    func testEachPageHasAModelOfItsOwn() async throws {
        let (room, over) = try await openBoth()
        XCTAssertTrue(room.chat == general && over.chat == thread)
        let (one, other) = (try XCTUnwrap(app.room(general)), try XCTUnwrap(app.room(thread)))
        XCTAssertFalse(one === other)
        XCTAssertTrue(one.chat == general && other.chat == thread && other.rid == "general")
        XCTAssertTrue(app.chatInFront == thread, "the room under its thread is not seen")
        app.setPath([.chat(general)], for: "a")
        XCTAssertNil(app.room(thread))
        XCTAssertTrue(app.room(general) === one && app.chatInFront == general)
        detached(room, 0)
        detached(over)
    }

    func testARoomThatEndsTakesItsThreadAlongAndSaysItOnce() async throws {
        for endsFirst in [general, thread] {
            let (room, over) = try await openBoth()
            try (endsFirst == general ? room : over).end(.gone)
            try await waitUntil("gone") { app.places.isEmpty }
            try? (endsFirst == general ? over : room).end(.gone)
            try await quietWindow(0.05)
            XCTAssertEqual(try said(), L10n.mobile_room_closed_gone)
            detached(room)
            detached(over)
        }
    }

    func testARoomThatLeavesTheListTakesItsThreadAlong() async throws {
        _ = try await openBoth()
        a.set(list(50, "random"))
        try a.publish()
        try await waitUntil("gone") { app.places.isEmpty }
        XCTAssertEqual(try said(), L10n.mobile_room_closed_gone)
    }

    /// A room that only a link has opened may be missing from the list: that says nothing of its thread either.
    func testARoomThatTheListNeverHadIsUnlistedUntilItComes() async throws {
        let rooms = OpenRooms()
        let (feed, outside) = (RoomFeed(), Chat(rid: "outside"))
        let opened = OpenedRoom(calls: FakeRoom("outside", observer: feed.relay), feed: feed)
        rooms.bring(opened) { XCTAssertNotNil(rooms.takeEarly(outside)) }
        XCTAssertTrue(rooms.isUnlisted("outside"))
        rooms.bring(opened) { XCTAssertNil(rooms.takeEarly(Chat(rid: "outside", thread: "t"))) }
        rooms.listHas("outside")
        XCTAssertFalse(rooms.isUnlisted("outside"))
    }

    // What was left

    private func leaveBoth() async throws -> (room: FakeRoom, thread: FakeRoom) {
        let one = try await open(thread: "t")
        send(one.model)
        leave()
        let other = try await open()
        XCTAssertEqual(other.model.writing.composer.state, .ready, "the line of the thread is another one")
        send(other.model)
        leave()
        try await waitUntil("rows") { [one, other].allSatisfy { $0.room.snapshot().onItsWay.count == 1 } }
        detached(one.room, 0)
        detached(other.room, 0)
        return (other.room, one.room)
    }

    func testEachIsWaitedForAndToldOfByItself() async throws {
        let (room, over) = try await leaveBoth()
        try over.settle("own-1", Self.failure)
        try await waitUntil("let go of") { over.count("detach") == 1 }
        XCTAssertEqual(try said(), L10n.mobile_room_left_not_sent(room: "Lounge (Server a)"))
        detached(room, 0)
        try room.settle("own-2")
        try await waitUntil("let go of") { room.count("detach") == 1 }
        XCTAssertNil(app.messages.current)
    }

    func testTheEndOfTheRoomIsToldOnceForBoth() async throws {
        let (room, over) = try await leaveBoth()
        try over.end(.gone)
        try await waitUntil("told") { app.messages.current != nil }
        XCTAssertEqual(try said(), L10n.mobile_room_left_gone(room: "Lounge (Server a)"))
        detached(room)
        detached(over)
    }

    /// The page tells it, also of the message in the thread.
    func testAnOpenRoomTellsOfTheThreadThatWasLeft() async throws {
        for pageEndsFirst in [true, false] {
            let one = try await open(thread: "t")
            send(one.model)
            leave()
            try await waitUntil("a row") { one.room.snapshot().onItsWay.count == 1 }
            let (_, room) = try await open()
            for handle in pageEndsFirst ? [room, one.room] : [one.room, room] {
                try? handle.end(.gone)
                try await quietWindow(0.05)
            }
            XCTAssertEqual(try said(), L10n.mobile_room_left_gone(room: "Lounge (Server a)"))
        }
    }

    func testAChangeIsTheSameInTheRoomAndInItsThread() async throws {
        let changes = MessageChanges(tracker: CallTracker(), clock: clock.model, log: { _ in })
        var told: [Chat] = []
        changes.told = { told.append($0.chat) }
        let gate = Gate()
        let (room, over) = (
            FakeRoom("general", observer: RoomFeed().relay),
            FakeRoom("general", thread: "t", observer: RoomFeed().relay)
        )
        over.onChange { _ in await gate.pass() }
        XCTAssertTrue(changes.begin(.pin(true), of: "m", in: over, named: "x"))
        XCTAssertFalse(changes.begin(.pin(true), of: "m", in: room, named: "x"))
        XCTAssertTrue(changes.state("general", "m").isUnderWay(.pin))
        gate.open()
        try await waitUntil("done") { changes.count == 0 }
        XCTAssertTrue(told == [thread])
    }
}
