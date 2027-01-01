import RustketCore
import XCTest

@testable import RustketKit

/// "Quote" and "Copy text" on a row, in a whole app over fakes. No failure prints a text.
@MainActor
final class RoomQuotesTests: WritingAppTestCase {
    private func message(_ id: String, _ text: String, at: Int64 = 5000) -> MessageRow {
        Records.message(id, at: at, body: RowRecords.plain(text))
    }

    /// The room with these rows drawn.
    private func opened(_ rows: MessageRow..., more: Bool = false) async throws -> (model: RoomModel, room: FakeRoom) {
        let (model, room) = try await open()
        model.draw(in: Records.setting())
        try await publish(rows, more: more, model, room)
        return (model, room)
    }

    private func publish(
        _ rows: [MessageRow], more: Bool = false, loaded: Bool = true, encrypted: Bool = false, _ model: RoomModel,
        _ room: FakeRoom
    ) async throws {
        let version = room.snapshot().version + 1
        try room.publish(Records.timeline(rows, more: more, loaded: loaded, version: version, encrypted: encrypted))
        try await waitUntil("drawn") { model.newest?.version == version && model.isDrawn(rows) }
    }

    func testAQuoteTakesItsTimeAndItsWords() async throws {
        let (model, room) = try await opened(message("a", " hello\nthere"), message("b", "it"))
        XCTAssertEqual(model.quote("a"), .added)
        let quote = try XCTUnwrap(model.writing.composer.quotes.first)
        XCTAssertTrue(quote == Quote(id: "a", atMs: 5000, words: QuoteWords(author: "Leo", excerpt: "hello")))
        let said = try XCTUnwrap(model.writing.said)
        XCTAssertTrue(said == WritingSaid(id: said.id, L10n.room_composer_quoting(user: "Leo")))
        XCTAssertEqual(model.quote("a"), .there)
        XCTAssertNotEqual(model.writing.said?.id, said.id, "the person has asked again")
        let composer = model.writing.composer
        composer.typed("yes", base: composer.version)
        composer.send("yes", base: composer.version, seen: ["a"])
        try await waitUntil("sent") { composer.sent == 1 }
        XCTAssertEqual(room.quotes, [["a"]])
        XCTAssertNil(app.messages.current)
    }

    /// As after "Reply in thread", and never later than that.
    func testAQuoteAsksForTheField() async throws {
        let (model, room) = try await opened(message("a", "hello"), message("b", "it"))
        let writing = model.writing
        for choice in [ComposerModel.Choice.added, .there] {
            XCTAssertFalse(writing.wantsField)
            XCTAssertEqual(model.quote("a"), choice)
            XCTAssertTrue(writing.wantsField)
            writing.fieldHasFocus()
        }
        writing.composer.removeQuote("a")
        XCTAssertFalse(writing.wantsField)
        // Another page comes over the room, or the app goes away.
        model.quote("a")
        app.openThread(of: "b", in: model)
        XCTAssertTrue(model.isUnderPage)
        XCTAssertFalse(writing.wantsField)
        app.setPath(app.places.dropLast(), for: "a")
        try await waitUntil("on top") { !model.isUnderPage }
        XCTAssertFalse(writing.wantsField)
        model.quote("a")
        app.scene(.background)
        XCTAssertFalse(writing.wantsField)
        app.scene(.active)
        // Something comes over the messages before the keyboard does.
        model.quote("a")
        model.selectText("b")
        XCTAssertNotNil(model.selecting)
        XCTAssertFalse(writing.wantsField)
        model.closeOver()
        XCTAssertFalse(writing.wantsField)
        model.quote("a")
        model.isUnderSystem = true
        XCTAssertFalse(writing.wantsField)
        model.isUnderSystem = false
        // No field is there any more.
        model.quote("a")
        XCTAssertTrue(writing.wantsField)
        let version = room.snapshot().version + 1
        try room.publish(
            Records.changed(
                Records.timeline([message("a", "hello")], version: version), header: Records.header(send: .readOnly)))
        try await waitUntil("nobody writes") { !writing.wantsField }
        XCTAssertNil(model.quote("a"))
        XCTAssertFalse(writing.wantsField)
    }

    func testTheTwentyFirstIsRefusedWithAWord() async throws {
        let (model, room) = try await opened()
        let rows = (0..<21).map { message("q\($0)", "hello", at: Int64($0)) }
        try await publish(rows, model, room)
        for number in 0..<20 { XCTAssertEqual(model.quote("q\(number)"), .added) }
        XCTAssertEqual(model.quote("q20"), .full)
        XCTAssertEqual(try said(), L10n.mobile_composer_quote_limit(count: 20))
        XCTAssertEqual(model.writing.composer.quotes.count, 20)
    }

