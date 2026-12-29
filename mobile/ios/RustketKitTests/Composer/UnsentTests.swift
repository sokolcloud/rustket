import RustketCore
import XCTest

@testable import RustketKit

/// Messages between the tap on "Send" and the server's word, across the end of a process.
@MainActor
final class UnsentTests: KeptTextsTestCase {
    private let gone = FfiError.Refused(refusal: .messageGone)
    private let asks = Records.header(send: .askUnencrypted(why: .roomOff, keyLocked: false))
    private let unknown = Records.timeline(
        typing: L10n.mobile_text(text: "x"), version: 50, send: .encryptionRequired(block: .roomUnknown))

    /// A start over a file with these; an id of nil is a call that the end of the process has cut.
    private func start(with messages: [(id: String?, text: String)], draft: String? = nil) async throws {
        let texts = KeptTexts(
            user: "alice", drafts: draft.map { [Chat(rid: "general"): .init(text: $0, at: 1)] } ?? [:],
            messages: messages.map { .init(chat: Chat(rid: "general"), id: $0.id, text: $0.text, at: 1) })
        try await restart { try texts.encoded()!.write(to: files!.file("a.json")) }
        try await waitUntil("read") { isMarked() }
    }

    /// The room with an answer for each question. Its page comes only then.
    private func enter(
        _ rows: MessageRow..., answer: @escaping @Sendable (String) async throws -> Void
    ) async throws -> (composer: ComposerModel, room: FakeRoom) {
        let before = a.opened.count
        app.open(.room(rid: "general"))
        let model = try XCTUnwrap(app.room("general"))
        try await waitUntil("open") { model.phase == .open && a.opened.count == before + 1 }
        let room = try XCTUnwrap(a.opened.last)
        room.onLocate {
            try await answer($0)
            return MessagePlace(threadId: nil, tsMs: 0)
        }
        try room.publish(Records.timeline(rows, version: UInt64(before + 1) * 100))
        return (model.writing.composer, room)
    }

    private func located(_ room: FakeRoom) -> [String] {
        room.calls.filter { $0.hasPrefix("locate ") }.map { String($0.dropFirst(7)) }
    }

    private func online(_ on: Bool, _ revision: UInt64) throws {
        a.set(Records.state(revision, phase: .signedIn, connection: on ? .online : .offline, user: "alice"))
        try a.publish()
    }

    // Around the call

    /// No field tells of it: a short message does, over any page.
    func testAMessageThatWaitsOnAFullDiskIsTold() async throws {
        let (model, room) = try await open()
        disk.refuseWrites(CocoaError(.fileWriteOutOfSpace))
        tap("Walnuts", model.writing.composer)
        try await waitUntil("called") { room.count("send") == 1 }
        try await written()
        XCTAssertNil(app.messages.current, "it is on its way")
        try room.settle("own-1", .failed(error: ErrorInfo(kind: .network, reason: nil)))
        try await waitUntil("told") { app.messages.current?.text == L10n.mobile_composer_unsaved }
    }

    /// With its id: whoever starts after the end of this process knows it by that.
    func testTheMessageIsOnTheDiskBeforeItsCall() async throws {
        let (model, room) = try await open()
        let write = disk.hold(.write)
        let send = hold(room)
        tap("Walnuts", model.writing.composer)
        try await quietWindow(0.05)
        XCTAssertEqual(room.count("send"), 0)
        write.open()
        try await waitUntil("called") { room.count("send") == 1 }
        has("Walnuts")
        has("own-1")
        send.open()
        try await waitUntil("noted") { model.writing.composer.state != .taking }
        XCTAssertFalse(isMarked() || account.hasTexts(), "it is on its way")
        try room.settle("own-1")
        try await waitUntil("settled") { disk.names.isEmpty }
        XCTAssertTrue(room.texts == ["Walnuts"])
    }

