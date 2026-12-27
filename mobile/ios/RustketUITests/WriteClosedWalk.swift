import QuartzCore
import XCTest

/// Pass 18: a room that is closed for writing while a text stands in its field, and one that asks before readable text
/// goes out.
final class WriteClosedWalk: WalkCase {
    private static let quiet = "demo-quiet"
    private static let text = "We meet at the back door."

    @MainActor
    override func setUp() async throws {
        continueAfterFailure = true
        XCUIDevice.shared.orientation = .portrait
    }

    @MainActor
    private func enterWithText() async throws -> (Walk, Mock.Server) {
        let walk = try Walk(self)
        walk.isAnimated = true
        let server = try await walk.enterReading()
        try await walk.openRoom(Self.quiet, "quiet-corner")
        try await walk.openField()
        try await walk.write(Self.text)
        return (walk, server)
    }

    /// Encryption comes and is switched off again: the sentence, the question, and after the yes the text goes out as it
    /// was typed, by a tap of its own.
    @MainActor
    func testEncryptionOff() async throws {
        let (walk, server) = try await enterWithText()
        try await walk.mock.set(server, Self.quiet, .encrypted, true)
        try await walk.needClosed("mobile.room.no_encrypted_writing", keeps: Self.text)
        try await walk.shoot("encryption-01-on")
        try await walk.mock.set(server, Self.quiet, .encrypted, false)
        try await walk.needQuestion(keeps: Self.text)
        try await walk.shoot("encryption-02-question")
        try await walk.agree()
        try await walk.expectNoKeyboard(after: "the yes")
        XCTAssertTrue(walk.typed == Self.text, "the typed text is not in the field after the yes")
        try await walk.openField()
        try await walk.needSent(try await walk.send(Self.text))
        XCTAssertEqual(
            walk.field.label,
            try walk.words("room_composer.placeholder_room_readable", ["room": "quiet-corner"]),
            "the empty field does not say that nothing is encrypted")
        try await walk.shoot("encryption-03-readable")
        try await walk.expectServer(server, Self.quiet, [(Self.text, true)])
    }

    /// A finger that taps where "Send" stood just when the question comes agrees to nothing. The same place takes the
    /// yes later.
    @MainActor
    func testTapMeantForSend() async throws {
        let (walk, server) = try await enterWithText()
        try await walk.closeKeyboardByButton()
        let send = walk.button("composer.send").frame
        try await walk.mock.set(server, Self.quiet, .encrypted, true)
        try await walk.needClosed("mobile.room.no_encrypted_writing", keeps: Self.text)
        let mark = try await walk.needPageRest()
        let before = try XCTUnwrap(try walk.frame.writing).composer
        let place = walk.app.windows.firstMatch.coordinate(withNormalizedOffset: .zero)
            .withOffset(CGVector(dx: send.midX, dy: send.midY))
        let (mock, rid) = (walk.mock, Self.quiet)
        let switching = Task.detached {
            try await Task.sleep(nanoseconds: 1_500_000_000)
            try await mock.set(server, rid, .encrypted, false)
        }
        // Tap after tap until one came down after the question. By the clock of the frames.
        var taps: [(from: Double, to: Double)] = []
        var came: Double?
        let end = Date().addingTimeInterval(30)
        while came.map({ time in !taps.contains { $0.from >= time } }) ?? true {
            guard Date() < end else { throw Walk.Stuck(what: "the question does not come under the taps") }
            let from = CACurrentMediaTime()
            place.tap()
            taps.append((from, CACurrentMediaTime()))
            came = walk.frames?.since(mark).first { $0.writing.map { $0.composer != before } ?? false }?.time
        }
        try await switching.value
        let shown = try XCTUnwrap(came)
        let late = try XCTUnwrap(taps.first { $0.from >= shown })
        try walk.note(
            "question", "\(taps.count) taps",
            "the first one after it from \(Int((late.from - shown) * 1000)) to \(Int((late.to - shown) * 1000)) ms")
        try await walk.needQuestion(keeps: Self.text)
        XCTAssertTrue(
            walk.button("composer.agree").frame.contains(CGPoint(x: send.midX, y: send.midY)),
            "the button is not where \"Send\" stood")
        let isAgreed = try await walk.wait(3) { !walk.element("composer.question").exists }
        XCTAssertFalse(isAgreed, "a tap meant for \"Send\" agreed")
        try await walk.expectServer(server, Self.quiet, [])
        place.tap()
        try await walk.need("the same place does not agree later") { !walk.element("composer.question").exists }
        try await walk.need(walk.field, "composer.field")
        XCTAssertTrue(walk.typed == Self.text, "the typed text is not in the field after the yes")
        try await walk.expectServer(server, Self.quiet, [])
    }

