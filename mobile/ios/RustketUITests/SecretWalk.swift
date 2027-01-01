import XCTest

/// Pass 46: writing in an encrypted room: a message and an answer in a thread, one that fails and is tried again, away
/// and back with the keyboard up while the keys are slow, and the encryption switched off under a text that stands there.
/// Each test ends with a look that nothing went readable into an encrypted room.
final class SecretWalk: WalkCase {
    private static let texts = [
        "The candles are in the blue box.", "I come by the side door.", "He thinks it is a meeting.",
    ]

    @MainActor
    override func setUp() async throws {
        continueAfterFailure = true
        XCUIDevice.shared.orientation = .portrait
    }

    override func tearDown() { Walk.end() }

    @MainActor
    func testWriteAndAnswer() async throws {
        let (walk, server) = try await Walk.inSecret(self)
        let texts = Self.texts
        XCTAssertFalse(walk.button("room.attach").exists, "files in an encrypted room")
        try await walk.shootWriting("write-01-lock", holds: "", audited: true)
        try await walk.openField()
        try await walk.write(texts[0])
        try await walk.needLock(true)
        try await walk.shootWriting("write-02-text", holds: texts[0])
        try await walk.needSent(try await walk.send(texts[0]))
        try await walk.shootWriting("write-03-sent", holds: "")
        try await walk.closeKeyboardByButton()

        try await walk.openPartyThread()
        try await walk.needLock(true)
        try await walk.openField()
        try await walk.write(texts[1])
        try await walk.shootWriting("write-04-thread", holds: texts[1])
        try await walk.needSent(try await walk.send(texts[1]))
        try await walk.shootWriting("write-05-answered", holds: "")
        try await walk.leaveThread(to: Walk.party)
        try await walk.expectSealed(
            server, texts, [Walk.Sealed(text: 1), Walk.Sealed(text: 2, thread: Walk.party.id("thread"))])
    }

    /// "Retry" sends encrypted. Then the encryption goes, while one message has failed and a text stands in the field:
    /// that message goes out encrypted or not at all, and the text only after the person's yes and a tap of its own.
    @MainActor
    func testFailedAndOff() async throws {
        let (walk, server) = try await Walk.inSecret(self)
        let (texts, rid) = (Self.texts, Walk.party.rid)
        try await walk.mock.answer(server, on: .send, how: .refused)
        try await walk.openField()
        try await walk.write(texts[0])
        let first = try await walk.send(texts[0])
        try await walk.needFailed(first, maybeSent: false)
        try await walk.shootWriting("failed-01", holds: "")
        try await walk.mock.answer(server, on: .send, how: .ok)
        try await walk.tapRetry(of: first)
        try await walk.needSent(first)

        try await walk.mock.answer(server, on: .send, how: .refused)
        try await walk.write(texts[1])
        let second = try await walk.send(texts[1])
        try await walk.needFailed(second, maybeSent: false)
        try await walk.write(texts[2])
        try await walk.mock.set(server, rid, .encrypted, false)
        try await walk.needQuestion(keeps: texts[2])
        XCTAssertFalse(walk.button("row.\(second).retry").isEnabled, "\"Retry\" before the yes")
        try await walk.shootWriting("off-01-question", holds: nil)
        try await walk.agree()
        XCTAssertTrue(walk.typed == texts[2], "the typed text is not in the field after the yes")
        try await walk.needLock(false)
        try await walk.needLine(try walk.words("mobile.composer.kept_until_closed"))
        try await walk.shootWriting("off-02-agreed", holds: texts[2])
        try await walk.mock.answer(server, on: .send, how: .ok)
        try await walk.tapRetry(of: second)
        try await walk.expectMessage("mobile.e2e.only_encrypted")
        try await walk.need("\"Retry\" stays on a message that is never sent again") {
            !walk.button("row.\(second).retry").exists && walk.button("row.\(second).discard").exists
        }
        // Without the audit: the sentence goes by itself meanwhile.
        try await walk.shootSystem("off-03-never-readable")
        try await walk.closeMessage()
        // The server's clock is behind the phone's: it comes above the message that failed.
        try await walk.touch(walk.button("composer.send"), "composer.send")
        let row = walk.row(texts[2])
        try await walk.need("no row of the message") { row.exists && walk.typed.isEmpty }
        let third = String(row.identifier.dropFirst("row.".count))
        try await walk.needSent(third)
        try await walk.shootWriting("off-04-readable", holds: "")
        // The room is encrypted again under the edit of the readable message.
        try await walk.edit("m:\(third)", holds: texts[2])
        try await walk.field.typeText("!")
        try await walk.need("\"Save\" stays off") { walk.save.isEnabled }
        try await walk.mock.set(server, rid, .encrypted, true)
        try await walk.needLine(try walk.words("mobile.refusal.encrypted"))
        XCTAssertFalse(walk.save.isEnabled, "\"Save\" of an edit in an encrypted room")
        // The message that has failed can go again.
        try await walk.need("no \"Retry\" in an encrypted room") { walk.button("row.\(second).retry").exists }
        XCTAssertTrue(walk.typed == texts[2] + "!", "the edit has another text")
        try await walk.shootWriting("off-05-edit", holds: texts[2] + "!", audited: true)
        try await walk.expectSealed(
            server, texts,
            [
                Walk.Sealed(text: 1, stored: false), Walk.Sealed(text: 1), Walk.Sealed(text: 2, stored: false),
                Walk.Sealed(text: 3, encrypted: false),
            ])
    }