    func testADiskThatDoesNotAnswerOrIsFullStopsNoMessage() async throws {
        let (model, room) = try await open()
        let write = disk.hold(.write)
        tap("Walnuts", model.writing.composer)
        try await waitUntil("waits") { clock.waits.contains(TextStore.patience) }
        XCTAssertEqual(room.count("send"), 0)
        clock.advance(by: TextStore.patience)
        try await waitUntil("called") { room.count("send") == 1 }
        write.open()
        try await waitUntil("noted") { model.writing.composer.state != .taking }
        try room.settle("own-1")
        try await waitUntil("settled") { disk.names.isEmpty && model.writing.composer.state == .ready }
        disk.refuseWrites(CocoaError(.fileWriteOutOfSpace))
        tap("Pecans", model.writing.composer)
        try await waitUntil("called") { room.count("send") == 2 }
        try await written()
        XCTAssertEqual(log.taken().count, 1, "once, not with each try")
        disk.refuseWrites(nil)
        try room.settle("own-2")
        try await waitUntil("settled") { disk.names.isEmpty }
    }

    /// "Send", Back, and only then the disk: one message, and nobody is asked anything.
    func testARoomThatIsLeftWhileTheDiskWaits() async throws {
        let (model, room) = try await open()
        let write = disk.hold(.write)
        tap("Walnuts", model.writing.composer)
        leave()
        try await quietWindow(0.05)
        XCTAssertFalse(isMarked() || account.hasTexts())
        write.open()
        try await waitUntil("a row") { room.snapshot().onItsWay.count == 1 }
        XCTAssertFalse(isMarked() || account.hasTexts())
        try room.settle("own-1")
        try await waitUntil("let go of") { room.count("detach") == 1 }
        try await written()
        XCTAssertEqual(disk.names, [])
        XCTAssertTrue(room.texts == ["Walnuts"])
    }

    func testARefusalPutsTheTextBackIntoTheDraft() async throws {
        let (model, room) = try await open()
        let send = hold(room, .Internal(reason: "x"))
        tap("Walnuts", model.writing.composer)
        type("Pecans", model.writing.composer)
        send.open()
        try await waitUntil("back") { model.writing.composer.text == "Walnuts\nPecans" }
        try await written()
        has("Walnuts\\nPecans")
        XCTAssertEqual(log.taken(), ["message not taken: internal"])
        try await restart()
        try await waitUntil("marked") { isMarked() }
        let after = try await open()
        XCTAssertTrue(after.model.writing.composer.text == "Walnuts\nPecans")
        XCTAssertNil(after.model.writing.composer.error, "a draft, not a message")
    }

    /// Encrypted while the message waits for the disk: no request, and no copy.
    func testARoomThatIsEncryptedWhileTheDiskWaits() async throws {
        let (model, room) = try await open()
        let write = disk.hold(.write)
        tap("Walnuts", model.writing.composer)
        let secret = Records.header(send: .encryptionRequired(block: .locked), encrypted: true)
        try room.publish(Records.changed(room.snapshot(), header: secret))
        try await quietWindow(0.05)
        write.open()
        try await waitUntil("back") { model.writing.composer.text == "Walnuts" }
        XCTAssertEqual(room.count("send"), 0)
        XCTAssertEqual(model.writing.composer.keptNote, L10n.mobile_composer_kept_memory)
        try await written()
        XCTAssertEqual(disk.names, [])
    }

    /// Encrypted while the message waits for the disk, and no timeline has said so yet: the snapshot does.
    func testARoomThatOnlyTheSnapshotKnowsToBeEncrypted() async throws {
        let (model, room) = try await open()
        let write = disk.hold(.write)
        tap("Walnuts", model.writing.composer)
        try await waitUntil("at the gate") { disk.calls.last == .write }
        let secret = Records.header(send: .encryptionRequired(block: .locked), encrypted: true)
        room.set(Records.changed(room.snapshot(), header: secret))
        write.open()
        try await waitUntil("back") { model.writing.composer.text == "Walnuts" }
        try await written()
        XCTAssertEqual(room.count("send"), 0)
        has("Walnuts", false)
    }

