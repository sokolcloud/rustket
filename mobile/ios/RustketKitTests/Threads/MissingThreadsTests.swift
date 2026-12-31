import RustketCore
import XCTest

@testable import RustketKit

/// A thread that is deleted while nobody has a handle of it: its room asks for the first message that it does not show.
/// No failure prints a text.
@MainActor
final class MissingThreadsTests: ThreadTestCase {
    private static let asks = "gone p"

    /// "Walnuts" waits in the thread, whose page was left.
    private func enterWithText() async throws -> Page {
        let room = try await enterRoom()
        let thread = try await enterThread(from: room)
        type("Walnuts", thread.composer)
        back()
        XCTAssertEqual(thread.detached, 1)
        try await written()
        return room
    }

    /// The server has no thread that it is asked for, or answers with this error.
    private func answers(_ room: Page, _ error: FfiError? = nil, at gate: Gate? = nil) {
        room.room.onGone { _ in
            await gate?.pass()
            if let error { throw error }
            return true
        }
    }

    private func moved(to room: Page, line: UInt = #line) async throws {
        try await waitUntil("moved, line \(line)") { room.composer.text == "Walnuts" }
        try await quietWindow(0.05)
        XCTAssertEqual(messages(), [L10n.mobile_thread_closed_gone], line: line)
        XCTAssertEqual(room.room.count(Self.asks), 1, line: line)
        isAt(Self.general, line: line)
        try await written()
        let kept = try KeptTexts(decoding: Data(contentsOf: disk.file("a.json")))
        XCTAssertTrue(Array(kept.drafts.keys) == [Self.general] && kept.messages.isEmpty, line: line)
    }

    private func nothingMoves(in room: Page, asked: Int, line: UInt = #line) async throws {
        try await waitUntil("asked, line \(line)") { room.room.count(Self.asks) >= asked }
        try await quietWindow(0.05)
        XCTAssertEqual(room.room.count(Self.asks), asked, line: line)
        XCTAssertTrue(room.composer.text.isEmpty && isMarked(), line: line)
        XCTAssertEqual(messages(), [], line: line)
    }

    func testAFirstMessageThatIsDeletedWhileTheRoomIsOpen() async throws {
        let room = try await enterWithText()
        answers(room)
        // It is among the rows.
        try await publish([parent, question], in: room)
        try await nothingMoves(in: room, asked: 0)
        try await publish([question], in: room)
        try await moved(to: room)
        try await publish([question, second], in: room)
        try await quietWindow(0.05)
        XCTAssertEqual(room.room.count(Self.asks), 1)
        XCTAssertEqual(messages(), [])
    }

    /// Its reply was refused before the eyes, and the core has its row still.
    func testAFailedReplyMovesToo() async throws {
        let room = try await enterRoom()
        answers(room)
        let thread = try await enterThread(from: room)
        tap("Walnuts", thread.composer)
        try await waitUntil("noted") { thread.composer.state == .waiting }
        let id = try XCTUnwrap(thread.room.snapshot().onItsWay.first)
        a.answerKept { [CoreMessage(chat: Self.thread, id: id, isOnDisk: true, isFailed: true)] }
        try thread.room.settle(id, Self.failure)
        try await waitUntil("failed") { thread.composer.state == .ready }
        back()
        try await waitUntil("the core's") { !isMarked() }
        try await publish([question], in: room)
        try await moved(to: room)
        XCTAssertEqual(a.outbox.recovered, [id])
        _ = log.taken()
    }

    /// Before the room was open, also before the process began.
    func testAFirstMessageThatWasDeletedBefore() async throws {
        for isNewProcess in [false, true] {
            _ = try await enterWithText()
            try await written()
            leave()
            if isNewProcess {
                try await restart()
                try await waitUntil("read") { isMarked() }
            }
            a.onOpened { $0.lacksAll() }
            app.open(.chat(Self.general))
            let model = try XCTUnwrap(app.room(Self.general))
            try await waitUntil("open") { model.phase == .open }
            let room = Page(model: model, room: try XCTUnwrap(a.opened.last), list: ScreenList(model))
            // What the disk has of the rows says nothing, nor do live messages alone.
            for (loaded, saved) in [(false, false), (true, true)] {
                try room.room.publish(
                    Records.timeline([question], loaded: loaded, saved: saved, version: loaded ? 901 : 900))
                try await nothingMoves(in: room, asked: 0)
            }
            try await publish([question], in: room)
            try await moved(to: room)
            a.onOpened(nil)
            type("", room.composer)
            leave()
        }
    }

    /// Once for each opening and each time that it leaves the rows, whatever else comes.
    func testAWindowThatMovedOnIsNoDeletion() async throws {
        let room = try await enterWithText()
        for times in 1...2 {
            try await publish([question], in: room)
            try await nothingMoves(in: room, asked: times)
            try await publish([question, second], in: room)
            type("Zucchini", room.composer)
            type("", room.composer)
            app.scene(.inactive)
            app.scene(.active)
            try await nothingMoves(in: room, asked: times)
            try await publish([parent, question], in: room)
        }
        try await nothingMoves(in: room, asked: 2)
        leave()
        app.open(.chat(Self.general))
        let next = try await page(Self.general, [question])
        try await nothingMoves(in: next, asked: 1)
    }