    /// The person may not write any more, and then again.
    @MainActor
    func testClosed() async throws {
        let (walk, server) = try await enterWithText()
        for (state, key) in [(Mock.State.readOnly, "read_only"), (.muted, "muted")] {
            try await walk.mock.set(server, Self.quiet, state, true)
            try await walk.needClosed("room_composer.block.\(key)", keeps: Self.text)
            try await walk.shoot("closed-\(key)")
            try await walk.mock.set(server, Self.quiet, state, false)
            try await walk.need(walk.field, "composer.field")
            try await walk.expectNoKeyboard(after: "the room is open again")
            XCTAssertTrue(walk.typed == Self.text, "\(key): the typed text is not in the field again")
            try await walk.openField()
        }
        try await walk.needSent(try await walk.send(Self.text))
        try await walk.expectServer(server, Self.quiet, [(Self.text, true)])
    }

    /// A room that is archived leaves the list, and its page goes with a sentence. Once it is back the text is there.
    @MainActor
    func testArchived() async throws {
        let (walk, server) = try await enterWithText()
        try await walk.mock.set(server, Self.quiet, .archived, true)
        try await walk.need(walk.element("message.text"), "message.text")
        XCTAssertEqual(walk.element("message.text").label, try walk.words("mobile.room.closed_gone"))
        try await walk.need("the page of an archived room stays") { !walk.element("timeline").exists }
        try await walk.expectNoKeyboard(after: "the page of the room has gone")
        XCTAssertFalse(walk.element("room.\(Self.quiet)").exists, "an archived room in the list")
        try await walk.shoot("archived-01-gone", audited: true)
        try await walk.needMessageToGo()
        try await walk.mock.set(server, Self.quiet, .archived, false)
        try await walk.openRoom(Self.quiet, "quiet-corner")
        try await walk.need(walk.field, "composer.field")
        XCTAssertTrue(walk.typed == Self.text, "the typed text is not in the field again")
        try await walk.openField()
        try await walk.needSent(try await walk.send(Self.text))
        try await walk.expectServer(server, Self.quiet, [(Self.text, true)])
    }

    override func tearDown() { Walk.end() }
}

extension Walk {
    /// No field and no keyboard, but why; what was typed can still be read. At the largest text the reason stands at the
    /// list's end, and is in the tree only where the list has come to it.
    func needClosed(_ key: String, keeps text: String?) async throws {
        let sentence = try words(key)
        if isLargest {
            try await need("the field stays") { !field.exists }
            for _ in 0..<8 where !element("room.bottom").exists {
                try await needPageRest()
                // It may have come on screen by itself meanwhile.
                if !element("room.bottom").exists { scroll(older: false) }
            }
        }
        try await need("the room does not say why nobody can write") {
            element("room.bottom").exists && element("room.bottom").label.contains(sentence)
        }
        try await expectWithoutField("the room is closed", keeps: text)
    }

    /// The question's words and the note behind them: that the text stays only until the app is closed, or, of a room
    /// with `locked` messages, that they come later; at the largest text the question goes before that one.
    func needQuestion(keeps text: String?, locked: Bool = false) async throws {
        let sentence = try words("e2e.ask_room_off")
        var note = ""
        if text != nil {
            note = try words("mobile.composer.kept_until_closed")
        } else if locked, !isLargest {
            note = try words("mobile.room.encryption_later")
        }
        try await need("no question, or another note behind it") {
            guard element("composer.question").exists else { return false }
            let label = element("composer.question").label
            // Between two sentences VoiceOver has a comma or a space.
            return label.hasPrefix(sentence) && label.hasSuffix(note)
                && label.count <= sentence.count + (note.isEmpty ? 0 : note.count + 2)
        }
        try await need(button("composer.agree"), "composer.agree")
        XCTAssertEqual(button("composer.agree").label, try words("e2e.ask_agree"))
        // At the largest text the question and its button come before what was typed.
        let hides = isLargest && !app.textViews["composer.kept"].firstMatch.exists
        try await expectWithoutField("the question", keeps: hides ? nil : text)
    }

    private func expectWithoutField(_ what: String, keeps text: String?) async throws {
        try await expectNoKeyboard(after: what)
        try await needPageRest()
        XCTAssertFalse(field.exists, "a field beside \(what)")
        XCTAssertFalse(button("composer.send").exists, "\"Send\" beside \(what)")
        let kept = app.textViews["composer.kept"].firstMatch
        XCTAssertEqual(kept.exists, text != nil, "what was typed, \(what)")
        if let text { XCTAssertTrue(kept.value as? String == text, "another text is kept, \(what)") }
    }

    /// The button takes a tap only once the question was in sight for a while: a tap that came too early is made again.
    func agree() async throws {
        for _ in 0..<3 {
            button("composer.agree").tap()
            if try await wait(4, { !element("composer.question").exists }) {
                return try await need(field, "composer.field")
            }
        }
        try await need("the button does not agree", timeout: 0) { false }
    }
}
