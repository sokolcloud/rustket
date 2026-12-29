import RustketCore
import XCTest

@testable import RustketKit

/// When the core is asked which messages it has, and what its answers and its silence do.
@MainActor
final class CoreOutboxQuestionsTests: CoreOutboxTestCase {
    private func isTold() -> Bool { app.messages.current?.text == L10n.mobile_composer_unsaved }

    // Asked again

    func testOnlyAHigherNumberAsks() async throws {
        let core = Core([message("m1")])
        try await start(core)
        try await isTaken()
        try await isTaken { try number(5) }
        XCTAssertEqual(a.askedForKept, 2)
        for same in [UInt64(5), 4, 0, 5] { try number(same) }
        try mark(.waiting, 3)
        clock.advance(by: CoreOutbox.pause)
        try await quietWindow(0.05)
        XCTAssertEqual(a.askedForKept, 2)
        core.messages = []
        try number(6)
        try await waitUntil("sent") { !account.hasTexts() && disk.names.isEmpty }
        XCTAssertEqual(a.askedForKept, 3)
    }

    /// Also when nothing is here, for the core may have what is not. The core counts a new message.
    func testANumberFromBeforeTheMessage() async throws {
        try await isTaken { try number(1) }
        XCTAssertEqual(a.askedForKept, 2)
        let (model, room) = try await open()
        tap("Walnuts", model.writing.composer)
        try await waitUntil("a row") { room.snapshot().onItsWay.count == 1 }
        try number(1)
        try await quietWindow(0.05)
        XCTAssertEqual(a.askedForKept, 2)
        try await isTaken { try number(2) }
        XCTAssertEqual(a.askedForKept, 3)
        try room.settle("own-1")
    }

    /// It could not read what it keeps, and says by the number that it can now: nobody waits for the 30 seconds.
    func testAnErrorAndThenAHigherNumber() async throws {
        let core = Core(nil)
        try await start(core)
        try await waitUntil("rests") { clock.waits.contains(CoreOutbox.pause) }
        try number(0)
        try await quietWindow(0.05)
        XCTAssertEqual(a.askedForKept, 1)
        core.messages = [message("m1")]
        try await isTaken { try number(1) }
        XCTAssertEqual(a.askedForKept, 2)
        XCTAssertFalse(isMarked())
        XCTAssertFalse(clock.waits.contains(CoreOutbox.pause))
        _ = log.taken()
    }

    /// The room keeps its mark, by the other message, which has failed.
    func testOneOfTwoIsSent() async throws {
        let core = Core([message("m1"), message("m2")])
        try await start(core, other: "Pecans")
        try await isTaken()
        core.messages = [message("m1")]
        try number(1)
        try await waitUntil("sent") { !disk.holds("Pecans") }
        has("Walnuts")
    }

    func testNobodyIsAskedForNothing() async throws {
        try await start(Core([]))
        try await waitUntil("marked") { isMarked() }
        clock.advance(by: CoreOutbox.pause)
        try await quietWindow(0.05)
        XCTAssertEqual(a.askedForKept, 1)
    }

    /// The answer under way may be older than the number.
    func testAHigherNumberWithinAQuestion() async throws {
        let core = Core([message("m1")])
        try await start(core)
        try await isTaken()
        let gate = holdAnswers(core)
        try number(1)
        try await waitUntil("asked") { a.askedForKept == 2 }
        try number(2)
        try number(3)
        try await quietWindow(0.05)
        XCTAssertEqual(a.askedForKept, 2, "one at a time")
        gate.open()
        try await waitUntil("asked again") { a.takenKept == 3 }
        try number(3)
        try await quietWindow(0.05)
        XCTAssertEqual(a.askedForKept, 3, "once, for both")
    }

    /// Suspended, the core may not have read what it keeps.
    func testAtTheReturnAfterAnError() async throws {
        let core = Core(nil)
        try await start(core)
        try await waitUntil("rests") { clock.waits.contains(CoreOutbox.pause) }
        _ = app.scene(.background)
        core.messages = [message("m1")]
        XCTAssertEqual(a.askedForKept, 1)
        try await isTaken { _ = app.scene(.active) }
        XCTAssertEqual(a.askedForKept, 2)
        XCTAssertFalse(isMarked())
        _ = log.taken()
    }

    /// The core has emptied itself for the removal: the message was not sent.
    func testAfterARemovalThatFailed() async throws {
        let core = Core([message("m1")])
        try await start(core)
        try await isTaken()
        await account.removalBegins()
        core.messages = []
        account.removalFailed()
        try await waitUntil("asked") { a.askedForKept == 2 }
        try await waitUntil("marked") { isMarked() }
        let composer = try await enter(gone).composer
        try await waitUntil("back") { composer.text == "Walnuts" }
    }

    /// The core marks the room of its message itself.
    func testTheMarkAfterAVisit() async throws {
        let core = Core([message("m1")])
        try await start(core)
        try await isTaken()
        let room = try await enter(gone).room
        try room.publish(Records.timeline([failed("m1")], version: 150))
        try await waitUntil("marked") { isMarked() }
        let gate = holdAnswers(core)
        leave()
        try await waitUntil("not marked") { !isMarked() }
        XCTAssertTrue(account.hasTexts())
        gate.open()
    }

    // A full disk

    /// A message that has failed on a full disk. Nobody is told of it before the core has answered.
    private func failOnAFullDisk() async throws {
        let asked = a.askedForKept
        let (composer, room) = try await enter(gone)
        disk.refuseWrites(CocoaError(.fileWriteOutOfSpace))
        tap("Pecans", composer)
        try await waitUntil("a row") { room.snapshot().onItsWay == ["own-1"] }
        try await waitUntil("noted") { composer.state != .taking }
        try room.settle("own-1", Self.failure)
        try await waitUntil("asked") { a.askedForKept == asked + 1 }
        try await quietWindow(0.05)
        XCTAssertFalse(isTold())
    }

