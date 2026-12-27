import RustketCore
import XCTest

@testable import RustketKit

/// Leaving while a message is on its way: the room, the workspace, the app, the session.
@MainActor
final class LeftWritingFlowTests: WritingFlowTestCase {
    private func hold(_ text: String) async throws {
        try await mock.answer(.send, .hold)
        write(text)
        try await row(text, .sending)
        // The row can come before the call's answer.
        try await waitUntil("the send waits") { composer.state == .waiting }
    }

    /// On its way until `refuse`: its answer was lost, and the core's question for it is held.
    private func holdToRefuse(_ text: String) async throws {
        try await mock.answer(.message, .hold)
        try await mock.answer(.send, .cut)
        write(text)
        try await mock.heard(1, "GET", "/api/v1/chat.getMessage")
        try await row(text, .sending)
        // The row can come before the call's answer.
        try await waitUntil("the send waits") { composer.state == .waiting }
    }

    private func refuse() async throws {
        try await mock.answer(.send, .refused)
        try await mock.answer(.message, .ok)
    }

    private var detached: Int { phone.core.count("detach") }

    func testARoomThatIsLeftWithAHeldSend() async throws {
        try await enterRoom()
        try await hold("Back in a minute")
        leave()
        XCTAssertNil(phone.app.room(Self.quiet))
        try await quietWindow(0.2)
        XCTAssertEqual(detached, 0)
        XCTAssertTrue(time.isRunning)
        try await mock.answer(.send, .ok)
        try await waitUntil("let go of", timeout: 30) { detached == 1 }
        timeEnded(1)
        XCTAssertNil(phone.app.messages.current)
        try await openRoom()
        try await row("Back in a minute", .sent)
        XCTAssertEqual(composer.state, .ready)
        try await server(holds: ["Back in a minute"], sent: [("Back in a minute", true)])
        leave()
        XCTAssertEqual(detached, 2)
    }

    /// In the same turn as the tap: without its handle the message would not go out.
    func testSendAndAtOnceBack() async throws {
        try await enterRoom()
        write("Off already")
        leave()
        try await waitUntil("let go of", timeout: 30) { detached == 1 }
        XCTAssertNil(phone.app.messages.current)
        XCTAssertTrue(composer.text.isEmpty)
        try await server(holds: ["Off already"], sent: [("Off already", true)])
        timeEnded(1)
    }

    func testAFailureInALeftRoomIsToldOnce() async throws {
        try await enterRoom()
        try await mock.echo(.never)
        try await hold("Did it arrive")
        leave()
        // Breaks off what is held; the server has it, and the core finds it by itself.
        try await mock.answer(.send, .cut)
        try await waitUntil("let go of", timeout: 30) { detached == 1 }
        XCTAssertNil(phone.app.messages.current)
        try await openRoom()
        try await row("Did it arrive", .sent)
        try await mock.answer(.send, .refused)
        write("This one not")
        leave()
        try await said(L10n.mobile_room_left_not_sent(room: "quiet-corner"))
        XCTAssertEqual(detached, 2)
        try await openRoom()
        try await mock.answer(.send, .ok)
        room.writing.retry(try await row("This one not", .notSent))
        try await row("This one not", .sent)
        try await server(
            holds: ["Did it arrive", "This one not"],
            sent: [("Did it arrive", true), ("This one not", false), ("This one not", true)])
        try await ready()
        timeEnded(3)
        XCTAssertNil(phone.app.messages.current)
    }

    func testARoomThatIsOpenAgainSaysTheFailureItself() async throws {
        try await enterRoom()
        try await holdToRefuse("Wait for me")
        leave()
        try await openRoom()
        XCTAssertEqual(composer.state, .waiting, "from its first timeline")
        try await refuse()
        try await row("Wait for me", .notSent)
        try await waitUntil("the first handle", timeout: 30) { detached == 1 }
        try await ready()
        try await quietWindow(0.2)
        XCTAssertNil(phone.app.messages.current)
        XCTAssertNotNil(phone.app.room(Self.quiet))
        timeEnded(1)
        try await server(holds: [], sent: [("Wait for me", false)])
    }

    func testARetryThatWaitsGoesOutAfterTheRoomWasLeft() async throws {
        try await enterRoom()
        try await mock.answer(.send, .refused)
        var ids: [String] = []
        for text in ["Up the hill", "Down the hill"] {
            write(text)
            ids.append(try await row(text, .notSent))
            try await ready()
        }
        try await mock.answer(.send, .hold)
        for id in ids { room.writing.retry(id) }
        try await row("Up the hill", .sending)
        leave()
        try await mock.answer(.send, .ok)
        try await waitUntil("let go of", timeout: 30) { detached == 1 }
        XCTAssertNil(phone.app.messages.current)
        try await server(
            holds: ["Up the hill", "Down the hill"],
            sent: [
                ("Up the hill", false), ("Down the hill", false), ("Up the hill", true), ("Down the hill", true),
            ])
        timeEnded(3)
    }

