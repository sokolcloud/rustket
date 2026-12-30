import RustketCore
import XCTest

@testable import RustketKit

/// What was typed in a thread that is deleted goes to its room, in memory and on the disk. No failure prints a text.
@MainActor
final class ThreadGoneTests: ThreadTestCase {
    /// What the file has.
    private func file() throws -> KeptTexts? {
        guard disk.names.contains("a.json") else { return nil }
        return try KeptTexts(decoding: Data(contentsOf: disk.file("a.json")))
    }

    /// A reply that the core has taken and could not send.
    private func fails(_ text: String, in thread: Page) async throws -> String {
        tap(text, thread.composer)
        try await waitUntil("a row") { thread.room.snapshot().onItsWay.count == 1 }
        let id = try XCTUnwrap(thread.room.snapshot().onItsWay.first)
        try await waitUntil("noted") { thread.composer.state == .waiting }
        try thread.room.settle(id, Self.failure)
        try await waitUntil("failed") { thread.composer.state == .ready }
        return id
    }

    private func isGone(_ thread: Page) async throws {
        try thread.room.end(.threadGone)
        try await waitUntil("closed") { !app.places.contains(.chat(Self.thread)) }
    }

    /// Nothing waits for the thread any more, also in the next process.
    private func nothingIsLeft(in room: Page, _ text: String, line: UInt = #line) async throws {
        XCTAssertTrue(room.composer.text == text, "the room's field", line: line)
        XCTAssertTrue(isMarked(), line: line)
        let threads = room.model.view.lines.filter(\.hasThreadText).count
        XCTAssertEqual(threads, 0, "the thread's line", line: line)
        XCTAssertEqual(account.lostTexts(), [.drafts], line: line)
        try await written()
        let kept = try XCTUnwrap(file(), line: line)
        XCTAssertTrue(Array(kept.drafts.keys) == [Self.general], line: line)
        XCTAssertTrue(kept.drafts[Self.general]?.text == text, line: line)
        XCTAssertTrue(kept.messages.isEmpty && kept.edits.isEmpty, line: line)
        try await restart()
        try await waitUntil("read") { isMarked() }
        let next = try await enterRoom()
        XCTAssertTrue(next.composer.text == text, "after the start", line: line)
        let thread = try await enterThread(from: next)
        XCTAssertTrue(thread.composer.text.isEmpty, line: line)
        XCTAssertFalse(thread.model.writing.edit.isOpen, line: line)
        XCTAssertEqual(messages(), [], line: line)
    }

    /// In the order in which they were typed, before what stands in the room.
    func testTheTextsOfADeletedThreadStandInTheRoomsField() async throws {
        let room = try await enterRoom()
        type("Zucchini", room.composer)
        room.model.quote("q")
        let thread = try await enterThread(from: room)
        let one = try await fails("Almonds", in: thread)
        let two = try await fails("Pecans", in: thread)
        thread.model.quote("r2")
        thread.model.sendAlsoToRoom(true)
        type("Walnuts", thread.composer)
        try await isGone(thread)
        XCTAssertEqual(messages(), [L10n.mobile_room_left_not_sent(room: Self.named)])
        XCTAssertEqual(room.composer.quotes.map(\.id), ["q"], "those of the thread go")
        XCTAssertNil(room.composer.error)
        XCTAssertFalse(room.composer.isAlsoToRoom)
        // The core's copy goes once the disk has the text.
        try await waitUntil("forgotten") { room.room.calls.filter { $0.hasPrefix("discard") }.count == 2 }
        XCTAssertEqual(Set(room.room.calls.filter { $0.hasPrefix("discard") }), ["discard \(one)", "discard \(two)"])
        try await nothingIsLeft(in: room, "Almonds\nPecans\nWalnuts\nZucchini")
    }

    func testADraftAloneIsToldOfAsTheThreadIs() async throws {
        let room = try await enterRoom()
        let thread = try await enterThread(from: room)
        type("Walnuts", thread.composer)
        try await isGone(thread)
        XCTAssertEqual(messages(), [L10n.mobile_thread_closed_gone])
        XCTAssertFalse(room.room.calls.contains { $0.hasPrefix("discard") })
        try await nothingIsLeft(in: room, "Walnuts")
    }