    /// The keyboard is up when the app goes and when it comes back, and the field takes letters while the keys are
    /// fetched: at once the first time, late the second.
    @MainActor
    func testAwayWithTheKeyboard() async throws {
        let (walk, server) = try await Walk.inSecret(self)
        let parts = ["We hide ", "behind the ", "curtain."]
        try await walk.openField()
        try await walk.write(parts[0])
        try await walk.leaveApp(server)
        walk.app.activate()
        try await back(walk, holds: parts[0])
        try await writeOnReturn(walk, parts[1])
        try await walk.need("\"Send\" stays off") { walk.button("composer.send").isEnabled }

        try await walk.leaveApp(server)
        try await walk.mock.fetchKeys(server, how: .hold)
        let mark = walk.frames?.mark ?? 0
        walk.app.activate()
        try await back(walk, holds: parts[0] + parts[1])
        try await writeOnReturn(walk, parts[2])
        try await walk.needHeld(parts.joined())
        try await walk.shootWriting("away-01-held", holds: parts.joined(), audited: true)
        try await walk.mock.fetchKeys(server, how: .ok)
        try await walk.need("that the keys load is still said") { !walk.element("composer.line").exists }
        try await walk.need("\"Send\" stays off") { walk.button("composer.send").isEnabled }
        XCTAssertTrue(walk.typed == parts.joined(), "the field lost letters")
        let seen = try walk.seen(since: mark)
        XCTAssertNil(
            seen.first { $0.isActive && $0.writing?.isFirstResponder == false }, "the field gave up the keyboard")
        try await walk.needSent(try await walk.send(parts.joined()))
        try await walk.shootWriting("away-02-sent", holds: "")
        try await walk.expectSealed(server, [parts.joined()], [Walk.Sealed(text: 1)])
    }

    @MainActor
    private func back(_ walk: Walk, holds text: String) async throws {
        try await walk.need("the keyboard is not there after the return") {
            walk.field.exists && walk.keyboard != nil && walk.frames?.last?.writing?.isFirstResponder == true
        }
        XCTAssertTrue(walk.typed == text, "the field holds another text after the return")
    }

    /// On iOS 27.3 the keys of a test that come right after the return are lost, all of them, in a room without encryption
    /// as well (12 of 12 times; none of 12 a second later). Only when nothing at all has come they are typed once more.
    @MainActor
    private func writeOnReturn(_ walk: Walk, _ text: String) async throws {
        let old = walk.typed
        walk.field.typeText(text)
        if try await !walk.wait(3, { walk.typed != old }) {
            try walk.note("composer.field", "lost keys", "none of \(text.count) came after the return")
            walk.field.typeText(text)
        }
        try await walk.need("the field does not hold what was typed") { walk.typed == old + text }
    }
}
