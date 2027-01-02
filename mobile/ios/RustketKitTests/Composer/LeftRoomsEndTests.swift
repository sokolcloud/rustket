import RustketCore
import XCTest

@testable import RustketKit

/// What a room that was left tells at its end, by whichever handle or call that is heard of, in a whole app over fakes.
@MainActor
final class LeftRoomsEndTests: WritingAppTestCase {
    private func three() async throws -> (model: RoomModel, room: FakeRoom) {
        let (model, room) = try await open(failed("a"), failed("b"), failed("c"))
        for id in ["a", "b", "c"] { model.writing.retry(id) }
        try await waitUntil("the first") { room.snapshot().onItsWay == ["a"] }
        return (model, room)
    }

    private func retries(_ room: FakeRoom) -> [String] { room.calls.filter { $0.hasPrefix("retry") } }

    // Its retries that wait

    func testARetryGivenUpInALeftRoomIsTold() async throws {
        let (_, room) = try await three()
        leave()
        app.scene(.background)
        clock.advance(by: .seconds(3 * 3600))
        app.scene(.active)
        try room.settle("a")
        try await waitUntil("let go of") { room.count("detach") == 1 }
        XCTAssertEqual(retries(room), ["retry a"])
        XCTAssertEqual(try said(), L10n.mobile_room_left_not_sent(room: "Lounge (Server a)"))
    }

    /// The line does not take it any more, and nobody is there to see it.
    func testARetryThatTheLineRefusesInALeftRoomIsTold() async throws {
        for header in [
            Records.header(send: .encryptionRequired(block: .waitingKeys), encrypted: true),
            Records.header(send: .askUnencrypted(why: .roomOff, keyLocked: false)),
        ] {
            let (_, room) = try await three()
            leave()
            try room.publish(Records.changed(room.snapshot(), header: header))
            try room.settle("a")
            try await waitUntil("let go of") { room.count("detach") == 1 }
            XCTAssertEqual(retries(room), ["retry a"])
            XCTAssertEqual(try said(), L10n.mobile_room_left_not_sent(room: "Lounge (Server a)"))
        }
    }

    // Which handle, which room

    /// Two rooms are left; only one ends.
    func testTheEndOfOneRoomLeavesTheOther() async throws {
        for isShown in [true, false] {
            let (model, room) = try await open()
            let composer = model.writing.composer
            composer.send("hello", base: composer.version)
            try await waitUntil("a row") { room.snapshot().onItsWay.count == 1 }
            leave()
            app.open(.room(rid: "random"))
            let other = try XCTUnwrap(app.room("random"))
            try await waitUntil("open") { other.phase == .open }
            let second = try XCTUnwrap(a.opened.last)
            if !isShown {
                other.writing.composer.send("there", base: other.writing.composer.version)
                try await waitUntil("a row") { second.snapshot().onItsWay.count == 1 }
                leave()
            }
            // Of the other one, on a page or left.
            try second.end(.gone)
            try await waitUntil("let go of") { second.count("detach") == 1 }
            XCTAssertEqual(
                try said(),
                isShown ? L10n.mobile_room_closed_gone : L10n.mobile_room_left_gone(room: "Lounge (Server a)"))
            detached(room, 0)
            try room.end(.gone)
            try await waitUntil("let go of") { room.count("detach") == 1 }
            XCTAssertEqual(app.messages.current?.text, L10n.mobile_room_left_gone(room: "Lounge (Server a)"))
            app.messages.current.map { app.messages.close($0.id) }
        }
    }

    /// The end comes by the handle that has lost nothing itself.
    func testWhicheverHandleHearsOfTheEndTheLossIsTold() async throws {
        let (_, old) = try await open(failed("x"), sending("other"))
        let model = try XCTUnwrap(app.room("general"))
        model.writing.retry("x")
        leave()
        let now = old.snapshot()
        let (_, new) = try await open(failed("x"), sending("other"), version: now.version)
        leave()
        detached(new, 0)
        // Of that one nothing is on its way any more, but nobody has heard of it yet.
        new.set(Records.changed(now, rows: [failed("x")]))
        try new.end(.gone)
        try await waitUntil("let go of") { new.count("detach") == 1 && old.count("detach") == 1 }
        XCTAssertEqual(app.messages.current?.text, L10n.mobile_room_left_gone(room: "Lounge (Server a)"))
    }

    /// The page has said that the room is gone, but it was only out of the list: it comes back, and then ends while
    /// something else waits.
    func testARoomThatCameBackAndEndsIsTold() async throws {
        let (model, room) = try await open(failed("x"))
        model.writing.composer.send("hello", base: 0)
        try await waitUntil("a row") { room.snapshot().onItsWay.count == 1 }
        a.set(list(3, "random"))
        try a.publish()
        try await waitUntil("back at the list") { app.places.isEmpty }
        XCTAssertEqual(try said(), L10n.mobile_room_closed_gone)
        detached(room, 0)
        a.set(list(4, "general", "random"))
        try a.publish()
        try await quietWindow(0.05)
        let now = room.snapshot()
        let (again, second) = try await open(failed("x"), sending("own-1", "hello"), version: now.version)
        again.writing.retry("x")
        XCTAssertTrue(again.writing.isRetrying("x"))
        leave()
        a.set(list(5, "random"))
        try a.publish()
        for room in [room, second] { try room.end(.gone) }
        try await waitUntil("let go of") { room.count("detach") == 1 && second.count("detach") == 1 }
        XCTAssertEqual(app.messages.current?.text, L10n.mobile_room_left_gone(room: "Lounge (Server a)"))
    }

    // The call learns of the end first

    /// The word of the end comes over another thread, mostly after the answer of the call.
    func testACallThatHearsOfTheEndFirst() async throws {
        let (model, room) = try await open()
        let gate = hold(room, .UnknownRoom)
        let composer = model.writing.composer
        composer.typed("hello", base: 0)
        composer.send("hello", base: composer.version)
        leave()
        gate.open()
        try await waitUntil("told") { app.messages.current != nil }
        XCTAssertEqual(try said(), L10n.mobile_room_left_gone(room: "Lounge (Server a)"))
        detached(room)
        XCTAssertTrue(composer.text == "hello")
        try room.end(.gone)
        try await quietWindow(0.05)
        XCTAssertNil(app.messages.current)
        XCTAssertEqual(log.taken(), ["message not taken: unknownRoom"])
    }

    func testARetryThatHearsOfTheEndFirst() async throws {
        let (model, room) = try await open(failed("x"))
        room.onRetry { _ in throw FfiError.UnknownRoom }
        model.writing.retry("x")
        leave()
        try await waitUntil("let go of") { room.count("detach") == 1 }
        XCTAssertEqual(try said(), L10n.mobile_room_left_gone(room: "Lounge (Server a)"))
        XCTAssertEqual(log.taken(), ["retry refused: unknownRoom"])
    }
}