    /// Its first message was removed and stands in no row, since it is older than the page or the room hides such: the
    /// replies live on, and nothing of the person's is taken from there, at the next opening either.
    func testAThreadWhoseFirstMessageWasRemovedKeepsEverything() async throws {
        a.answerKept { [outbox = a.outbox] in outbox.kept }
        var room = try await enterRoom()
        let thread = try await enterThread(from: room)
        thread.model.edit("r1")
        let edit = thread.model.writing.edit
        try await waitUntil("the edit") { edit.isOpen }
        edit.typed("Hazelnuts", base: edit.version, withWord: nil)
        back()
        try await written()
        let again = try await enterThread(from: room)
        tap("Almonds", again.composer)
        try await waitUntil("noted") { again.composer.state == .waiting }
        let id = try XCTUnwrap(again.room.snapshot().onItsWay.first)
        try again.room.settle(id, Self.failure)
        try await waitUntil("failed") { again.composer.state == .ready }
        type("Walnuts", again.composer)
        back()
        try await written()
        for _ in 0..<2 {
            // `locate` says of such a message that it is gone.
            room.room.onLocate { _ in throw FfiError.Refused(refusal: .messageGone) }
            try await publish([question], in: room)
            try await nothingMoves(in: room, asked: 1)
            XCTAssertEqual(a.outbox.recovered, [])
            XCTAssertFalse(room.room.calls.contains { $0.hasPrefix("recover") })
            try await written()
            let kept = try KeptTexts(decoding: Data(contentsOf: disk.file("a.json")))
            XCTAssertTrue(kept.drafts[Self.thread]?.text == "Walnuts" && kept.drafts.count == 1)
            XCTAssertTrue(kept.edits[Self.thread]?.map(\.text) == ["Hazelnuts"])
            leave()
            room = try await enterRoom()
        }
        _ = log.taken()
    }

    /// No word of the server, or another one: once more with the next opening.
    func testAnAnswerThatSaysNothingMovesNothing() async throws {
        var room = try await enterWithText()
        let errors: [FfiError] = [
            .NotConnected, .Timeout, .Refused(refusal: .notAllowed), .Refused(refusal: .messageGone), .Cancelled,
        ]
        for error in errors {
            answers(room, error)
            try await publish([question], in: room)
            try await nothingMoves(in: room, asked: 1)
            try await publish([question, second], in: room)
            try await nothingMoves(in: room, asked: 1)
            leave()
            room = try await enterRoom()
        }
        _ = log.taken()
    }

    /// Neither of a thread without a text nor from another room.
    func testNothingIsAskedOfThreadsWithoutATextOrOfAnotherRoom() async throws {
        let room = try await enterWithText()
        answers(room)
        try await publish([parent], in: room)
        try await quietWindow(0.05)
        XCTAssertFalse(room.room.calls.contains { $0.hasPrefix("gone") })
        leave()
        app.open(.room(rid: "random"))
        let other = try await page(Chat(rid: "random"), [question])
        answers(other)
        try await publish([], in: other)
        try await nothingMoves(in: other, asked: 0)
    }

    /// Under another room it asks as well, and says of which room it is.
    func testUnderAnotherRoomTheSentenceNamesTheRoom() async throws {
        let room = try await enterWithText()
        answers(room)
        app.navigator.path = HomePath(server: "a", places: app.places + [.room(rid: "random")])
        try await waitUntil("open") { app.room("random")?.phase == .open }
        try await publish([question], in: room)
        try await waitUntil("told") { app.messages.current != nil }
        XCTAssertEqual(
            messages(), [L10n.mobile_notice_in_room(room: Self.named, text: L10n.mobile_thread_closed_gone)])
        try await waitUntil("moved") { room.composer.text == "Walnuts" }
    }

    func testNothingIsAskedInTheBackgroundOrWithoutAConnection() async throws {
        let room = try await enterWithText()
        answers(room)
        app.scene(.inactive)
        try await FakeLife.returns("the background") { [app] in await app!.scene(.background)?.value }
        try room.room.publish(Records.timeline([question], version: 5000))
        try await waitUntil("taken") { room.model.newest?.version == 5000 }
        try await nothingMoves(in: room, asked: 0)
        a.set(Records.state(50, phase: .signedIn, connection: .offline, user: "alice"))
        try a.publish()
        let account = try XCTUnwrap(app.account("a"))
        try await waitUntil("offline") { account.state.connection == .offline }
        app.scene(.active)
        try await waitUntil("back") { app.lifecycle.isResumed }
        try await nothingMoves(in: room, asked: 0)
        a.set(Records.state(51, phase: .signedIn, connection: .online, user: "alice"))
        try a.publish()
        try await moved(to: room)
    }

