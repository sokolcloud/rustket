import XCTest

/// The steps around the encryption password. It is the mock's: a failure and a picture may show it.
extension Walk {
    static let party = Place(rid: "demo-party", name: "surprise-party")
    static let gifts = Place(rid: "demo-gifts", name: "gift-list")

    /// Signed in, and the password is asked for.
    static func withLockedKeys(
        _ test: XCTestCase, language: String? = nil, size: String? = nil
    ) async throws -> (Walk, Mock.Server) {
        let walk = try Walk(test, language: language)
        walk.textSize = size
        let server = try await walk.enterReading("keys")
        try await walk.needKeysBanner("e2e.banner_enter_password")
        return (walk, server)
    }

    // Over the rooms

    /// The banner says this, and its button takes a tap.
    func needKeysBanner(_ key: String) async throws {
        let words = try words(key)
        try await need("the banner does not say \(key)") {
            element("rooms.keys").exists && element("rooms.keys").label.contains(words)
                && button("rooms.keys.act").isEnabled
        }
    }

    func needNoKeysBanner() async throws {
        try await need("the banner stays") { !element("rooms.keys").exists && !button("rooms.keys.act").exists }
    }

    // The page

    var unlockSheet: XCUIElement { element("unlock.sheet") }
    var secretField: XCUIElement { app.secureTextFields["unlock.field"].firstMatch }

    /// How many letters its field holds, by its dots.
    var secretLength: Int {
        guard let value = secretField.value as? String else { return 0 }
        return value.allSatisfy { $0 == "•" } ? value.count : 0
    }

    func needUnlock() async throws {
        try await need(secretField, "unlock.field")
        try await restingFrame(of: button("unlock.later"), "unlock.later")
    }

    func needNoUnlock() async throws {
        try await need("the page for the password stays") { !secretField.exists && !button("unlock.later").exists }
        try await need("its keyboard stays") { keyboard == nil }
    }

    /// Opens the page by this button or row.
    func openUnlock(by element: XCUIElement, _ id: String) async throws {
        try await touch(element, id)
        try await needUnlock()
    }

    func openSecretField() async throws {
        if keyboard == nil {
            try await reachInUnlock(secretField, "unlock.field")
            try await openKeyboard(secretField, "unlock.field")
        }
        try await restingFrame(of: button("unlock.later"), "unlock.later")
    }

    /// Into the empty field.
    func typeSecret(_ words: String) async throws {
        try await openSecretField()
        try await needKeys(of: words)
        secretField.typeText(words)
        try await need("the field has not taken the password", timeout: 10) { secretLength == words.count }
    }

    /// Below the bar of either page for the password and above the keyboard.
    var unlockFree: CGRect {
        let later = button("unlock.later")
        let top = (later.exists ? later : button("save.close")).frame.maxY + 8
        let bottom = min(window.maxY - 34, keyboard?.minY ?? .infinity)
        return CGRect(x: 0, y: top, width: window.width, height: bottom - top)
    }

    /// Into sight with its whole height, or its beginning when that is more than there is room for.
    func reachInUnlock(_ element: XCUIElement, _ id: String) async throws {
        for _ in 0..<30 {
            let (free, frame) = (unlockFree, element.frame)
            if frame.minY >= free.minY - 1, frame.maxY <= free.maxY + 1 { return }
            if frame.height > free.height, (free.minY - 1...free.midY).contains(frame.minY) { return }
            let isBelow = frame.midY > free.midY
            let rest = isBelow ? frame.maxY - free.maxY : free.minY - frame.minY
            let distance = min(max(rest + 24, 60), free.height * 0.6)
            drag(by: isBelow ? -distance : distance, in: free, velocity: .slow)
            try await restingFrame(of: element, id)
        }
        throw stuck("\(id) cannot be brought into sight on the page for the password")
    }

    /// "Enable encryption", in sight and by one tap.
    func sendSecret() async throws {
        let send = button("unlock.send")
        try await need("\"Enable encryption\" stays off") { send.exists && send.isEnabled }
        try await reachInUnlock(send, "unlock.send")
        try await touch(send, "unlock.send")
    }

    /// The line under the field, and nothing in the field.
    func needWrong() async throws {
        let words = try words("e2e.wrong_password")
        try await need("the page does not say that the password is wrong") {
            element("unlock.said").exists && element("unlock.said").label.contains(words)
        }
        try await need("the field keeps the wrong password") { secretLength == 0 }
        try await restingFrame(of: element("unlock.said"), "unlock.said")
    }

    /// The page has gone, the message says that it is done, and the banner has gone.
    func needUnlocked() async throws {
        try await needNoUnlock()
        try await expectMessage("e2e.enabled_toast")
    }

    // The room

    /// By a finger in the middle of the message.
    func openUnlock(byRow line: FrameLog.Frame.Line) async throws {
        try await touchPlace(CGPoint(x: window.width / 2, y: (line.top + line.bottom) / 2), line.id)
        try await needUnlock()
    }

    /// In a room whose messages are locked.
    func openLockedRoom(_ place: Place = Walk.party) async throws {
        try await openRoom(place.rid, place.name)
        try await need(button("timeline.unlock"), "timeline.unlock")
        try await needPageRest()
    }

