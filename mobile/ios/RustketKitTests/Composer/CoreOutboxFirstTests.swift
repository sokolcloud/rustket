import RustketCore
import XCTest

@testable import RustketKit

/// The first question of a session, which waits for nothing of ours, and what the core names that is not here.
@MainActor
final class CoreOutboxFirstTests: CoreOutboxTestCase {
    /// A start over a file with "Walnuts" as `m1`, which cannot be read before the gate opens. The core was asked.
    private func startUnread(_ core: Core, answers: Gate? = nil) async throws -> Gate {
        prepares = { account in
            account.answerKept {
                await answers?.pass()
                return try core.answer()
            }
        }
        let texts = KeptTexts(
            user: "alice", drafts: [:], messages: [.init(chat: Chat(rid: "general"), id: "m1", text: "Walnuts", at: 1)])
        var reads: Gate?
        try await restart { [texts] in
            try texts.encoded()!.write(to: files!.file("a.json"))
            reads = files!.hold(.read)
        }
        try await waitUntil("asked") { a.askedForKept == 1 }
        return try XCTUnwrap(reads)
    }

    private func settled(_ id: String) -> CoreMessage {
        CoreMessage(chat: Chat(rid: "general"), id: id, isOnDisk: false, isSettled: true)
    }

    /// Until then it is in doubt what a sign-out would lose.
    private func isRead() async throws {
        try await waitUntil("read") { account.lostTexts() != [.drafts, .messages] }
    }

    // Before our file is read

    /// The core has sent it before our disk was through.
    func testAMessageThatIsSentBeforeTheFileIsRead() async throws {
        let core = Core([message("m1")])
        let reads = try await startUnread(core)
        try await isTaken()
        core.messages = []
        try await isTaken { try number(1) }
        reads.open()
        try await waitUntil("sent") { !account.hasTexts() && disk.names.isEmpty }
        XCTAssertFalse(isMarked())
        XCTAssertEqual(a.askedForKept, 2)
    }

    /// The core has sent it before it was asked at all, and says so with every answer.
    func testAMessageThatIsSentBeforeTheFirstQuestion() async throws {
        for isAnswerFirst in [true, false] {
            let (core, answers) = (Core([settled("m1"), settled("x")]), Gate())
            let reads = try await startUnread(core, answers: answers)
            if isAnswerFirst {
                answers.open()
                try await isTaken()
                reads.open()
            } else {
                reads.open()
                try await isRead()
                answers.open()
            }
            try await waitUntil("sent") { !account.hasTexts() && disk.names.isEmpty }
            XCTAssertFalse(isMarked())
            XCTAssertEqual(account.lostTexts(), [], "the core has nothing more to send")
            let (composer, room) = try await enter(gone)
            try await isTaken { try number(1) }
            XCTAssertEqual(composer.text, "")
            XCTAssertEqual(room.count("locate m1"), 0)
            XCTAssertNil(app.messages.current)
        }
    }

    /// It waits at the first answer, and is over with the next one, by its name.
    func testAMessageThatIsSettledLater() async throws {
        let core = Core([message("m1")])
        try await start(core)
        try await isTaken()
        XCTAssertEqual(account.lostTexts(), [.messages])
        core.messages = [settled("m1")]
        try number(1)
        try await waitUntil("sent") { !account.hasTexts() && disk.names.isEmpty }
        XCTAssertEqual(account.lostTexts(), [])
        XCTAssertFalse(isMarked())
    }

    /// The same end when the file is read between the two answers.
    func testAMessageThatIsSentAfterTheFileIsRead() async throws {
        let core = Core([message("m1")])
        let reads = try await startUnread(core)
        try await isTaken()
        reads.open()
        try await isRead()
        try await written()
        has("Walnuts")
        XCTAssertFalse(isMarked(), "the core marks its own")
        XCTAssertEqual(account.lostTexts(), [.messages])
        XCTAssertEqual(a.askedForKept, 1)
        core.messages = []
        try number(1)
        try await waitUntil("sent") { !account.hasTexts() && disk.names.isEmpty }
    }

    /// The core never had it, and its only answer says so, in either order.
    func testAMessageThatTheCoreNeverNamed() async throws {
        for isAnswerFirst in [true, false] {
            let answers = Gate()
            let reads = try await startUnread(Core([]), answers: answers)
            for gate in isAnswerFirst ? [answers, reads] : [reads, answers] {
                gate.open()
                if gate === answers { try await isTaken() } else { try await isRead() }
            }
            try await waitUntil("marked") { isMarked() }
            has("Walnuts")
            let (composer, _) = try await enter(gone)
            try await waitUntil("back") { composer.text == "Walnuts" }
            XCTAssertEqual(a.askedForKept, 1)
        }
    }

    /// The question began before the file was read, and its answer comes after.
    func testAnAnswerThatComesAfterTheFile() async throws {
        let (core, answers) = (Core([message("m1")]), Gate())
        let reads = try await startUnread(core, answers: answers)
        reads.open()
        try await isRead()
        answers.open()
        try await isTaken()
        let (composer, room) = try await enter(gone)
        try await quietWindow(0.05)
        XCTAssertEqual(composer.text, "")
        XCTAssertEqual(room.count("locate m1"), 0)
        core.messages = []
        try number(1)
        try await waitUntil("sent") { !account.hasTexts() && disk.names.isEmpty }
    }

    func testARoomThatIsGoneBeforeTheFileIsRead() async throws {
        let reads = try await startUnread(Core([lost("m1")]))
        try await waitUntil("told") { app.messages.current != nil }
        XCTAssertEqual(try said(), L10n.mobile_room_left_gone(room: "Lounge (Server a)"))
        reads.open()
        try await waitUntil("nothing is kept") { !account.hasTexts() && disk.names.isEmpty }
        XCTAssertNil(app.messages.current)
    }

