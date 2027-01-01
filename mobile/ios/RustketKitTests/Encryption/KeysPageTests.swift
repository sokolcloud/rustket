import RustketCore
import XCTest

@testable import RustketKit

private typealias R = RowRecords

/// What the page for the password lies over, what keeps it away, and what takes it away.
@MainActor
final class KeysPageTests: KeysTestCase {
    private func room() async throws -> (model: RoomModel, room: FakeRoom) {
        let opened = try await open(Records.message("m", at: 1000, body: R.plain("words")))
        try await drawn(opened.model)
        return opened
    }

    // What lies in front

    func testNothingOfTheRoomsGoesOnUnderIt() async throws {
        _ = try opened()
        XCTAssertTrue(app.isRoomCovered)
        XCTAssertFalse(app.showsRooms(of: "a"))
        XCTAssertFalse(app.mayAskForNotifications)
        app.open(.room(rid: "general"))
        XCTAssertEqual(app.places, [])
        app.closeKeys()
        XCTAssertTrue(app.showsRooms(of: "a"))
        XCTAssertTrue(app.mayAskForNotifications)
        app.open(.account)
        app.openKeys(of: "a")
        XCTAssertNotNil(app.keysPage)
        app.openNotices()
        XCTAssertEqual(app.places, [.account])
        app.closeKeys()
        app.openNotices()
        XCTAssertEqual(app.places, [.account, .notices])
        app.openKeys(of: "a")
        XCTAssertNil(app.keysPage, "the notices lie over the account")
    }

    func testARoomIsNotSeenUnderIt() async throws {
        let (model, _) = try await room()
        XCTAssertEqual(app.chatInFront, Chat(rid: "general"))
        app.openKeys(in: model)
        XCTAssertNotNil(app.keysPage)
        XCTAssertNil(app.chatInFront)
        XCTAssertNil(app.roomSeen)
        XCTAssertTrue(app.isRoomCovered)
        app.openCard(named: "bob", in: model)
        XCTAssertNil(account.people.over)
        model.selectText("m")
        XCTAssertNil(model.over)
        app.closeKeys()
        model.selectText("m")
        XCTAssertNotNil(model.over)
        model.closeOver()
        XCTAssertEqual(app.chatInFront, Chat(rid: "general"))
    }

    /// The other page is in the same place, and stands for the one password that waits.
    func testThePasswordOfThisPhoneHasTheSamePlace() async throws {
        let (model, _) = try await room()
        core(says: .passphraseToSave)
        let ways: [(String, @MainActor () -> Void)] = [
            ("a room", { self.app.openKeys(in: model) }),
            (
                "the rooms",
                {
                    self.leave()
                    self.app.openKeys(of: "a")
                }
            ),
            (
                "the account",
                {
                    self.app.open(.account)
                    self.app.openKeys(of: "a")
                }
            ),
        ]
        for (what, go) in ways {
            go()
            XCTAssertNotNil(app.saving, what)
            XCTAssertNil(app.unlocking, what)
            if what == "a room" { XCTAssertTrue(model.isUnderPerson) }
            XCTAssertNil(app.chatInFront, what)
            XCTAssertTrue(app.isRoomCovered, what)
            XCTAssertFalse(app.showsRooms(of: "a"), what)
            XCTAssertFalse(app.mayAskForNotifications, what)
            app.closeKeys()
            XCTAssertNil(keys.saving, what)
        }
    }

    // What keeps it away