    /// The draft was on the disk, and nothing of it goes out: it is there still.
    func testARefusedSendInARoomThatIsNotKnownStaysOnTheDisk() async throws {
        let (model, room) = try await open()
        let composer = model.writing.composer
        type("Walnuts", composer)
        try await pause()
        has("Walnuts")
        let write = disk.hold(.write)
        composer.send("Walnuts", base: composer.version)
        try await waitUntil("at the gate") { disk.calls.last == .write }
        model.draw(in: Records.setting())
        try room.publish(unknown)
        try await waitUntil("told") { model.typing != nil }
        write.open()
        try await waitUntil("back") { composer.text == "Walnuts" }
        try await written()
        XCTAssertEqual(room.count("send"), 0)
        has("Walnuts")
        has("\"unsent\":[]")
        try await restart()
        let after = try await open().model.writing.composer
        XCTAssertTrue(after.text == "Walnuts", "after a new start")
    }

    /// It was on the disk as a message and is there as a draft, with the one that was there; not with what was typed.
    func testAMessageThatComesBackInARoomThatAsksStaysOnTheDisk() async throws {
        for draft in ["Pecans", nil] {
            try await start(with: [("m1", "Walnuts")], draft: draft)
            a.opens(with: Records.timeline(loaded: false))
            let gone = gone
            app.open(.room(rid: "general"))
            let model = try XCTUnwrap(app.room("general"))
            try await waitUntil("open") { model.phase == .open && !a.opened.isEmpty }
            let (composer, room) = (model.writing.composer, try XCTUnwrap(a.opened.last))
            room.onLocate { _ in throw gone }
            if draft == nil { type("Pecans", composer) }
            try room.publish(Records.changed(Records.timeline(version: 100), header: asks))
            try await waitUntil("back") { composer.text == "Walnuts\nPecans" }
            try await written()
            has(draft == nil ? "\"Walnuts\"" : "\"Walnuts\\nPecans\"")
            has("\"unsent\":[]")
            try await restart()
            let after = try await open().model.writing.composer
            try await waitUntil("there") { !after.text.isEmpty }
            XCTAssertTrue(after.text == (draft == nil ? "Walnuts" : "Walnuts\nPecans"), "after a new start")
        }
    }

    func testAMessageThatFailedStaysUntilItIsSentOrDiscarded() async throws {
        for isDiscarded in [true, false] {
            let (model, room) = try await open()
            let number = room.texts.count + 1
            tap("Walnuts", model.writing.composer)
            try await waitUntil("a row") { room.snapshot().onItsWay.count == 1 }
            try room.settle("own-\(number)", Self.failure)
            try await waitUntil("marked") { isMarked() }
            XCTAssertTrue(account.hasTexts())
            try await written()
            has("Walnuts")
            if isDiscarded {
                model.writing.discard("own-1")
            } else {
                model.writing.retry("own-1")
                try await waitUntil("on its way") { !isMarked() }
                try room.settle("own-1")
            }
            try await waitUntil("gone") { disk.names.isEmpty }
            XCTAssertFalse(isMarked())
            try await restart()
        }
        _ = log.taken()
    }

    /// The room was left, and the call takes too long: the message counts as one from before.
    func testAMessageThatIsNotWaitedForAnyLongerHasItsMark() async throws {
        let (model, room) = try await open()
        tap("Walnuts", model.writing.composer)
        try await waitUntil("noted") { model.writing.composer.state != .taking }
        XCTAssertFalse(isMarked())
        leave()
        clock.advance(by: OutLine.longest)
        try await waitUntil("let go of") { room.count("detach") == 1 }
        _ = try said()
        try await waitUntil("marked") { isMarked() }
        XCTAssertTrue(account.hasTexts())
        // The server has it by now.
        let next = try await open().model.writing.composer
        try await waitUntil("settled") { disk.names.isEmpty }
        XCTAssertTrue(next.text == "")
    }

