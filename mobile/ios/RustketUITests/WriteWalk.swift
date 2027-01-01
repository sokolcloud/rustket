import QuartzCore
import XCTest

/// Pass 18: writing in a room. Each test starts by itself on a server of its own, and at its end the server has what
/// the person sent, message by message, and nothing else.
final class WriteWalk: WalkCase {
    private static let quiet = "demo-quiet"
    private static let five =
        "The shelves are here.\nThe lamps too.\nThe chairs come later.\nWe begin at nine.\nSee you there."

    @MainActor
    override func setUp() async throws {
        continueAfterFailure = true
        XCUIDevice.shared.orientation = .portrait
    }

    /// The app draws its animations: the frames are those that a person sees.
    @MainActor
    private func enter(_ rid: String = quiet, _ name: String = "quiet-corner") async throws -> (Walk, Mock.Server) {
        let walk = try Walk(self)
        walk.isAnimated = true
        let server = try await walk.enterReading()
        try await walk.openRoom(rid, name)
        try await walk.need(walk.field, "composer.field")
        return (walk, server)
    }

    /// The newest message is whole in every frame: while the keyboard comes, goes by a finger or by its button, while a
    /// message goes and another comes, and while the field grows.
    @MainActor
    func testWriting() async throws {
        let (walk, server) = try await enter()
        var newest = "m:demo-quiet-h005"
        var mark = try await walk.needPageRest()
        try await walk.openField()
        try walk.expectNewestWhole(try walk.seen(since: mark), newest, "the keyboard comes")
        try await walk.shoot("writing-01-keyboard")

        try await walk.write("The key is under the mat.")
        let id = try await walk.send("The key is under the mat.")
        newest = "m:\(id)"
        try await walk.needSent(id)
        mark = try await walk.needPageRest()
        try walk.expectAtBottom(newest)

        let answer = "m:\(try await walk.mock.message(server, in: Self.quiet, from: "leo", "Thank you, I found it."))"
        try await walk.need("the answer does not come") { (try? walk.frame.line(answer)) != nil }
        try await walk.needPageRest()
        XCTAssertNotNil(walk.keyboard, "the keyboard goes when an answer comes")
        let came = try walk.seen(since: mark).drop { $0.line(answer) == nil }
        try walk.expectNewestWhole(Array(came), answer, "an answer comes")
        newest = answer
        // Before the audit, which changes the text size and leaves the field large for a moment.
        let height = walk.field.frame.height
        try await walk.shoot("writing-02-answer")

        mark = try await walk.needPageRest()
        try await walk.write(Self.five)
        try await walk.needPageRest()
        XCTAssertGreaterThan(walk.field.frame.height, height * 2, "the field does not grow")
        try walk.expectNewestWhole(try walk.seen(since: mark), newest, "five lines are typed")
        try await walk.shoot("writing-03-five")

        mark = try await walk.needPageRest()
        try await walk.pullKeyboardDown()
        try walk.expectPulled(try walk.seen(since: mark), newest)
        XCTAssertTrue(walk.typed == Self.five, "another text after the finger")
        try await walk.shoot("writing-04-closed")

        // The list went with the finger; back to its end.
        try await walk.pullToEnd()
        mark = try await walk.needPageRest()
        try await walk.openField()
        try walk.expectNewestWhole(try walk.seen(since: mark), newest, "the keyboard comes again")
        mark = try await walk.needPageRest()
        try await walk.closeKeyboardByButton()
        try walk.expectNewestWhole(try walk.seen(since: mark), newest, "the button closes the keyboard")
        XCTAssertTrue(walk.typed == Self.five, "another text after the button")
        // Without the keyboard it does not come by itself either.
        try await walk.needSent(try await walk.send("The shelves are here."))
        try await walk.expectServer(
            server, Self.quiet, [("The key is under the mat.", true), (Self.five, true)])
    }

    /// The phone is turned with the keyboard open, and back: field and buttons stand on the keyboard, the text stays, and
    /// upright the newest message is over them. Pass 20 has the audit of a turned phone.
    @MainActor
    func testTurnedWhileWriting() async throws {
        let (walk, _) = try await enter()
        try await walk.openField()
        try await walk.write("I can bring")
        try await walk.turn()
        try await walk.shootWriting("turned-01-keyboard", holds: "I can bring", audited: true)
        try walk.expectFieldOnScreen("turned-01-keyboard")
        try await walk.write(" the ladder.")
        try await walk.turn(to: .portrait)
        try await walk.shootWriting("turned-02-back", holds: "I can bring the ladder.", audited: true)
        try walk.expectFieldOnScreen("turned-02-back")
        try walk.expectAtBottom("m:demo-quiet-h005")
    }

