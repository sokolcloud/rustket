import RustketCore
import XCTest

@testable import RustketKit

/// Messages that the core has over the end of the process and sends by itself.
@MainActor
final class CoreOutboxTests: CoreOutboxTestCase {
    /// The core sends it in a room that nobody opens: the draft's mark is not there for it, and the copy goes with it.
    func testAMessageThatGoesOutByItself() async throws {
        let core = Core([message("m1")])
        try await start(core)
        try await isTaken()
        XCTAssertEqual(account.lostTexts(), [.messages], "a sign-out would lose it")
        try await isTaken { try number(1) }
        has("Walnuts")
        core.messages = []
        try number(2)
        try await waitUntil("sent") { !account.hasTexts() && disk.names.isEmpty }
        XCTAssertFalse(isMarked())
        XCTAssertEqual(a.opened.count, 0)
    }

    /// One that the core does not have may have been sent just before the end: the server is asked, as ever.
    func testAMessageThatTheCoreDoesNotHave() async throws {
        try await start(Core([]))
        try await waitUntil("marked") { isMarked() }
        let (composer, room) = try await enter(gone)
        try await waitUntil("back") { composer.text == "Walnuts" }
        XCTAssertEqual(room.count("locate m1"), 1)
        XCTAssertEqual(composer.error, L10n.mobile_composer_came_back)
    }

    /// It would come back into the field and go out besides.
    func testNothingComesBackBeforeTheCoreHasAnswered() async throws {
        for isThere in [true, false] {
            let gate = Gate()
            try await start(Core(isThere ? [message("m1")] : []), gate: gate)
            let (composer, room) = try await enter(gone)
            try await waitUntil("waits") { clock.waits.contains(CoreOutbox.patience) }
            try await quietWindow(0.05)
            XCTAssertFalse(composer.isUnconfirmed, "the note would only flash")
            XCTAssertFalse(isMarked(), "nobody knows yet whose it is")
            clock.advance(by: CoreOutbox.patience)
            try await waitUntil("unconfirmed") { composer.isUnconfirmed }
            try await quietWindow(0.05)
            XCTAssertEqual(room.count("locate m1"), 0)
            gate.open()
            try await waitUntil("answered") { !composer.isUnconfirmed }
            if !isThere { try await waitUntil("back") { composer.text == "Walnuts" } }
            try await quietWindow(0.05)
            XCTAssertEqual(room.count("locate m1"), isThere ? 0 : 1)
            XCTAssertEqual(composer.text.isEmpty, isThere)
        }
    }

    /// The core could not read what it keeps.
    func testAnErrorIsNoAnswer() async throws {
        let core = Core(nil)
        try await start(core)
        try await waitUntil("waits") { clock.waits.contains(CoreOutbox.pause) }
        XCTAssertTrue(isMarked(), "in doubt a text is shown")
        let (composer, room) = try await enter(gone)
        try await quietWindow(0.05)
        XCTAssertTrue(composer.isUnconfirmed)
        XCTAssertEqual(room.count("locate m1"), 0)
        core.messages = [message("m1")]
        clock.advance(by: CoreOutbox.pause)
        try await waitUntil("answered") { !composer.isUnconfirmed }
        XCTAssertEqual(composer.text, "")
        XCTAssertFalse(isMarked())
        XCTAssertEqual(log.taken().count, 1)
    }

    /// Nor does it answer: the room is marked after a while, and no more once the core has the message.
    func testAnAnswerThatDoesNotCome() async throws {
        let gate = Gate()
        try await start(Core([message("m1")]), gate: gate)
        try await waitUntil("waits") { clock.waits.contains(CoreOutbox.patience) }
        XCTAssertFalse(isMarked())
        clock.advance(by: CoreOutbox.patience)
        try await waitUntil("marked") { isMarked() }
        gate.open()
        try await waitUntil("the core's") { !isMarked() }
        XCTAssertTrue(account.hasTexts())
    }

    /// The server ends the session: what the core had is lost there, not sent.
    func testWhatWentWithTheSessionComesBack() async throws {
        let core = Core([message("m1")])
        try await start(core)
        try await isTaken()
        core.messages = []
        try await endSession()
        try await written()
        has("Walnuts")
        try beginSession()
        try await waitUntil("marked") { isMarked() }
        let composer = try await enter(gone).composer
        try await waitUntil("back") { composer.text == "Walnuts" }
    }

