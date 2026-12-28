import RustketCore
import XCTest

@testable import RustketKit

/// Links to a room: which one opens, and everything that ends the wait for it.
@MainActor
final class RoomLinkTests: XCTestCase {
    private let log = FakeLog()
    private let clock = ManualClock()
    private let (a, b) = (FakeAccount("a"), FakeAccount("b"))
    private var core: FakeCore!
    private var app: AppModel!
    private var revision: UInt64 = 10

    /// Two workspaces, signed in; `b` is still loading its rooms.
    override func setUp() async throws {
        for account in [a, b] {
            account.set(Records.state(2, id: account.id, phase: .signedIn, connection: .online, user: "alice"))
        }
        a.set(list(2, "general", "random"))
        b.set(list(2, loaded: false))
        core = FakeCore([a, b])
        let log = log
        app = AppModel(core: core, clock: clock.model, log: { log.write($0) })
        app.launch()
        app.scene(.active)
        try await waitUntil("started") { app.screen == .home(id: "a") }
    }

    override func tearDown() async throws {
        try await closeInTime(app)
        app = nil
        XCTAssertEqual(log.lines, [])
    }

    private func list(_ revision: UInt64, loaded: Bool = true, filter: String = "", _ rids: String...)
        -> RoomListSnapshot
    {
        let rows = rids.map { Records.row($0, name: "Name of \($0)", roomName: "own-\($0)") }
        let section = RoomSection(
            id: "channels", kind: nil, title: .verbatim(text: "channels"), rooms: rows, folded: nil)
        return RoomListSnapshot(
            revision: revision, filter: filter, loaded: loaded, sections: rids.isEmpty ? [] : [section])
    }

    /// The person goes elsewhere before the way has asked for anything.
    func testAWayThatEndsBeforeItsBeginning() async throws {
        app.roomRequest = RoomRequest(server: "a", rid: "outside", path: nil)
        app.isCalm = true
        app.followRequest()
        XCTAssertTrue(app.roomRequest == nil)
        app.dropRequest()
        try await quietWindow(0.05)
        XCTAssertFalse(app.isOnTheWay)
        XCTAssertEqual(a.targets, [])
    }

    private func model(_ account: FakeAccount) -> AccountModel { app.accounts[account === a ? 0 : 1] }

    private func publish(_ account: FakeAccount, _ list: RoomListSnapshot) async throws {
        account.set(list)
        try account.observer?.onRoomList(list: list)
        try await waitUntil("the list") { model(account).rooms.latest.revision == list.revision }
    }

    private func publish(
        _ account: FakeAccount, _ phase: AccountPhase, _ connection: Connection = .online,
        _ sync: SyncStatus = .idle, user: String? = nil
    ) async throws {
        revision += 1
        let next = revision
        account.set(Records.state(next, id: account.id, phase: phase, connection: connection, sync: sync, user: user))
        try account.observer?.onState(state: account.state())
        try await waitUntil("the state") { model(account).state.revision == next }
    }

    /// Hands over a link to a room and waits until the app has its answer.
    private func open(_ server: FakeAccount, rid: String? = nil, path: String? = nil) async throws {
        let id = server.id
        core.onLink { _ in .openRoom(serverId: id, rid: rid, path: path, messageId: nil) }
        try await handOver()
        XCTAssertEqual(app.selectedAccount?.id, id)
    }

    private func handOver() async throws {
        let before = core.links.count
        app.handleLink("rocketchat://x")
        try await waitUntil("the answer") { core.links.count == before + 1 && app.browser.linksUnderWay == 0 }
    }

    /// A link to a room of `b`, which waits for the first load.
    private func waitForB() async throws {
        try await open(b, rid: "later")
        XCTAssertTrue(app.roomRequest == RoomRequest(server: "b", rid: "later", path: nil))
        XCTAssertEqual(app.places, [])
        XCTAssertNil(app.messages.current)
    }

    /// The list that the request waited for changes nothing any more.
    private func nothingComes() async throws {
        XCTAssertTrue(app.roomRequest == nil)
        let path = app.navigator.path
        try await publish(b, list(90, "later"))
        XCTAssertEqual(app.navigator.path, path)
        XCTAssertNil(app.messages.current)
    }