    /// In the middle of the messages no line moves for the keyboard. "Send" leads to the newest one.
    @MainActor
    func testInTheMiddle() async throws {
        let (walk, server) = try await enter("demo-long", "release-planning")
        try await walk.bring(Walk.message(380), to: 60...300)
        var mark = try await walk.needPageRest()
        try await walk.openField()
        walk.expectStill(try walk.seen(since: mark), after: "the keyboard came in the middle")
        try await walk.write("I can bring the ladder.")
        walk.expectStill(try walk.seen(since: mark), after: "a text was typed in the middle")
        XCTAssertTrue(walk.button("button.newest").isHittable, "no way to the newest message over the field")
        try await walk.shoot("middle-01-open")
        mark = try await walk.needPageRest()
        let id = try await walk.send("I can bring the ladder.")
        try await walk.needSent(id)
        try await walk.needPageRest()
        try walk.expectAtBottom("m:\(id)")
        XCTAssertFalse(walk.button("button.newest").exists, "the button stays at the end")
        try await walk.shoot("middle-02-sent")
        try await walk.expectServer(server, "demo-long", [("I can bring the ladder.", true)])
    }

    /// While the first one is on its way "Send" waits and says so, and the second one goes out by a tap of its own.
    @MainActor
    func testOneAfterTheOther() async throws {
        let (walk, server) = try await enter()
        try await walk.mock.answer(server, on: .send, how: .hold)
        try await walk.openField()
        try await walk.write("The first box is full.")
        let first = try await walk.send("The first box is full.")
        try await walk.needSending(first)
        try await walk.write("The second one is empty.")
        let send = walk.button("composer.send")
        XCTAssertFalse(send.isEnabled, "\"Send\" is on while a message is on its way")
        let waits = try walk.words("mobile.composer.waits")
        XCTAssertEqual(send.value as? String, waits, "\"Send\" does not say what it waits for")
        try await walk.needLine(waits)
        send.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5)).tap()
        try await walk.shoot("order-01-waits", audited: true, still: false)
        XCTAssertTrue(walk.typed == "The second one is empty.", "the second text does not stay")

        try await walk.mock.answer(server, on: .send, how: .ok)
        try await walk.needSent(first)
        try await walk.need("the line stays") { !walk.element("composer.line").exists }
        XCTAssertTrue(walk.typed == "The second one is empty.", "the second text goes out by itself")
        let second = try await walk.send("The second one is empty.")
        try await walk.needSent(second)
        XCTAssertNotEqual(first, second)
        try await walk.expectServer(
            server, Self.quiet, [("The first box is full.", true), ("The second one is empty.", true)])
    }

    /// The answer of the server is lost. The app asks for the message and sends it again by itself, after a pause or by
    /// "Send now", and makes no second one.
    @MainActor
    func testLostAnswers() async throws {
        let (walk, server) = try await enter()
        try await walk.openField()
        // It never arrived, and the second try at once neither.
        try await walk.mock.answer(server, on: .send, how: .cut)
        try await walk.write("The door is open.")
        let cut = try await walk.send("The door is open.")
        try await walk.needWaiting(cut, "cache.waiting_retry")
        try await walk.shoot("lost-01-cut")
        try await walk.needNextTry(server, cut)
        try await walk.mock.answer(server, on: .send, how: .ok)
        try await walk.tapRetry(of: cut)
        try await walk.needSent(cut)

        // It is there, and nothing tells the app: it finds it.
        try await walk.mock.echo(server, .never)
        try await walk.mock.answer(server, on: .send, how: .lost)
        try await walk.write("The window is closed.")
        try await walk.needSent(try await walk.send("The window is closed."))
        try await walk.shoot("lost-02-sent")
        try await walk.expectServer(
            server, Self.quiet,
            [("The door is open.", false), ("The door is open.", true), ("The window is closed.", true)])
    }

    /// What the server refuses stands in the room with its reason until it is discarded; what is too long for it does
    /// not even leave the field.
    @MainActor
    func testRefused() async throws {
        let (walk, server) = try await enter()
        try await walk.openField()
        try await walk.mock.answer(server, on: .send, how: .refused)
        try await walk.write("Who has the list?")
        let refused = try await walk.send("Who has the list?")
        try await walk.needFailed(refused, maybeSent: false)
        try await walk.shoot("refused-01-row")
        try await walk.touch(walk.button("row.\(refused).discard"), "row.discard")
        try await walk.need("the discarded message stays") { !walk.element("row.\(refused)").exists }
        XCTAssertTrue(walk.typed.isEmpty, "the discarded text is in the field")
        try await walk.mock.answer(server, on: .send, how: .ok)

        try await walk.mock.longest(server, 30)
        // What the server tells after the setting comes after it.
        try await walk.needTyping(server, in: Self.quiet, "leo")
        let long = "This one has more words in it than the server wants to have."
        try await walk.write(long)
        walk.button("composer.send").tap()
        try await walk.needLine(try walk.words("room_composer.too_long", count: 30))
        XCTAssertTrue(walk.typed == long, "the refused text is not back in the field")
        XCTAssertFalse(walk.row(long).exists, "a row of a text that is in the field")
        XCTAssertNotNil(walk.keyboard, "the keyboard goes though there is room for the reason")
        try await walk.shoot("refused-02-long")
        try await walk.emptyField()
        try await walk.need("the reason stays over another text") { !walk.element("composer.line").exists }
        try await walk.write("Then a short one.")
        try await walk.needSent(try await walk.send("Then a short one."))
        try await walk.expectServer(
            server, Self.quiet, [("Who has the list?", false), ("Then a short one.", true)])
    }

    /// Without a network messages wait and say so, in the room and in the list. Once there is one they go out by
    /// themselves in their order, though nobody looks at the room.
    @MainActor
    func testWithoutNetwork() async throws {
        let (walk, server) = try await enter()
        try await walk.openField()
        try await walk.mock.port(server, open: false)
        try await walk.need("no strip without a network") { walk.hasStrip }
        try await walk.write("The train is late.")
        let first = try await walk.send("The train is late.")
        try await walk.needWaiting(first, "mobile.room.waiting")
        // It holds up nothing.
        try await walk.write("I will take the bus.")
        let second = try await walk.send("I will take the bus.")
        try await walk.needWaiting(second, "mobile.room.waiting")
        try await walk.shoot("network-01-wait", still: false)
        try await walk.goBack()
        try await walk.needMark("mobile.uploads.waiting", in: Self.quiet, true)
        XCTAssertFalse(walk.element("message.text").exists, "a message about what only waits")
        try await walk.shoot("network-02-list", still: false)
        try await walk.mock.port(server, open: true)
        try await walk.needMark("mobile.uploads.waiting", in: Self.quiet, false)
        try await walk.needLiveRooms()
        try await walk.openRoom(Self.quiet, "quiet-corner")
        try await walk.needSent(first)
        try await walk.needSent(second)
        XCTAssertTrue(walk.typed.isEmpty, "the text of a sent message is in the field")
        try await walk.shoot("network-03-sent")
        try await walk.expectServer(
            server, Self.quiet, [("The train is late.", true), ("I will take the bus.", true)])
    }

    /// To the home screen while a message is on its way: it settles there or after the way back.
    @MainActor
    func testHome() async throws {
        let (walk, server) = try await enter()
        try await walk.mock.answer(server, on: .send, how: .hold)
        try await walk.openField()
        try await walk.write("The tea is ready.")
        let id = try await walk.send("The tea is ready.")
        try await walk.needStored(server, 1)
        XCUIDevice.shared.press(.home)
        try await walk.need("the app does not go to the background") { walk.app.state != .runningForeground }
        try await walk.mock.answer(server, on: .send, how: .ok)
        walk.app.activate()
        try await walk.needSent(id)
        XCTAssertTrue(walk.typed.isEmpty, "the text of the sent message is in the field")
        try await walk.shoot("home-01-back")
        try await walk.expectServer(server, Self.quiet, [("The tea is ready.", true)])
    }

    /// "Send" and at once back to the rooms: their page says in which room a message was refused. One whose answer is
    /// lost is nothing to be told of: the app finds it out by itself.
    @MainActor
    func testLeaving() async throws {
        let (walk, server) = try await enter()
        try await walk.mock.echo(server, .never)
        try await walk.mock.answer(server, on: .send, how: .hold)
        try await walk.openField()
        try await walk.write("The lift is out of order.")
        let lost = try await walk.send("The lift is out of order.")
        try await walk.goBack()
        // Only now, or the answer would be there before the way back.
        try await walk.mock.answer(server, on: .send, how: .cut)
        let isTold = try await walk.wait(3) { walk.element("message.text").exists }
        XCTAssertFalse(isTold, "a message about what the app finds out by itself")
        try await walk.needMark("mobile.uploads.waiting", in: Self.quiet, false)
        try await walk.openRoom(Self.quiet, "quiet-corner")
        try await walk.needSent(lost)
        XCTAssertTrue(walk.typed.isEmpty, "the text of the message is in the field")

        // On its way until the app is told whether the server has it.
        try await walk.mock.answer(server, on: .message, how: .hold)
        try await walk.openField()
        try await walk.write("Take the stairs.")
        let refused = try await walk.send("Take the stairs.")
        try await walk.goBack()
        try await walk.mock.answer(server, on: .send, how: .refused)
        try await walk.mock.answer(server, on: .message, how: .ok)
        try await walk.need(walk.element("message.text"), "message.text")
        XCTAssertEqual(
            walk.element("message.text").label,
            try walk.words("mobile.room.left_not_sent", ["room": "quiet-corner"]))
        try await walk.needMark("mobile.room_mark.not_sent", in: Self.quiet, true)
        try await walk.shoot("leaving-01-rooms", audited: true)
        try await walk.needMessageToGo()
        try await walk.openRoom(Self.quiet, "quiet-corner")
        try await walk.needFailed(refused, maybeSent: false)
        XCTAssertTrue(walk.typed.isEmpty, "the text of the message is in the field")
        try await walk.expectServer(
            server, Self.quiet, [("The lift is out of order.", true), ("Take the stairs.", false)])
    }

    /// The room is left and opened again: the typed text is there, and the keyboard stays closed.
    @MainActor
    func testLeftWithText() async throws {
        let (walk, server) = try await enter()
        try await walk.openField()
        try await walk.write("I will think about it")
        try await walk.goBack()
        try await walk.expectNoKeyboard(after: "the way back")
        try await walk.openRoom("demo-short", "standup")
        try await walk.need(walk.field, "composer.field")
        XCTAssertTrue(walk.typed.isEmpty, "another room has the text")
        try await walk.goBack()
        try await walk.openRoom(Self.quiet, "quiet-corner")
        try await walk.need(walk.field, "composer.field")
        try await walk.expectNoKeyboard(after: "the room was opened again")
        XCTAssertTrue(walk.typed == "I will think about it", "the typed text is not there")
        try await walk.shoot("left-01-again")
        try await walk.openField()
        try await walk.write(" today.")
        try await walk.needSent(try await walk.send("I will think about it today."))
        try await walk.expectServer(server, Self.quiet, [("I will think about it today.", true)])
    }

    /// The first message of a room without any: the field keeps its keyboard when the list comes.
    @MainActor
    func testFirstMessage() async throws {
        let (walk, server) = try await enter("demo-empty", "new-room")
        XCTAssertEqual(walk.element("timeline.state").label, try walk.words("room_timeline.empty_title"))
        try await walk.openField()
        try await walk.write("Welcome to the new room.")
        try await walk.shoot("first-01-empty")
        XCTAssertTrue(walk.element("timeline.state").exists, "\"No messages\" goes before there is one")
        let id = try await walk.send("Welcome to the new room.")
        try await walk.needSent(id)
        XCTAssertFalse(walk.element("timeline.state").exists, "\"No messages\" over a message")
        try walk.expectAtBottom("m:\(id)")
        // Nobody has to tap the field again.
        try await walk.write("Make yourselves at home.")
        try await walk.shoot("first-02-list")
        try await walk.needSent(try await walk.send("Make yourselves at home."))
        try await walk.expectServer(
            server, "demo-empty", [("Welcome to the new room.", true), ("Make yourselves at home.", true)])
    }

    override func tearDown() { Walk.end() }
}