    /// Its page was left, and the room's as well: the next page of the room has the text, and throws the copy away.
    func testAThreadThatWasLeft() async throws {
        let room = try await enterRoom()
        let thread = try await enterThread(from: room)
        let id = try await fails("Almonds", in: thread)
        type("Walnuts", thread.composer)
        try thread.room.publish(
            Records.changed(thread.room.snapshot(), rows: thread.room.snapshot().rows + [sending("own")]))
        try await waitUntil("its way") { thread.composer.state == .waiting }
        back()
        leave()
        XCTAssertEqual([room.detached, thread.detached], [1, 0])
        try thread.room.end(.threadGone)
        try await waitUntil("told") { app.messages.current != nil }
        XCTAssertEqual(messages(), [L10n.mobile_room_left_maybe_sent(room: Self.named)])
        XCTAssertTrue(isMarked())
        let next = try await enterRoom()
        try await waitUntil("forgotten") { next.room.calls.contains("discard \(id)") }
        try await nothingIsLeft(in: next, "Almonds\nWalnuts")
    }

    /// Nobody has heard of the failure yet: the last timeline of the handle has it.
    func testAMessageThatFailsAsItsThreadGoes() async throws {
        let room = try await enterRoom()
        let thread = try await enterThread(from: room)
        tap("Almonds", thread.composer)
        try await waitUntil("noted") { thread.composer.state == .waiting }
        let id = try XCTUnwrap(thread.room.snapshot().onItsWay.first)
        back()
        XCTAssertEqual(thread.detached, 0)
        let now = thread.room.snapshot()
        let failed = Records.message(
            id, at: 60, revision: 9, body: RowRecords.plain("words"), mine: true, delivery: Self.failure, tmid: "p")
        thread.room.set(Records.changed(now, rows: now.rows.map { $0.id == id ? failed : $0 }))
        try thread.room.end(.threadGone)
        try await waitUntil("told") { app.messages.current != nil }
        XCTAssertEqual(messages(), [L10n.mobile_room_left_not_sent(room: Self.named)])
        try await waitUntil("forgotten") { room.room.calls.contains("discard \(id)") }
        XCTAssertFalse(room.room.calls.contains("locate \(id)"))
        try await nothingIsLeft(in: room, "Almonds")
    }

    func testAThreadThatDoesNotOpenAsItIsGone() async throws {
        let room = try await enterRoom()
        let thread = try await enterThread(from: room)
        type("Walnuts", thread.composer)
        back()
        a.onOpenChat { chat in if chat.thread != nil { throw FfiError.Refused(refusal: .messageGone) } }
        // Of a reply that is gone nobody knows whether the thread is.
        app.openThread(of: "r2", in: room.model)
        try await waitUntil("closed") { app.places.count == 1 }
        XCTAssertTrue(room.composer.text.isEmpty)
        app.openThread(of: "p", in: room.model)
        try await waitUntil("closed") { app.places.count == 1 }
        let sentence = Sentences.inRoom(FfiError.Refused(refusal: .messageGone))
        XCTAssertEqual(messages(), [sentence, sentence])
        a.onOpenChat(nil)
        _ = log.taken()
        try await nothingIsLeft(in: room, "Walnuts")
    }

    /// Somebody tries it once more and writes meanwhile: the words stay under the fingers for as long as the page does.
    func testWhatIsTypedWhileAGoneThreadIsTriedAgain() async throws {
        let room = try await enterRoom()
        let gate = Gate()
        a.onOpenChat { chat in if chat.thread != nil { throw FfiError.Refused(refusal: .messageGone) } }
        app.openThread(of: "p", in: room.model)
        try await waitUntil("closed") { app.places.count == 1 }
        a.onOpenChat { chat in if chat.thread != nil { await gate.pass() } }
        app.openThread(of: "p", in: room.model)
        let composer = try XCTUnwrap(app.room(Self.thread)).writing.composer
        type("Walnuts", composer)
        XCTAssertTrue(composer.text == "Walnuts" && room.composer.text.isEmpty)
        // Left before anybody knows whether it opens.
        back()
        XCTAssertTrue(composer.text.isEmpty && room.composer.text == "Walnuts")
        gate.open()
        a.onOpenChat(nil)
        XCTAssertEqual(messages().count, 1)
        _ = log.taken()
        try await nothingIsLeft(in: room, "Walnuts")
    }

