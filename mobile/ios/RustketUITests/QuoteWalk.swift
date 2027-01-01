import XCTest

/// Pass 22: the menu of a message, and quotes. Each test starts by itself on a server of its own; where something is
/// sent, its end compares what the server has.
final class QuoteWalk: WalkCase {
    private static let long = "demo-long"
    private static let planning = "release-planning"
    private static let blocks = "demo-blocks"

    @MainActor
    override func setUp() async throws {
        continueAfterFailure = true
        XCUIDevice.shared.orientation = .portrait
    }

    override func tearDown() { Walk.end() }

    /// The app draws its animations: the frames are those that a person sees.
    @MainActor
    private func enter(
        _ rid: String = long, _ name: String = planning, state: String? = nil
    ) async throws -> (Walk, Mock.Server) {
        let walk = try Walk(self)
        walk.isAnimated = true
        let server = try await walk.enterReading(state: state)
        try await walk.openRoom(rid, name)
        try await walk.need(walk.field, "composer.field")
        try await walk.needPageRest()
        return (walk, server)
    }

    /// The first line of a message, as its bar has it.
    @MainActor
    private func beginning(_ id: String, _ walk: Walk, _ server: Mock.Server, in rid: String = long) async throws
        -> String
    {
        let all = try await walk.mock.messages(server, in: rid)
        let text = try XCTUnwrap(all.first { $0.id == id }, "the server does not have \(id)").text
        return String(text.prefix { $0 != "\n" })
    }

    /// The menu of a message of somebody else there.
    private static let ofOthers: [Walk.Choice] = [
        .thread, .quote, .copy, .select, .link, .star, .unread, .follow, .report, .reportUser,
    ]

    private static func id(_ number: Int) -> String { "demo-long-h\(number)" }

    // Quote and send

    /// In the middle of the messages with the keyboard open: no line moves for the menu, the bar and the keyboard that
    /// goes and comes back, and the room is never taken for hidden.
    @MainActor
    func testQuoteAndSend() async throws {
        let (walk, server) = try await enter()
        let (id, line) = (Self.id(381), Walk.message(381))
        let words = try await beginning(id, walk, server)
        try await walk.bring(line, to: 60...260)
        try await walk.openField()
        let mark = try await walk.needPageRest()
        try await walk.openMenu(line)
        XCTAssertEqual(try walk.choices(), Self.ofOthers, "the choices")
        try await walk.shoot("quote-01-menu", audited: true)
        try await walk.choose(.quote)
        try await walk.needBars(1)
        try await walk.need("the keyboard does not come back") { walk.keyboard != nil }
        try await walk.needPageRest()
        // The end of a menu is told about a second after it.
        try await Task.sleep(nanoseconds: 1_500_000_000)
        let seen = try walk.seen(since: mark)
        walk.expectStill(seen, after: "a message was quoted")
        try walk.expectNeverHidden(seen, "a message was quoted")
        let said = walk.bar(1).label
        XCTAssertTrue(said.contains(try walk.words("room_composer.quoting", ["user": "Priya Raman"])), "whose it is")
        XCTAssertTrue(said.contains(words), "the bar does not have the beginning of the message")
        try await walk.shoot("quote-02-bar")

        let text = "I can do that today."
        try await walk.write(text)
        let sent = try await walk.send(text)
        XCTAssertEqual(walk.bars, 0, "a bar is left")
        try await walk.needSent(sent)
        let row = walk.element("row.\(sent)")
        try await walk.need("no card of the quote in the row") { row.label.contains(words) }
        try await walk.needPageRest()
        try walk.expectAtBottom("m:\(sent)")
        try await walk.shoot("quote-03-sent")
        try await walk.expectServer(
            server, Self.long, [(Walk.quoting([id], in: Self.planning, of: server, text), true)])
    }

    // Several