    /// Between the opening of the menu and the choice.
    func testAMessageThatWasDeletedMeanwhile() async throws {
        let (model, room) = try await opened(message("a", "hello"), message("b", "hello"))
        // Without a turn: the page still shows them.
        try room.publish(
            Records.timeline([Records.message("a", body: .removed)], version: room.snapshot().version + 1))
        try await waitUntil("known") { model.newest?.rows.count == 1 }
        for id in ["a", "b"] {
            XCTAssertNil(model.quote(id))
            XCTAssertEqual(try said(), L10n.mobile_refusal_message_gone)
            XCTAssertTrue(model.copy(id) == nil)
            XCTAssertEqual(try said(), L10n.mobile_refusal_message_gone)
        }
        XCTAssertTrue(model.writing.composer.quotes.isEmpty)
    }

    /// The timeline has begun anew with its newest page: what the menu was opened on is only not loaded any more.
    func testAMessageThatIsNotLoadedAnyMore() async throws {
        let (model, room) = try await opened(message("a", "hello"), message("b", "hello", at: 9000), more: true)
        for epoch in [UInt64(1), 2] {
            let version = room.snapshot().version + 1
            try room.publish(
                Records.timeline(
                    [message("b", "hello", at: 9000)], epoch: epoch, more: true, version: version, from: 9000))
            try await waitUntil("drawn") { model.newest?.version == version && model.view.epoch == epoch }
            try await waitUntil("its line has gone") { !model.view.lines.contains { $0.id == "m:a" } }
            XCTAssertFalse(model.isDeleted("a", atMs: 5000))
            XCTAssertTrue(model.copy("a", atMs: 5000) == nil)
            model.selectText("a", atMs: 5000)
            XCTAssertNil(model.selecting)
            XCTAssertNil(app.messages.current)
            XCTAssertEqual(model.quote("a", atMs: 5000), .added)
            XCTAssertNil(app.messages.current)
            let quote = try XCTUnwrap(model.writing.composer.quotes.first)
            XCTAssertTrue(quote == Quote(id: "a", atMs: 5000, words: nil))
            model.writing.composer.removeQuote("a")
            // Everything later than 9000 is loaded, and it is not there.
            XCTAssertTrue(model.isDeleted("c", atMs: 9500))
            XCTAssertNil(model.quote("c", atMs: 9500))
            XCTAssertEqual(try said(), L10n.mobile_refusal_message_gone)
            XCTAssertTrue(model.copy("c", atMs: 9500) == nil)
            XCTAssertEqual(try said(), L10n.mobile_refusal_message_gone)
        }
        // Before the first page nothing is known.
        try room.publish(Records.timeline([], epoch: 3, loaded: false, version: 90))
        try await waitUntil("held") { model.isHeld || model.newest?.epoch == 3 }
        XCTAssertFalse(model.isDeleted("a", atMs: 5000))
    }

    func testNothingIsQuotedWhereNobodyWrites() async throws {
        let (model, room) = try await opened(message("a", "hello"))
        try await publish([message("a", "hello")], encrypted: true, model, room)
        XCTAssertNil(model.quote("a"))
        XCTAssertNil(app.messages.current)
        XCTAssertTrue(model.copy("a")?.words == "hello")
        XCTAssertTrue(model.copy("nosuch") == nil)
    }

    /// After a new start: once their rows are there, also those that a page brings.
    func testABarWithoutWordsGetsThemFromTheRows() async throws {
        let (model, room) = try await opened(message("a", "hello"), more: true)
        let composer = model.writing.composer
        composer.restore(
            Written(text: "", quotes: ["a", "z"].map { Quote(id: $0, atMs: RowRecords.at, words: nil) }))
        XCTAssertTrue(composer.quotes[0].words?.excerpt == "hello")
        XCTAssertNil(composer.quotes[1].words)
        XCTAssertTrue(model.name(of: composer.quotes[1]) != L10n.room_composer_format_quote, "it has its time")
        try await publish([message("z", "older"), message("a", "hello")], model, room)
        try await waitUntil("its words") { composer.quotes[1].words?.excerpt == "older" }
        XCTAssertTrue(model.name(of: composer.quotes[1]) == L10n.room_composer_quoting(user: "Leo"))
    }