    /// Any other refusal leaves it where it is.
    func testAThreadThatDoesNotOpenForNowKeepsItsText() async throws {
        let room = try await enterRoom()
        let thread = try await enterThread(from: room)
        type("Walnuts", thread.composer)
        back()
        a.onOpenChat { chat in if chat.thread != nil { throw FfiError.Timeout } }
        app.openThread(of: "p", in: room.model)
        try await waitUntil("closed") { app.places.count == 1 }
        a.onOpenChat(nil)
        XCTAssertTrue(room.composer.text.isEmpty)
        let again = try await enterThread(from: room)
        XCTAssertTrue(again.composer.text == "Walnuts")
        XCTAssertEqual(messages().count, 1)
        _ = log.taken()
    }

    /// The person has never been in the room since the start, and the text is only on the disk.
    func testATextFromBeforeTheStart() async throws {
        let room = try await enterRoom()
        type("Zucchini", room.composer)
        let thread = try await enterThread(from: room)
        type("Walnuts", thread.composer)
        try await written()
        try await end()
        let gate = disk.hold(.read)
        try await start()
        let next = try await enterRoom()
        a.onOpenChat { chat in if chat.thread != nil { throw FfiError.Refused(refusal: .messageGone) } }
        app.openThread(of: "p", in: next.model)
        try await waitUntil("closed") { app.places.count == 1 }
        XCTAssertTrue(next.composer.text.isEmpty)
        gate.open()
        try await waitUntil("read") { !next.composer.text.isEmpty }
        a.onOpenChat(nil)
        XCTAssertEqual(messages().count, 1)
        _ = log.taken()
        try await nothingIsLeft(in: next, "Walnuts\nZucchini")
    }

    // A message at its call

    /// The process can end before anybody knows what became of it: the file has it with the room by then.
    func testAMessageAtItsCallIsTheRoomsOnTheDisk() async throws {
        let room = try await enterRoom()
        let thread = try await enterThread(from: room)
        let gate = hold(thread.room, .Refused(refusal: .messageGone))
        tap("Pecans", thread.composer)
        try await waitUntil("called") { thread.room.count("send") == 1 }
        type("Walnuts", thread.composer)
        try await isGone(thread)
        try await written()
        var kept = try XCTUnwrap(file())
        XCTAssertTrue(kept.messages.map(\.chat) == [Self.general] && kept.messages.first?.text == "Pecans")
        XCTAssertTrue(Array(kept.drafts.keys) == [Self.general])
        XCTAssertTrue(room.composer.text == "Walnuts")
        gate.open()
        try await waitUntil("back") { room.composer.text == "Pecans\nWalnuts" }
        try await written()
        kept = try XCTUnwrap(file())
        XCTAssertTrue(kept.messages.isEmpty)
        XCTAssertEqual(messages(), [L10n.mobile_room_left_maybe_sent(room: Self.named)])
        _ = log.taken()
        try await nothingIsLeft(in: room, "Pecans\nWalnuts")
    }

    private func isTakenAsTheThreadGoes(_ core: [CoreMessage]?) async throws -> (room: Page, id: String) {
        let room = try await enterRoom()
        room.room.onLocate { _ in throw FfiError.Refused(refusal: .messageGone) }
        let thread = try await enterThread(from: room)
        let gate = Gate()
        thread.room.onSent { await gate.pass() }
        tap("Pecans", thread.composer)
        try await waitUntil("a row") { thread.room.snapshot().onItsWay.count == 1 }
        let id = try XCTUnwrap(thread.room.ids.last)
        try await isGone(thread)
        a.answerKept { core ?? [CoreMessage(chat: Self.thread, id: id, isOnDisk: true)] }
        let asked = a.takenKept
        gate.open()
        try await waitUntil("asked") { a.takenKept > asked }
        XCTAssertEqual(messages(), [L10n.mobile_room_left_maybe_sent(room: Self.named)])
        return (room, id)
    }