    func testARoomThatIsInTheListOpensAtOnce() async throws {
        try await open(a, rid: "random")
        XCTAssertEqual(app.navigator.path, HomePath(server: "a", places: [.room(rid: "random")]))
        XCTAssertTrue(app.roomRequest == nil)
        try await open(a, path: "channel/own-general?msg=m1")
        XCTAssertEqual(app.places, [.room(rid: "general")])
        XCTAssertNil(app.messages.current)
        // The page has its name also when nothing is loaded any more.
        try await publish(a, list(11, loaded: false))
        XCTAssertNotEqual(model(a).rooms.place("general"), .waiting)
    }

    func testARoomOfAnotherWorkspaceWaitsForItsFirstLoad() async throws {
        try await waitForB()
        try await publish(b, list(11, loaded: false, "saved"))
        XCTAssertEqual(app.places, [])
        // Another workspace's list decides nothing.
        try await publish(a, list(11, "later"))
        XCTAssertEqual(app.places, [])
        try await publish(b, list(12, loaded: false, "saved", "later"))
        XCTAssertEqual(app.navigator.path, HomePath(server: "b", places: [.room(rid: "later")]))
        XCTAssertTrue(app.roomRequest == nil)
    }

    func testARoomThatComesInTheBackgroundOpensWithTheApp() async throws {
        try await waitForB()
        await app.scene(.background)?.value
        try await publish(b, list(11, "later"))
        XCTAssertEqual(app.places, [])
        app.scene(.active)
        try await waitUntil("the room") {
            app.navigator.path == HomePath(server: "b", places: [.room(rid: "later")])
        }
        XCTAssertTrue(app.roomRequest == nil)
    }

    func testAnUnknownRoomIsToldOnceTheListHasLoaded() async throws {
        app.open(.account)
        try await waitForB()
        try await publish(b, list(11, "other"))
        XCTAssertEqual(app.screen, .home(id: "b"))
        try await denied()
        XCTAssertEqual(app.places, [])
        XCTAssertTrue(app.roomRequest == nil)
        XCTAssertFalse(clock.waits.contains(.seconds(1)))
    }

    /// Told only after a moment.
    private func denied() async throws {
        try await waitUntil("the moment") { clock.waits.contains(.seconds(1)) }
        XCTAssertNil(app.messages.current)
        clock.advance(by: .seconds(1))
        try await waitUntil("told") { app.messages.current != nil }
        XCTAssertEqual(app.messages.current?.text, L10n.mobile_link_room_not_found)
    }

    /// The list of before says that it is loaded, and does not know what came while the app was away.
    func testARoomThatCameWhileTheAppWasAwayIsNotDenied() async throws {
        try await publish(a, .suspended, .offline, user: "alice")
        try await open(a, rid: "new")
        for (phase, connection, sync) in [
            (.suspended, .offline, .idle), (.signedIn, .connecting, .idle), (.signedIn, .online, .loading),
        ] as [(AccountPhase, Connection, SyncStatus)] {
            try await publish(a, phase, connection, sync, user: "alice")
            clock.advance(by: .seconds(100))
            try await quietWindow(0.05)
            XCTAssertNil(app.messages.current)
            XCTAssertFalse(app.roomRequest == nil)
        }
        // The state comes first.
        try await publish(a, .signedIn, user: "alice")
        XCTAssertNil(app.messages.current)
        try await publish(a, list(20, "general", "random", "new"))
        XCTAssertEqual(app.places, [.room(rid: "new")])
        clock.advance(by: .seconds(100))
        try await quietWindow(0.05)
        XCTAssertNil(app.messages.current)
    }

    func testTheMomentBeforeADenialStartsAnewOnlyWhenTheConnectionWasLost() async throws {
        try await open(a, rid: "nobody")
        try await waitUntil("the moment") { clock.waits.contains(.seconds(1)) }
        clock.advance(by: .milliseconds(600))
        try await publish(a, .signedIn, .connecting, user: "alice")
        try await waitUntil("stopped") { !clock.waits.contains(.milliseconds(400)) }
        try await publish(a, .signedIn, user: "alice")
        try await waitUntil("anew") { clock.waits.contains(.seconds(1)) }
        clock.advance(by: .milliseconds(600))
        // Nothing that matters here has changed.
        try await publish(a, .signedIn, user: "alice")
        try await publish(a, list(20, "general"))
        XCTAssertTrue(clock.waits.contains(.milliseconds(400)))
        XCTAssertNil(app.messages.current)
        clock.advance(by: .milliseconds(400))
        try await waitUntil("told") { app.messages.current != nil }
        XCTAssertEqual(app.messages.current?.text, L10n.mobile_link_room_not_found)
    }