    /// Messages are seen, and none of them says that it is locked or waits for its key.
    func needOpenRows() async throws {
        let closed = [try words("e2e.msg_locked"), try words("e2e.msg_waiting")]
        try await need("no message is open") {
            let lines: [FrameLog.Frame.Line] = (try? frame)?.lines ?? []
            let seen = lines.filter { $0.id.hasPrefix("m:") }.map { element("row." + $0.id.dropFirst(2)) }
            guard !seen.isEmpty else { return false }
            return seen.allSatisfy { row in
                guard row.exists else { return false }
                let label = row.label
                return !closed.contains { label.contains($0) }
            }
        }
        try await needPageRest()
    }

    // Writing

    /// In `party`, with the password given and its field open for writing.
    static func inSecret(
        _ test: XCTestCase, language: String? = nil, size: String? = nil
    ) async throws -> (Walk, Mock.Server) {
        let (walk, server) = try await withLockedKeys(test, language: language, size: size)
        try await walk.openLockedRoom()
        try await walk.unlockRoom()
        try await walk.needLock(true)
        return (walk, server)
    }

    /// By the button over the messages. The short message is closed: an audit complains of it while it goes.
    func unlockRoom() async throws {
        try await openUnlock(by: button("timeline.unlock"), "timeline.unlock")
        try await typeSecret(Mock.keysPassword)
        try await sendSecret()
        try await needUnlocked()
        try await closeMessage()
        try await needOpenRows()
    }

    /// The field says what its lock means, after its name and as one with it; or it has none.
    func needLock(_ isThere: Bool) async throws {
        let words = try words("mobile.e2e.composer_encrypted")
        try await need("the field \(isThere ? "says nothing" : "speaks") of a lock") {
            field.exists && field.label.hasSuffix(", \(words)") == isThere
        }
    }

    /// The keys are fetched and not there: that is said over the field, which stays as it is, and "Send" is off.
    func needHeld(_ text: String) async throws {
        try await needLine(try words("e2e.account_state_loading"))
        XCTAssertTrue(field.exists, "no field while the keys load")
        XCTAssertTrue(typed == text, "the field holds another text while the keys load")
        XCTAssertFalse(button("composer.send").isEnabled, "\"Send\" while the keys load")
        try await needLock(true)
    }

    /// The thread of `party`, with its field.
    func openPartyThread() async throws {
        let first = Walk.party.id("thread")
        try await touch(try await way(first, .replies), "row.\(first).thread")
        try await need("no page of the thread") { element("thread.bar").exists && !element("room.title").exists }
        try await needPageRest()
        try await need(field, "composer.field")
    }

    /// A message that failed in an encrypted room, and would go out readable by now: it says so, and has no "Retry".
    func needSealed(_ id: String) async throws {
        let words = try words("mobile.e2e.only_encrypted")
        try await need("the row does not say that it goes out encrypted only") {
            element("row.\(id)").exists && element("row.\(id)").label.contains(words)
        }
        try await need(button("row.\(id).discard"), "row.discard")
        XCTAssertFalse(button("row.\(id).retry").exists, "\"Retry\" of a sealed message")
    }

    struct Sealed: Equatable, CustomStringConvertible {
        let text: Int
        var thread: String?
        var stored = true
        var encrypted = true

        var description: String {
            "text \(text) to \(thread ?? "the room"), \(encrypted ? "encrypted" : "readable"), stored \(stored)"
        }
    }

    /// Exactly these came in, in this order, each encrypted one with the key of its room; `texts`: what they say, by
    /// number from 1. Tries of one message after the other that the server did not keep count once.
    func expectSealed(
        _ server: Mock.Server, _ texts: [String], _ expected: [Sealed], file: StaticString = #filePath,
        line: UInt = #line
    ) async throws {
        func came() async throws -> [Mock.Sending] {
            try await mock.sent(server).reduce(into: []) { all, next in
                if let last = all.last, last.id == next.id, !last.stored, !next.stored { return }
                all.append(next)
            }
        }
        let end = Date().addingTimeInterval(20)
        while try await came().count < expected.count, Date() < end {
            try await Task.sleep(nanoseconds: 50_000_000)
        }
        // One too many would come on the heels of what the walk did last.
        try await Task.sleep(nanoseconds: 1_000_000_000)
        let all = try await came()
        let sent = all.map { one in
            Sealed(
                text: (texts.firstIndex(of: one.text) ?? -1) + 1, thread: one.tmid, stored: one.stored,
                encrypted: one.encrypted == true)
        }
        XCTAssertEqual(sent, expected, "what was sent", file: file, line: line)
        XCTAssertTrue(
            all.allSatisfy { $0.encrypted != true || $0.opened == true }, "the key does not open what was sent",
            file: file, line: line)
        try await expectNothingPlain(server, file: file, line: line)
    }

    func expectNothingPlain(
        _ server: Mock.Server, file: StaticString = #filePath, line: UInt = #line
    ) async throws {
        let plain = try await mock.plain(server)
        XCTAssertEqual(plain, Mock.Plain(), "something went readable into an encrypted room", file: file, line: line)
    }
}