    /// In the order in which they were chosen. One whose message is deleted holds up the message, which stays with its
    /// quotes until that one is removed.
    @MainActor
    func testSeveral() async throws {
        let (walk, server) = try await enter()
        // The keyboard comes with each quote and leaves too little room for the next message.
        for number in [398, 400, 397, 399] {
            try await walk.quote(Walk.message(number))
            try await walk.needWritable()
            try await walk.closeKeyboardByButton()
        }
        try await walk.shoot("several-01-four")
        try await walk.removeQuote(2)
        // One bar goes, also without the wait after a tap: that one is held by `RoomQuoteBarsTests`.
        let (button, fingers) = (walk.button("composer.quote.2.remove"), walk.fingers.count)
        button.doubleTap()
        try await walk.need("two quick taps remove nothing") { walk.bars < 3 }
        try await Task.sleep(nanoseconds: 1_000_000_000)
        XCTAssertEqual(walk.fingers.count, fingers + 2, "the fingers of two quick taps")
        XCTAssertEqual(walk.bars, 2, "two quick taps on a button")
        try await walk.needPageRest()
        try await walk.quote(Walk.message(396))
        try await walk.needWritable()
        try await walk.closeKeyboardByButton()
        // 398, 399, 396.
        try await walk.shoot("several-02-three")

        let gone = Self.id(399)
        try await walk.mock.delete(server, gone, in: Self.long)
        try await walk.need("the deleted message stays") { !walk.element("row.\(gone)").exists }
        let text = "Then we start with these two."
        try await walk.openField()
        try await walk.write(text)
        let asked = try await walk.pages(server)
        try await walk.touch(walk.button("composer.send"), "composer.send")
        try await walk.needLine(try walk.words("mobile.composer.quote_unavailable"))
        XCTAssertTrue(walk.typed == text, "the text does not stay")
        try await walk.needBars(3)
        let isGone = try walk.words("mobile.refusal.message_gone")
        XCTAssertEqual(
            (1...3).map { walk.bar($0).label.contains(isGone) }, [false, true, false], "which one is said to be gone")
        try await walk.shoot("several-03-gone")
        let more = try await walk.pages(server) - asked
        XCTAssertEqual(more, 0, "pages asked for a message that is gone")

        try await walk.removeQuote(2)
        try await walk.need("the error stays") { !walk.element("composer.line").exists }
        XCTAssertTrue(walk.typed == text, "the text goes with a quote")
        try await walk.needSent(try await walk.send(text))
        XCTAssertEqual(walk.bars, 0, "a bar is left")
        try await walk.shoot("several-04-sent")
        let whole = Walk.quoting([Self.id(398), Self.id(396)], in: Self.planning, of: server, text)
        try await walk.expectServer(server, Self.long, [(whole, true)])
    }

    // Waiting and "Cancel"

    /// The app ends with a quote over the field. Its message is above the first page then: "Send" waits for it.
    @MainActor
    func testWaitingAndCancel() async throws {
        let state = Walk.freshState()
        let (walk, server) = try await enter(state: state)
        let (id, line, text) = (Self.id(349), Walk.message(349), "Is this still open?")
        try await walk.bring(line, to: 60...400)
        try await walk.quote(line)
        try await walk.openField()
        try await walk.write(text)
        try await walk.goBack()
        try await walk.endInBackground(server)
        walk.launch(state: state)
        try await walk.needRoomsTitle()
        try await walk.needLiveRooms()
        try await walk.openRoom(Self.long, Self.planning)
        try await walk.need(walk.field, "composer.field")
        try await walk.needBars(1)
        XCTAssertTrue(walk.typed == text, "the text is not there after a new start")
        let when = try walk.beginning("mobile.room.quote_at")
        XCTAssertTrue(walk.bar(1).label.hasPrefix(when), "a bar without its row says more than when it was")
        try await walk.expectNoKeyboard(after: "a room with a quote was opened")
        try await walk.shoot("waiting-01-back")

        try await walk.mock.answer(server, on: .history, how: .hold)
        try await walk.touch(walk.button("composer.send"), "composer.send")
        let loading = try walk.words("mobile.composer.quote_loading")
        try await walk.needLine(loading)
        try await walk.need(walk.button("composer.cancel"), "composer.cancel")
        XCTAssertEqual(walk.button("composer.send").value as? String, loading, "what \"Send\" waits for")
        XCTAssertTrue(walk.typed == text, "the text does not stay while a page loads")
        try await walk.shoot("waiting-02-loading", audited: true, still: false)
        try await walk.touch(walk.button("composer.cancel"), "composer.cancel")
        try await walk.need("the line stays after \"Cancel\"") { !walk.element("composer.line").exists }
        XCTAssertTrue(walk.typed == text, "the text goes with \"Cancel\"")
        try await walk.needBars(1)
        try await walk.shoot("waiting-03-cancelled")

        // What was asked for comes now, and nothing goes out for it.
        try await walk.mock.answer(server, on: .history, how: .ok)
        try await walk.expectServer(server, Self.long, [])
        try await walk.needBars(1)
        try await walk.needSent(try await walk.send(text))
        XCTAssertEqual(walk.bars, 0, "a bar is left")
        try await walk.shoot("waiting-04-sent")
        try await walk.expectServer(
            server, Self.long, [(Walk.quoting([id], in: Self.planning, of: server, text), true)])
    }