    func testItDoesNotComeOverWhatLiesOverARoom() async throws {
        let (model, _) = try await room()
        func isKeptAway(_ what: String) {
            app.openKeys(in: model)
            XCTAssertNil(app.keysPage, what)
            XCTAssertNil(keys.page, what)
        }
        a.people.shows(PeopleRecords.card())
        app.openCard(named: "bob", in: model)
        isKeptAway("a card")
        account.people.closeOver()
        model.selectText("m")
        XCTAssertTrue(model.isOverMessages)
        isKeptAway("a page of the message")
        model.closeOver()
        model.isUnderSystem = true
        isKeptAway("a page of the system")
        model.isUnderSystem = false
        app.navigator.path = HomePath(server: "a", places: [.room(rid: "general"), .account])
        isKeptAway("another page")
        app.navigator.path = HomePath(server: "a", places: [.room(rid: "general")])
        app.openKeys(of: "a")
        XCTAssertNil(app.keysPage, "a tap on the list that comes late")
        app.openKeys(in: try XCTUnwrap(app.room(Chat(rid: "general"))))
        XCTAssertNotNil(app.keysPage)
    }

    func testItComesOnlyForAPassword() async throws {
        for state in [
            Encryption.off, .loading, .ready, .readOnly, .failed(failure: .network, retrying: false),
        ] {
            core(says: state)
            app.openKeys(of: "a")
            XCTAssertNil(app.keysPage)
        }
    }

    // What takes it away

    func testAStateWithoutAPasswordTakesItAway() async throws {
        for state in [Encryption.off, .readOnly, .ready, .passphraseToSave] {
            core(says: .passphraseNeeded(lastWrong: false))
            let page = try opened()
            page.edit(Secret(Self.password))
            core(says: .loading)
            XCTAssertNotNil(app.keysPage)
            core(says: state)
            XCTAssertNil(app.keysPage)
            XCTAssertNil(keys.page)
            XCTAssertTrue(page.isEmpty)
            XCTAssertNil(app.messages.current)
        }
    }

    func testEachWayElsewhereTakesItAway() async throws {
        let ways: [(String, @MainActor () -> Void)] = [
            ("another workspace", { self.app.select("b") }),
            ("add server", { self.app.openAddServer() }),
            ("a question", { self.app.leave.ask(.signOut, serverId: "a") }),
            ("the session has ended", { self.app.left("a") }),
        ]
        for (what, go) in ways {
            app.select("a")
            let page = try opened()
            page.edit(Secret(Self.password))
            go()
            try await waitUntil(what) { app.keysPage == nil }
            XCTAssertNil(keys.page, what)
            XCTAssertTrue(page.isEmpty, what)
            app.leave.cancel()
        }
        core(says: .passphraseToSave)
        for (what, go) in ways {
            app.select("a")
            app.openKeys(of: "a")
            let page = try XCTUnwrap(app.saving)
            page.seen(true)
            try await waitUntil("the words") { page.secret != nil }
            go()
            try await waitUntil(what) { app.keysPage == nil }
            XCTAssertNil(keys.saving, what)
            XCTAssertNil(page.secret, what)
            app.leave.cancel()
        }
    }

    /// Also while the password is checked: the answer is a message then.
    func testALinkAndANotificationGoOnWithoutIt() async throws {
        let core = core!
        core.onLink { _ in .openRoom(serverId: "a", rid: "random", path: nil, messageId: nil) }
        let ways: [(String, @MainActor () -> Void)] = [
            ("a link", { self.app.handleLink("rocketchat://x") }),
            (
                "a notification",
                {
                    self.app.lead(to: PushTarget(account: "a", room: "random", thread: nil))
                    self.app.followRequest()
                }
            ),
        ]
        for (what, go) in ways {
            for isBusy in [false, true] {
                for isInRoom in [false, true] {
                    core.fake("a")?.set(.passphraseNeeded(lastWrong: false))
                    account.readState()
                    leave()
                    if isInRoom {
                        let version = UInt64(a.opened.count + 2) * 900
                        let row = Records.message("m", at: 1000, body: R.plain("words"))
                        let (model, _) = try await open(row, version: version)
                        app.openKeys(in: model)
                    } else {
                        app.openKeys(of: "a")
                    }
                    let page = try XCTUnwrap(page)
                    let gate = isBusy ? try await sent(page, Self.wrong) : nil
                    go()
                    try await waitUntil(what) { app.places == [.room(rid: "random")] }
                    XCTAssertNil(app.keysPage, what)
                    XCTAssertTrue(page.isEmpty, what)
                    try await waitUntil("the room") { app.room(Chat(rid: "random"))?.phase == .open }
                    if let gate {
                        gate.open()
                        try await answered()
                        XCTAssertEqual(try said(), L10n.e2e_wrong_password, what)
                    }
                }
            }
        }
    }