    /// The list is empty since the session has ended or is somebody else's, and the app has not heard of it yet.
    func testAnAnswerFromAfterTheEndDoesNotCount() async throws {
        let ends = [
            Records.state(5, phase: .signedOut(reason: .forceLogout)),
            Records.state(5, phase: .signedIn, connection: .online, user: "bob"),
        ]
        for end in ends {
            try await start(Core([message("m1")]))
            try await isTaken()
            let gate = holdAnswers(Core([]))
            try number(1)
            try await waitUntil("asked") { a.askedForKept == 2 }
            a.set(end)
            gate.open()
            try await waitUntil("no answer") { clock.waits.contains(CoreOutbox.pause) }
            has("Walnuts")
            XCTAssertTrue(account.hasTexts())
        }
    }

    /// A message whose room is left is the core's, once it says so, and until then marked as before.
    func testAMessageOfARoomThatIsLeft() async throws {
        let core = Core([message("own-1")])
        a.answerKept { try core.answer() }
        let (model, room) = try await open()
        tap("Walnuts", model.writing.composer)
        try await waitUntil("noted") { model.writing.composer.state != .taking }
        try room.settle("own-1", Self.failure)
        try await waitUntil("marked") { isMarked() }
        XCTAssertEqual(a.askedForKept, 1, "its page hears of it")
        leave()
        try await waitUntil("the core's") { !isMarked() && a.askedForKept == 2 }
        XCTAssertEqual(account.lostTexts(), [.messages])
        try await isTaken { try number(1) }
        core.messages = []
        try number(2)
        try await waitUntil("thrown away elsewhere") { disk.names.isEmpty }
    }

    /// The room is let go of before the call has returned, and no state comes after that.
    func testAMessageWhoseCallReturnsAfterTheQuestion() async throws {
        let core = Core([message("own-1")])
        a.answerKept { try core.answer() }
        let (model, room) = try await open()
        let gate = Gate()
        room.onSent { await gate.pass() }
        tap("Walnuts", model.writing.composer)
        try await waitUntil("a row") { room.snapshot().onItsWay.count == 1 }
        try await isTaken { try number(1) }
        leave()
        clock.advance(by: OutLine.longest)
        try await waitUntil("let go of") { room.count("detach") == 1 }
        _ = try said()
        XCTAssertEqual(a.askedForKept, 2)
        try await isTaken { gate.open() }
        XCTAssertFalse(isMarked(), "it is the core's")
        core.messages = []
        try number(2)
        try await waitUntil("sent") { !account.hasTexts() && disk.names.isEmpty }
    }

    /// The drafts are ours, and iOS ends an app that touches a file while it is suspended.
    func testWhatTheCoreSaves() async throws {
        XCTAssertEqual(
            FacadeCore.keeps, KeepUnsent(messages: true, drafts: false, uploads: false, whileSuspended: false))
    }

    // The id of a new message

    /// A room in which "Walnuts" is at its call, which does not return. The process ends within it.
    private func endWithinTheCall(_ core: Core) async throws {
        a.answerKept { [] }
        let (model, room) = try await open()
        let gate = Gate()
        room.onSent { await gate.pass() }
        tap("Walnuts", model.writing.composer)
        try await waitUntil("at its call") { room.count("send") == 1 }
        has("own-1")
        prepares = { account in
            account.answerKept { try core.answer() }
        }
        disk.die()
        gate.open()
        try await restart()
        try await waitUntil("read and asked") { account.hasTexts() && a.askedForKept == 1 }
    }

    /// The core has taken it: it would come back into the field while the core sends it.
    func testTheEndWithinTheCallOfAMessageThatTheCoreHas() async throws {
        let core = Core([message("own-1")])
        try await endWithinTheCall(core)
        try await isTaken()
        let (composer, room) = try await enter(gone)
        try await quietWindow(0.05)
        XCTAssertEqual(composer.text, "")
        XCTAssertEqual(room.count("locate own-1"), 0)
        leave()
        core.messages = []
        try number(1)
        try await waitUntil("sent") { !account.hasTexts() && disk.names.isEmpty }
    }