    /// The core sends it, or tells that it failed: a copy in the field would go out besides.
    func testAMessageThatTheCoreHasTakenIsNotCopied() async throws {
        let (room, id) = try await isTakenAsTheThreadGoes(nil)
        try await quietWindow(0.05)
        XCTAssertTrue(room.composer.text.isEmpty)
        XCTAssertFalse(room.room.calls.contains("locate \(id)"))
        XCTAssertFalse(isMarked())
        XCTAssertEqual(account.lostTexts(), [.messages])
        _ = log.taken()
    }

    /// Nobody has it: the server is asked from the room.
    func testAMessageThatTheCoreDoesNotHaveIsAskedForInTheRoom() async throws {
        let (room, id) = try await isTakenAsTheThreadGoes([])
        try await waitUntil("back") { room.composer.text == "Pecans" }
        XCTAssertEqual(room.room.count("locate \(id)"), 1)
        XCTAssertEqual(room.composer.error, L10n.mobile_composer_came_back)
        _ = messages()
        _ = log.taken()
        try await nothingIsLeft(in: room, "Pecans")
    }

    // The room

    /// The text goes to the draft that waits for the field.
    func testTheRoomsEditStaysAsItIs() async throws {
        let mine = Records.message("mine", at: 50, body: RowRecords.plain("old"), mine: true)
        let room = try await enterRoom()
        try await publish([parent, second, question, mine], in: room)
        type("Zucchini", room.composer)
        room.model.edit("mine")
        let edit = room.model.writing.edit
        try await waitUntil("the edit") { edit.isOpen }
        edit.typed("Hazelnuts", base: edit.version, withWord: nil)
        let thread = try await enterThread(from: room)
        type("Walnuts", thread.composer)
        try await isGone(thread)
        XCTAssertTrue(edit.isOpen && edit.text == "Hazelnuts")
        XCTAssertTrue(room.composer.text == "Walnuts\nZucchini")
    }

    /// The message goes, and with it what was to stand there.
    func testAnEditInADeletedThreadGoesWithItsMessage() async throws {
        let room = try await enterRoom()
        let thread = try await enterThread(from: room)
        thread.model.edit("r1")
        let edit = thread.model.writing.edit
        try await waitUntil("the edit") { edit.isOpen }
        edit.typed("Hazelnuts", base: edit.version, withWord: nil)
        try await written()
        has("Hazelnuts")
        try await isGone(thread)
        XCTAssertFalse(edit.isOpen)
        XCTAssertFalse(account.hasTexts() || isMarked())
        XCTAssertTrue(room.composer.text.isEmpty)
        try await written()
        has("Hazelnuts", false)
    }

    /// Nothing of it goes to the disk, and nothing goes out.
    func testAnEncryptedRoomHasTheTextInMemoryOnly() async throws {
        let room = try await enterRoom()
        try encrypted(10)
        try await waitUntil("known") { room.composer.isInMemoryOnly }
        let thread = try await enterThread(from: room)
        let id = try await fails("Almonds", in: thread)
        type("Walnuts", thread.composer)
        try await isGone(thread)
        XCTAssertTrue(room.composer.text == "Almonds\nWalnuts")
        XCTAssertTrue(room.composer.isInMemoryOnly && room.composer.keptNote != nil)
        try await waitUntil("forgotten") { room.room.calls.contains("discard \(id)") }
        try await written()
        for text in ["Almonds", "Walnuts"] { has(text, false) }
        XCTAssertEqual(room.room.count("send"), 0)
        XCTAssertTrue(room.room.drafts.allSatisfy(\.isEmpty))
    }

    /// Where nobody can write it stands beside the reason, as every text there.
    func testARoomThatTakesNoTextKeepsItAsItsDraft() async throws {
        let room = try await enterRoom()
        let thread = try await enterThread(from: room)
        type("Walnuts", thread.composer)
        try room.room.publish(
            Records.changed(room.room.snapshot(), header: Records.header(send: .readOnly)))
        try await waitUntil("read only") { room.model.header?.send == .readOnly }
        try await isGone(thread)
        try await nothingIsLeft(in: room, "Walnuts")
    }

