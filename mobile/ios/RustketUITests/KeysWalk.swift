import XCTest

/// Pass 42: the keys of encrypted messages: from the banner, "My account" and a room to the password, a wrong one and
/// the right one, and keys that cannot be fetched.
final class KeysWalk: WalkCase {
    @MainActor
    override func setUp() async throws {
        continueAfterFailure = true
        XCUIDevice.shared.orientation = .portrait
    }

    override func tearDown() { Walk.end() }

    /// The banner, "Later", the row in "My account", a wrong password and the right one.
    @MainActor
    func testFromTheRooms() async throws {
        let (walk, server) = try await Walk.withLockedKeys(self)
        try await walk.shoot("rooms-01-asked")
        try await walk.openUnlock(by: walk.button("rooms.keys.act"), "rooms.keys.act")
        try await walk.shoot("page-01-empty")
        XCTAssertFalse(walk.button("unlock.send").isEnabled, "an empty password can be sent")
        try await walk.typeSecret("not the password")
        try await walk.touch(walk.button("unlock.later"), "unlock.later")
        try await walk.needNoUnlock()
        try await walk.needKeysBanner("e2e.banner_enter_password")

        try await walk.touch(walk.button("rooms.keys.later"), "rooms.keys.later")
        try await walk.needNoKeysBanner()
        try await walk.shoot("rooms-02-later")
        try await walk.openAccount()
        try await walk.reachKeys("e2e.account_state_locked")
        try await walk.shoot("account-01-locked")
        try await walk.openUnlock(by: walk.button("home.keys.act"), "home.keys.act")
        XCTAssertEqual(walk.secretLength, 0, "the page keeps what was typed before")
        try await walk.typeSecret("not the password")
        try await walk.sendSecret()
        try await walk.needWrong()
        try await walk.shoot("page-02-wrong")
        try await walk.typeSecret(Mock.keysPassword)
        try await walk.sendSecret()
        try await walk.needUnlocked()
        try await walk.reachKeys("e2e.account_state_ready")
        XCTAssertFalse(walk.button("home.keys.act").exists, "a button though nothing is to be done")
        try await walk.shoot("account-02-ready")
        try await walk.goBack()
        try await walk.needNoKeysBanner()
        try await walk.expectNothingPlain(server)
    }

    /// A message in the middle of the room opens the page, and the room stays where it was read.
    @MainActor
    func testFromAMessage() async throws {
        let (walk, server) = try await Walk.withLockedKeys(self)
        try await walk.openLockedRoom()
        try await walk.shoot("room-01-locked")
        for _ in 0..<2 {
            walk.scroll(older: true)
            try await walk.needPageRest()
        }
        let tapped = try walk.rowInTheMiddle()
        try await walk.shoot("room-02-further-up")
        try await walk.openUnlock(byRow: tapped)
        try await walk.typeSecret(Mock.keysPassword)
        try await walk.show(true)
        XCTAssertEqual(walk.element("unlock.words").label, Mock.keysPassword, "the words that are shown")
        try await walk.shoot("page-03-shown")
        try await walk.sendSecret()
        try await walk.needUnlocked()
        try await walk.needOpenRows()
        // The room opens in two steps: the strip leaves, then the texts come.
        let after = try XCTUnwrap(try walk.frame.line(tapped.id), "the message that was tapped is not on screen")
        try walk.note("the row", "from \(tapped.top) to \(after.top)")
        XCTAssertEqual(after.top, tapped.top, accuracy: 1, "the message that was tapped has moved")
        XCTAssertFalse(walk.button("timeline.unlock").exists, "the button over the messages stays")
        try await walk.shoot("room-03-open")
        // Reading only, so far.
        try await walk.needClosed("mobile.room.no_encrypted_writing", keeps: nil)
        try await walk.goBack()

        // The key of this one is with somebody else.
        try await walk.openRoom(Walk.gifts.rid, Walk.gifts.name)
        try await walk.needPageRest()
        XCTAssertFalse(walk.button("timeline.unlock").exists, "a button that opens nothing")
        try await walk.shoot("room-04-waits")
        try await walk.mock.offerKey(server, Walk.gifts.rid)
        let waiting = try walk.words("e2e.msg_waiting")
        let rows = walk.app.staticTexts.matching(NSPredicate(format: "label CONTAINS %@", waiting))
        try await walk.need("its messages stay closed") { !rows.firstMatch.exists }
        try await walk.shoot("room-05-key-came")
        try await walk.goBack()
        try await walk.expectNothingPlain(server)
    }

    /// The password by the system's menu, and what the home screen leaves of it.
    @MainActor
    func testPasteAndTheHomeScreen() async throws {
        let (walk, server) = try await Walk.withLockedKeys(self)
        try await walk.openLockedRoom()
        try await walk.openUnlock(by: walk.button("timeline.unlock"), "timeline.unlock")
        try await walk.typeSecret(Mock.keysPassword)
        try await walk.show(true)
        try await walk.leaveApp(server)
        walk.app.activate()
        try await walk.need(walk.element("unlock.cleared"), "unlock.cleared")
        XCTAssertEqual(walk.secretLength, 0, "the password is there after the home screen")
        XCTAssertFalse(walk.element("unlock.words").exists, "its words are there after the home screen")
        try await walk.shoot("page-04-cleared")

        // As it is copied from a note, with a line break at its end. This is the runner's own pasteboard entry.
        UIPasteboard.general.string = "\n\(Mock.keysPassword)\n"
        try await walk.pasteSecret()
        UIPasteboard.general.items = []
        try await walk.need("the paste is another text: \(walk.secretLength)", timeout: 10) {
            walk.secretLength == Mock.keysPassword.count
        }
        try await walk.sendSecret()
        try await walk.needUnlocked()
        try await walk.needOpenRows()
        try await walk.goBack()
        try await walk.needNoKeysBanner()
        try await walk.expectNothingPlain(server)
    }

