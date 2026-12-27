import RustketCore
import XCTest

@testable import RustketKit

/// What was typed survives the process, against the core and the mock server. A process ends here without a word: what
/// the disk has by then is all there is.
@MainActor
final class KeptWritingFlowTests: WritingFlowTestCase {
    private var disk: HeldFiles { phone.texts }

    private func onDisk(_ text: String, _ there: Bool = true, line: UInt = #line) async throws {
        try await waitUntil("on the disk: \(there), line \(line)", timeout: 30) { disk.holds(text) == there }
    }

    /// What the field shows once it has heard of the newest text.
    private var shown: String {
        field.update()
        return field.shown
    }

    private func isMarked(_ rid: String = quiet) -> Bool { rooms.shown.row(rid)?.hasDraft == true }

    /// The process ends; `change` is done to its files.
    private func end(_ change: (_ file: URL, _ user: String) throws -> Void = { _, _ in }) async throws {
        let (id, user) = (account.id, try XCTUnwrap(account.state.me?.userId))
        try await needSaved()
        disk.die()
        (room, field) = (nil, nil)
        try await background()
        account = nil
        try await phone.stop()
        try change(phone.dirs.texts.appendingPathComponent("\(id).json"), user)
    }

    private func startAgain(live isLive: Bool = true) async throws {
        try await phone.start()
        account = try XCTUnwrap(phone.app.accounts.first)
        if isLive { try await live() }
    }

    private func put(_ messages: [(id: String?, text: String)], draft: String? = nil) -> (URL, String) throws -> Void {
        { file, user in
            let texts = KeptTexts(
                user: user, drafts: draft.map { [Self.quiet: .init(text: $0, at: 1)] } ?? [:],
                messages: messages.map { .init(rid: Self.quiet, id: $0.id, text: $0.text, at: 1) })
            try texts.encoded()?.write(to: file)
        }
    }

    private func hold(_ text: String) async throws {
        try await mock.answer(.send, .hold)
        write(text)
        try await row(text, .sending)
    }

    // 15

    func testADraftOutlivesTheRoomAndTheProcess() async throws {
        try await enterRoom()
        type("Leaves on the path")
        leave()
        try await openRoom()
        XCTAssertTrue(shown == "Leaves on the path")
        type(", still wet")
        // Without a word of anybody.
        try await onDisk("Leaves on the path, still wet")
        try await end()
        try await startAgain()
        try await waitRow("marked", Self.quiet) { $0.hasDraft }
        try await openRoom()
        XCTAssertTrue(shown == "Leaves on the path, still wet")
        try await waitUntil("the core has it") { phone.core.drafts.last == "Leaves on the path, still wet" }
        // The core's own word, too.
        try await waitUntil("in the core's list", timeout: 30) {
            rooms.latest.sections.flatMap(\.rooms).contains { $0.rid == Self.quiet && $0.hasDraft }
        }
        field.send()
        try await row("Leaves on the path, still wet", .sent)
        try await waitRow("not marked", Self.quiet) { !$0.hasDraft }
        try await waitUntil("no file", timeout: 30) { disk.names.isEmpty }
        try await server(holds: ["Leaves on the path, still wet"], sent: [("Leaves on the path, still wet", true)])
    }

    // 16

    func testAMessageThatTheServerHasIsNotSaidToBeLost() async throws {
        try await enterRoom()
        try await mock.echo(.never)
        // The server has it, and the app ends before its answer.
        try await mock.answer(.send, .hold)
        write("Did the kettle boil")
        try await mock.heard(1, "POST", "/api/v1/chat.sendMessage")
        try await onDisk("\"id\"")
        try await end()
        try await mock.answer(.send, .ok)
        try await startAgain()
        try await waitUntil("the texts read") { isMarked() || disk.names.isEmpty }
        try await openRoom()
        try await waitUntil("settled", timeout: 30) { disk.names.isEmpty }
        XCTAssertNil(composer.note)
        XCTAssertTrue(shown == "")
        XCTAssertFalse(isMarked())
        try await server(holds: ["Did the kettle boil"], sent: [("Did the kettle boil", true)])
    }