    /// The core's copy is the only one that outlives the process until the disk has the text.
    func testTheCoreKeepsItsCopyWhileTheDiskRefuses() async throws {
        let room = try await enterRoom()
        let thread = try await enterThread(from: room)
        let id = try await fails("Almonds", in: thread)
        try await written()
        disk.refuseWrites(CocoaError(.fileWriteOutOfSpace))
        try await isGone(thread)
        try await waitUntil("refused") { room.composer.isRefusedByDisk }
        try await quietWindow(0.05)
        XCTAssertTrue(room.composer.text == "Almonds")
        XCTAssertFalse(room.room.calls.contains("discard \(id)"))
        disk.refuseWrites(nil)
        try await written()
        leave()
        let next = try await enterRoom()
        try await waitUntil("forgotten") { next.room.calls.contains("discard \(id)") }
        _ = messages()
        _ = log.taken()
    }

    /// Nor while it takes its time: if the process ends now, the file has the text on no page.
    func testTheCoreKeepsItsCopyWhileTheDiskIsSlow() async throws {
        let room = try await enterRoom()
        let thread = try await enterThread(from: room)
        let id = try await fails("Almonds", in: thread)
        try await written()
        let gate = disk.hold(.write)
        try await isGone(thread)
        try await waitUntil("a write") { disk.calls.last == .write }
        clock.advance(by: TextStore.patience)
        try await quietWindow(0.05)
        XCTAssertFalse(room.room.calls.contains("discard \(id)"))
        XCTAssertTrue(try XCTUnwrap(file()).drafts[Self.general] == nil)
        // Nobody else waits for it for longer than ever.
        tap("Pecans", room.composer)
        try await waitUntil("asks the disk") { clock.waits.contains(TextStore.patience) }
        clock.advance(by: TextStore.patience)
        try await waitUntil("sent") { room.room.count("send") == 1 }
        gate.open()
        try await waitUntil("forgotten") { room.room.calls.contains("discard \(id)") }
        _ = messages()
    }

    /// Its text never goes to the disk, whether that works or not.
    func testTheCoreForgetsWhatAnEncryptedRoomHasWhileTheDiskRefuses() async throws {
        try encrypted(10)
        disk.refuseWrites(CocoaError(.fileWriteOutOfSpace))
        app.open(.room(rid: "random"))
        let other = try XCTUnwrap(app.room("random")).writing.composer
        type("Zucchini", other)
        try await pause()
        XCTAssertTrue(other.isRefusedByDisk)
        leave()
        let room = try await enterRoom()
        try await waitUntil("known") { room.composer.isInMemoryOnly }
        let thread = try await enterThread(from: room)
        let id = try await fails("Almonds", in: thread)
        try await isGone(thread)
        XCTAssertTrue(room.composer.text == "Almonds")
        try await waitUntil("forgotten") { room.room.calls.contains("discard \(id)") }
        _ = messages()
        _ = log.taken()
    }

    /// The core has a reply that was tried again in the room: a copy in the field would go out besides. `isTold`: the
    /// timeline that says so has come.
    private func triedAgainAsTheThreadGoes(isTold: Bool) async throws {
        let room = try await enterRoom()
        let thread = try await enterThread(from: room)
        let id = try await fails("Almonds", in: thread)
        let failed = try XCTUnwrap(thread.room.snapshot().row(id))
        try await publish([parent, second, failed], in: room)
        back()
        if isTold {
            room.model.writing.retry(id)
            try await waitUntil("tried") { room.room.snapshot().onItsWay == [id] }
            try await waitUntil("drawn") { room.model.newest?.onItsWay == [id] }
        } else {
            let now = room.room.snapshot()
            let row = Records.message(
                id, at: 60, revision: 9, body: RowRecords.plain("words"), mine: true, delivery: .sending, tmid: "p")
            room.room.set(Records.changed(now, rows: now.rows.map { $0.id == id ? row : $0 }))
        }
        XCTAssertEqual(room.room.snapshot().onItsWay, [id])
        a.onOpenChat { chat in if chat.thread != nil { throw FfiError.Refused(refusal: .messageGone) } }
        app.openThread(of: "p", in: room.model)
        try await waitUntil("closed") { app.places.count == 1 }
        a.onOpenChat(nil)
        try await quietWindow(0.05)
        XCTAssertTrue(room.composer.text.isEmpty)
        XCTAssertFalse(room.room.calls.contains("discard \(id)"))
        try room.room.settle(id)
        leave()
        _ = messages()
        _ = log.taken()
    }