    func testTheMomentBeforeADenialEndsWithTheRequest() async throws {
        try await open(a, rid: "nobody")
        try await waitUntil("the moment") { clock.waits.contains(.seconds(1)) }
        app.open(.account)
        try await waitUntil("stopped") { !clock.waits.contains(.seconds(1)) }
        try await open(a, rid: "nobody")
        try await waitUntil("the moment") { clock.waits.contains(.seconds(1)) }
        try await closeInTime(app)
        try await waitUntil("closed") { !clock.waits.contains(.seconds(1)) }
        XCTAssertNil(app.messages.current)
    }

    // Several links

    /// The core still looks at the first link when it has answered the second.
    func testTheNewestLinkWinsWhicheverIsAnsweredFirst() async throws {
        let gate = Gate()
        core.onLink { link in
            let isFirst = link.hasSuffix("1")
            if isFirst { await gate.pass() }
            return .openRoom(
                serverId: isFirst ? "b" : "a", rid: isFirst ? "general" : "random", path: nil, messageId: nil)
        }
        app.handleLink("rocketchat://1")
        try await waitUntil("the first") { core.links.count == 1 }
        app.handleLink("rocketchat://2")
        try await waitUntil("the second") { app.places == [.room(rid: "random")] }
        gate.open()
        try await waitUntil("both") { app.browser.linksUnderWay == 0 }
        XCTAssertEqual(app.navigator.path, HomePath(server: "a", places: [.room(rid: "random")]))
        XCTAssertTrue(app.roomRequest == nil)
    }

    /// Only a newer link that led somewhere takes an older one's room away.
    func testANewerLinkThatLeadsNowhereLeavesTheRoom() async throws {
        let newer: [(LinkOutcome, opens: Bool)] = [
            (.ignored, true), (.unsupported, true), (.offerAddServer(url: "https://chat.example.com"), false),
        ]
        for (outcome, opens) in newer {
            let gate = Gate()
            core.onLink { link in
                guard link.hasSuffix("1") else { return outcome }
                await gate.pass()
                return .openRoom(serverId: "a", rid: "random", path: nil, messageId: nil)
            }
            let before = core.links.count
            app.handleLink("rocketchat://1")
            try await waitUntil("the older") { core.links.count == before + 1 }
            app.handleLink("rocketchat://2")
            try await waitUntil("the newer") { core.links.count == before + 2 && app.browser.linksUnderWay == 1 }
            gate.open()
            try await waitUntil("both") { app.browser.linksUnderWay == 0 }
            XCTAssertEqual(app.places, opens ? [.room(rid: "random")] : [])
            XCTAssertEqual(app.navigator.addServer, !opens)
            app.setPath([], for: "a")
        }
    }

    func testAnOlderLinkIsNotAnsweredWhileANewerOneIsLookedAt() async throws {
        for isRoom in [true, false] {
            try await open(a, rid: "nobody")
            let gate = Gate()
            core.onLink { _ in
                await gate.pass()
                return isRoom ? .openRoom(serverId: "a", rid: "random", path: nil, messageId: nil) : .ignored
            }
            let before = core.links.count
            app.handleLink("rocketchat://x")
            try await waitUntil("looked at") { core.links.count == before + 1 }
            clock.advance(by: .seconds(100))
            try await publish(a, list(UInt64(20 + before), "general", "random"))
            try await quietWindow(0.05)
            XCTAssertNil(app.messages.current)
            gate.open()
            if isRoom {
                try await waitUntil("the newer one's room") { app.places == [.room(rid: "random")] }
                XCTAssertNil(app.messages.current)
            } else {
                // One that leads nowhere takes nothing away.
                try await waitUntil("told") {
                    clock.advance(by: .seconds(1))
                    return app.messages.current != nil
                }
            }
        }
    }