    /// The words under a cover go neither to the pasteboard nor into a bar.
    func testACopyOfACoveredSpoiler() async throws {
        let body = RowRecords.rich(
            RowRecords.block(.paragraph, RowRecords.span("it was "), RowRecords.span("the butler", spoiler: true)))
        let (model, _) = try await opened(Records.message("s", at: 5000, body: body))
        XCTAssertTrue(model.copy("s") == nil, "not while something is covered")
        XCTAssertEqual(model.quote("s"), .added)
        XCTAssertTrue(model.writing.composer.quotes[0].words?.excerpt?.contains("butler") == false)
        model.openSpoilers(of: "s")
        try await waitUntil("uncovered") { model.view.lines.contains { $0.opensSpoilers } }
        XCTAssertTrue(model.copy("s")?.words == "it was the butler")
    }

    /// Whoever copies knows whether the copy may go to the person's other devices.
    func testACopySaysWhereItMayGo() async throws {
        let (model, _) = try await opened(
            RowRecords.row(RowRecords.rich(RowRecords.block(.paragraph, RowRecords.span("hello")), cut: true)))
        let plain = try XCTUnwrap(model.copy("m"))
        XCTAssertFalse(plain.staysHere)
        XCTAssertTrue(plain.isCut)
        XCTAssertTrue(plain.author == "Bob" && plain.words == "hello")
        for mark in [EncryptedMark.decrypted, .decryptedPlaintextEdited] {
            leave()
            let (model, _) = try await opened(RowRecords.row(encrypted: mark))
            let text = try XCTUnwrap(model.copy("m"))
            XCTAssertTrue(text.staysHere)
            XCTAssertFalse(text.isCut)
        }
    }

    func testTheTextOfASystemLineHasNoAuthor() async throws {
        let (model, _) = try await opened(Records.message("a", text: "Leo has joined"))
        XCTAssertTrue(model.copy("a")?.author == "")
    }

    /// The page of "Select text…" stays as it was opened, for as long as its message is there.
    func testThePageOfATextGoesWithItsMessage() async throws {
        let (model, room) = try await opened(message("a", "hello"), message("b", "it"))
        func publish(
            _ rows: [MessageRow], epoch: UInt64 = 1, more: Bool = false, loaded: Bool = true, from: Int64? = nil
        )
            async throws
        {
            let version = room.snapshot().version + 1
            try room.publish(
                Records.timeline(rows, epoch: epoch, more: more, loaded: loaded, version: version, from: from))
            try await waitUntil("taken") { model.newest?.version == version || model.isHeld }
        }
        model.selectText("a")
        let text = try XCTUnwrap(model.selecting)
        try await publish([message("a", "another"), message("b", "it"), message("c", "new")])
        XCTAssertTrue(model.selecting == text, "edited, and another came")
        try await publish([], epoch: 2, loaded: false)
        XCTAssertTrue(model.selecting == text, "the timeline begins anew")
        try await publish([message("c", "new", at: 9000)], epoch: 2, more: true, from: 9000)
        XCTAssertTrue(model.selecting == text, "it is older than what is loaded")
        try await publish([message("c", "new", at: 9000)], epoch: 2, more: true, from: 4000)
        XCTAssertNil(model.selecting, "it is not there")
        try await publish([message("a", "hello"), message("b", "it")], epoch: 2)
        try await waitUntil("drawn") { model.isDrawn([message("a", "hello"), message("b", "it")]) }
        model.selectText("a")
        XCTAssertNotNil(model.selecting)
        try await publish([Records.message("a", at: 5000, body: .removed), message("b", "it")], epoch: 2)
        XCTAssertNil(model.selecting, "a removed one can stay as a row")
        model.selectText("b")
        XCTAssertNotNil(model.selecting)
        model.closeOver()
        XCTAssertNil(model.selecting)
        XCTAssertNil(app.messages.current)
        model.selectText("b")
        model.selectText("nosuch")
        XCTAssertNil(model.selecting, "the text of an earlier choice")
        XCTAssertEqual(app.messages.current?.text, L10n.mobile_refusal_message_gone)
    }

    func testThePageOfATextGoesWithTheRoom() async throws {
        let (left, _) = try await opened(message("a", "hello"))
        left.selectText("a")
        XCTAssertNotNil(left.selecting)
        leave()
        try await waitUntil("left") { left.selecting == nil }
        for reason in [RoomClosedReason.gone, .signedOut] {
            let (model, room) = try await opened(message("a", "hello"))
            model.selectText("a")
            XCTAssertNotNil(model.selecting)
            try room.end(reason)
            try await waitUntil("closed") { model.selecting == nil }
            leave()
        }
    }