    /// The person is removed from the room meanwhile: what was on its way goes with it.
    func testARoomThatEndsAfterItWasLeft() async throws {
        try await enterRoom()
        try await mock.answer(.send, .refused)
        var ids: [String] = []
        for text in ["Over the wall", "Under the wall"] {
            write(text)
            ids.append(try await row(text, .notSent))
            try await ready()
        }
        try await mock.answer(.send, .hold)
        for id in ids { room.writing.retry(id) }
        try await row("Over the wall", .sending)
        leave()
        try await mock.remove(Self.quiet)
        try await said(L10n.mobile_room_left_gone(room: "quiet-corner"))
        XCTAssertEqual(detached, 1)
        timeEnded(3)
        try await mock.answer(.send, .ok)
        try await quietWindow(0.3)
        XCTAssertNil(phone.app.messages.current)
        let requests = try await mock.sent().count
        XCTAssertEqual(requests, 3)
    }

    func testAnotherWorkspaceWithAHeldSend() async throws {
        try await enterRoom()
        try await holdToRefuse("Meanwhile elsewhere")
        let second = try await MockServer.start(scene: "empty")
        _ = try await phone.add(second.url)
        XCTAssertNil(phone.app.room(Self.quiet))
        XCTAssertEqual(detached, 0)
        try await refuse()
        try await said(L10n.mobile_room_left_not_sent(room: "quiet-corner"))
        XCTAssertEqual(detached, 1)
        timeEnded(1)
        phone.app.select(account.id)
        try await openRoom()
        try await row("Meanwhile elsewhere", .notSent)
    }

    func testTheBackgroundWithAHeldSend() async throws {
        try await enterRoom()
        try await hold("In the pocket")
        try await background()
        XCTAssertTrue(time.isRunning)
        XCTAssertEqual(time.ended, [])
        try await mock.answer(.send, .ok)
        try await waitUntil("settled", timeout: 30) { !time.isRunning }
        timeEnded(1)
        XCTAssertEqual(detached, 0)
        phone.app.scene(.active)
        try await online()
        try await row("In the pocket", .sent)
        try await ready()
        try await server(holds: ["In the pocket"], sent: [("In the pocket", true)])
    }

    /// The system does not wait: the message settles all the same once the app is back.
    func testTheSystemTakesItsTimeBack() async throws {
        try await enterRoom()
        try await hold("Out of time")
        leave()
        try await background()
        XCTAssertTrue(time.takeBack())
        timeEnded(1)
        XCTAssertEqual(detached, 0)
        // In front again it has its time anew.
        phone.app.scene(.active)
        XCTAssertTrue(time.isRunning)
        try await mock.answer(.send, .ok)
        try await waitUntil("let go of", timeout: 30) { detached == 1 }
        timeEnded(2)
        XCTAssertNil(phone.app.messages.current)
        try await online()
    }

    func testASignOutWithAHeldSend() async throws {
        try await enterRoom()
        try await hold("Gone for good")
        leave()
        try await openRoom()
        type("And a draft")
        await account.signOut()
        XCTAssertEqual(detached, 2)
        timeEnded(1)
        XCTAssertTrue(composer.text.isEmpty)
        try await mock.answer(.send, .ok)
        try await quietWindow(0.3)
        XCTAssertNil(phone.app.messages.current)
        // Whoever signs in next finds nothing.
        try await signIn()
        try await live()
        try await openRoom()
        XCTAssertTrue(field.shown.isEmpty)
        XCTAssertEqual(composer.state, .ready)
    }

    func testARemovalWithAHeldSend() async throws {
        try await enterRoom()
        try await hold("Not to be seen")
        leave()
        try await phone.leave(.remove, account, reaches: .confirm)
        phone.app.leave.confirmed()
        try await waitUntil("removed", timeout: 30) { phone.app.accounts.isEmpty }
        XCTAssertEqual(detached, 1)
        timeEnded(1)
        try await mock.answer(.send, .ok)
        try await quietWindow(0.3)
        XCTAssertNil(phone.app.messages.current)
    }

    func testTheEndOfTheAppWithAHeldSend() async throws {
        try await enterRoom()
        try await hold("Last of all")
        leave()
        try await closeInTime(phone.app)
        XCTAssertEqual(detached, 1)
        timeEnded(1)
        try await mock.answer(.send, .ok)
    }
}