    func testTheLinkClosesTheSearchAndWaitsForTheWholeList() async throws {
        let rooms = model(a).rooms
        rooms.openSearch()
        rooms.type("gen")
        try await waitUntil("the pause") { !clock.waits.isEmpty }
        clock.advance(by: FilterSender.pause)
        try await waitUntil("sent") { a.filters == ["gen"] }
        try await publish(a, list(11, filter: "gen", "general"))
        try await open(a, rid: "random")
        XCTAssertNil(rooms.searchText)
        XCTAssertEqual(app.places, [])
        XCTAssertNil(app.messages.current)
        try await waitUntil("the empty filter") { a.filters == ["gen", ""] }
        try await publish(a, list(12, "general", "random"))
        XCTAssertEqual(app.places, [.room(rid: "random")])
    }

    /// The room is found only after the sign-in.
    func testALinkWaitsForTheSignIn() async throws {
        try await publish(b, .signedOut(reason: nil))
        try await open(b, rid: "later")
        XCTAssertEqual(app.screen, .login(id: "b"))
        XCTAssertNil(app.messages.current)
        b.set(list(20, "later"))
        try await publish(b, .signedIn, user: "alice")
        XCTAssertEqual(app.places, [.room(rid: "later")])
    }

    func testALinkLetsTheListGo() async throws {
        model(a).rooms.touch(true)
        try await publish(a, list(11, "random"))
        XCTAssertEqual(model(a).rooms.shown.revision, 2)
        try await open(a, rid: "random")
        XCTAssertEqual(app.places, [.room(rid: "random")])
        XCTAssertEqual(model(a).rooms.shown.revision, 11)
    }

    // Everything that ends the wait

    func testARowThatIsTappedMeanwhile() async throws {
        try await waitForB()
        try await publish(b, list(11, loaded: false, "saved"))
        app.open(.room(rid: "saved"))
        XCTAssertEqual(app.places, [.room(rid: "saved")])
        XCTAssertTrue(app.roomRequest == nil)
        try await publish(b, list(90, "saved", "later"))
        XCTAssertEqual(app.places, [.room(rid: "saved")])
        XCTAssertNil(app.messages.current)
    }

    func testASearchThatIsOpenedMeanwhile() async throws {
        try await waitForB()
        let rooms = model(b).rooms
        // Nothing typed yet, and closed again before the room comes.
        rooms.openSearch()
        XCTAssertTrue(app.roomRequest == nil)
        rooms.closeSearch()
        try await nothingComes()
        XCTAssertEqual(app.places, [])
    }

    func testMyAccountMeanwhile() async throws {
        try await waitForB()
        app.open(.account)
        try await nothingComes()
        XCTAssertEqual(app.places, [.account])
    }

    func testAnotherWorkspaceMeanwhile() async throws {
        try await waitForB()
        app.select("a")
        try await nothingComes()
        XCTAssertEqual(app.selectedAccount?.id, "a")
    }

    func testTheSameWorkspaceChosenAgainKeepsIt() async throws {
        try await waitForB()
        app.select("b")
        XCTAssertFalse(app.roomRequest == nil)
    }

    func testAddAWorkspaceMeanwhile() async throws {
        try await waitForB()
        app.openAddServer()
        try await nothingComes()
        app.back()
        XCTAssertEqual(app.places, [])
    }

    func testANewerLinkTakesItsPlace() async throws {
        try await waitForB()
        try await open(b, rid: "newer")
        XCTAssertTrue(app.roomRequest == RoomRequest(server: "b", rid: "newer", path: nil))
        try await publish(b, list(11, loaded: false, "later"))
        XCTAssertEqual(app.places, [])
        core.onLink { _ in .offerAddServer(url: "https://chat.example.com") }
        try await handOver()
        XCTAssertTrue(app.navigator.addServer)
        XCTAssertTrue(app.roomRequest == nil)
    }

    func testALinksWarningEndsIt() async throws {
        try await waitForB()
        core.onLink { _ in .otherOrigin(serverId: "a", url: "http://a.example.com:8080") }
        try await handOver()
        XCTAssertNotNil(app.warning)
        try await nothingComes()
    }

