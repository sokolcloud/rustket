import RustketCore
import XCTest

@testable import RustketKit

/// A question to the core belongs to its session, and an answer to what was there when it was asked.
@MainActor
final class CoreOutboxSessionsTests: CoreOutboxTestCase {
    /// The same person is back. The question of before neither holds up the new one nor counts when it returns.
    func testAQuestionOfTheSessionBefore() async throws {
        let gate = Gate()
        try await start(Core([message("m1")]), gate: gate)
        try await endSession()
        let core = Core([])
        a.answerKept { try core.answer() }
        try beginSession()
        try await waitUntil("marked") { isMarked() }
        XCTAssertEqual(a.askedForKept, 2)
        gate.open()
        try await quietWindow(0.05)
        XCTAssertTrue(isMarked())
        XCTAssertEqual(a.askedForKept, 2)
    }

    /// The core's list went with the session, and its number is higher from then on. The state that ends the session asks
    /// nothing, and the one that begins the next asks once.
    func testANumberThatComesWithTheEndAndTheBeginning() async throws {
        let core = Core([message("m1")])
        try await start(core)
        try await isTaken()
        core.messages = []
        a.set(Records.state(Records.state(5, phase: .signedOut(reason: .forceLogout)), kept: 1))
        try a.publish()
        try await waitUntil("ended") { account.state.me == nil }
        try await quietWindow(0.05)
        XCTAssertEqual(a.askedForKept, 1)
        a.set(Records.state(Records.state(7, phase: .signedIn, connection: .online, user: "alice"), kept: 2))
        a.set(list(8, "general", "random"))
        try await isTaken { try a.publish() }
        try number(2)
        try await quietWindow(0.05)
        XCTAssertEqual(a.askedForKept, 2)
        try await waitUntil("marked") { isMarked() }
        has("Walnuts")
    }

    /// The same person is back when the empty answer of before the end returns: neither the user nor the phase tells it.
    /// Whoever signs in here was shown the end of the session.
    func testAnEmptyAnswerWhenTheSamePersonIsBack() async throws {
        try await start(Core([message("m1")]))
        try await isTaken()
        let gate = holdAnswers(Core([]))
        try number(1)
        try await waitUntil("asked") { a.askedForKept == 2 }
        try await endSession()
        a.answerKept { [] }
        try beginSession()
        try await waitUntil("asked anew") { a.takenKept == 2 }
        gate.open()
        try await waitUntil("answered") { a.takenKept == 3 }
        try await waitUntil("marked") { isMarked() }
        has("Walnuts")
        let composer = try await enter(gone).composer
        try await waitUntil("back") { composer.text == "Walnuts" }
    }

    /// An answer that came while the workspace was being removed has ended the first five seconds.
    func testASilenceAfterAnAnswer() async throws {
        let gate = Gate()
        try await start(Core([]), gate: gate)
        try await waitUntil("waits") { clock.waits.contains(CoreOutbox.patience) }
        await account.removalBegins()
        gate.open()
        try await waitUntil("answered") { !clock.waits.contains(CoreOutbox.patience) }
        let never = holdAnswers(Core([]))
        account.removalFailed()
        try await waitUntil("waits again") { clock.waits.contains(CoreOutbox.patience) }
        XCTAssertFalse(isMarked())
        clock.advance(by: CoreOutbox.patience)
        try await waitUntil("marked") { isMarked() }
        never.open()
    }

    func testTheEndOfTheApp() async throws {
        let core = Core([message("m1")])
        try await start(core)
        try await isTaken()
        let gate = holdAnswers(core)
        try number(1)
        try await waitUntil("asked") { a.askedForKept == 2 }
        // Another one is due.
        try number(2)
        let old = app!
        let end = FakeLife.Outcome { await old.close() }
        try await waitUntil("no wait") { clock.waits.isEmpty }
        gate.open()
        try await waitUntil("closed") { end.value != nil }
        try await quietWindow(0.05)
        XCTAssertEqual(a.askedForKept, 2)
        XCTAssertEqual(clock.waits, [])
    }

