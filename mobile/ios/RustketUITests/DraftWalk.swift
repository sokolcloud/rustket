import XCTest

/// Pass 21: what was typed outlives the app, and goes with a sign-out that says so. Each test compares at its end what the
/// server was sent and has.
final class DraftWalk: WalkCase {
    private static let quiet = "demo-quiet"
    private static let text = "The keys are with Tom."

    private struct Place {
        let walk: Walk
        let server: Mock.Server
        let state: String

        /// The app starts again over what it left.
        @MainActor
        func start() async throws {
            walk.launch(state: state)
            try await walk.needRoomsTitle()
            try await walk.needLiveRooms()
        }

        @MainActor
        func open() async throws {
            try await walk.openRoom(DraftWalk.quiet, "quiet-corner")
            try await walk.need(walk.field, "composer.field")
        }
    }

    @MainActor
    override func setUp() async throws {
        continueAfterFailure = true
        XCUIDevice.shared.orientation = .portrait
    }

    /// In a room with nothing typed in it.
    @MainActor
    private func enter() async throws -> Place {
        let walk = try Walk(self)
        walk.isAnimated = true
        let state = Walk.freshState()
        let place = Place(walk: walk, server: try await walk.enterReading(state: state), state: state)
        try await place.open()
        return place
    }

    /// The mark in the list, and the text after a new start: whole in the first look at the page, with a closed keyboard
    /// and the newest message above it. Sent, it leaves no mark.
    @MainActor
    func testDraft() async throws {
        let place = try await enter()
        let (walk, server) = (place.walk, place.server)
        try await walk.openField()
        try await walk.write(Self.text)
        try await walk.goBack()
        try await walk.needDraft(in: Self.quiet, true)
        try await walk.shoot("draft-01-mark")

        try await walk.endInBackground(server)
        try await place.start()
        try await walk.needDraft(in: Self.quiet, true)
        try await place.open()
        XCTAssertTrue(walk.typed == Self.text, "the text is not in the field after a new start")
        try await walk.expectNoKeyboard(after: "a room with a draft was opened")
        try walk.expectNewestWhole([try walk.frame], "m:demo-quiet-h005", "a room with a draft")
        XCTAssertFalse(walk.element("composer.line").exists, "a line over a draft")
        try await walk.shoot("draft-02-again")

        try await walk.openField()
        try await walk.write(" Ask him.")
        try await walk.needSent(try await walk.send("\(Self.text) Ask him."))
        try await walk.goBack()
        try await walk.needDraft(in: Self.quiet, false)
        try await walk.shoot("draft-03-sent")
        try await walk.expectServer(server, Self.quiet, [("\(Self.text) Ask him.", true)])
    }

    /// The app ends within the call, and the server has the message: nothing comes back.
    @MainActor
    func testEndedWhileSending() async throws {
        let place = try await enter()
        let (walk, server) = (place.walk, place.server)
        try await walk.mock.answer(server, on: .send, how: .hold)
        try await walk.openField()
        try await walk.write(Self.text)
        let id = try await walk.send(Self.text)
        // Not "Sending" on the row: on a slow machine the app may find the message on the server before the answer.
        try await walk.needStored(server, 1)
        walk.app.terminate()
        try await walk.mock.answer(server, on: .send, how: .ok)
        try await place.start()
        try await place.open()
        try await walk.needSent(id)
        try await walk.expectNothingBack()
        try await walk.shoot("ended-01-there")
        try await walk.goBack()
        try await walk.needDraft(in: Self.quiet, false)
        try await walk.expectServer(server, Self.quiet, [(Self.text, true)])
    }