    /// The last rows of the closed handle still have it on its way.
    func testAnIdThatComesWhenNobodyWaitsAnyLonger() async throws {
        let (model, room) = try await open()
        let gate = Gate()
        room.onSent { await gate.pass() }
        tap("Walnuts", model.writing.composer)
        try await waitUntil("a row") { room.snapshot().onItsWay.count == 1 }
        leave()
        clock.advance(by: OutLine.longest)
        try await waitUntil("let go of") { room.count("detach") == 1 }
        _ = try said()
        gate.open()
        try await waitUntil("noted") { model.writing.composer.state != .taking }
        try await waitUntil("marked") { isMarked() }
        XCTAssertTrue(account.hasTexts())
    }

    /// The room is open again by then, and that handle knows more than the closed one.
    func testAnIdThatComesWhenTheRoomIsOpenAgain() async throws {
        for delivery in [Delivery.sent, Self.failure] {
            let (model, room) = try await open()
            let gate = Gate()
            room.onSent { await gate.pass() }
            tap("Walnuts", model.writing.composer)
            try await waitUntil("a row") { room.snapshot().onItsWay.count == 1 }
            leave()
            clock.advance(by: OutLine.longest)
            try await waitUntil("let go of") { room.count("detach") == 1 }
            _ = try said()
            let row = Records.message("own-1", body: RowRecords.plain("Walnuts"), mine: true, delivery: delivery)
            app.open(.room(rid: "general"))
            let next = try XCTUnwrap(app.room("general"))
            try await waitUntil("open") { next.phase == .open && a.opened.count == 2 }
            try a.opened[1].publish(Records.timeline([row], version: 200))
            // The rows are seen before the id is known.
            try await quietWindow(0.05)
            gate.open()
            try await waitUntil("noted") { model.writing.composer.state != .taking }
            try await written()
            if delivery == .sent {
                XCTAssertEqual(disk.names, [], "the server has it")
                leave()
                try await quietWindow(0.05)
                XCTAssertFalse(isMarked(), "the mark of a message that is sent")
            } else {
                XCTAssertTrue(account.hasTexts(), "it has failed")
            }
            try await restart { try? FileManager.default.removeItem(at: disk.file("a.json")) }
        }
    }

    // After a new start

    func testWhatTheServerHasGoesAndWhatItDoesNotComesBack() async throws {
        try await start(
            with: [("m1", "Walnuts"), ("m2", "Pecans"), (nil, "Almonds"), ("m4", "Hazelnuts")], draft: "Now")
        let gone = gone
        let (composer, room) = try await enter { if $0 != "m2" { throw gone } }
        try await waitUntil("settled") { composer.text == "Walnuts\nAlmonds\nHazelnuts\nNow" }
        XCTAssertEqual(located(room).sorted(), ["m1", "m2", "m4"])
        XCTAssertEqual(composer.error, L10n.mobile_composer_came_back_unsure, "the one that may have gone out")
        try await written()
        has("Walnuts\\nAlmonds\\nHazelnuts\\nNow")
        has("Pecans", false)
        has("\"unsent\":[]")
        try await quietWindow(0.1)
        XCTAssertEqual(room.count("send"), 0, "nothing goes out by itself")
        XCTAssertEqual(located(room).count, 3)
        // It is a draft now.
        try await restart()
        try await waitUntil("marked") { isMarked() }
        let after = try await enter { _ in throw gone }
        XCTAssertTrue(after.composer.text == "Walnuts\nAlmonds\nHazelnuts\nNow")
        XCTAssertNil(after.composer.error)
    }

    func testOneThatTheServerDoesNotHaveIsSaidWithCertainty() async throws {
        try await start(with: [("m1", "Walnuts")])
        let gone = gone
        let composer = try await enter { _ in throw gone }.composer
        try await waitUntil("back") { composer.text == "Walnuts" }
        XCTAssertEqual(composer.error, L10n.mobile_composer_came_back)
    }

