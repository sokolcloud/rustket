import RustketCore
import XCTest

@testable import RustketKit

/// Messages that the core has over the end of the process, against the core and the mock server: they go out by
/// themselves, and what it does not have comes back into the field.
@MainActor
final class CoreKeptFlowTests: WritingFlowTestCase {
    private var disk: HeldFiles { phone.texts }

    private func fileIsGone() async throws { try await waitUntil("no file", timeout: 30) { disk.names.isEmpty } }

    /// The calls of the core that runs, past the models.
    private func core() throws -> any AccountCalls { try phone.core.account(account.id) }

    private func connect(_ on: Bool) async throws {
        try await mock.port(open: on)
        guard !on else { return }
        try await mock.kill()
        try await waitUntil("no connection", timeout: 30) { account.state.connection != .online }
    }

    /// Written, and in the core's hands until it can go out.
    private func wait(_ text: String, _ reason: WaitReason? = nil) async throws {
        write(text)
        try await row(text, .waits(reason))
        try await waitUntil("its call is over") { composer.state != .taking }
        try await waitUntil("on our disk", timeout: 30) { disk.holds(text) }
    }

    /// The process ends without a word to the texts.
    private func end() async throws {
        try await needSaved()
        disk.die()
        (room, field) = (nil, nil)
        try await background()
        account = nil
        try await phone.stop()
    }

    private func startAgain() async throws {
        try await phone.start()
        account = try XCTUnwrap(phone.app.accounts.first)
    }

    private func nothingIsSaid() {
        XCTAssertNil(phone.app.messages.current)
        XCTAssertFalse(rooms.shown.row(Self.quiet)?.hasDraft == true)
    }

    // By itself

    func testAMessageOfARoomThatWasLeftGoesOutAfterANewStart() async throws {
        try await enterRoom()
        try await connect(false)
        try await wait("The gate is open")
        leave()
        try await end()
        try await connect(true)
        try await startAgain()
        try await live()
        try await arrived("The gate is open")
        try await fileIsGone()
        nothingIsSaid()
        try await openRoom()
        try await row("The gate is open", .sent)
        XCTAssertTrue(composer.text.isEmpty)
        XCTAssertNil(composer.note)
        try await server(holds: ["The gate is open"], sent: [("The gate is open", true)])
    }

    /// The room is open at the end, and again before there is a connection.
    func testAMessageOfAnOpenRoomGoesOutAfterANewStart() async throws {
        try await enterRoom()
        try await connect(false)
        try await wait("The lamp is lit")
        try await end()
        try await startAgain()
        try await waitUntil("the saved list", timeout: 30) { rooms.shown.row(Self.quiet) != nil }
        room = try open(Self.quiet)
        field = FakeField(composer)
        try await row("The lamp is lit", .waits(nil))
        XCTAssertTrue(disk.holds("The lamp is lit"))
        try await connect(true)
        try await row("The lamp is lit", .sent)
        try await fileIsGone()
        try await live()
        nothingIsSaid()
        XCTAssertTrue(composer.text.isEmpty)
        XCTAssertNil(composer.note)
        try await server(holds: ["The lamp is lit"], sent: [("The lamp is lit", true)])
    }

    /// The core is quicker than our disk: when our file is read, it has nothing any more.
    func testAMessageThatIsSentBeforeOurFileIsRead() async throws {
        try await enterRoom()
        try await mock.answer(.send, .cut)
        try await wait("Gone before the kettle boils", .nextTry)
        leave()
        try await end()
        try await mock.answer(.send, .ok)
        var gate: Gate?
        phone.preparesTexts = { gate = $0.hold(.read) }
        try await startAgain()
        try await live()
        try await arrived("Gone before the kettle boils")
        let calls = try core()
        let end = Date().addingTimeInterval(30)
        // Named on, as one that is over.
        while try await calls.keptMessages().map(\.isSettled) != [true] {
            guard Date() < end else { throw TimedOut(what: "one kept, and settled") }
            try await Task.sleep(nanoseconds: 10_000_000)
        }
        XCTAssertTrue(disk.holds("Gone before the kettle boils"))
        gate?.open()
        try await fileIsGone()
        nothingIsSaid()
        XCTAssertFalse(account.hasTexts())
        try await openRoom()
        try await row("Gone before the kettle boils", .sent)
        XCTAssertTrue(composer.text.isEmpty)
        XCTAssertNil(composer.note)
        try await server(
            holds: ["Gone before the kettle boils"],
            sent: [("Gone before the kettle boils", false), ("Gone before the kettle boils", true)])
    }