    func testAReplyThatIsTriedAgainInTheRoomStaysWithTheCore() async throws {
        try await triedAgainAsTheThreadGoes(isTold: true)
    }

    func testAReplyThatIsAboutToBeShownOnItsWayStaysWithTheCore() async throws {
        try await triedAgainAsTheThreadGoes(isTold: false)
    }

    /// The core does not have a message from before the start: the room asks for it as soon as the thread is gone.
    func testAMessageFromBeforeTheStartIsAskedForInTheRoom() async throws {
        let room = try await enterRoom()
        let thread = try await enterThread(from: room)
        let gate = hold(thread.room, .UnknownRoom)
        tap("Pecans", thread.composer)
        try await waitUntil("called") { thread.room.count("send") == 1 }
        let id = try XCTUnwrap(thread.room.ids.last)
        type("Walnuts", thread.composer)
        try await written()
        prepares = { $0.answerKept { [] } }
        disk.die()
        gate.open()
        try await restart()
        _ = log.taken()
        try await waitUntil("known") { isMarked() }
        let next = try await enterRoom()
        next.room.onLocate { _ in throw FfiError.Refused(refusal: .messageGone) }
        try await quietWindow(0.05)
        XCTAssertFalse(next.room.calls.contains("locate \(id)"))
        try await publish([question], in: next)
        try await waitUntil("back") { next.composer.text == "Pecans\nWalnuts" }
        XCTAssertEqual(next.room.count("locate \(id)"), 1)
        _ = messages()
        _ = log.taken()
    }

    /// The list has the mark by the core's draft, too.
    func testTheCoreHasTheTextAsTheRoomsDraft() async throws {
        let room = try await enterRoom()
        let thread = try await enterThread(from: room)
        type("Walnuts", thread.composer)
        try await isGone(thread)
        clock.advance(by: CoreDraft.pause)
        try await waitUntil("its draft") { room.room.drafts.last == "Walnuts" }
        _ = messages()
    }

    /// It opens after all, as one that is new: with no error, box or edit from before.
    func testAThreadThatIsThereAfterAllBeginsAnew() async throws {
        let third = Records.message("r3", at: 25, mine: true, tmid: "p")
        let room = try await enterRoom()
        let before = try await enterThread(from: room, "p", [first, third])
        before.model.edit("r1")
        try await waitUntil("the edit") { before.model.writing.edit.isOpen }
        let old = before.model.writing.edit
        old.typed("Hazelnuts", base: old.version, withWord: nil)
        try await written()
        try await end()
        let gate = disk.hold(.read)
        try await start()
        let next = try await enterRoom()
        let thread = try await enterThread(from: next, "p", [first, third])
        thread.model.sendAlsoToRoom(true)
        let edit = thread.model.writing.edit
        thread.model.edit("r3")
        try await waitUntil("the edit") { edit.isOpen }
        edit.typed("Cashews", base: edit.version, withWord: nil)
        gate.open()
        try await waitUntil("both") { edit.kept.count == 2 }
        thread.room.onSend { _ in throw FfiError.MessageTooLong(max: 3) }
        tap("Walnuts", thread.composer)
        try await waitUntil("refused") { thread.composer.error != nil }
        XCTAssertTrue(thread.composer.isAlsoToRoom)
        // No page of the thread is left that would do it once more.
        back()
        next.room.onLocate { _ in throw FfiError.Refused(refusal: .messageGone) }
        try await publish([question], in: next)
        try await waitUntil("moved") { next.composer.text == "Walnuts" }
        try await publish([parent], in: next)
        let again = try await enterThread(from: next)
        XCTAssertNil(again.composer.error)
        XCTAssertFalse(again.composer.isAlsoToRoom)
        XCTAssertFalse(edit.isOpen)
        XCTAssertTrue(edit.kept.isEmpty)
        try await written()
        for text in ["Hazelnuts", "Cashews"] { has(text, false) }
        _ = messages()
        _ = log.taken()
    }
}
