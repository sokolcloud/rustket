import XCTest

/// Pass 47: the lower end of an encrypted room in each of its states, in Russian and in the dark, and the longest of
/// them in Thai at the largest text.
final class SecretGalleryWalk: WalkCase {
    private struct Said {
        let one: String
        let lines: String
        let second: String

        init(_ language: String) {
            if language == "ru" {
                one = "Свечи лежат в синей коробке."
                lines = "Торт везёт Инес.\nМузыку берёт Лео.\nЯ отвлекаю его до пяти."
                second = "Он думает, что это собрание."
            } else {
                one = "เทียนอยู่ในกล่องสีน้ำเงิน"
                lines = "อิเนสเอาเค้กมา\nลีโอดูแลเพลง\nฉันจะถ่วงเวลาไว้ถึงห้าโมง"
                second = "เขาคิดว่าเป็นการประชุม"
            }
        }
    }

    @MainActor
    override func setUp() async throws {
        continueAfterFailure = true
        XCUIDevice.shared.orientation = .portrait
    }

    override func tearDown() { Walk.end() }

    /// Locked, then the lock without a text, with one and with three lines, while the keys load, and in a thread.
    @MainActor
    func testTheLock() async throws { try await lock("") }

    @MainActor
    func testTheLockInThaiAtTheLargestText() async throws { try await lock("th-", "th", Walk.largest) }

    @MainActor
    private func lock(_ name: String, _ language: String? = nil, _ size: String? = nil) async throws {
        let (walk, server) = try await Walk.withLockedKeys(self, language: language, size: size)
        let said = Said(walk.language)
        try await walk.openLockedRoom()
        try await walk.needClosed("e2e.composer_locked", keeps: nil)
        try await walk.shootWriting("\(name)lock-01-locked", holds: nil, last: walk.lastLine)
        try await walk.unlockRoom()
        try await walk.needLock(true)
        try await walk.shootWriting("\(name)lock-02-empty", holds: "", audited: true)
        try await walk.openField()
        try await walk.write(said.one)
        try await walk.shootWriting("\(name)lock-03-one", holds: said.one)
        try await walk.emptyField()
        try await walk.write(said.lines)
        try await walk.shootWriting("\(name)lock-04-lines", holds: said.lines)
        try await walk.leaveApp(server)
        try await walk.mock.fetchKeys(server, how: .hold)
        let sent = Date()
        walk.app.activate()
        try await walk.needHeld(said.lines)
        let isHeld = { walk.field.exists && walk.element("composer.line").exists }
        if try await walk.isUnderWay("\(name)lock-05-held", since: sent, isHeld) {
            // The app gives the keys up after 60 s, and an audit can take as long on a slow machine.
            let isLate = Date().timeIntervalSince(sent) > 15
            if isLate { try walk.note("\(name)lock-05-held", "too slow", "no audit while the keys are held") }
            try await walk.shootWriting("\(name)lock-05-held", holds: said.lines, audited: isLate)
        }
        try await walk.mock.fetchKeys(server, how: .ok)
        try await walk.need("that the keys load is still said") { !walk.element("composer.line").exists }
        // With the sentence in place of the field the keyboard goes.
        if walk.keyboard == nil {
            guard Date().timeIntervalSince(sent) > 50 else {
                throw walk.stuck("the keyboard went while the keys loaded")
            }
            try walk.note("\(name)lock-05-held", "too slow", "the app gave the keys up, and the keyboard with them")
            try await walk.openField()
        }
        try await walk.emptyField()
        try await walk.closeKeyboardByButton()
        if walk.isLargest {
            try await walk.turn()
            try await walk.shootWriting("\(name)lock-06-turned", holds: "")
            try await walk.turn(to: .portrait)
        } else {
            try await walk.openPartyThread()
            try await walk.needLock(true)
            try await walk.shootWriting("\(name)lock-07-thread", holds: "")
        }
        try await walk.expectSealed(server, [], [])
    }

    /// Each sentence that stands in place of the field of an encrypted room, over a text that was typed.
    @MainActor
    func testClosed() async throws {
        let (walk, server) = try await Walk.inSecret(self)
        let said = Said(walk.language)
        // One that waits for a try of its own, and then for the key.
        try await walk.mock.answer(server, on: .send, how: .cut)
        try await walk.openField()
        try await walk.write(said.second)
        let waiting = try await walk.send(said.second)
        try await walk.needWaiting(waiting, "cache.waiting_retry")
        try await walk.write(said.one)
        try await walk.mock.changeKey(server, Walk.party.rid)
        try await walk.needClosed("e2e.composer_waiting", keeps: said.one)
        try await walk.mock.answer(server, on: .send, how: .ok)
        let why = try walk.words("cache.waiting_key")
        try await walk.need("the row does not say that it waits for the key") {
            walk.element("row.\(waiting)").exists && walk.element("row.\(waiting)").label.contains(why)
        }
        XCTAssertFalse(walk.button("row.\(waiting).retry").exists, "\"Send now\" of what waits for the key")
        try await walk.shootWriting("closed-01-waiting", holds: nil)
        try await walk.mock.offerKey(server, Walk.party.rid)
        try await walk.needLock(true)
        try await walk.needSent(waiting)
        XCTAssertTrue(walk.typed == said.one, "the typed text is not in the field once the key is there")

        try await walk.leaveApp(server)
        try await walk.mock.fetchKeys(server, how: .error)
        walk.app.activate()
        try await walk.needClosed("e2e.composer_unavailable", keeps: said.one)
        try await walk.shootWriting("closed-02-unavailable", holds: nil)
        try await walk.mock.fetchKeys(server, how: .ok)
        try await walk.needLock(true)

        try await walk.mock.encryption(server, on: false)
        try await walk.needClosed("mobile.room.no_encrypted_writing", keeps: said.one)
        try await walk.shootWriting("closed-03-server-off", holds: nil)
        try await walk.mock.encryption(server, on: true)
        try await walk.needLock(true)
        XCTAssertTrue(walk.typed == said.one, "the typed text is not in the field again")
        try await walk.expectNothingPlain(server)
    }

    /// The encryption of the room is off: a message that failed before stays sealed, and the field has no lock.
    @MainActor
    func testSealed() async throws { try await sealed("") }

    @MainActor
    func testSealedInThaiAtTheLargestText() async throws { try await sealed("th-", "th", Walk.largest) }

    @MainActor
    private func sealed(_ name: String, _ language: String? = nil, _ size: String? = nil) async throws {
        let (walk, server) = try await Walk.inSecret(self, language: language, size: size)
        let said = Said(walk.language)
        try await walk.mock.answer(server, on: .send, how: .cut)
        try await walk.openField()
        try await walk.write(said.one)
        let id = try await walk.send(said.one)
        try await walk.needWaiting(id, "cache.waiting_retry")
        try await walk.closeKeyboardByButton()
        try await walk.shootWriting("\(name)sealed-01-waits", holds: "")
        try await walk.mock.set(server, Walk.party.rid, .encrypted, false)
        try await walk.needQuestion(keeps: nil)
        try await walk.shootWriting("\(name)sealed-02-question", holds: nil)
        try await walk.agree()
        try await walk.needLock(false)
        try await walk.needSealed(id)
        try await walk.shootWriting("\(name)sealed-03-agreed", holds: "")
        try await walk.expectSealed(server, [said.one], [Walk.Sealed(text: 1, stored: false)])
    }
}
