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
        try await waitUntil("the room's field, line \(line)") { room.composer.text == text }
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
        try await waitUntil("moved") { room.composer.text != "Zucchini" }
        XCTAssertEqual(room.room.recoveries, ["Walnuts"])
        XCTAssertEqual(room.room.drafts, ["Zucchini", "Almonds\nPecans\nWalnuts\nZucchini"], "before and after")
        XCTAssertEqual(room.composer.quotes.map(\.id), ["q"], "those of the thread go")
        XCTAssertNil(room.composer.error)
        XCTAssertFalse(room.composer.isAlsoToRoom)
        XCTAssertEqual(a.outbox.recovered, [one, two])
        try await nothingIsLeft(in: room, "Almonds\nPecans\nWalnuts\nZucchini")
    }

    func testADraftAloneIsToldOfAsTheThreadIs() async throws {
        let room = try await enterRoom()
        let thread = try await enterThread(from: room)
        type("Walnuts", thread.composer)
        try await isGone(thread)
        XCTAssertEqual(messages(), [L10n.mobile_thread_closed_gone])
        try await nothingIsLeft(in: room, "Walnuts")
    }

    /// Its page was left, and the room's as well: all waits with the thread until somebody opens the room.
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
        XCTAssertEqual(a.outbox.recovered, [])
        XCTAssertEqual(log.lines, [], "nobody was asked")
        let next = try await enterRoom()
        try await waitUntil("asked") { a.outbox.recovered == [id] }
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
        try await waitUntil("asked") { a.outbox.recovered == [id] }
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
        try await waitUntil("moved") { composer.text.isEmpty && room.composer.text == "Walnuts" }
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
        try await waitUntil("moved") { room.composer.text == "Walnuts" }
        try await written()
        var kept = try XCTUnwrap(file())
        XCTAssertTrue(kept.messages.map(\.chat) == [Self.general] && kept.messages.first?.text == "Pecans")
        XCTAssertTrue(Array(kept.drafts.keys) == [Self.general])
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
        room.room.lacksAll()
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
        _ = try await fails("Almonds", in: thread)
        type("Walnuts", thread.composer)
        try await isGone(thread)
        try await waitUntil("moved") { room.composer.text == "Almonds\nWalnuts\nZucchini" }
        XCTAssertTrue(edit.isOpen && edit.text == "Hazelnuts")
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
        try await waitUntil("moved") { room.composer.text == "Almonds\nWalnuts" }
        XCTAssertTrue(room.composer.isInMemoryOnly && room.composer.keptNote != nil)
        XCTAssertEqual(a.outbox.recovered, [id])
        try await written()
        for text in ["Almonds", "Walnuts"] { has(text, false) }
        XCTAssertEqual(room.room.count("send"), 0)
        XCTAssertTrue(room.room.drafts.allSatisfy(\.isEmpty))
    }

    /// It was typed while the room was encrypted, which it is not any more: no disk has it, neither ours nor the core's.
    func testWhatWasTypedInSecretStaysOffTheDisk() async throws {
        let room = try await enterRoom()
        try encrypted(10)
        try await waitUntil("known") { room.composer.isInMemoryOnly }
        let thread = try await enterThread(from: room)
        let id = try await fails("Almonds", in: thread)
        type("Walnuts", thread.composer)
        try encrypted(11, "general", false)
        try room.room.publish(Records.changed(room.room.snapshot(), header: Records.header()))
        try await waitUntil("plain") { !room.composer.isInMemoryOnly }
        XCTAssertTrue(thread.composer.isInMemoryOnly)
        type("Zucchini", room.composer)
        try await written()
        has("Zucchini")
        try await isGone(thread)
        try await waitUntil("moved") { room.composer.text == "Almonds\nWalnuts\nZucchini" }
        XCTAssertEqual(a.outbox.recovered, [id])
        XCTAssertEqual(room.room.recoveries, [""], "the core is not told of the draft")
        try await pause()
        for text in ["Almonds", "Walnuts", "Zucchini"] { has(text, false) }
        XCTAssertFalse(room.room.drafts.contains { $0.contains("Walnuts") })
        XCTAssertEqual(room.room.drafts.last, "", "what the core wrote itself")
        XCTAssertTrue(room.composer.isInMemoryOnly)
        _ = messages()
        _ = log.taken()
    }

    func testASecretReplyAloneTakesItsMarkAlong() async throws { try await movesInSecret(isDraft: false) }

    func testASecretDraftAloneTakesItsMarkAlong() async throws { try await movesInSecret(isDraft: true) }

    private func movesInSecret(isDraft: Bool) async throws {
        let room = try await enterRoom()
        try encrypted(10)
        try await waitUntil("known") { room.composer.isInMemoryOnly }
        let thread = try await enterThread(from: room)
        if isDraft {
            type("Walnuts", thread.composer)
        } else {
            _ = try await fails("Almonds", in: thread)
        }
        try encrypted(11, "general", false)
        try room.room.publish(Records.changed(room.room.snapshot(), header: Records.header()))
        try await waitUntil("plain") { !room.composer.isInMemoryOnly }
        try await isGone(thread)
        try await waitUntil("moved") { room.composer.text == (isDraft ? "Walnuts" : "Almonds") }
        try await pause()
        for text in ["Almonds", "Walnuts"] { has(text, false) }
        XCTAssertEqual(room.room.drafts.last, "", "what the core wrote itself")
        XCTAssertTrue(room.composer.isInMemoryOnly)
        _ = messages()
        _ = log.taken()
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

    /// The core throws its copy away with its answer. While the file has none the text stays where it is.
    func testTheCoreKeepsItsCopyUntilTheDiskHasOne() async throws {
        let room = try await enterRoom()
        let thread = try await enterThread(from: room)
        disk.refuseWrites(CocoaError(.fileWriteOutOfSpace))
        let id = try await fails("Almonds", in: thread)
        try await isGone(thread)
        try await waitUntil("refused") { room.composer.isRefusedByDisk }
        type("Zucchini", room.composer)
        try await pause()
        XCTAssertEqual(room.room.count("recover p"), 0)
        XCTAssertTrue(isMarked() && room.composer.text == "Zucchini")
        disk.refuseWrites(nil)
        try await written()
        try await waitUntil("moved") { room.composer.text == "Almonds\nZucchini" }
        XCTAssertEqual(a.outbox.recovered, [id])
        _ = messages()
        _ = log.taken()
        try await nothingIsLeft(in: room, "Almonds\nZucchini")
    }

    /// The disk has it with the thread and takes nothing more: the next process finds the text there, once.
    func testTheProcessEndsBeforeTheDiskHasTheTextInTheRoom() async throws {
        for isSlow in [false, true] {
            var room = try await enterRoom()
            type("Zucchini", room.composer)
            let thread = try await enterThread(from: room)
            let id = try await fails("Almonds", in: thread)
            type("Walnuts", thread.composer)
            try await written()
            var gate: Gate?
            if isSlow { gate = disk.hold(.write) } else { disk.refuseWrites(CocoaError(.fileWriteOutOfSpace)) }
            try await isGone(thread)
            try await waitUntil("moved") { room.composer.text == "Almonds\nWalnuts\nZucchini" }
            XCTAssertEqual(a.outbox.recovered, [id])
            disk.die()
            gate?.open()
            try await restart()
            _ = log.taken()
            try await waitUntil("read") { isMarked() }
            room = try await comesBack()
            try await nothingIsLeft(in: room, "Almonds\nWalnuts\nZucchini")
            type("", try await page(Self.general, [parent]).composer)
            leave()
        }
    }

    /// In a new process, whose server has neither the thread nor the replies.
    private func comesBack(_ prepare: @escaping @Sendable (FakeRoom) -> Void = { _ in }) async throws -> Page {
        a.onOpened {
            $0.lacksAll()
            prepare($0)
        }
        app.open(.chat(Self.general))
        let room = try await page(Self.general, [question])
        try await waitUntil("told") { app.messages.current != nil }
        XCTAssertEqual(messages(), [L10n.mobile_thread_closed_gone])
        a.onOpened(nil)
        return room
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
        try await waitUntil("moved") { room.composer.text == "Almonds" }
        XCTAssertEqual(a.outbox.recovered, [id])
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
        XCTAssertEqual(a.outbox.recovered, [])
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
        next.room.lacksAll()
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
        next.room.lacksAll()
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

    // The core's answer

    private func leavesAll() async throws -> (room: Page, thread: Page, id: String) {
        let room = try await enterRoom()
        type("Zucchini", room.composer)
        let thread = try await enterThread(from: room)
        let id = try await fails("Almonds", in: thread)
        type("Walnuts", thread.composer)
        try await written()
        return (room, thread, id)
    }

    /// Nothing was changed, and nothing goes away: the next page of the room asks once more, and no other does.
    func testACallThatThrows() async throws {
        let (room, thread, id) = try await leavesAll()
        room.room.onRecover { _ in throw FfiError.NotSignedIn }
        try await isGone(thread)
        try await waitUntil("asked") { room.room.count("recover p") == 1 }
        type("Zucchini and more", room.composer)
        try await written()
        try await quietWindow(0.05)
        XCTAssertEqual(room.room.count("recover p"), 1)
        XCTAssertTrue(room.composer.text == "Zucchini and more")
        for text in ["Almonds", "Walnuts"] { has(text) }
        room.room.onRecover(nil)
        a.answerKept { [outbox = a.outbox] in outbox.kept }
        leave()
        let next = try await enterRoom()
        try await waitUntil("moved") { next.composer.text == "Almonds\nWalnuts\nZucchini and more" }
        XCTAssertEqual(a.outbox.recovered, [id])
        _ = messages()
        XCTAssertEqual(log.taken().count, 1)
        try await nothingIsLeft(in: next, "Almonds\nWalnuts\nZucchini and more")
    }

    /// The core has thrown its copies away, and nobody hears of it before the process ends: ours come back, once. `ends`:
    /// what the core names meanwhile takes nothing away.
    func testACallThatNobodyAnswers() async throws {
        let (room, thread, id) = try await leavesAll()
        a.answerKept { [outbox = a.outbox] in outbox.kept }
        let gate = Gate()
        room.room.onRecovered { await gate.pass() }
        try await isGone(thread)
        try await waitUntil("asked") { a.outbox.recovered == [id] }
        for number in 1...2 as ClosedRange<UInt64> {
            let taken = a.takenKept
            a.set(kept: number)
            try a.publish()
            try await waitUntil("its answer") { a.takenKept > taken }
        }
        type("Zucchini!", room.composer)
        try await written()
        XCTAssertTrue(room.composer.text == "Zucchini!")
        for text in ["Almonds", "Walnuts"] { has(text) }
        XCTAssertEqual(room.room.count("recover p"), 1)
        disk.die()
        gate.open()
        try await restart()
        _ = messages()
        try await waitUntil("read") { isMarked() }
        let next = try await comesBack()
        try await nothingIsLeft(in: next, "Almonds\nWalnuts\nZucchini!")
    }

    /// The core has thrown the reply away, and the process ends before we know. The next one asks the core before it has
    /// read our file: whichever of the two comes first, the reply comes back.
    private func startsAnew(isAnswerFirst: Bool) async throws {
        _ = try await leavesAll()
        let answers = Gate()
        prepares = {
            $0.answerKept {
                await answers.pass()
                return []
            }
        }
        var reads: Gate?
        try await restart { reads = disk.hold(.read) }
        try await waitUntil("asked") { a.askedForKept == 1 }
        if isAnswerFirst {
            answers.open()
            try await waitUntil("its answer") { a.takenKept == 1 }
            try XCTUnwrap(reads).open()
            try await waitUntil("read") { isMarked() }
        } else {
            try XCTUnwrap(reads).open()
            try await waitUntil("read") { isMarked() }
            answers.open()
            try await waitUntil("its answer") { a.takenKept == 1 }
        }
        let room = try await comesBack()
        try await nothingIsLeft(in: room, "Almonds\nWalnuts\nZucchini")
    }

    /// The core has nothing of the reply, and gives the draft back late: the reply waits, or the draft would stand before
    /// it.
    func testAReplyOfBeforeTheStartWaitsForTheDraft() async throws {
        _ = try await leavesAll()
        prepares = { $0.answerKept { [] } }
        try await restart()
        try await waitUntil("read") { isMarked() && a.takenKept > 0 }
        let gate = Gate()
        let room = try await comesBack { $0.onRecovered { await gate.pass() } }
        try await waitUntil("asked") { room.room.count("recover p") == 1 }
        try await quietWindow(0.1)
        XCTAssertTrue(room.composer.text == "Zucchini")
        try await written()
        XCTAssertEqual(try file()?.messages.map(\.chat), [Self.thread], "the next process has the same order")
        gate.open()
        try await nothingIsLeft(in: room, "Almonds\nWalnuts\nZucchini")
    }

    /// It waits for no draft that does not come.
    func testAReplyOfBeforeTheStartComesWithoutTheDraft() async throws {
        _ = try await leavesAll()
        prepares = { $0.answerKept { [] } }
        try await restart()
        try await waitUntil("read") { isMarked() && a.takenKept > 0 }
        let room = try await comesBack { $0.onRecover { _ in throw FfiError.NotSignedIn } }
        try await waitUntil("the reply") { room.composer.text == "Almonds\nZucchini" }
        try await written()
        has("Walnuts")
        _ = log.taken()
    }

    func testTheCoreAnswersBeforeOurFileIsRead() async throws { try await startsAnew(isAnswerFirst: true) }

    func testOurFileIsReadBeforeTheCoreAnswers() async throws { try await startsAnew(isAnswerFirst: false) }

    /// The composer outlives the page, and the next page asks for nothing.
    func testAnAnswerThatComesAfterTheRoomWasLeft() async throws {
        let (room, thread, id) = try await leavesAll()
        let gate = Gate()
        room.room.onRecovered { await gate.pass() }
        try await isGone(thread)
        try await waitUntil("asked") { a.outbox.recovered == [id] }
        leave()
        let next = try await enterRoom()
        XCTAssertTrue(next.composer.text == "Zucchini")
        gate.open()
        try await waitUntil("moved") { next.composer.text == "Almonds\nWalnuts\nZucchini" }
        XCTAssertEqual(next.room.count("recover p"), 0)
        _ = messages()
        try await nothingIsLeft(in: next, "Almonds\nWalnuts\nZucchini")
    }

    private func signIn(_ revision: UInt64) async throws {
        a.set(Records.state(revision, phase: .signedIn, connection: .online, user: "alice"))
        try a.publish()
        try await waitUntil("signed in") { account.state.me?.userId == "alice" }
    }

    /// The person signs out: whoever signs in next finds nothing of it.
    func testAnAnswerThatComesAfterTheSignOut() async throws {
        let (room, thread, id) = try await leavesAll()
        let gate = Gate()
        room.room.onRecovered { await gate.pass() }
        try await isGone(thread)
        try await waitUntil("asked") { a.outbox.recovered == [id] }
        try await FakeLife.returns("signed out") { [account] in await account.signOut() }
        gate.open()
        try a.publish()
        _ = messages()
        try await signIn(60)
        let next = try await enterRoom()
        try await quietWindow(0.05)
        XCTAssertTrue(next.composer.text.isEmpty)
        XCTAssertEqual(disk.names, [])
        _ = log.taken()
    }

    /// The server ends the session: the same person finds all of it, once.
    func testAnAnswerThatComesAfterTheEndOfTheSession() async throws {
        let (room, thread, id) = try await leavesAll()
        let gate = Gate()
        room.room.onRecovered { await gate.pass() }
        try await isGone(thread)
        try await waitUntil("asked") { a.outbox.recovered == [id] }
        a.move(to: .signedOut(reason: .forceLogout))
        try a.publish()
        try await waitUntil("signed out") { app.places.isEmpty && account.state.me == nil }
        gate.open()
        _ = messages()
        try await signIn(60)
        a.onOpened { $0.lacksAll() }
        let next = try await enterRoom()
        a.onOpened(nil)
        try await waitUntil("moved") { next.composer.text.count == "Almonds\nWalnuts\nZucchini".count }
        XCTAssertEqual(next.room.recoveries, ["Walnuts"])
        _ = messages()
        _ = log.taken()
        try await nothingIsLeft(in: next, next.composer.text)
    }

    /// The field tells of its text as it was before the answer, and nothing of either is lost.
    func testWhatIsTypedInTheRoomMeanwhileStandsBehind() async throws {
        let (room, thread, id) = try await leavesAll()
        let gate = Gate()
        room.room.onRecovered { await gate.pass() }
        try await isGone(thread)
        try await waitUntil("asked") { a.outbox.recovered == [id] }
        let field = room.composer.version
        room.composer.typed("Zucchini a", base: field)
        gate.open()
        try await waitUntil("moved") { room.composer.text == "Almonds\nWalnuts\nZucchini a" }
        room.composer.typed("Zucchini ab", base: field)
        XCTAssertTrue(room.composer.text == "Almonds\nWalnuts\nZucchini ab")
        _ = messages()
        try await nothingIsLeft(in: room, "Almonds\nWalnuts\nZucchini ab")
    }

    /// A message comes back into the thread while the core is asked: it stays there with the draft, and both follow.
    func testWhatComesBackIntoTheThreadMeanwhileFollows() async throws {
        let room = try await enterRoom()
        let thread = try await enterThread(from: room)
        let id = try await fails("Almonds", in: thread)
        let (send, answer) = (hold(thread.room, .MessageTooLong(max: 3)), Gate())
        room.room.onRecovered { await answer.pass() }
        tap("Pecans", thread.composer)
        try await waitUntil("called") { thread.room.count("send") == 2 }
        type("Walnuts", thread.composer)
        try await isGone(thread)
        try await waitUntil("asked") { a.outbox.recovered == [id] }
        send.open()
        try await waitUntil("back") { thread.composer.text == "Pecans\nWalnuts" }
        XCTAssertTrue(room.composer.text.isEmpty)
        answer.open()
        try await waitUntil("moved") { thread.composer.text.isEmpty }
        XCTAssertEqual(room.room.recoveries, ["Walnuts", "Pecans\nWalnuts"])
        _ = messages()
        _ = log.taken()
        try await nothingIsLeft(in: room, "Pecans\nWalnuts\nAlmonds")
    }

    /// Somebody opens it once more before the answer: the draft stays under the fingers, and the replies go.
    func testAThreadThatIsTriedAgainBeforeTheAnswer() async throws {
        let (room, thread, id) = try await leavesAll()
        let (answer, opening) = (Gate(), Gate())
        room.room.onRecovered { await answer.pass() }
        try await isGone(thread)
        try await waitUntil("asked") { a.outbox.recovered == [id] }
        a.onOpenChat { chat in if chat.thread != nil { await opening.pass() } }
        app.openThread(of: "p", in: room.model)
        answer.open()
        try await waitUntil("the reply") { room.composer.text == "Almonds\nZucchini" }
        XCTAssertTrue(thread.composer.text == "Walnuts")
        back()
        try await waitUntil("the draft") { room.composer.text == "Walnuts\nAlmonds\nZucchini" }
        opening.open()
        a.onOpenChat(nil)
        _ = messages()
        try await nothingIsLeft(in: room, "Walnuts\nAlmonds\nZucchini")
    }

    private func isRefusedAgain(_ room: Page) async throws {
        a.onOpenChat { chat in if chat.thread != nil { throw FfiError.Refused(refusal: .messageGone) } }
        app.openThread(of: "p", in: room.model)
        try await waitUntil("closed") { app.places.count == 1 }
        a.onOpenChat(nil)
        _ = log.taken()
    }

    func testTheSameThreadTwiceMovesOnce() async throws {
        let (room, thread, id) = try await leavesAll()
        let gate = Gate()
        room.room.onRecovered { await gate.pass() }
        try await isGone(thread)
        try await waitUntil("asked") { a.outbox.recovered == [id] }
        try await isRefusedAgain(room)
        gate.open()
        try await waitUntil("moved") { room.composer.text == "Almonds\nWalnuts\nZucchini" }
        try await isRefusedAgain(room)
        try await quietWindow(0.05)
        XCTAssertEqual(room.room.count("recover p"), 1)
        _ = messages()
        try await nothingIsLeft(in: room, "Almonds\nWalnuts\nZucchini")
    }

    /// The core had it on its way as the thread went, and says later that it has failed.
    private func failsLater(isOpen: Bool, line: UInt = #line) async throws {
        a.answerKept { [outbox = a.outbox] in outbox.kept }
        var room = try await enterRoom()
        let thread = try await enterThread(from: room)
        tap("Pecans", thread.composer)
        try await waitUntil("noted") { thread.composer.state == .waiting }
        let id = try XCTUnwrap(thread.room.snapshot().onItsWay.first)
        type("Walnuts", thread.composer)
        try await isGone(thread)
        try await waitUntil("the draft, line \(line)") { room.composer.text == "Walnuts" }
        XCTAssertEqual(a.outbox.recovered, [], line: line)
        if !isOpen { leave() }
        a.outbox.saw([Records.message(id, mine: true, delivery: Self.failure, tmid: "p")])
        a.set(kept: 5)
        try a.publish()
        if !isOpen {
            try await quietWindow(0.05)
            XCTAssertEqual(a.outbox.recovered, [], line: line)
            room = try await enterRoom()
        }
        try await waitUntil("moved, line \(line)") { room.composer.text == "Pecans\nWalnuts" }
        XCTAssertEqual(room.room.recoveries, isOpen ? ["Walnuts", ""] : [""], line: line)
        XCTAssertFalse(room.room.calls.contains("locate \(id)"), line: line)
        _ = messages()
        try await nothingIsLeft(in: room, "Pecans\nWalnuts", line: line)
    }

    func testAReplyThatFailsLater() async throws { try await failsLater(isOpen: true) }

    func testAReplyThatFailsLaterWhileNobodyHasTheRoomOpen() async throws { try await failsLater(isOpen: false) }

    /// Its thread is being tried once more as it fails, with nothing in the field: it follows when the page goes.
    func testAReplyThatFailsWhileItsThreadIsTriedAgain() async throws {
        a.answerKept { [outbox = a.outbox] in outbox.kept }
        let room = try await enterRoom()
        let thread = try await enterThread(from: room)
        tap("Pecans", thread.composer)
        try await waitUntil("noted") { thread.composer.state == .waiting }
        let id = try XCTUnwrap(thread.room.snapshot().onItsWay.first)
        try await isGone(thread)
        let opening = Gate()
        a.onOpenChat { chat in if chat.thread != nil { await opening.pass() } }
        app.openThread(of: "p", in: room.model)
        a.outbox.saw([Records.message(id, mine: true, delivery: Self.failure, tmid: "p")])
        let taken = a.takenKept
        a.set(kept: 5)
        try a.publish()
        try await waitUntil("its answer") { a.takenKept > taken }
        try await quietWindow(0.05)
        XCTAssertEqual(room.room.count("recover p"), 0)
        back()
        try await waitUntil("moved") { room.composer.text == "Pecans" }
        opening.open()
        a.onOpenChat(nil)
        _ = messages()
        try await nothingIsLeft(in: room, "Pecans")
    }

    /// The core has thrown its copies away and says that it could not: nobody takes ours for discarded by the person.
    func testACallThatThrowsAfterItWasDone() async throws {
        let (room, thread, id) = try await leavesAll()
        a.answerKept { [outbox = a.outbox] in outbox.kept }
        room.room.onRecovered { throw FfiError.Timeout }
        try await isGone(thread)
        try await waitUntil("told") { !log.lines.isEmpty }
        XCTAssertEqual(a.outbox.recovered, [id])
        let taken = a.takenKept
        a.set(kept: 5)
        try a.publish()
        try await waitUntil("its answer") { a.takenKept > taken }
        try await written()
        for text in ["Almonds", "Walnuts"] { has(text) }
        leave()
        a.onOpened { $0.lacksAll() }
        let next = try await enterRoom()
        a.onOpened(nil)
        try await waitUntil("moved") {
            Set(next.composer.text.split(separator: "\n")) == ["Almonds", "Walnuts", "Zucchini"]
                && next.composer.text.hasSuffix("Zucchini")
        }
        _ = messages()
        _ = log.taken()
        try await nothingIsLeft(in: next, next.composer.text)
    }

    /// The core still has the thread's draft, which the person took back after the thread's handle had ended.
    func testADraftThatWasTakenBackDoesNotComeFromTheCore() async throws {
        let (room, thread, _) = try await leavesAll()
        a.outbox.draft("Walnuts", in: Self.thread)
        room.room.onRecover { _ in throw FfiError.Timeout }
        try await isGone(thread)
        try await waitUntil("told") { !log.lines.isEmpty }
        let opening = Gate()
        a.onOpenChat { chat in if chat.thread != nil { await opening.pass() } }
        app.openThread(of: "p", in: room.model)
        XCTAssertTrue(thread.composer.text == "Walnuts")
        type("", thread.composer)
        leave()
        opening.open()
        a.onOpenChat(nil)
        a.onOpened { $0.lacksAll() }
        let next = try await enterRoom()
        a.onOpened(nil)
        try await waitUntil("moved") { next.composer.text != "Zucchini" }
        XCTAssertEqual(next.room.recoveries, [""])
        _ = messages()
        _ = log.taken()
        try await nothingIsLeft(in: next, "Almonds\nZucchini")
    }

    /// The thread was there again after a call that failed, and goes once more while the room stays open.
    func testAThreadThatWasThereAgainAfterACallThatThrew() async throws {
        let (room, thread, id) = try await leavesAll()
        room.room.onRecover { _ in throw FfiError.Timeout }
        try await isGone(thread)
        try await waitUntil("told") { !log.lines.isEmpty }
        room.room.onRecover(nil)
        let again = try await enterThread(from: room)
        type("Walnuts and more", again.composer)
        try await isGone(again)
        try await waitUntil("asked") { a.outbox.recovered == [id] }
        _ = messages()
        _ = log.taken()
        try await nothingIsLeft(in: room, "Almonds\nWalnuts and more\nZucchini")
    }

    private func onItsWay(_ text: String, in thread: Page) async throws -> String {
        tap(text, thread.composer)
        try await waitUntil("noted") { thread.composer.state == .waiting }
        return try XCTUnwrap(thread.room.snapshot().onItsWay.first)
    }

    private func refused(_ id: String) {
        a.outbox.saw([Records.message(id, mine: true, delivery: Self.failure, tmid: "p")])
    }

    /// The core names what it has now.
    private func isNamed() async throws {
        let taken = a.takenKept
        a.set(kept: 5)
        try a.publish()
        try await waitUntil("its answer") { a.takenKept > taken }
    }

    /// The core gives a reply back before it has named it once.
    func testAReplyThatTheCoreHadNotNamedComesOnce() async throws {
        let late = Gate()
        let room = try await enterRoom()
        room.room.lacksAll()
        let thread = try await enterThread(from: room)
        a.answerKept { [outbox = a.outbox] in
            await late.pass()
            return outbox.kept
        }
        let id = try await onItsWay("Pecans", in: thread)
        a.set(kept: 5)
        try a.publish()
        type("Walnuts", thread.composer)
        try await written()
        refused(id)
        try await isGone(thread)
        try await waitUntil("moved") { room.composer.text == "Pecans\nWalnuts" }
        let taken = a.takenKept
        late.open()
        try await waitUntil("its answer") { a.takenKept > taken }
        try await quietWindow(0.05)
        _ = messages()
        _ = log.taken()
        try await nothingIsLeft(in: room, "Pecans\nWalnuts")
    }

    /// In the background the core would throw it away in memory alone.
    func testNobodyAsksInTheBackground() async throws {
        a.answerKept { [outbox = a.outbox] in outbox.kept }
        let room = try await enterRoom()
        let thread = try await enterThread(from: room)
        let id = try await onItsWay("Pecans", in: thread)
        try await isGone(thread)
        app.scene(.background)
        refused(id)
        try await isNamed()
        // Nothing is left to write, nor does the core say anything new: the return alone is enough.
        try await written()
        try await quietWindow(0.05)
        XCTAssertEqual(room.room.recoveries, [])
        let late = Gate()
        a.answerKept { [outbox = a.outbox] in
            await late.pass()
            return outbox.kept
        }
        app.scene(.active)
        try await waitUntil("moved") { room.composer.text == "Pecans" }
        late.open()
        _ = messages()
        try await nothingIsLeft(in: room, "Pecans")
    }

    /// The reply fails behind the core's answer, and the core names it before that is here.
    func testAReplyThatFailsBehindTheAnswerFollows() async throws {
        a.answerKept { [outbox = a.outbox] in outbox.kept }
        let room = try await enterRoom()
        let thread = try await enterThread(from: room)
        let id = try await onItsWay("Pecans", in: thread)
        type("Walnuts", thread.composer)
        let gate = Gate()
        room.room.onRecovered { await gate.pass() }
        try await isGone(thread)
        try await waitUntil("asked") { room.room.count("recover p") == 1 }
        refused(id)
        try await isNamed()
        room.room.onRecovered(nil)
        gate.open()
        try await waitUntil("moved") { room.composer.text == "Pecans\nWalnuts" }
        XCTAssertEqual(room.room.recoveries, ["Walnuts", ""])
        _ = messages()
        try await nothingIsLeft(in: room, "Pecans\nWalnuts")
    }

    /// Neither file takes the reply: waiting for ours would keep it from the person.
    func testAReplyThatNoDiskTakes() async throws {
        a.answerKept { [outbox = a.outbox] in
            outbox.kept.map { CoreMessage(chat: $0.chat, id: $0.id, isOnDisk: false, isFailed: $0.isFailed) }
        }
        let room = try await enterRoom()
        let thread = try await enterThread(from: room)
        disk.refuseWrites(CocoaError(.fileWriteOutOfSpace))
        _ = try await fails("Almonds", in: thread)
        type("Walnuts", thread.composer)
        try await isNamed()
        try await isGone(thread)
        try await waitUntil("moved") { room.composer.text == "Almonds\nWalnuts" }
        disk.refuseWrites(nil)
        _ = messages()
        _ = log.taken()
        try await nothingIsLeft(in: room, "Almonds\nWalnuts")
    }

    /// White space at the end of the draft of a thread that is tried once more: the core gives it back without.
    func testADraftWithWhiteSpaceAtItsEndIsNotTakenForAReply() async throws {
        let (room, thread, id) = try await leavesAll()
        type("Walnuts \n", thread.composer)
        let (answer, opening) = (Gate(), Gate())
        room.room.onRecovered { await answer.pass() }
        try await isGone(thread)
        try await waitUntil("asked") { a.outbox.recovered == [id] }
        a.onOpenChat { chat in if chat.thread != nil { await opening.pass() } }
        app.openThread(of: "p", in: room.model)
        answer.open()
        try await waitUntil("moved") { room.composer.text != "Zucchini" }
        XCTAssertTrue(room.composer.text == "Almonds\nZucchini")
        XCTAssertTrue(thread.composer.text == "Walnuts \n")
        room.room.onRecovered(nil)
        back()
        opening.open()
        a.onOpenChat(nil)
        try await waitUntil("the draft") { room.composer.text == "Walnuts\nAlmonds\nZucchini" }
        _ = messages()
        try await nothingIsLeft(in: room, "Walnuts\nAlmonds\nZucchini")
    }

    /// The draft of a thread goes while its room is being opened under it.
    func testARoomThatOpensLateKnowsWhatWaitsInItsThreads() async throws {
        var room = try await enterRoom()
        type("Walnuts", try await enterThread(from: room).composer)
        leave()
        let gate = Gate()
        a.onOpenChat { chat in if chat.thread == nil { await gate.pass() } }
        app.open(.chat(Self.thread))
        type("", try await page(Self.thread, [parent]).composer)
        gate.open()
        a.onOpenChat(nil)
        back()
        room = try await page(Self.general, [question, parent])
        XCTAssertEqual(room.model.view.lines.filter(\.hasThreadText).count, 0)
        XCTAssertFalse(isMarked())
    }

    /// The core kept a reply that failed, with a copy here and without one: the room finds out that the thread is gone.
    func testAReplyOfBeforeTheStart() async throws {
        for hasCopy in [true, false] {
            let (_, thread, id) = try await leavesAll()
            type("", thread.composer)
            try await written()
            try await end()
            if !hasCopy { try FileManager.default.removeItem(at: disk.file("a.json")) }
            prepares = {
                $0.outbox.add(id, "Almonds", in: Self.thread, Self.failure)
                $0.answerKept { [outbox = $0.outbox] in outbox.kept }
            }
            try await start()
            prepares = { _ in }
            try await waitUntil("known") { account.lostTexts().contains(.messages) }
            let room = try await comesBack()
            let text = hasCopy ? "Almonds\nZucchini" : "Almonds"
            try await waitUntil("moved") { room.composer.text == text }
            XCTAssertEqual(room.room.recoveries, [""])
            XCTAssertFalse(room.room.calls.contains("locate \(id)"))
            a.set(kept: 5)
            try a.publish()
            try await waitUntil("forgotten") { account.lostTexts() == [.drafts] }
            try await nothingIsLeft(in: room, text)
            type("", try await page(Self.general, [parent]).composer)
            leave()
        }
    }
}