    func testASignOutMeanwhile() async throws {
        try await waitForB()
        // Another workspace's end is not this one's.
        try await publish(a, .signedOut(reason: .forceLogout))
        XCTAssertFalse(app.roomRequest == nil)
        try await publish(b, .signedOut(reason: .forceLogout))
        XCTAssertTrue(app.roomRequest == nil)
        b.set(list(20, "later"))
        try await publish(b, .signedIn, user: "alice")
        XCTAssertEqual(app.places, [])
    }

    private func ask(_ leave: Leave, of server: FakeAccount) async throws {
        app.leave.ask(leave, serverId: server.id)
        try await waitUntil("the question") { app.leave.ask?.step == .confirm }
    }

    /// The link came last: it is not lost with the question.
    func testALinkUnderAQuestionOpensAfterCancel() async throws {
        app.open(.account)
        try await ask(.remove, of: a)
        try await open(a, rid: "random")
        XCTAssertEqual(app.places, [])
        XCTAssertNotNil(app.leave.ask)
        app.leave.cancel()
        XCTAssertEqual(app.places, [.room(rid: "random")])
        XCTAssertTrue(app.roomRequest == nil)
    }

    func testAnUnknownRoomUnderAQuestionIsToldAfterCancel() async throws {
        try await ask(.remove, of: a)
        try await open(a, rid: "nobody")
        clock.advance(by: .seconds(2))
        XCTAssertNil(app.messages.current)
        app.leave.cancel()
        try await denied()
    }

    func testALinkUnderAQuestionGoesWithItsWorkspace() async throws {
        try await ask(.remove, of: a)
        try await open(a, rid: "random")
        app.leave.confirmed()
        XCTAssertTrue(app.places.isEmpty, "a room of the workspace that goes")
        try await waitUntil("removed") { app.accounts.count == 1 }
        XCTAssertTrue(app.roomRequest == nil)
        XCTAssertEqual(app.places, [])
    }

    /// What is typed in its room meanwhile would go with the sign-out.
    func testALinkUnderASignOutWaits() async throws {
        for isRefused in [false, true] {
            let gate = Gate()
            a.onLogout {
                await gate.pass()
                if isRefused { throw FfiError.Timeout }
            }
            app.open(.account)
            app.leave.ask(.signOut, serverId: "a")
            let account = try XCTUnwrap(app.selectedAccount)
            try await waitUntil("signing out") { account.signingOut }
            try await open(a, rid: "random")
            try await publish(a, list(revision + 1, "general", "random"))
            revision += 1
            try await quietWindow(0.05)
            XCTAssertEqual(app.places, [])
            XCTAssertFalse(app.roomRequest == nil, "it waits")
            if !isRefused {
                a.set(Records.state(revision + 1, id: "a", phase: .signedOut(reason: nil)))
                revision += 1
            }
            gate.open()
            try await waitUntil("its end") { !account.signingOut }
            if isRefused {
                try await waitUntil("the room") { app.places == [.room(rid: "random")] }
                app.messages.close(try XCTUnwrap(app.messages.current).id)
                XCTAssertEqual(log.taken().count, 1)
            } else {
                try await waitUntil("signed out") { app.screen == .login(id: "a") }
                XCTAssertTrue(app.roomRequest == nil)
                XCTAssertEqual(app.places, [])
                try await publish(a, .signedIn, user: "alice")
            }
        }
    }

    func testALinkToAnotherWorkspaceEndsTheQuestion() async throws {
        try await publish(b, list(11, "later"))
        try await ask(.remove, of: a)
        try await open(b, rid: "later")
        XCTAssertNil(app.leave.ask)
        XCTAssertEqual(app.places, [.room(rid: "later")])
        XCTAssertEqual(app.accounts.count, 2)
    }