    func testAMessageThatTheServerDoesNotHaveComesBackOnce() async throws {
        try await enterRoom()
        try await mock.answer(.send, .cut)
        write("Did the parcel leave")
        try await row("Did the parcel leave", .waits(.nextTry))
        try await onDisk("\"id\"")
        try await end()
        let before = try await mock.sent().count
        try await startAgain()
        try await openRoom()
        try await waitUntil("back", timeout: 30) { shown == "Did the parcel leave" }
        XCTAssertEqual(composer.note, L10n.mobile_composer_came_back)
        leave()
        try await openRoom()
        try await quietWindow(0.3)
        XCTAssertTrue(shown == "Did the parcel leave")
        let sent = try await mock.sent().count
        XCTAssertEqual(sent, before, "it does not go out by itself")
        try await mock.answer(.send, .ok)
    }

    func testAStartWithoutAConnectionWaitsWithTheQuestion() async throws {
        try await enterRoom()
        try await end(put([("nosuchmessage00001", "Is the shed locked")]))
        try await mock.port(open: false)
        try await startAgain(live: false)
        try await waitUntil("the saved list", timeout: 30) { isMarked() }
        // No page comes: only the line in place of the messages.
        room = try open(Self.quiet)
        field = FakeField(composer)
        try await waitUntil("said", timeout: 30) { composer.note == L10n.mobile_composer_unsent_waiting }
        XCTAssertTrue(shown == "")
        try await mock.port(open: true)
        try await waitUntil("back", timeout: 60) { shown == "Is the shed locked" }
        XCTAssertEqual(composer.note, L10n.mobile_composer_came_back)
        try await online()
    }

    // 17, 18

    func testAMessageWithoutAnIdComesBackUnsure() async throws {
        try await enterRoom()
        try await end(put([(nil, "Was that the bell")]))
        try await startAgain()
        try await openRoom()
        try await waitUntil("back", timeout: 30) { shown == "Was that the bell" }
        XCTAssertEqual(composer.note, L10n.mobile_composer_came_back_unsure)
        let asked = try await mock.count("GET", "/api/v1/chat.getMessage")
        XCTAssertEqual(asked, 0)
    }

    func testSeveralComeBackInTheirOrder() async throws {
        try await enterRoom()
        try await end(put([("nosuch1", "First kettle"), ("nosuch2", "Second kettle")], draft: "Third kettle"))
        try await startAgain()
        try await openRoom()
        try await waitUntil("back", timeout: 30) { shown == "First kettle\nSecond kettle\nThird kettle" }
        let sent = try await mock.sent().count
        XCTAssertEqual(sent, 0)
    }

    func testTwelveWithALimitInTheMiddleAreAllSettled() async throws {
        try await enterRoom()
        let texts = (1...12).map { "Kettle number \($0)." }
        try await end(put(texts.enumerated().map { ("nosuch\($0.offset)", $0.element) }))
        try await startAgain()
        let sockets = try await mock.sockets().opened
        try await openRoom()
        try await waitUntil("some", timeout: 30) { shown.contains(texts[11]) }
        try await mock.answer(.message, .limit)
        try await waitUntil("all", timeout: 60) { shown == texts.joined(separator: "\n") }
        let after = try await mock.sockets().opened
        XCTAssertEqual(after, sockets, "without a new connection")
        XCTAssertNotEqual(composer.note, L10n.mobile_composer_unsent_waiting)
    }

    // 19

    func testASessionThatTheServerEndedKeepsItForTheSamePerson() async throws {
        try await enterRoom()
        try await hold("Half a message")
        type("And a whole draft")
        try await mock.forceLogout()
        try await waitUntil("signed out", timeout: 30) { account.state.phase != .signedIn }
        XCTAssertTrue(composer.text.isEmpty)
        try await onDisk("And a whole draft")
        try await onDisk("Half a message")
        try await mock.answer(.send, .ok)
        try await signIn()
        try await live()
        try await waitRow("marked", Self.quiet) { $0.hasDraft }
        try await openRoom()
        // The held message may have reached the server after all: then it stands in the room.
        try await waitUntil("settled", timeout: 30) { disk.holds("\"unsent\":[]") }
        XCTAssertTrue(shown.hasSuffix("And a whole draft"))
        let stored = try await mock.sent().filter { $0.text == "Half a message" && $0.stored }.count
        XCTAssertEqual(stored + (shown.contains("Half a message") ? 1 : 0), 1, "never lost, never twice")
    }

    func testTheOwnSignOutLeavesNothing() async throws {
        try await enterRoom()
        try await hold("Gone with me")
        type("So is this")
        // Within the half second in which it is not written yet.
        await account.signOut()
        XCTAssertEqual(disk.names, [])
        try await mock.answer(.send, .ok)
        try await quietWindow(0.7)
        XCTAssertEqual(disk.names, [])
        try await signIn()
        try await live()
        try await openRoom()
        XCTAssertTrue(shown.isEmpty)
        XCTAssertFalse(isMarked())
    }