    /// Also within the seconds in which the person could not close it.
    func testALinkAndANotificationGoOnWithoutThePasswordOfThisPhone() async throws {
        core.onLink { _ in .openRoom(serverId: "a", rid: "random", path: nil, messageId: nil) }
        let ways: [(String, @MainActor () -> Void)] = [
            ("a link", { self.app.handleLink("rocketchat://x") }),
            (
                "a notification",
                {
                    self.app.lead(to: PushTarget(account: "a", room: "random", thread: nil))
                    self.app.followRequest()
                }
            ),
        ]
        for (what, go) in ways {
            leave()
            core(says: .passphraseToSave)
            app.openKeys(of: "a")
            let page = try XCTUnwrap(app.saving)
            page.seen(true)
            try await waitUntil("the words") { page.secret != nil }
            let (gate, a) = (Gate(), a!)
            a.onSaved { [weak a] in
                await gate.pass()
                a?.set(.ready)
            }
            page.inSight()
            page.saved()
            page.agree()
            XCTAssertFalse(page.mayClose)
            go()
            try await waitUntil(what) { app.places == [.room(rid: "random")] }
            XCTAssertNil(app.keysPage, what)
            XCTAssertNil(page.secret, what)
            gate.open()
            try await waitUntil("answered") { !keys.isSaving }
            XCTAssertEqual(try said(), L10n.e2e_enabled_toast, what)
        }
    }

    // The question before leaving

    private func asks(_ leave: Leave) async throws {
        app.leave.ask(leave, serverId: "a")
        try await waitUntil("the warning") { app.leave.ask?.step == .warning }
    }

    func testTheQuestionLeadsToThePassword() async throws {
        a.onPending { true }
        for isLoading in [false, true] {
            for leave in [Leave.signOut, .remove] {
                core(says: .passphraseToSave)
                try await asks(leave)
                XCTAssertEqual(app.leave.ask?.showsPassword, true)
                // The alert keeps its words, and the page its empty box, until the keys are there.
                if isLoading { core(says: .loading) }
                app.leave.showsPassword()
                XCTAssertNil(app.leave.ask)
                let page = try XCTUnwrap(app.saving)
                page.seen(true)
                if isLoading { XCTAssertNil(page.secret) }
                core(says: .passphraseToSave)
                try await waitUntil("the words") { page.secret != nil }
                app.closeKeys()
                XCTAssertNil(app.leave.ask, "the way out begins by itself")
                XCTAssertFalse(a.calls.contains("logout"))
                XCTAssertEqual(core.removals, [])
            }
        }
    }

    /// Nobody goes on from there to nothing: a room that was asked for meanwhile opens.
    func testNothingIsLeftToBeShown() async throws {
        a.onPending { true }
        core(says: .passphraseToSave)
        try await asks(.signOut)
        core(says: .ready)
        core.onLink { _ in .openRoom(serverId: "a", rid: "random", path: nil, messageId: nil) }
        app.handleLink("rocketchat://x")
        try await waitUntil("the link") { app.roomRequest != nil }
        XCTAssertEqual(app.places, [])
        app.leave.showsPassword()
        XCTAssertNil(app.leave.ask)
        XCTAssertNil(app.keysPage)
        XCTAssertFalse(a.calls.contains("logout"))
        try await waitUntil("the room") { app.places == [.room(rid: "random")] }
    }