    // The menu and nothing else

    /// A long press on what a tap acts on opens the menu, and nothing else happens; a tap does what it did.
    @MainActor
    func testMenuOnly() async throws {
        let (walk, server) = try await enter(Self.blocks, "formatting")
        try await walk.mock.answer(server, on: .send, how: .refused)
        try await walk.openField()
        try await walk.write("Who has the list?")
        let failed = try await walk.send("Who has the list?")
        try await walk.needFailed(failed, maybeSent: false)
        try await walk.closeKeyboardByButton()
        let discard = walk.button("row.\(failed).discard")
        try await press(walk, server, "m:\(failed)", "\"Discard\"", [.copy, .select]) { discard.frame.center }
        try await walk.needFailed(failed, maybeSent: false)
        try await walk.touch(discard, "row.discard")
        try await walk.need("the discarded message stays") { !walk.element("row.\(failed)").exists }

        let spoiler = "demo-blocks-spoiler"
        let covered = try walk.words("mobile.room.spoiler")
        try await walk.bring("m:\(spoiler)", to: 40...400)
        let row = walk.element("row.\(spoiler)")
        // To copy the text would tell what is covered.
        try await press(
            walk, server, "m:\(spoiler)", "a spoiler",
            [.thread, .quote, .link, .star, .unread, .follow, .report, .reportUser]
        ) {
            CGPoint(x: row.frame.maxX - 8, y: row.frame.maxY - 6)
        }
        XCTAssertTrue(row.label.contains(covered), "a long press uncovers a spoiler")
        XCTAssertFalse(row.label.contains("the gardener"), "a long press tells what is covered")
        tap(walk, CGPoint(x: row.frame.maxX - 8, y: row.frame.maxY - 6))
        try await walk.need("a tap does not uncover the spoiler") { row.label.contains("the gardener") }

        let links = "demo-blocks-links"
        try await walk.bring("m:\(links)", to: 40...300)
        let link = try walk.link(in: "row.\(links)", to: "/channel/release-planning?msg=demo-long-h200")
        try await press(walk, server, "m:\(links)", "a link", Self.ofOthers) { link.frame.center }
        try await leads(walk, to: Walk.message(200)) { link.frame.center }

        let reply = "demo-blocks-reply"
        try await walk.bring("m:\(reply)", to: 40...300, older: false)
        let quoted = walk.element("row.\(reply)").descendants(matching: .any)
            .matching(NSPredicate(format: "label CONTAINS %@", "Shall we close the list today?"))
        func card() -> CGPoint {
            quoted.allElementsBoundByIndex.map(\.frame).min { $0.height < $1.height }?.center ?? .zero
        }
        // One's own, too old to delete.
        try await press(
            walk, server, "m:\(reply)", "the card of a quote",
            [.thread, .quote, .copy, .select, .link, .edit, .star, .follow],
            at: card)
        try await leads(walk, to: Walk.message(280), at: card)
        try await walk.expectServer(server, Self.blocks, [("Who has the list?", false)])
    }