    /// The core has not: the server is asked, and knows for certain.
    func testTheEndWithinTheCallOfAMessageThatTheCoreDoesNotHave() async throws {
        try await endWithinTheCall(Core([]))
        let (composer, room) = try await enter(gone)
        try await waitUntil("back") { composer.text == "Walnuts" }
        XCTAssertEqual(room.count("locate own-1"), 1)
        XCTAssertEqual(composer.error, L10n.mobile_composer_came_back)
    }

    /// Each goes out with an id of its own, also when the same text is sent again after a refusal.
    func testEachCallHasAnIdOfItsOwn() async throws {
        let (model, room) = try await open()
        let gate = hold(room, .MessageTooLong(max: 3))
        let composer = model.writing.composer
        tap("Walnuts", composer)
        gate.open()
        try await waitUntil("back") { composer.text == "Walnuts" }
        room.onSend { _ in }
        composer.send("Walnuts", base: composer.version)
        try await waitUntil("a row") { room.snapshot().onItsWay == ["own-2"] }
        _ = log.taken()
    }

    /// The core does not take the id, as it does with one that is somebody else's: the text is in the field again, and the
    /// next "Send" has another id.
    func testAnIdThatTheCoreRefuses() async throws {
        let (model, room) = try await open()
        room.onSend { _ in throw FfiError.Refused(refusal: .messageIdRefused) }
        let composer = model.writing.composer
        tap("Walnuts", composer)
        try await waitUntil("back") { composer.text == "Walnuts" }
        XCTAssertEqual(composer.error, L10n.mobile_refusal_message_id_refused)
        XCTAssertEqual(room.snapshot().rows.count, 0)
        room.onSend { _ in }
        composer.send("Walnuts", base: composer.version)
        try await waitUntil("a row") { room.snapshot().onItsWay == ["own-2"] }
        XCTAssertEqual(room.ids, ["own-1", "own-2"])
        XCTAssertEqual(log.taken(), ["message not taken: refused"])
    }

    /// The person may change it in the field: under the old id the core would take it for the message from before.
    func testWhatComesBackGoesOutWithANewId() async throws {
        try await start(Core([]))
        let (composer, room) = try await enter(gone)
        try await waitUntil("back") { composer.text == "Walnuts" }
        composer.send("Walnuts", base: composer.version)
        try await waitUntil("a row") { room.snapshot().onItsWay.count == 1 }
        XCTAssertEqual(room.ids, ["own-1"], "not m1")
        try await waitUntil("noted") { composer.state != .taking }
        try await written()
        has("m1", false)
    }

    // The store alone

    /// A question that began before the message had its id says nothing of it.
    func testAMessageThatIsNewerThanTheQuestion() async throws {
        let (store, number) = try await store()
        store.coreHas([], of: [])
        XCTAssertFalse(store.numbered.isEmpty)
        store.coreHas([message("m1")], of: [number])
        XCTAssertFalse(store.numbered.isEmpty)
        store.coreHas([], of: [number])
        XCTAssertTrue(store.numbered.isEmpty)
    }

    /// The core empties itself before the removal of the workspace fails.
    func testWhileAWorkspaceIsBeingRemoved() async throws {
        let (store, number) = try await store()
        store.coreHas([message("m1")], of: [number])
        await store.hold()
        store.coreHas([], of: [number])
        XCTAssertFalse(store.numbered.isEmpty)
    }

    /// Of a message that the core has on the disk nobody has to be told that ours is full.
    func testAFullDisk() async throws {
        let (store, number) = try await store(isFull: true)
        XCTAssertEqual(store.unsaved([:]).messages, [], "the core may have it")
        XCTAssertEqual(store.unsaved([:], goingToo: true).messages, [Chat(rid: "general")])
        store.coreHas([message("m1", isOnDisk: false)], of: [number])
        XCTAssertEqual(store.unsaved([:]).messages, [Chat(rid: "general")], "neither has it")
        store.coreHas([message("m1")], of: [number])
        XCTAssertEqual(store.unsaved([:]).messages, [])
    }
}