    func testARemovalMeanwhile() async throws {
        try await waitForB()
        // Whoever is asked now has gone on to something else.
        try await ask(.remove, of: b)
        XCTAssertTrue(app.roomRequest == nil)
        try await publish(b, list(11, "later"))
        XCTAssertEqual(app.places, [])
        app.leave.cancel()
        XCTAssertEqual(app.places, [])
        try await open(b, rid: "nobody", path: nil)
        try await denied()
        app.messages.close(try XCTUnwrap(app.messages.current).id)
        try await publish(b, list(12, loaded: false))
        try await open(b, rid: "later")
        app.leave.ask(.remove, serverId: "b")
        try await waitUntil("the question") { app.leave.ask?.step == .confirm }
        app.leave.confirmed()
        try await waitUntil("removed") { app.accounts.count == 1 }
        XCTAssertTrue(app.roomRequest == nil)
        XCTAssertEqual(app.places, [])
    }

    func testTheClosedAppFollowsNothing() async throws {
        try await waitForB()
        try await closeInTime(app)
        XCTAssertTrue(app.roomRequest == nil)
    }

    /// The word of the path is the id of one room, the own name of another and the shown name of a third.
    func testAPathOpensOnlyARoomOfItsKind() async {
        let named: [RoomKind] = [.channel, .private, .team(private: true), .discussion]
        let kinds = named + [.direct, .groupDirect, .omnichannel]
        /// The kinds of the rooms that open.
        func opened(_ path: String, _ row: (RoomKind) -> RoomRow) -> [RoomKind] {
            kinds.filter { kind in
                let list = Records.list(1, Records.section("s", row(kind)))
                let request = RoomRequest(server: "a", rid: nil, path: path)
                return RoomLinks.decide(request, list: list, loaded: true, signedIn: true) != .notFound
            }
        }
        for (path, byId, byName) in [
            ("channel/x", named, named), ("/group/x?msg=m/1", named, named),
            ("direct/x", [.direct, .groupDirect], [.direct]), ("live/x", [.omnichannel], []),
            ("Channel/x", [], []), ("home/x", [], []), ("x", [], []), ("channel", [], []), ("a/channel/x", [], []),
        ] as [(String, [RoomKind], [RoomKind])] {
            XCTAssertEqual(opened(path) { Records.row("x", name: "shown", roomName: "own", kind: $0) }, byId, path)
            XCTAssertEqual(opened(path) { Records.row("id", name: "shown", roomName: "x", kind: $0) }, byName, path)
            XCTAssertEqual(opened(path) { Records.row("id", name: "x", roomName: "own", kind: $0) }, [], path)
        }
        // Another room can have the name that only looks the same.
        XCTAssertEqual(opened("channel/caf%C3%A9") { Records.row("id", roomName: "caf\u{E9}", kind: $0) }, named)
        XCTAssertEqual(opened("channel/caf%C3%A9") { Records.row("id", roomName: "cafe\u{301}", kind: $0) }, [])
    }

    func testARequestIsNotPrinted() async throws {
        let request = RoomRequest(server: "s-7Hq", rid: "rid-7Hq", path: "channel/name-7Hq")
        XCTAssertTrue(request.name == "name-7Hq")
        let answer = RoomLinks.Answer.open(Records.row("rid-7Hq"))
        for value in [request, answer, LinkRoute(room: request)] as [Any] {
            var text = "\(value)" + String(reflecting: value)
            dump(value, to: &text)
            XCTAssertFalse(text.contains("7Hq"), "\(type(of: value))")
        }
    }

    /// The search of a workspace that is left is over.
    func testAnotherWorkspaceClosesTheSearch() async throws {
        let rooms = model(a).rooms
        rooms.openSearch()
        rooms.type("gen")
        app.select("a")
        XCTAssertEqual(rooms.searchText, "gen")
        app.openAddServer()
        app.back()
        XCTAssertEqual(rooms.searchText, "gen")
        app.select("b")
        XCTAssertNil(rooms.searchText)
        try await waitUntil("the empty filter") { a.filters == [""] }
        XCTAssertEqual(b.filters, [])
    }

    func testARowOfTheSearchOpens() async throws {
        let rooms = model(a).rooms
        rooms.openSearch()
        rooms.type("gen")
        try await publish(a, list(11, filter: "gen", "general"))
        app.open(.room(rid: "general"))
        XCTAssertEqual(app.places, [.room(rid: "general")])
        XCTAssertEqual(rooms.searchText, "gen")
        // The room leaves the filtered list: that is not its end.
        try await publish(a, list(12, filter: "gen"))
        XCTAssertEqual(app.places, [.room(rid: "general")])
    }
}