    @MainActor
    private func tap(_ walk: Walk, _ point: CGPoint) {
        walk.app.windows.firstMatch.coordinate(withNormalizedOffset: .zero)
            .withOffset(CGVector(dx: point.x, dy: point.y)).tap()
    }

    @MainActor
    private func press(
        _ walk: Walk, _ server: Mock.Server, _ line: String, _ what: String, _ choices: [Walk.Choice],
        at point: @MainActor () -> CGPoint
    ) async throws {
        let mark = try await walk.needPageRest()
        let asked = try await lookedFor(walk, server)
        try await walk.openMenu(line, at: point())
        XCTAssertEqual(try walk.choices(), choices, "the choices on \(what)")
        // What the end of a tap does would come by now.
        try await Task.sleep(nanoseconds: 1_000_000_000)
        let name = what.filter { $0.isLetter || $0 == " " }.replacing(" ", with: "-")
        try await walk.shoot("only-\(name)", audited: true)
        try await walk.closeMenu()
        try await Task.sleep(nanoseconds: 1_000_000_000)
        XCTAssertEqual(walk.app.state, .runningForeground, "a long press on \(what) leaves the app")
        XCTAssertEqual(walk.element("room.title").label, "formatting", "a long press on \(what) leaves the room")
        let now = try await lookedFor(walk, server)
        XCTAssertEqual(now, asked, "a long press on \(what) looks for a message")
        let seen = try walk.seen(since: mark)
        walk.expectStill(seen, after: "a long press on \(what)")
        try walk.expectNeverHidden(seen, "a long press on \(what)")
    }

    @MainActor
    private func lookedFor(_ walk: Walk, _ server: Mock.Server) async throws -> Int {
        try await walk.mock.asked(server).filter { $0.path == "/api/v1/chat.getMessage" }.count
    }

    /// A tap goes to the message of another room, and back.
    @MainActor
    private func leads(_ walk: Walk, to line: String, at point: @MainActor () -> CGPoint) async throws {
        try await walk.needPageRest()
        tap(walk, point())
        try await walk.needPlace(Self.planning)
        try await walk.need("\(line) is not there") { (try? walk.frame.line(line)) != nil }
        walk.app.navigationBars.buttons.firstMatch.tap()
        try await walk.needPlace("formatting")
        try await walk.needPageRest()
    }

    // Copy and select

    private static let links = """
        docs.example.org (example.com) is a named link
        https://example.org/handbook
        Write to the team
        A message of release-planning
        A message of guests
        A message of leads
        A message that is not there
        """

