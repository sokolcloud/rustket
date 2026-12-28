import RustketCore
import XCTest

@testable import RustketKit

/// What becomes of the messages of a room while it lies under another one: nobody sees its rows or its field.
@MainActor
final class CoveredRoomTests: KeptTextsTestCase {
    private func enter(_ rid: String, over: Bool = false) async throws -> (model: RoomModel, room: FakeRoom) {
        let before = a.opened.count
        if over {
            app.navigator.path = HomePath(server: "a", places: app.places + [.room(rid: rid)])
        } else {
            app.open(.room(rid: rid))
        }
        let model = try XCTUnwrap(app.room(rid))
        try await waitUntil("open") { model.phase == .open && a.opened.count == before + 1 }
        let room = try XCTUnwrap(a.opened.last)
        try room.publish(Records.timeline([], rid: rid, version: 2 + UInt64(before) * 100))
        try await waitUntil("its header") { model.writing.composer.state == .ready }
        return (model, room)
    }

    private func messages() -> [LocalizedText] {
        var all: [LocalizedText] = []
        while let next = app.messages.current {
            all.append(next.text)
            app.messages.close(next.id)
        }
        return all
    }

    /// A link was followed over the room; its message comes back.
    func testACoveredRoomGivesATextBack() async throws {
        let (model, room) = try await enter("general")
        let gate = hold(room, .MessageTooLong(max: 3))
        tap("Hazelnuts", model.writing.composer)
        try await waitUntil("called") { room.count("send") == 1 }
        _ = try await enter("random", over: true)
        XCTAssertEqual(app.places.count, 2)
        gate.open()
        try await waitUntil("back") { model.writing.composer.text == "Hazelnuts" }
        try await quietWindow(0.05)
        XCTAssertEqual(messages(), [L10n.mobile_room_left_not_sent(room: "general (Server a)")])
        leave()
        try await quietWindow(0.05)
        XCTAssertEqual(messages(), [], "once")
        _ = log.taken()
    }

    /// The same with a row that failed, and another workspace.
    func testACoveredRoomHasAFailedRow() async throws {
        let (model, room) = try await enter("general")
        tap("Hazelnuts", model.writing.composer)
        try await waitUntil("a row") { room.snapshot().onItsWay.count == 1 }
        _ = try await enter("random", over: true)
        let said = model.writing.said
        try room.settle("own-1", Self.failure)
        try await quietWindow(0.05)
        XCTAssertEqual(model.writing.said, said)
        XCTAssertEqual(messages(), [L10n.mobile_room_left_not_sent(room: "general (Server a)")])
        app.select("b")
        try await quietWindow(0.05)
        XCTAssertEqual(messages(), [], "once")
    }

    /// Of one that goes out by itself the list says it.
    func testACoveredRoomHasAMessageThatWaits() async throws {
        let (model, room) = try await enter("general")
        tap("Hazelnuts", model.writing.composer)
        try await waitUntil("a row") { room.snapshot().onItsWay.count == 1 }
        _ = try await enter("random", over: true)
        try room.settle("own-1", .waiting(reason: .connection))
        try await quietWindow(0.05)
        XCTAssertEqual(messages(), [])
        try room.settle("own-1", Self.failure)
        try await waitUntil("told") { app.messages.current != nil }
        XCTAssertEqual(messages(), [L10n.mobile_room_left_not_sent(room: "general (Server a)")])
    }

    /// It is left while its message is at its call: told once, by whoever has it then.
    func testACoveredRoomIsLeft() async throws {
        let (model, room) = try await enter("general")
        let gate = hold(room, .MessageTooLong(max: 3))
        tap("Hazelnuts", model.writing.composer)
        try await waitUntil("called") { room.count("send") == 1 }
        _ = try await enter("random", over: true)
        leave()
        try await quietWindow(0.05)
        XCTAssertEqual(messages(), [])
        gate.open()
        try await waitUntil("told") { app.messages.current != nil }
        try await quietWindow(0.05)
        XCTAssertEqual(messages(), [L10n.mobile_room_left_not_sent(room: "general (Server a)")])
        _ = log.taken()
    }

    /// The page under the other one is shown again before the answer is there: the row says it.
    func testARoomThatIsOnTopAgain() async throws {
        let (model, room) = try await enter("general")
        tap("Hazelnuts", model.writing.composer)
        try await waitUntil("a row") { room.snapshot().onItsWay.count == 1 }
        _ = try await enter("random", over: true)
        app.navigator.path = HomePath(server: "a", places: [.room(rid: "general")])
        let said = model.writing.said
        try room.settle("own-1", Self.failure)
        try await waitUntil("said") { model.writing.said != said }
        try await quietWindow(0.05)
        XCTAssertEqual(messages(), [])
    }
}