    /// The room goes while the server is asked: its next page asks anew.
    func testAnAnswerThatComesAfterThePageSaysNothing() async throws {
        let room = try await enterWithText()
        let gate = Gate()
        answers(room, at: gate)
        try await publish([question], in: room)
        try await waitUntil("asked") { room.room.count(Self.asks) == 1 }
        leave()
        gate.open()
        try await quietWindow(0.05)
        XCTAssertEqual(messages(), [])
        try await written()
        let kept = try KeptTexts(decoding: Data(contentsOf: disk.file("a.json")))
        XCTAssertTrue(Array(kept.drafts.keys) == [Self.thread])
    }

    func testARoomThatEndsMeanwhileTellsOfItselfAlone() async throws {
        let room = try await enterWithText()
        let gate = Gate()
        answers(room, at: gate)
        try await publish([question], in: room)
        try await waitUntil("asked") { room.room.count(Self.asks) == 1 }
        try room.room.end(.gone)
        try await waitUntil("closed") { app.places.isEmpty }
        gate.open()
        try await quietWindow(0.05)
        XCTAssertEqual(messages(), [L10n.mobile_room_closed_gone])
        XCTAssertTrue(isMarked())
    }

    /// Whoever has a handle of the thread hears of its end by that.
    func testAThreadThatIsOpenIsNotAskedFor() async throws {
        let room = try await enterRoom()
        answers(room)
        let thread = try await enterThread(from: room)
        type("Walnuts", thread.composer)
        try await publish([question], in: room)
        try await nothingMoves(in: room, asked: 0)
        try thread.room.end(.threadGone)
        try await waitUntil("closed") { app.places.count == 1 }
        XCTAssertEqual(messages(), [L10n.mobile_thread_closed_gone])
        try await waitUntil("moved") { room.composer.text == "Walnuts" }
        try await quietWindow(0.05)
        XCTAssertEqual(room.room.count(Self.asks), 0)
    }

    /// The room had no row to show once the page of the thread was left.
    func testAFirstMessageThatWasDeletedWhileItsThreadWasOpen() async throws {
        let room = try await enterRoom()
        answers(room)
        let thread = try await enterThread(from: room)
        type("Walnuts", thread.composer)
        // Else its way to the disk would be what makes the room look.
        try await written()
        try await publish([question], in: room)
        try await nothingMoves(in: room, asked: 0)
        back()
        try await moved(to: room)
    }

    /// The handle that was left is let go of once its message is sent: from then on nobody hears of the end.
    func testAThreadWhoseHandleIsLetGoOf() async throws {
        let room = try await enterRoom()
        answers(room)
        let thread = try await enterThread(from: room)
        tap("Pecans", thread.composer)
        try await waitUntil("noted") { thread.composer.state == .waiting }
        let id = try XCTUnwrap(thread.room.snapshot().onItsWay.first)
        type("Walnuts", thread.composer)
        back()
        XCTAssertEqual(thread.detached, 0)
        try await publish([question], in: room)
        try await nothingMoves(in: room, asked: 0)
        try await written()
        // Else the write that follows would be what makes the room look.
        let gate = disk.hold(.write)
        try thread.room.settle(id)
        try await waitUntil("asked") { room.room.count(Self.asks) == 1 }
        gate.open()
        try await moved(to: room)
        XCTAssertEqual(thread.detached, 1)
    }

    /// The person taps on it before the answer comes: its page tells, or it is asked for once more.
    func testAThreadThatIsOpenedMeanwhile() async throws {
        let room = try await enterWithText()
        let (answer, opening) = (Gate(), Gate())
        answers(room, at: answer)
        app.setPath([.chat(Self.general)], for: "a")
        try await publish([question, second], in: room)
        try await waitUntil("asked") { room.room.count(Self.asks) == 1 }
        a.onOpenChat { chat in
            guard chat.thread != nil else { return }
            await opening.pass()
            throw FfiError.Timeout
        }
        // By the reply that the room shows.
        app.openThread(of: "r2", in: room.model)
        answer.open()
        try await nothingMoves(in: room, asked: 1)
        opening.open()
        try await waitUntil("closed") { app.places.count == 1 }
        a.onOpenChat(nil)
        try await waitUntil("moved") { room.composer.text == "Walnuts" }
        XCTAssertEqual(room.room.count(Self.asks), 2)
        XCTAssertEqual(messages(), [Sentences.inRoom(FfiError.Timeout), L10n.mobile_thread_closed_gone])
        _ = log.taken()
    }

    /// One after the other, each with its own sentence.
    func testTwoThreads() async throws {
        let room = try await enterWithText()
        let other = try await enterThread(from: room, "q", [])
        type("Hazelnuts", other.composer)
        back()
        answers(room)
        try await publish([second], in: room)
        try await waitUntil("both") { room.composer.text == "Hazelnuts\nWalnuts" }
        try await quietWindow(0.05)
        XCTAssertEqual(messages(), [L10n.mobile_thread_closed_gone, L10n.mobile_thread_closed_gone])
    }
}