    func testARemovalLeavesNothing() async throws {
        try await enterRoom()
        try await hold("Off the phone")
        type("This one too")
        try await onDisk("This one too")
        try await phone.leave(.remove, account, reaches: .confirm)
        XCTAssertEqual(phone.app.leave.ask?.losses, [.drafts])
        phone.app.leave.confirmed()
        try await waitUntil("removed", timeout: 30) { phone.app.accounts.isEmpty }
        try await waitUntil("no file", timeout: 30) { disk.names.isEmpty }
        try await mock.answer(.send, .ok)
        try await quietWindow(0.7)
        XCTAssertEqual(disk.names, [])
    }

    // 20

    func testAFullDiskStopsNoMessage() async throws {
        try await enterRoom()
        let folder = phone.dirs.texts.path
        try FileManager.default.setAttributes([.posixPermissions: 0o500], ofItemAtPath: folder)
        defer { try? FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: folder) }
        write("No room for this")
        try await row("No room for this", .sent)
        try await server(holds: ["No room for this"], sent: [("No room for this", true)])
        XCTAssertEqual(disk.names, [])
        try await waitUntil("logged") { !phone.log.lines.isEmpty }
        phone.expectedLog = phone.log.lines
        XCTAssertEqual(phone.log.lines.count, 1)
    }

    // 21

    func testARoomThatIsEncryptedByNow() async throws {
        try await enterRoom()
        type("Only for us")
        try await onDisk("Only for us")
        try await mock.state(Self.quiet, .encrypted, true)
        try await waitUntil("said", timeout: 30) { composer.keptNote == L10n.mobile_composer_kept_memory }
        try await waitUntil("no file", timeout: 30) { disk.names.isEmpty }
        XCTAssertTrue(shown == "Only for us")
        type(", the two")
        try await quietWindow(0.7)
        XCTAssertEqual(disk.names, [])
        XCTAssertTrue(phone.core.drafts.last == "")
        XCTAssertTrue(isMarked())
    }

    func testARoomThatIsEncryptedWhileTheMessageWaitsForTheDisk() async throws {
        try await enterRoom()
        let gate = disk.hold(.write)
        write("Not in the open")
        try await mock.state(Self.quiet, .encrypted, true)
        // It has a second.
        try await waitUntil("known", timeout: 30) { now?.header.encryption.encrypted == true }
        gate.open()
        try await waitUntil("back or gone", timeout: 30) { composer.state != .taking }
        // After its second it goes out, when the room was not known to be encrypted by then.
        let sent = try await mock.sent()
        XCTAssertTrue(sent.isEmpty || sent.map(\.text) == ["Not in the open"], "once, and nothing else")
        XCTAssertTrue(shown == (sent.isEmpty ? "Not in the open" : ""), "in the field or in the room")
        try await waitUntil("no file", timeout: 30) { disk.names.isEmpty }
    }

    // 23, 24

    func testSendBackAndThenTheDisk() async throws {
        try await enterRoom()
        let gate = disk.hold(.write)
        write("Quick, the bus")
        leave()
        XCTAssertFalse(isMarked() || account.hasTexts())
        gate.open()
        try await waitUntil("let go of", timeout: 30) { phone.core.count("detach") == 1 }
        XCTAssertFalse(isMarked() || account.hasTexts())
        try await waitUntil("no file", timeout: 30) { disk.names.isEmpty }
        try await server(holds: ["Quick, the bus"], sent: [("Quick, the bus", true)])
    }

    func testAHeldMessageIsLeftAloneByANewConnection() async throws {
        try await enterRoom()
        try await hold("Still on its way")
        try await mock.kill()
        try await waitUntil("a new connection", timeout: 60) { account.state.connection != .online }
        try await online()
        try await quietWindow(0.5)
        let asked = try await mock.count("GET", "/api/v1/chat.getMessage")
        XCTAssertEqual(asked, 0)
        XCTAssertTrue(shown == "")
        XCTAssertNotEqual(composer.note, L10n.mobile_composer_unsent_waiting)
        try await mock.answer(.send, .ok)
        try await row("Still on its way", .sent)
        try await waitUntil("no file", timeout: 30) { disk.names.isEmpty }
        try await server(holds: ["Still on its way"], sent: [("Still on its way", true)])
    }
}