    @MainActor
    func testCopyAndSelect() async throws {
        let (walk, server) = try await enter(Self.blocks, "formatting")
        let line = "m:demo-blocks-links"
        try await walk.bring(line, to: 40...300)
        try await walk.openMenu(line)
        try await walk.choose(.copy)
        try await walk.openField()
        let copied = try await walk.paste()
        XCTAssertTrue(copied == Self.links, "\"Copy text\" copies something else")
        try await walk.shoot("copy-01-pasted")
        try await walk.emptyField()
        try await walk.closeKeyboardByButton()

        try await walk.bring(line, to: 40...300)
        let mark = try await walk.needPageRest()
        try await walk.openTextPage(line)
        XCTAssertTrue(walk.textPage.value as? String == Self.links, "the page has another text")
        // A link is words there: the middle of the first one.
        let top = try XCTUnwrap(walk.app.navigationBars.allElementsBoundByIndex.map(\.frame.maxY).max())
        let word = CGPoint(x: 60, y: top + 26)
        tap(walk, word)
        try await Task.sleep(nanoseconds: 1_000_000_000)
        XCTAssertEqual(walk.app.state, .runningForeground, "a link on the page leads out")
        XCTAssertTrue(walk.textPage.exists, "a tap on a link closes the page")
        walk.app.windows.firstMatch.coordinate(withNormalizedOffset: .zero)
            .withOffset(CGVector(dx: word.x, dy: word.y)).press(forDuration: 1)
        let copy = walk.app.menuItems["Copy"].firstMatch
        try await walk.need(copy, "the system's \"Copy\"")
        try await walk.shootSystem("select-02-word")
        copy.tap()
        try await walk.need("the system's menu stays") { !copy.exists }
        try await walk.closeTextPage()
        walk.expectStill(try walk.seen(since: mark), after: "the page of a text")
        XCTAssertEqual(walk.element("room.title").label, "formatting")
        // The audit changes the text size, and with it the list under the page.
        try await walk.openTextPage(line)
        try await walk.shoot("select-01-page")
        try await walk.closeTextPage()
        try await walk.shoot("select-03-closed")
        try await walk.openField()
        let part = try await walk.paste()
        XCTAssertTrue(["docs", "example", "docs.example.org"].contains(part), "not one word was selected")
        try await walk.expectServer(server, Self.blocks, [])
    }

    // The menu goes with its list

    /// A link from outside puts another room in the place of this one, and later this one goes: each time with a menu
    /// open over it. What comes after the first is read again.
    @MainActor
    func testTheMenuGoesWithItsRoom() async throws {
        let quiet = "demo-quiet"
        let (walk, server) = try await enter(quiet, "quiet-corner")
        try await walk.openMenu("m:demo-quiet-h004")
        try walk.openLink(to: "path=channel/standup", of: server)
        try await walk.needPlace("standup")
        try await walk.needMenuGone()
        try await walk.shoot("goes-01-link", audited: true)
        try await walk.needRead(server, "demo-short")
        try await walk.goBack()
        try await walk.openRoom(quiet, "quiet-corner")
        let mark = try await walk.needPageRest()
        let new = "m:\(try await walk.mock.message(server, in: quiet, from: "leo", "Is anybody there?"))"
        let read = try await walk.needRead(server, quiet, after: 1)
        try walk.expectSeen(new, before: read, since: mark)

        try await walk.needPageRest()
        try await walk.openMenu("m:demo-quiet-h004")
        try await walk.mock.remove(server, quiet)
        try await walk.need("the page stays under a menu") {
            walk.element("rooms.title").exists && !walk.element("room.title").exists
        }
        XCTAssertEqual(try walk.choices(), [], "the menu stays without its room")
        try await walk.shoot("goes-02-room", audited: true)
        try await walk.expectOnlyRead(server, ["demo-short", quiet])
    }

    // For the eye

    /// Six messages of two people, one of them with a quote of another.
    @MainActor
    func testTheTalk() async throws {
        let room = "demo-empty"
        let (walk, server) = try await enter(room, "new-room")
        func says(_ user: String, _ text: String) async throws -> String {
            let id = try await walk.mock.message(server, in: room, from: user, text)
            try await walk.need("a message does not come") { walk.element("row.\(id)").exists }
            return id
        }
        let first = try await says("leo", "The shelves come on Friday, between nine and eleven. Can you let them in?")
        _ = try await says("maya", "I am in the office from eight.")
        _ = try await says("leo", "And who carries the boxes upstairs?")
        try await walk.quote("m:\(first)")
        try await walk.openField()
        try await walk.write("Yes, I will be at the door.")
        let answer = try await walk.send("Yes, I will be at the door.")
        try await walk.needSent(answer)
        _ = try await says("leo", "Perfect, thank you.")
        _ = try await says("maya", "See you on Friday.")
        try await walk.closeKeyboardByButton()
        try await walk.shoot("talk-01")
        XCTAssertEqual(try walk.frame.messages.count, 6, "the messages on screen")
    }
}

extension CGRect {
    var center: CGPoint { CGPoint(x: midX, y: midY) }
}