    /// The keys cannot be fetched at first; a return that takes long moves nothing.
    @MainActor
    func testKeysThatDoNotCome() async throws {
        let walk = try Walk(self)
        walk.recordFrames()
        let server = try await walk.addWorkspace("keys", state: Walk.freshState())
        try await walk.mock.fetchKeys(server, how: .error)
        try await walk.signIn()
        try await walk.needRoomsTitle()
        try await walk.refuseSaving()
        try await walk.needKeysBanner("e2e.banner_error")
        XCTAssertFalse(walk.button("rooms.keys.later").exists, "an error can be put off")
        try await walk.shoot("failed-01")
        // While the server refuses, no try of the core's own can put another button under the finger.
        try await walk.retryKeys(server)
        try await walk.needKeysBanner("e2e.banner_error")
        try await walk.mock.fetchKeys(server, how: .ok)
        try await walk.needKeysBanner("e2e.banner_enter_password")

        try await walk.leaveApp(server)
        try await walk.mock.fetchKeys(server, how: .hold)
        walk.app.activate()
        try await walk.need("the button does not rest") {
            walk.button("rooms.keys.act").exists && !walk.button("rooms.keys.act").isEnabled
        }
        XCTAssertTrue(walk.element("rooms.keys").exists, "the banner goes while the keys are fetched")
        try await walk.shoot("failed-02-return", audited: true)
        try await walk.mock.fetchKeys(server, how: .ok)
        try await walk.needKeysBanner("e2e.banner_enter_password")
        try await walk.openUnlock(by: walk.button("rooms.keys.act"), "rooms.keys.act")
        try await walk.typeSecret(Mock.keysPassword)
        try await walk.sendSecret()
        try await walk.needUnlocked()
        try await walk.needNoKeysBanner()
        try await walk.expectNothingPlain(server)
    }
}

extension Walk {
    /// The words are shown, or covered again.
    func show(_ isShown: Bool) async throws {
        try await reachInUnlock(button("unlock.show"), "unlock.show")
        try await touch(button("unlock.show"), "unlock.show")
        try await need("the words of the password: \(!isShown)") { element("unlock.words").exists == isShown }
        try await restingFrame(of: button("unlock.show"), "unlock.show")
    }

    /// "Retry" asks the server at once. The core tries by itself too, after 5, 10 and 20 seconds: the tap comes right
    /// after such a try, and counts when it is answered before the next one is due.
    func retryKeys(_ server: Mock.Server) async throws {
        var asked = try await mock.keyFetches(server)
        for _ in 1...3 {
            let end = Date().addingTimeInterval(60)
            while try await mock.keyFetches(server) == asked {
                guard Date() < end else { throw stuck("the core does not try the keys again") }
                try await Task.sleep(nanoseconds: 100_000_000)
            }
            // Not the first of them: the next is at least 10 seconds away.
            let tried = Date()
            asked = try await mock.keyFetches(server)
            try await touch(button("rooms.keys.act"), "rooms.keys.act")
            var now = asked
            while now == asked, Date().timeIntervalSince(tried) < 9 {
                try await Task.sleep(nanoseconds: 100_000_000)
                now = try await mock.keyFetches(server)
            }
            let took = Date().timeIntervalSince(tried)
            try note("rooms.keys.act", "asked \(now - asked) times", "\(took) s after the core")
            if now > asked, took < 9 { return }
            asked = now
        }
        throw stuck("\"Retry\" does not ask the server")
    }

    /// "End-to-end encryption" in "My account" says this.
    func reachKeys(_ key: String) async throws {
        let words = try words(key)
        try await need("the account does not say \(key)") {
            element("home.keys").exists && element("home.keys").label.contains(words)
        }
        XCTAssertTrue(reach(element("home.keys")), "home.keys cannot be brought into sight")
        if button("home.keys.act").exists { reach(button("home.keys.act")) }
        try await restingFrame(of: element("home.keys"), "home.keys")
    }

    /// The message nearest to the middle of what is seen.
    func rowInTheMiddle() throws -> FrameLog.Frame.Line {
        let now = try frame
        guard let free = now.free, let lines = now.lines else { throw Stuck(what: "no lines") }
        let middle = (free.lowerBound + free.upperBound) / 2
        func away(_ line: FrameLog.Frame.Line) -> CGFloat { abs((line.top + line.bottom) / 2 - middle) }
        let rows = lines.filter { $0.id.hasPrefix("m:") }
        guard let row = rows.min(by: { away($0) < away($1) }) else { throw Stuck(what: "no message on screen") }
        return row
    }

    /// By the system's menu, into the empty field.
    func pasteSecret() async throws {
        try await openSecretField()
        let paste = app.menuItems.matching(NSPredicate(format: "label IN {'Paste', 'Вставить'}")).firstMatch
        for round in 1...2 {
            secretField.press(forDuration: 1.2)
            try await need(paste, "\"Paste\"")
            try await restingFrame(of: paste, "\"Paste\"")
            paste.tap()
            if try await wait(10, { secretLength > 0 }) { return }
            if round == 1 { try note("unlock.field", "chosen again", "nothing was pasted") }
        }
        throw stuck("nothing is pasted into the field for the password")
    }
}