    /// The server never got it: after a new start the text is in the field, once, and goes out by a tap.
    @MainActor
    func testEndedAfterACut() async throws {
        let place = try await enter()
        let (walk, server) = (place.walk, place.server)
        try await walk.mock.answer(server, on: .send, how: .cut)
        try await walk.openField()
        try await walk.write(Self.text)
        let id = try await walk.send(Self.text)
        try await walk.needWaiting(id, "cache.waiting_retry")
        walk.app.terminate()
        try await walk.mock.answer(server, on: .send, how: .ok)
        try await place.start()
        // For a message that did not go out as for a draft.
        try await walk.needDraft(in: Self.quiet, true)
        try await place.open()
        try await walk.needLine(try walk.words("mobile.composer.came_back"))
        XCTAssertTrue(walk.typed == Self.text, "the text is not back in the field")
        XCTAssertFalse(walk.element("row.\(id)").exists, "a row of a text that is in the field")
        try await walk.expectNoKeyboard(after: "a text came back")
        try await walk.shoot("cut-01-back")
        try await walk.goBack()
        try await walk.needDraft(in: Self.quiet, true)
        try await walk.shoot("cut-02-mark")
        try await place.open()
        XCTAssertTrue(walk.typed == Self.text, "the text came back twice, or went")
        try await walk.openField()
        try await walk.needSent(try await walk.send(Self.text))
        try await walk.goBack()
        try await walk.needDraft(in: Self.quiet, false)
        try await walk.expectServer(server, Self.quiet, [(Self.text, false), (Self.text, true)])
    }

    /// "Send" and at once back: what goes out is no draft, in no moment that is seen.
    @MainActor
    func testSendAndBack() async throws {
        let place = try await enter()
        let (walk, server) = (place.walk, place.server)
        try await walk.mock.answer(server, on: .send, how: .hold)
        try await walk.openField()
        try await walk.write(Self.text)
        walk.button("composer.send").tap()
        try await walk.goBack()
        try await walk.needStored(server, 1)
        try await walk.needDraft(in: Self.quiet, false)
        try await walk.shoot("left-01-no-mark")
        try await walk.mock.answer(server, on: .send, how: .ok)
        try await place.open()
        try await walk.need("no row of the message") { walk.row(Self.text).exists }
        try await walk.needSent(String(walk.row(Self.text).identifier.dropFirst("row.".count)))
        try await walk.expectNothingBack()
        try await walk.goBack()
        try await walk.needDraft(in: Self.quiet, false)
        try await walk.expectServer(server, Self.quiet, [(Self.text, true)])
    }

    /// The warning names the drafts. A "Cancel" leaves them; the sign-out takes them, also from the same person.
    @MainActor
    func testSignOut() async throws {
        let place = try await enter()
        let (walk, server) = (place.walk, place.server)
        try await walk.openField()
        try await walk.write(Self.text)
        try await walk.goBack()
        try await walk.needDraft(in: Self.quiet, true)
        try await walk.openAccount()
        try await walk.tap("home.signOut")
        let what = try walk.words("mobile.leave.drafts")
        try await walk.needAlert("mobile.leave.unsent_title", ["what": what])
        try walk.expectAlert(says: [Mock.demoName, try walk.words("mobile.leave.unsent", ["what": what])])
        try await walk.shoot("sign-out-01-warning")
        try await walk.answer("e2e.cancel")
        try await walk.needNoAlert()
        try await walk.goBack()
        try await walk.needDraft(in: Self.quiet, true)
        try await place.open()
        XCTAssertTrue(walk.typed == Self.text, "the text is not in the field after \"Cancel\"")
        try await walk.goBack()

        try await walk.openAccount()
        // The removal says it in its own question.
        try await walk.tap("home.remove")
        try await walk.needAlert("app.remove_title")
        try walk.expectAlert(says: [try walk.words("mobile.leave.unsent", ["what": what])])
        try await walk.shoot("sign-out-02-remove")
        try await walk.answer("app.cancel")
        try await walk.needNoAlert()

        try await walk.tap("home.signOut")
        try await walk.needAlert("mobile.leave.unsent_title", ["what": what])
        try await walk.answer("e2e.sign_out_anyway")
        try await walk.expectSignIn(server.address)
        try await walk.signIn()
        try await walk.needRoomsTitle()
        try await walk.refuseSaving()
        try await walk.needLiveRooms()
        try await walk.needDraft(in: Self.quiet, false)
        try await place.open()
        try await walk.expectNothingBack()
        try await walk.shoot("sign-out-03-empty")
        try await walk.expectServer(server, Self.quiet, [])
    }