    /// A row knows better than the server.
    func testARowOfTheMessageIsItsState() async throws {
        try await start(with: [("m1", "Walnuts"), ("m2", "Pecans")])
        let sent = Records.message("m1", body: RowRecords.plain("Walnuts"), mine: true)
        let (composer, room) = try await enter(sent, failed("m2")) { _ in }
        try await written()
        try await waitUntil("known") { !disk.holds("Walnuts") }
        has("Pecans")
        XCTAssertTrue(composer.text == "")
        XCTAssertNil(composer.note)
        XCTAssertEqual(located(room), [])
        XCTAssertTrue(isMarked(), "one has failed")
    }

    func testNothingIsAskedBeforeThePageIsThereAndTheAccountOnline() async throws {
        try await start(with: [("m1", "Walnuts")])
        try online(false, 10)
        a.opens(with: Records.timeline([failed("old")], loaded: false, saved: true))
        let gone = gone
        app.open(.room(rid: "general"))
        let model = try XCTUnwrap(app.room("general"))
        try await waitUntil("open") { model.phase == .open }
        let (composer, room) = (model.writing.composer, try XCTUnwrap(a.opened.last))
        room.onLocate { _ in throw gone }
        try await waitUntil("said") { composer.note == L10n.mobile_composer_unsent_waiting }
        try room.publish(Records.timeline(version: 100))
        try await quietWindow(0.05)
        XCTAssertEqual(located(room), [])
        XCTAssertTrue(composer.text == "")
        XCTAssertTrue(isMarked())
        try online(true, 11)
        try await waitUntil("back") { composer.text == "Walnuts" }
        XCTAssertEqual(composer.note, L10n.mobile_composer_came_back)
    }

    func testAnErrorOfTheServerIsAskedAgainOnlyAfterHalfAMinute() async throws {
        try await start(with: [("m1", "Walnuts")])
        let count = Count()
        let (composer, room) = try await enter { _ in
            if count.next() == 1 { throw FfiError.Server(reason: "x") }
        }
        try await waitUntil("said") { composer.note == L10n.mobile_composer_unsent_waiting }
        clock.advance(by: .seconds(29))
        try room.publish(Records.timeline(version: 900))
        try await quietWindow(0.05)
        XCTAssertEqual(located(room), ["m1"])
        XCTAssertTrue(composer.text == "")
        clock.advance(by: .seconds(1))
        try await waitUntil("found") { disk.names.isEmpty }
        XCTAssertEqual(located(room), ["m1", "m1"])
        XCTAssertNil(composer.note)
        XCTAssertFalse(isMarked())
        XCTAssertEqual(log.taken(), ["message from before not looked up: server"])
    }

    /// Asked again and again, it is unconfirmed all the while.
    func testAMessageWithoutAnAnswerIsUnconfirmedUntilItHasOne() async throws {
        try await start(with: [("m1", "Walnuts")])
        let (count, gates) = (Count(), (0..<4).map { _ in Gate() })
        let (composer, room) = try await enter { _ in
            let number = count.next()
            await gates[number - 1].pass()
            if number < 4 { throw FfiError.Server(reason: "x") }
        }
        for (number, gate) in gates.enumerated() {
            try await waitUntil("asked \(number)") { located(room).count == number + 1 }
            XCTAssertEqual(composer.note, number == 0 ? nil : L10n.mobile_composer_unsent_waiting, "asked \(number)")
            gate.open()
            guard number < 3 else { break }
            try await waitUntil("no answer \(number)") { clock.waits.contains(Unsent.pause) }
            XCTAssertEqual(composer.note, L10n.mobile_composer_unsent_waiting, "no answer \(number)")
            clock.advance(by: Unsent.pause)
        }
        try await waitUntil("found") { disk.names.isEmpty && composer.note == nil }
        XCTAssertEqual(log.taken().count, 3)
    }

    func testAnotherErrorWaitsForTheNextConnection() async throws {
        try await start(with: [("m1", "Walnuts")])
        let count = Count()
        let (composer, room) = try await enter { _ in if count.next() == 1 { throw FfiError.NotConnected } }
        try await waitUntil("said") { composer.note == L10n.mobile_composer_unsent_waiting }
        clock.advance(by: .seconds(120))
        try await quietWindow(0.05)
        XCTAssertEqual(located(room), ["m1"])
        try online(false, 10)
        try online(true, 11)
        try await waitUntil("found") { disk.names.isEmpty }
        XCTAssertNil(composer.note)
        XCTAssertEqual(log.taken().count, 1)
    }