    /// Whoever wants to see the password has gone on from the link, as with every page that is opened by hand.
    func testThePasswordTakesThePlaceOfALink() async throws {
        a.onPending { true }
        core(says: .passphraseToSave)
        try await asks(.signOut)
        core.onLink { _ in .openRoom(serverId: "a", rid: "random", path: nil, messageId: nil) }
        app.handleLink("rocketchat://x")
        try await waitUntil("the link") { app.roomRequest != nil }
        app.leave.showsPassword()
        XCTAssertNotNil(app.saving)
        XCTAssertNil(app.roomRequest)
        app.closeKeys()
        account.readState()
        XCTAssertEqual(app.places, [])
    }

    /// Asked while the keys load, it waits for them as long as for the core.
    func testTheQuestionWaitsForTheKeys() async throws {
        a.onPending { true }
        core(says: .loading)
        for (state, hasButton) in [(Encryption.passphraseToSave, true), (.ready, false)] {
            core(says: .loading)
            let before = a.calls.count { $0 == "pending" }
            app.leave.ask(.signOut, serverId: "a")
            try await waitUntil("answered") { a.calls.count { $0 == "pending" } == before + 1 }
            try await quietWindow(0.1)
            XCTAssertEqual(app.leave.ask?.step, .asking)
            core(says: state)
            XCTAssertEqual(app.leave.ask?.step, .warning)
            XCTAssertEqual(app.leave.ask?.showsPassword, hasButton)
            app.leave.cancel()
        }
        XCTAssertFalse(a.calls.contains("logout"))
    }

    func testOnlyOnItsOwnScreenThePasswordCanBeShown() async {
        core(says: .passphraseToSave)
        XCTAssertEqual(app.passwordLeft(in: "a"), .shown)
        core(says: .loading)
        XCTAssertEqual(app.passwordLeft(in: "a"), .loading)
        core(says: .passphraseToSave)
        app.select("b")
        XCTAssertEqual(app.passwordLeft(in: "a"), .unsure)
    }

    func testWhatTheQuestionSaysOfThePassword() async throws {
        a.onPending { true }
        let hint = L10n.e2e_sign_out_warning_hint
        func says(_ leave: Leave, _ sentences: [LocalizedText], _ hasButton: Bool, _ what: String) async throws {
            try await asks(leave)
            XCTAssertEqual(app.leave.ask?.sentences(server: "x"), sentences, what)
            XCTAssertEqual(app.leave.ask?.showsPassword, hasButton, what)
            XCTAssertEqual(app.leave.ask?.title, L10n.e2e_sign_out_warning_title, what)
            app.leave.showsPassword()
            if !hasButton { XCTAssertNotNil(app.leave.ask, what) }
            app.leave.cancel()
            app.closeKeys()
        }
        core(says: .passphraseToSave)
        try await says(.signOut, [L10n.e2e_sign_out_warning_body, hint], true, "shown")
        try await says(.remove, [L10n.e2e_remove_warning_body, hint], true, "shown")
        // No answer of the core, but the state tells.
        a.onPending { throw FfiError.Internal(reason: "x") }
        try await says(.signOut, [L10n.e2e_sign_out_warning_body, hint], true, "an error")
        a.onPending { true }
        for state in [Encryption.ready, .off, .failed(failure: .storage, retrying: false)] {
            core(says: state)
            try await says(.signOut, [L10n.mobile_e2e_sign_out_unsure], false, "unsure")
            try await says(.remove, [L10n.mobile_e2e_remove_unsure], false, "unsure")
        }
        a.move(to: .signedOut(reason: nil))
        account.readState()
        try await says(.remove, [L10n.mobile_e2e_remove_signed_out_body], false, "signed out")
    }

    func testAWarningTakesItsPlace() async throws {
        _ = try opened()
        core.onLink { _ in .otherOrigin(serverId: "a", url: "https://x.example.com") }
        app.handleLink("rocketchat://x")
        try await waitUntil("the warning") { app.warning != nil }
        XCTAssertNil(app.keysPage)
        app.openKeys(of: "a")
        XCTAssertNil(app.keysPage)
    }
}