    /// Nothing is here to ask about, and the session asks all the same, once.
    func testAnEmptyStoreAsksOnce() async throws {
        try await isTaken()
        for _ in 1...3 { try a.publish() }
        try await quietWindow(0.05)
        XCTAssertEqual(a.askedForKept, 1)
    }

    /// Each session has a first question, whatever its number.
    func testTheNextSessionAsksToo() async throws {
        try await isTaken()
        try await endSession()
        try await quietWindow(0.05)
        XCTAssertEqual(a.askedForKept, 1)
        try await isTaken { try beginSession() }
        XCTAssertEqual(a.askedForKept, 2)
    }

    /// The app is at rest before the core has opened what it saves: no fault, and it is asked at the return.
    func testAQuestionThatFailsAtRest() async throws {
        try await isTaken()
        let core = Core(nil)
        a.answerKept { try core.answer() }
        a.set(Records.state(5, phase: .suspended, user: "alice"))
        _ = app.scene(.background)
        try number(1)
        try await waitUntil("rests") { clock.waits.contains(CoreOutbox.pause) }
        XCTAssertEqual(log.taken(), [])
        core.messages = []
        a.set(Records.state(6, phase: .signedIn, connection: .online, user: "alice"))
        try await isTaken { _ = app.scene(.active) }
    }

    // What only the core has

    /// The disk refused our copy, and the process ended.
    func testAMessageThatOnlyTheCoreHasBeforeLeaving() async throws {
        let core = Core([message("x")])
        prepares = { account in account.answerKept { try core.answer() } }
        try await restart()
        try await isTaken()
        try await waitUntil("counted") { account.lostTexts() == [.messages] }
        core.messages = []
        try number(1)
        try await waitUntil("sent") { !account.hasTexts() }
    }

    /// The person has hidden the room on another device: the core would still send it.
    func testAHiddenRoomBeforeLeaving() async throws {
        let core = Core([message("m1")])
        try await start(core)
        try await isTaken()
        a.set(list(3, "random"))
        try a.publish()
        try await waitUntil("listed") { account.rooms.shown.row("general") == nil }
        XCTAssertEqual(account.lostTexts(), [.messages])
    }

    /// It is not unsent yet, though the core names it.
    func testAMessageOnItsWayBeforeLeaving() async throws {
        let core = Core([message("own-1")])
        a.answerKept { try core.answer() }
        let ((model, room), returns) = (try await open(), Gate())
        room.onSent { await returns.pass() }
        tap("Walnuts", model.writing.composer)
        // The core has it before the call returns, which waits for the disk.
        try await waitUntil("a row") { room.snapshot().onItsWay.count == 1 }
        try await isTaken { try number(1) }
        XCTAssertEqual(model.writing.composer.state, .taking)
        XCTAssertEqual(account.lostTexts(), [])
        returns.open()
        try await waitUntil("noted") { model.writing.composer.state != .taking }
        try await isTaken { try number(2) }
        XCTAssertEqual(account.lostTexts(), [])
        // Its end is seen here before the core's next answer.
        try room.settle("own-1")
        try await waitUntil("sent") { disk.names.isEmpty }
        XCTAssertEqual(account.lostTexts(), [])
    }

    /// The end of its room is told, once for the room, and not again when the room is back: the core names it on.
    func testAGoneMessageWithoutACopy() async throws {
        let core = Core([lost("x"), lost("y")])
        prepares = { account in account.answerKept { try core.answer() } }
        try await restart()
        try await waitUntil("told") { app.messages.current != nil }
        XCTAssertEqual(try said(), L10n.mobile_room_left_gone(room: "Lounge (Server a)"))
        XCTAssertEqual(account.lostTexts(), [])
        for (revision, isBack) in [(UInt64(3), false), (4, true)] {
            a.set(isBack ? list(revision, "general", "random") : list(revision, "random"))
            try a.publish()
            try await waitUntil("listed") { (account.rooms.shown.row("general") != nil) == isBack }
        }
        try await isTaken { try number(1) }
        try await quietWindow(0.05)
        XCTAssertNil(app.messages.current)
    }

    /// The page tells it.
    func testAGoneMessageWithoutACopyWhoseRoomIsOpen() async throws {
        let core = Core([])
        a.answerKept { try core.answer() }
        let (_, room) = try await open()
        core.messages = [lost("x")]
        try await isTaken { try number(1) }
        XCTAssertNil(app.messages.current, "its page will say it")
        try room.end(.gone)
        try await waitUntil("told") { app.messages.current != nil }
        XCTAssertEqual(try said(), Self.left)
        try await isTaken { try number(2) }
        try await quietWindow(0.05)
        XCTAssertNil(app.messages.current)
    }

    // The list before the core's word

    /// The message is older than thirty days.
    func testAnOldMessageAndTheListFirst() async throws {
        for isTheCores in [true, false] {
            let (core, gate) = (Core(isTheCores ? [message("m1")] : []), Gate())
            try await start(core, gate: gate)
            a.set(list(3, "random"))
            try a.publish()
            try await waitUntil("listed") { account.rooms.shown.row("general") == nil }
            try await written()
            has("Walnuts")
            gate.open()
            try await isTaken()
            // The next list looks at it again.
            a.set(list(4, "random"))
            try a.publish()
            try await quietWindow(0.05)
            try await written()
            has("Walnuts", isTheCores)
        }
    }
}