    /// The words of an ignored person stand nowhere before their message is shown.
    func testAnIgnoredAuthorHasAName() async throws {
        let row = RowRecords.row(collapsed: .ignoredAuthor)
        let (model, _) = try await opened(row)
        let composer = model.writing.composer
        composer.restore(Written(text: "", quotes: [Quote(id: "m", atMs: nil, words: nil)]))
        XCTAssertTrue(composer.quotes[0].words == QuoteWords(author: "Bob", excerpt: nil))
        XCTAssertNil(model.quote("m"))
        XCTAssertTrue(model.copy("m") == nil)
        model.showAnyway("m")
        try await waitUntil("its words") { composer.quotes[0].words?.excerpt == "hello" }
        XCTAssertEqual(model.quote("m"), .there)
        XCTAssertTrue(model.copy("m")?.words == "hello")
    }

    /// The pages are told of a timeline when the model has it, and not while another one is held.
    func testAPageOfTheRoomBringsTheMessageThatIsQuoted() async throws {
        let (model, room) = try await opened(message("a", "hello"), more: true)
        let gate = Gate()
        let version = room.snapshot().version
        room.onOlder(
            [
                Records.timeline([message("y", "x"), message("a", "hello")], more: true, version: version + 1),
                Records.timeline(
                    [message("z", "x"), message("y", "x"), message("a", "hello")], more: true, version: version + 2),
            ], at: gate)
        let composer = model.writing.composer
        composer.restore(Written(text: "yes", quotes: [Quote(id: "z", atMs: nil, words: nil)]))
        let before = room.count("older")
        composer.send("yes", base: composer.version, seen: ["z"])
        XCTAssertEqual(composer.state, .loading)
        gate.open()
        try await waitUntil("sent") { composer.sent == 1 }
        XCTAssertEqual(room.count("older") - before, 2)
        XCTAssertEqual(room.quotes, [["z"]])
    }

    /// The page and the answer that it came: whichever is first.
    func testAWaitingTimelineIsTheOneThatTheModelHas() async throws {
        let (model, room) = try await opened(message("a", "hello"), more: true)
        let composer = model.writing.composer
        // The first page of a new start is not there yet.
        try room.publish(Records.timeline([], epoch: 2, loaded: false, version: 50))
        try await waitUntil("held") { model.isHeld || model.newest?.epoch == 2 }
        composer.restore(Written(text: "yes", quotes: [Quote(id: "a", atMs: nil, words: nil)]))
        composer.send("yes", base: composer.version, seen: ["a"])
        XCTAssertEqual(composer.state, .loading)
        try await quietWindow(0.05)
        XCTAssertEqual(room.count("older"), 0)
        try room.publish(Records.timeline([message("a", "hello")], epoch: 2, version: 51))
        try await waitUntil("sent", timeout: 5) { composer.sent == 1 }
        XCTAssertEqual(room.count("older"), 0)
        XCTAssertEqual(room.quotes, [["a"]])
    }

    /// The core has begun anew, and the timeline that says so is still on its way to the main actor: the old one, which
    /// has the message, does not count.
    func testATapBeforeTheNewTimelineIsKnown() async throws {
        let (model, room) = try await opened(message("a", "hello"), more: true)
        let composer = model.writing.composer
        XCTAssertEqual(model.quote("a"), .added)
        composer.typed("yes", base: composer.version)
        room.set(Records.timeline([], epoch: 2, loaded: false, version: 50))
        composer.send("yes", base: composer.version, seen: ["a"])
        try await quietWindow(0.05)
        XCTAssertEqual(composer.state, .loading)
        XCTAssertNil(composer.error)
        try room.publish(room.snapshot())
        try await quietWindow(0.05)
        XCTAssertEqual(composer.state, .loading)
        XCTAssertEqual(room.count("send"), 0)
        try room.publish(Records.timeline([message("a", "hello")], epoch: 2, version: 51))
        try await waitUntil("sent") { composer.sent == 1 }
        XCTAssertEqual(room.quotes, [["a"]])
        XCTAssertEqual(room.count("older"), 0)
    }