    func testNoWaitOutlivesItsSession() async throws {
        let waits = [CoreOutbox.pause, CoreOutbox.patience]
        for wait in waits {
            let gate = wait == CoreOutbox.patience ? Gate() : nil
            try await start(Core(wait == CoreOutbox.pause ? nil : [message("m1")]), gate: gate)
            try await waitUntil("waits") { clock.waits.contains(wait) }
            try await endSession()
            try await waitUntil("no wait") { Set(clock.waits).isDisjoint(with: waits) }
            gate?.open()
        }
        _ = log.taken()
    }

    // Without an app

    func testAnAnswerFromBeforeASignOut() async throws {
        let (store, _) = try await store()
        let gate = Gate()
        var returned = 0
        let ask: CoreOutbox.Ask = {
            await gate.pass()
            returned += 1
            return []
        }
        let outbox = CoreOutbox(ask, store: store, clock: clock.model, log: { _ in })
        outbox.look()
        outbox.ended()
        store.signedOut()
        store.entered()
        store.signedIn("alice")
        await store.idle()
        gate.open()
        try await waitUntil("returned") { returned == 1 }
        try await quietWindow(0.05)
        XCTAssertEqual(store.coreWord, .waits)
    }

    /// Its call returns when the app has closed, and an earlier question is under way still.
    func testAMessageThatIsNotedAfterTheEnd() async throws {
        let (store, _) = try await store()
        let composers = Composers(clock: clock.model, store: store, log: { _ in })
        let gate = Gate()
        var asked = 0
        composers.ask {
            asked += 1
            await gate.pass()
            return []
        }
        let second = try XCTUnwrap(store.took(Chat(rid: "general"), Written(text: "Pecans", quotes: []), rest: .none))
        store.unwatched()
        try await waitUntil("asked") { asked == 1 }
        composers.close()
        store.noted(second, "m2", isWatched: false)
        try await quietWindow(0.05)
        XCTAssertEqual(asked, 1)
        gate.open()
        await store.idle()
    }

    /// The core may have been asked before it had the second one.
    func testAMessageThatIsNotedWithinAQuestion() async throws {
        let (store, _) = try await store()
        let gate = Gate()
        let kept = [message("m1")]
        let ask: CoreOutbox.Ask = {
            await gate.pass()
            return kept
        }
        let outbox = CoreOutbox(ask, store: store, clock: clock.model, log: { _ in })
        outbox.look()
        let second = try XCTUnwrap(store.took(Chat(rid: "general"), Written(text: "Pecans", quotes: []), rest: .none))
        store.noted(second, "m2", isWatched: false)
        gate.open()
        try await waitUntil("taken in") { store.left(Chat(rid: "general")).count == 1 }
        XCTAssertEqual(store.left(Chat(rid: "general")).map(\.number), [second])
        outbox.ended()
    }

    /// Nothing new is written of a room whose encryption is not known. The draft that the file has becomes the message, and
    /// it needs the message's id.
    func testTheIdOfAMessageInARoomOfUnsureEncryption() async throws {
        let (store, _) = try await store()
        store.newId = { "own-1" }
        let pecans = Written(text: "Pecans", quotes: [])
        store.typed(Chat(rid: "random"), pecans)
        await store.save().value
        let asks = Records.header(send: .askUnencrypted(why: .roomOff, keyLocked: false))
        _ = store.saw("random", asks, isFresh: true)
        XCTAssertEqual(store.secrecy("random"), .unsure)
        _ = store.took(Chat(rid: "random"), pecans, rest: .none)
        await store.save().value
        let read = try await disk.read("s")
        let texts = try XCTUnwrap(read)
        XCTAssertEqual(texts.messages.last?.id, "own-1")
        XCTAssertTrue(texts.messages.last?.text == "Pecans")
    }
}