    private func hasRoomAgain() {
        disk.refuseWrites(nil)
        if let message = app.messages.current { app.messages.close(message.id) }
        _ = log.taken()
    }

    func testAFullDiskAndAMessageThatTheCoreHas() async throws {
        for isOnDisk in [true, false] {
            let core = Core([message("own-1", isOnDisk: isOnDisk)])
            let gate = holdAnswers(core)
            try await failOnAFullDisk()
            gate.open()
            if !isOnDisk { try await waitUntil("told") { isTold() } }
            try await quietWindow(0.05)
            XCTAssertEqual(isTold(), !isOnDisk)
            XCTAssertEqual(a.askedForKept, 2, "asked once")
            hasRoomAgain()
            try await restart { try? FileManager.default.removeItem(at: disk.file("a.json")) }
            try await ready()
        }
    }

    /// The core has written it by now, for which there is no number.
    func testAFullDiskAndAMessageThatTheCoreWritesLater() async throws {
        let core = Core([message("own-1", isOnDisk: false)])
        let gate = holdAnswers(core)
        try await failOnAFullDisk()
        gate.open()
        try await waitUntil("told") { isTold() }
        core.messages = [message("own-1")]
        _ = app.scene(.background)
        _ = app.scene(.active)
        try await waitUntil("no more") { !isTold() }
        XCTAssertEqual(a.askedForKept, 3)
        hasRoomAgain()
    }

    /// Also of a question that is not the first one.
    func testAFullDiskAndACoreThatDoesNotAnswer() async throws {
        for isError in [true, false] {
            let core = Core([message("m1")])
            try await start(core)
            try await isTaken()
            let gate = Gate()
            a.answerKept {
                await gate.pass()
                throw FfiError.Storage(failure: .other)
            }
            try await failOnAFullDisk()
            if isError {
                gate.open()
            } else {
                try await waitUntil("waits") { clock.waits.contains(CoreOutbox.patience) }
                clock.advance(by: CoreOutbox.patience)
            }
            try await waitUntil("told") { isTold() }
            XCTAssertEqual(a.askedForKept, 2)
            gate.open()
            hasRoomAgain()
        }
    }

    /// The five seconds of an earlier question are over, which the core has not answered.
    func testAFullDiskAndAMessageThatIsNewerThanTheQuestion() async throws {
        let core = Core([message("m1")])
        try await start(core)
        try await isTaken()
        let (composer, room) = try await enter(gone)
        let gate = holdAnswers(core)
        try number(1)
        try await waitUntil("asked") { a.askedForKept == 2 && clock.waits.contains(CoreOutbox.patience) }
        disk.refuseWrites(CocoaError(.fileWriteOutOfSpace))
        tap("Pecans", composer)
        try await waitUntil("a row") { room.snapshot().onItsWay == ["own-1"] }
        try await waitUntil("noted") { composer.state != .taking }
        try room.settle("own-1", Self.failure)
        try await quietWindow(0.05)
        XCTAssertFalse(isTold())
        clock.advance(by: CoreOutbox.patience)
        try await waitUntil("told") { isTold() }
        XCTAssertEqual(a.askedForKept, 2)
        gate.open()
        hasRoomAgain()
    }

    // Before the id is known

    /// The server knows the message by the id that it went with.
    func testTheSessionEndsWithinTheCall() async throws {
        a.answerKept { [] }
        let (model, room) = try await open()
        let gate = Gate()
        room.onSent { await gate.pass() }
        tap("Walnuts", model.writing.composer)
        try await waitUntil("at its call") { room.snapshot().onItsWay == ["own-1"] }
        try await endSession()
        try beginSession()
        try await waitUntil("marked") { isMarked() }
        let (composer, next) = try await enter()
        try await waitUntil("found") { disk.names.isEmpty }
        XCTAssertEqual(composer.text, "")
        XCTAssertEqual(next.count("locate own-1"), 1)
        gate.open()
    }

    func testAMessageThatIsThrownAwayWithinItsCall() async throws {
        a.answerKept { [] }
        let (model, room) = try await open()
        let gate = Gate()
        room.onSent { await gate.pass() }
        let composer = model.writing.composer
        tap("Walnuts", composer)
        try await waitUntil("a row") { room.snapshot().onItsWay == ["own-1"] }
        try room.settle("own-1", .waiting(reason: .connection))
        model.writing.discard("own-1")
        gate.open()
        try await waitUntil("over") { composer.state != .taking }
        try await written()
        has("Walnuts", false)
        XCTAssertFalse(account.hasTexts())
        XCTAssertEqual(composer.text, "")
    }

    /// The call has failed, and nobody knows whether the core has the message: its id says it, not its words.
    func testTheRowOfACallThatFailed() async throws {
        for isThere in [true, false] {
            a.answerKept { [] }
            let (model, room) = try await open()
            let rows = [sending("other", "Walnuts")] + (isThere ? [sending("own-1", "Walnuts")] : [])
            room.onSend { [weak room] _ in
                if let room { try room.publish(Records.changed(room.snapshot(), rows: rows)) }
                throw FfiError.Timeout
            }
            let composer = model.writing.composer
            tap("Walnuts", composer)
            try await waitUntil("over") { composer.state != .taking }
            XCTAssertEqual(composer.text, isThere ? "" : "Walnuts")
            if isThere {
                try room.settle("other")
                try await written()
                has("Walnuts")
                try room.settle("own-1")
                try await waitUntil("sent") { disk.names.isEmpty }
            }
            _ = log.taken()
            try await restart()
        }
    }
}