    /// As long as the server says, and then the same one.
    func testManyWithALimitAreAllSettled() async throws {
        try await start(with: (1...12).map { ("m\($0)", "Walnuts \($0)") })
        let count = Count()
        let (composer, room) = try await enter { _ in
            if count.next() == 6 { throw FfiError.RateLimited(retryAfterMs: 47_000) }
        }
        try await waitUntil("limited") { clock.waits.contains(.seconds(47)) }
        XCTAssertEqual(located(room).count, 6)
        XCTAssertEqual(composer.note, L10n.mobile_composer_unsent_waiting)
        clock.advance(by: .seconds(47))
        try await waitUntil("settled") { disk.names.isEmpty }
        XCTAssertEqual(located(room).count, 13)
        XCTAssertEqual(located(room)[5], located(room)[6])
        XCTAssertNil(composer.note)
        XCTAssertTrue(composer.text == "")
    }

    func testARoomThatIsLeftEndsTheQuestions() async throws {
        try await start(with: [("m1", "Walnuts"), ("m2", "Pecans")])
        let (gate, gone) = (Gate(), gone)
        let (composer, room) = try await enter { _ in
            await gate.pass()
            throw gone
        }
        try await waitUntil("asked") { located(room) == ["m2"] }
        leave()
        gate.open()
        try await quietWindow(0.1)
        XCTAssertEqual(located(room), ["m2"])
        XCTAssertTrue(composer.text == "", "not behind somebody's back")
        XCTAssertTrue(isMarked())
        try await written()
        has("Pecans")
        // The next visit asks again.
        let after = try await enter { _ in throw gone }
        try await waitUntil("back") { after.composer.text == "Walnuts\nPecans" }
    }

    /// The server says that it has no such message, and the row is there by then.
    func testARowThatComesWhileItIsAskedFor() async throws {
        let row = Records.message("m1", body: RowRecords.plain("Walnuts"), mine: true)
        for isDrawn in [true, false] {
            try await start(with: [("m1", "Walnuts")])
            let (gate, gone) = (Gate(), gone)
            let (composer, room) = try await enter { _ in
                await gate.pass()
                throw gone
            }
            try await waitUntil("asked") { located(room) == ["m1"] }
            let next = Records.timeline([row], version: 1000)
            // Else only the snapshot has it.
            if isDrawn { try room.publish(next) } else { room.set(next) }
            gate.open()
            try await waitUntil("settled") { disk.names.isEmpty }
            try await quietWindow(0.05)
            XCTAssertTrue(composer.text == "", "the text came back beside its row")
            XCTAssertEqual(disk.names, [])
        }
    }

    /// Of this process, and on its way: the server does not know it yet.
    func testAMessageOfThisProcessIsNotAskedFor() async throws {
        let (model, room) = try await open()
        let gone = gone
        room.onLocate { _ in throw gone }
        tap("Walnuts", model.writing.composer)
        try await waitUntil("a row") { room.snapshot().onItsWay.count == 1 }
        try online(false, 10)
        try online(true, 11)
        // As after a reload that has not brought it.
        try room.publish(Records.timeline(epoch: 2, version: 300))
        try await quietWindow(0.1)
        XCTAssertEqual(located(room), [])
        XCTAssertTrue(model.writing.composer.text == "")
        XCTAssertFalse(isMarked())
        try room.publish(
            Records.timeline(
                [Records.message("own-1", body: RowRecords.plain("Walnuts"), mine: true)], epoch: 2, version: 301))
        try await waitUntil("settled") { disk.names.isEmpty }
    }
}

/// Counts from any thread.
private final class Count: @unchecked Sendable {
    private let lock = NSLock()
    private var number = 0

    func next() -> Int {
        lock.withLock {
            number += 1
            return number
        }
    }
}