    /// An encryption password nobody has seen, a draft and a message that failed: one warning with both sentences, then
    /// the removal's own question.
    @MainActor
    func testWarningWithPassword() async throws {
        let walk = try Walk(self)
        let server = try await walk.enterWithKeysAndTexts(said: Self.text)
        try await walk.shootBothWarnings("both")
        try await walk.expectServer(server, Walk.withKeys, [(Self.text, false)])
    }

    override func tearDown() { Walk.end() }
}

extension Walk {
    /// Whether the row of the room says that a text waits there, beside its other words.
    func needDraft(in rid: String, _ on: Bool) async throws {
        try await needMark("mobile.room_mark.draft", in: rid, on)
    }

    /// One of the marks of what is written there. A message that needs the person goes before one that waits, and both
    /// before a draft.
    func needMark(_ key: String, in rid: String, _ on: Bool) async throws {
        let (row, mark) = (element("room.\(rid)"), try words(key))
        // At the largest text it can lie below what is built.
        if !row.exists { try await reachRow("room.\(rid)") }
        try await need("the row \(on ? "does not say" : "says") \"\(key)\"", timeout: 90) {
            row.exists && row.label.components(separatedBy: ", ").contains(mark) == on
        }
    }

    func needStored(_ server: Mock.Server, _ count: Int) async throws {
        for _ in 0..<200 {
            if try await mock.sent(server).filter(\.stored).count == count { return }
            try await Task.sleep(nanoseconds: 100_000_000)
        }
        try await need("the server does not have the message", timeout: 0) { false }
    }

    /// The field is empty and stays so while the server is asked, and nothing is said over it.
    func expectNothingBack(file: StaticString = #filePath, line: UInt = #line) async throws {
        let came = try await wait(2) { !typed.isEmpty || element("composer.line").exists }
        XCTAssertFalse(came, "a text or a line comes back", file: file, line: line)
    }

    /// The alert has each of these sentences.
    func expectAlert(says sentences: [String], file: StaticString = #filePath, line: UInt = #line) throws {
        let said = app.alerts.firstMatch.staticTexts.allElementsBoundByIndex.map(\.label).joined(separator: "\n")
        for (number, sentence) in sentences.enumerated() {
            XCTAssertTrue(said.contains(sentence), "sentence \(number + 1) is not in the alert", file: file, line: line)
        }
    }

    /// A room without encryption on the server of `enterWithKeysAndTexts`.
    static let withKeys = "demo-engineering"

    /// The app has made keys whose password nobody has seen, a message was refused, and another text is in the field.
    /// At the rooms.
    func enterWithKeysAndTexts(said text: String) async throws -> Mock.Server {
        let server = try await enterReading("new-keys")
        try await needKeys(server)
        try await openRoom(Self.withKeys, "engineering")
        try await mock.answer(server, on: .send, how: .refused)
        try await openField()
        try await write(text)
        try await needFailed(try await send(text), maybeSent: false)
        try await write(text)
        try await goBack()
        try await needMark("mobile.room_mark.not_sent", in: Self.withKeys, true)
        return server
    }

    /// Both questions with both sentences, and the removal's after its warning; every one is cancelled.
    func shootBothWarnings(_ name: String) async throws {
        let what = try words(
            "mobile.leave.two", ["first": words("mobile.leave.drafts"), "second": words("mobile.leave.messages")])
        let texts = try words("mobile.leave.unsent", ["what": what])
        try await openAccount()
        for (number, id, password) in [
            ("01", "home.signOut", "mobile.e2e.sign_out_unsure"), ("02", "home.remove", "mobile.e2e.remove_unsure"),
        ] {
            try await tap(id)
            try await needAlert("e2e.sign_out_warning_title")
            try expectAlert(says: [try words(password), texts])
            try await shoot("\(name)-\(number)-warning")
            if id == "home.remove" {
                try await answer("e2e.remove_anyway")
                try await needAlert("app.remove_title")
                try await shoot("\(name)-03-confirm")
            }
            try await answer("app.cancel")
            try await needNoAlert()
        }
    }
}
