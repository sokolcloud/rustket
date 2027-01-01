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
            Encryption.off, .loading, .passphraseToSave, .ready, .readOnly, .failed(failure: .network, retrying: false),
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