    /// The same without a new beginning: the first page has come after all and has taken the place of the saved rows.
    func testATapBeforeTheFirstPageIsKnown() async throws {
        let (model, room) = try await opened()
        let composer = model.writing.composer
        try room.publish(
            Records.timeline(
                [message("a", "hello")], more: true, loaded: false, error: ErrorInfo(kind: .network, reason: nil),
                saved: true, version: 20))
        try await waitUntil("the saved row") { model.newest?.version == 20 && model.isDrawn([message("a", "hello")]) }
        XCTAssertEqual(model.quote("a"), .added)
        composer.typed("yes", base: composer.version)
        let first = message("m", "it", at: 9000)
        room.set(Records.timeline([first], more: true, version: 21, from: 9000))
        let gate = Gate()
        gate.open()
        room.onOlder([Records.timeline([message("a", "hello"), first], more: true, version: 22)], at: gate)
        composer.send("yes", base: composer.version, seen: ["a"])
        try await quietWindow(0.05)
        XCTAssertEqual(composer.state, .loading)
        XCTAssertNil(composer.error)
        XCTAssertEqual(room.count("send"), 0)
        try room.publish(room.snapshot())
        try await waitUntil("sent") { composer.sent == 1 }
        XCTAssertEqual(room.quotes, [["a"]])
        XCTAssertEqual(room.count("older"), 1)
    }

    /// "Cancel" with more pages to come.
    func testNoPageIsAskedForAfterCancel() async throws {
        let (model, room) = try await opened(message("a", "hello"), more: true)
        let gate = Gate()
        let version = room.snapshot().version
        room.onOlder(
            (1...6).map { count in
                let rows = (0..<count).map { message("p\($0)", "x", at: Int64($0)) } + [message("a", "hello")]
                return Records.timeline(rows, more: true, version: version + UInt64(count))
            }, at: gate)
        let composer = model.writing.composer
        composer.restore(Written(text: "yes", quotes: [Quote(id: "z", atMs: nil, words: nil)]))
        composer.send("yes", base: composer.version, seen: ["z"])
        try await waitUntil("asked") { room.count("older") == 1 }
        composer.stopLoading()
        gate.open()
        try await waitUntil("the page") { model.newest?.rows.count ?? 0 > 1 }
        try await quietWindow(0.2)
        XCTAssertEqual(room.count("older"), 1)
        XCTAssertEqual(room.count("send"), 0)
        XCTAssertTrue(composer.text == "yes")
        XCTAssertEqual(composer.quotes.map(\.id), ["z"])
    }

    /// The room was left while the pages of its message loaded: nothing goes out, and it is said once.
    func testLeavingWhilePagesLoad() async throws {
        let (model, room) = try await opened(message("a", "hello"), more: true)
        let gate = Gate()
        room.onOlder([], at: gate)
        let composer = model.writing.composer
        composer.restore(Written(text: "yes", quotes: [Quote(id: "z", atMs: nil, words: nil)]))
        composer.send("yes", base: composer.version, seen: ["z"])
        XCTAssertEqual(composer.state, .loading)
        leave()
        XCTAssertNotEqual(composer.state, .loading)
        try await waitUntil("told") { app.messages.current != nil }
        XCTAssertEqual(try said(), L10n.mobile_room_left_not_sent(room: "Lounge (Server a)"))
        gate.open()
        try await waitUntil("let go of") { room.count("detach") == 1 }
        XCTAssertEqual(room.count("send"), 0)
        XCTAssertTrue(composer.text == "yes")
        XCTAssertEqual(composer.quotes.map(\.id), ["z"])
        XCTAssertNil(app.messages.current)
    }

    /// The menu is no page over the list: the room stays shown.
    func testTheMenuEndsTheWaysAndHidesNothing() async throws {
        let (model, room) = try await opened(message("a", "hello"))
        let list = ScreenList(model)
        try await list.stand()
        let number = model.reading.moves()
        model.reading.menu(isOpen: true)
        model.reading.moved(number)
        let before = room.calls.count
        let version = room.snapshot().version + 1
        try room.publish(Records.timeline([message("a", "hello"), message("b", "new")], version: version))
        try await waitUntil("drawn") { model.view.lines.contains { $0.id == "m:b" } }
        list.toEnd()
        list.lay()
        XCTAssertEqual(Array(room.calls[before...]), [])
        model.reading.menu(isOpen: false)
        XCTAssertEqual(Array(room.calls[before...]), ["renewed"])
        try await list.stand()
        XCTAssertEqual(room.count("hidden"), 0)
        XCTAssertTrue(room.calls[before...].contains("shown b"))
    }
}

extension RoomModel {
    fileprivate func isDrawn(_ rows: [MessageRow]) -> Bool {
        view.lines.filter(\.isMessage).map { TimelineLines.message(ofLine: $0.id) } == rows.map(\.id)
    }
}