    // Back into the field

    /// The core touches no disk while the app is suspended: what was sent then ends with the process there.
    func testAMessageThatTheCoreDidNotWriteComesBack() async throws {
        try await enterRoom()
        try await needSaved()
        try await connect(false)
        try await background()
        try await wait("Is the well deep")
        let id = try XCTUnwrap(rows("Is the well deep").first?.id)
        let kept = try await core().keptMessages()
        XCTAssertEqual(kept.map(\.id), [id])
        XCTAssertEqual(kept.map(\.isOnDisk), [false])
        disk.die()
        (room, field, account) = (nil, nil, nil)
        try await phone.stop()
        try await connect(true)
        try await startAgain()
        try await live()
        try await openRoom()
        try await waitUntil("back", timeout: 30) { composer.text == "Is the well deep" }
        XCTAssertEqual(composer.note, L10n.mobile_composer_came_back)
        let before = try await mock.sent().count
        XCTAssertEqual(before, 0, "it does not go out by itself")
        field.update()
        field.send()
        let next = try await row("Is the well deep", .sent)
        XCTAssertNotEqual(next, id)
        try await fileIsGone()
        try await server(holds: ["Is the well deep"], sent: [("Is the well deep", true)])
    }

    /// Without our file nothing is left of a draft: the core has saved none.
    func testADraftIsNotTheCores() async throws {
        try await enterRoom()
        type("Half a thought")
        leave()
        try await waitRow("its mark", Self.quiet) { $0.hasDraft }
        try await waitUntil("on our disk", timeout: 30) { disk.holds("Half a thought") }
        try await end()
        phone.preparesTexts = { files in
            for name in files.names { try? FileManager.default.removeItem(at: files.file(name)) }
        }
        try await startAgain()
        try await live()
        try await openRoom()
        try await quietWindow(0.3)
        XCTAssertTrue(composer.text.isEmpty)
        leave()
        XCTAssertFalse(rooms.latest.sections.flatMap(\.rooms).contains { $0.hasDraft })
    }

    // One id

    func testTwoSendsWithOneIdAreOneMessage() async throws {
        try await enterRoom()
        let calls = try core()
        let handle = try await calls.openRoom(Chat(rid: Self.quiet), observer: RoomFeed().relay)
        defer { handle.detach() }
        let id = calls.newMessageId()
        try await mock.answer(.send, .hold)
        for _ in 1...2 {
            let made = try await handle.send("Twice is once", quoting: [], id: id)
            XCTAssertEqual(made, id)
        }
        try await arrived("Twice is once")
        try await mock.answer(.send, .ok)
        try await row("Twice is once", .sent)
        let again = try await handle.send("Twice is once", quoting: [], id: id)
        XCTAssertEqual(again, id)
        try await quietWindow(0.3)
        try await server(holds: ["Twice is once"], sent: [("Twice is once", true)])
    }

    // What takes it away

    func testAWorkspaceThatIsRemovedWhileAMessageWaits() async throws {
        try await enterRoom()
        try await mock.answer(.send, .cut)
        try await wait("Off with the lid", .nextTry)
        leave()
        try await phone.leave(.remove, account, reaches: .confirm)
        XCTAssertEqual(phone.app.leave.ask?.losses, [.messages])
        phone.app.leave.confirmed()
        try await waitUntil("removed", timeout: 30) { phone.app.accounts.isEmpty }
        try await fileIsGone()
        try await quietWindow(0.3)
        XCTAssertNil(phone.app.messages.current, "the question has said it")
    }

    /// After a new start nobody has the room open: only the core tells of its end.
    func testARoomThatEndsWhileAMessageOfBeforeWaits() async throws {
        try await enterRoom()
        try await mock.answer(.send, .cut)
        try await wait("Down by the mill", .nextTry)
        leave()
        try await end()
        try await startAgain()
        try await live()
        XCTAssertTrue(disk.holds("Down by the mill"))
        XCTAssertNil(phone.app.messages.current)
        try await mock.remove(Self.quiet)
        try await said(L10n.mobile_room_left_gone(room: "quiet-corner"))
        try await fileIsGone()
        // Neither the return to the app nor another change of the core's list tells it again.
        try await background()
        phone.app.scene(.active)
        try await online()
        try await quietWindow(0.3)
        XCTAssertNil(phone.app.messages.current)
        XCTAssertFalse(account.hasTexts())
        _ = try await read("demo-long")
    }
}
