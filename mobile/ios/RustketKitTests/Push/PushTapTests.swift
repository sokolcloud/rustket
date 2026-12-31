import RustketCore
import XCTest

@testable import RustketKit

/// Where the tap on a notification leads, and everything that ends the wait for its room. The `userInfo` here is
/// "<account> <room> <thread>", read by the fake core.
@MainActor
final class PushTapTests: XCTestCase {
    private let log = FakeLog()
    private let clock = ManualClock()
    /// Without the permission the number on the icon waits for no server: every wait here is that for the room.
    private let push = FakePush(.denied)
    private let window = FakeWindow()
    private let (a, b) = (FakeAccount("a"), FakeAccount("b"))
    private var core: FakeCore!
    private var app: AppModel!
    private var revision: UInt64 = 10
    private var taps = 0
    /// What the server was asked for by something else than a tap.
    private var asked = 0

    /// Two workspaces, signed in and online.
    override func setUp() async throws {
        for account in [a, b] {
            account.set(
                Records.state(2, id: account.id, phase: .signedIn, connection: .online, user: "user-\(account.id)"))
        }
        a.set(list(2, "general", "random"))
        b.set(list(2, "other"))
        core = FakeCore([a, b])
        core.onNote { info in
            let words = info.split(separator: " ").map(String.init)
            guard let account = words.first else { return nil }
            return Records.note(
                account, words.count > 1 ? words[1] : nil, thread: words.count > 2 ? words[2] : nil)
        }
    }

    override func tearDown() async throws {
        if let app { try await closeInTime(app) }
        app = nil
        XCTAssertEqual(log.lines.filter { !$0.hasPrefix("push token") }, [])
        XCTAssertEqual(a.targets.count + b.targets.count, asked, "the server was asked for a room")
    }

    private func make() {
        let log = log
        app = AppModel(
            core: core, window: window, clock: clock.model, push: push, pushName: "app", log: { log.write($0) })
    }

    private func start() async throws {
        make()
        app.launch()
        app.scene(.active)
        try await waitUntil("started") { app.lifecycle.isResumed && app.push.isOn != nil }
        XCTAssertEqual(app.screen, .home(id: "a"))
    }

    private func list(_ revision: UInt64, loaded: Bool = true, _ rids: String...) -> RoomListSnapshot {
        let section = RoomSection(
            id: "channels", kind: nil, title: .verbatim(text: "channels"), rooms: rids.map { Records.row($0) },
            folded: nil)
        return RoomListSnapshot(revision: revision, filter: "", loaded: loaded, sections: [section])
    }

    private func model(_ account: FakeAccount) -> AccountModel { app.accounts[account === a ? 0 : 1] }

    private func publish(_ account: FakeAccount, _ list: RoomListSnapshot) async throws {
        account.set(list)
        try account.observer?.onRoomList(list: list)
        try await waitUntil("the list") { model(account).rooms.latest.revision == list.revision }
    }

    private func publish(_ account: FakeAccount, _ phase: AccountPhase, user: String? = nil) async throws {
        revision += 1
        let next = revision
        account.set(Records.state(next, id: account.id, phase: phase, connection: .online, user: user))
        try account.observer?.onState(state: account.state())
        try await waitUntil("the state") { model(account).state.revision == next }
    }

    private func tap(_ info: String) {
        taps += 1
        push.tap(DeliveredPush(id: "push-\(taps)", date: .now, userInfo: info))
    }

    /// Taps and waits until the note has been looked at.
    private func open(_ info: String) async throws {
        tap(info)
        try await waitUntil("looked at") { app.answered == app.links }
    }

    private func isAt(_ account: String, _ rids: String..., line: UInt = #line) {
        XCTAssertEqual(app.selectedAccount?.id, account, line: line)
        XCTAssertEqual(app.places, rids.map { .room(rid: $0) }, line: line)
    }

    private var isWaiting: Bool { clock.waits.contains { $0 > .seconds(1) } }

    /// The tap that has waited for its room is given up after 15 s, not before.
    private func givenUp(after passed: Duration = .zero) async throws {
        try await waitUntil("the wait") { clock.waits.contains(.seconds(15) - passed) }
        clock.advance(by: .seconds(15) - passed - .milliseconds(1))
        try await quietWindow(0.05)
        XCTAssertNil(app.messages.current)
        XCTAssertNotNil(app.roomRequest)
        clock.advance(by: .milliseconds(1))
        try await waitUntil("given up") { app.roomRequest == nil }
    }

    private func toldNotFound() throws {
        XCTAssertEqual(app.messages.current?.text, L10n.mobile_link_room_not_found)
        app.messages.close(try XCTUnwrap(app.messages.current).id)
        XCTAssertNil(app.messages.current)
    }

    // Where it leads

    func testTheRoomOfTheListOpens() async throws {
        try await start()
        try await open("a random")
        isAt("a", "random")
        try await open("b other thread")
        // A thread's is over its room.
        XCTAssertEqual(app.selectedAccount?.id, "b")
        XCTAssertTrue(app.places == [.room(rid: "other"), .chat(Chat(rid: "other", thread: "thread"))])
        app.open(.account)
        app.openNotices()
        XCTAssertEqual(app.places.count, 2)
        // Without a room: the list of its workspace.
        try await open("a")
        isAt("a")
        try await open("a general")
        try await open("a")
        isAt("a")
        XCTAssertNil(app.roomRequest)
        XCTAssertNil(app.messages.current)
    }

    /// The thread waits as a room does, and what is on screen is left only for both.
    func testAThreadWaitsForItsRoom() async throws {
        try await start()
        app.open(.room(rid: "general"))
        try await open("a new thread")
        isAt("a", "general")
        try await publish(a, list(20, "general", "new"))
        XCTAssertTrue(app.places == [.room(rid: "new"), .chat(Chat(rid: "new", thread: "thread"))])
        try await waitUntil("open") { app.room(Chat(rid: "new", thread: "thread"))?.phase == .open }
        // On top already.
        let model = app.room(Chat(rid: "new", thread: "thread"))
        try await open("a new thread")
        XCTAssertTrue(app.room(Chat(rid: "new", thread: "thread")) === model)
        XCTAssertNil(app.messages.current)
        // Its room alone.
        try await open("a new")
        isAt("a", "new")
        // Of a room that never comes: told as for a room.
        try await open("a other thread")
        try await givenUp()
        try toldNotFound()
        isAt("a", "new")
    }

    /// One that is gone says so over its room.
    func testAThreadThatIsGone() async throws {
        try await start()
        a.onOpenChat { chat in if chat.thread != nil { throw FfiError.Refused(refusal: .messageGone) } }
        try await open("a random thread")
        try await waitUntil("told") { app.messages.current != nil }
        isAt("a", "random")
        XCTAssertEqual(
            app.messages.current?.text, Sentences.inRoom(FfiError.Refused(refusal: .messageGone)))
        _ = log.taken()
    }

    /// The person comes back to the thread that they had tapped for.
    func testTheBackgroundWhileAThreadOpens() async throws {
        try await start()
        let gate = Gate()
        a.onOpenChat { chat in if chat.thread != nil { await gate.pass() } }
        try await open("a random thread")
        try await waitUntil("asked") { a.openers.count == 2 }
        try await FakeLife.returns("the background") { [app] in await app!.scene(.background)?.value }
        isAt("a", "random")
        gate.open()
        a.onOpenChat(nil)
        try await waitUntil("let go") { a.opened.contains { $0.tmid() != nil && $0.count("detach") == 1 } }
        isAt("a", "random")
        app.scene(.active)
        try await waitUntil("the thread") { app.places.count == 2 }
        XCTAssertTrue(app.places.last == .chat(Chat(rid: "random", thread: "thread")))
        XCTAssertNil(app.messages.current)
    }

    /// The room on top stays as it is, with its model.
    func testTheRoomOnTopStays() async throws {
        try await start()
        app.open(.room(rid: "general"))
        let room = try XCTUnwrap(app.room("general"))
        try await waitUntil("open") { room.phase == .open }
        try await open("a general")
        isAt("a", "general")
        XCTAssertTrue(app.room("general") === room)
        XCTAssertNil(app.roomRequest)
    }

    func testWithoutATargetNothingMoves() async throws {
        try await start()
        app.open(.room(rid: "random"))
        for info in ["", "gone general", "a\u{7} general", String(repeating: "a", count: 256) + " general"] {
            try await open(info)
            isAt("a", "random")
            XCTAssertNil(app.roomRequest)
            XCTAssertNil(app.messages.current)
        }
        // Its room is none: the workspace is known all the same.
        for room in ["r\u{7}", "r\u{85}", String(repeating: "r", count: 256)] {
            app.open(.room(rid: "random"))
            try await open("a \(room)")
            isAt("a")
            XCTAssertNil(app.roomRequest)
        }
    }

    func testAWorkspaceThatIsBeingRemovedIsNotOpened() async throws {
        try await start()
        let gate = Gate()
        core.onRemove { await gate.pass() }
        app.leave.ask(.remove, serverId: "a")
        try await waitUntil("the question") { app.leave.ask?.step == .confirm }
        app.leave.confirmed()
        try await waitUntil("removing") { app.removing == ["a"] }
        app.select("b")
        try await open("a general")
        isAt("b")
        XCTAssertNil(app.roomRequest)
        gate.open()
        try await waitUntil("removed") { app.accounts.count == 1 }
    }

    // When it may lead anywhere

    func testATapBeforeTheStartOpensOnceAfterIt() async throws {
        // Before there is an app at all.
        tap("b other")
        let gate = Gate()
        core.life.hold(.start, at: gate)
        make()
        app.launch()
        try await quietWindow(0.05)
        XCTAssertEqual(app.screen, .starting)
        gate.open()
        try await waitUntil("started") { app.lifecycle.state == .started && app.answered == 1 }
        // The core does not go on yet.
        isAt("b")
        app.scene(.active)
        try await waitUntil("the room") { !app.places.isEmpty }
        isAt("b", "other")
        app.setPath([], for: "b")
        try await publish(b, list(20, "other", "another"))
        isAt("b")
    }

    func testATapUnderTheTermsIsDropped() async throws {
        core.set(pending: true)
        make()
        // Also when they were pending only before the start.
        tap("b other")
        XCTAssertEqual(log.taken(), ["notification dropped: the terms are pending"])
        app.launch()
        app.scene(.active)
        try await waitUntil("started") { app.screen == .terms }
        tap("b other")
        XCTAssertEqual(log.taken(), ["notification dropped: the terms are pending"])
        app.terms.accept()
        try await waitUntil("accepted") { app.screen == .home(id: "a") }
        try await quietWindow(0.05)
        isAt("a")
    }

    func testATapUnderASignInInTheBrowserIsDropped() async throws {
        b.set(Records.state(3, id: "b"))
        try await start()
        app.select("b")
        let gate = Gate()
        b.onBegin { _ in
            await gate.pass()
            throw FfiError.Cancelled
        }
        // It began while the note was read.
        let busy = Busy()
        core.onNote { _ in
            busy.enter()
            return Records.note("a", "general")
        }
        tap("a general")
        try await waitUntil("being read") { busy.entered == 1 }
        let login = model(b).login
        let run = Task { await login.begin(nil) }
        try await waitUntil("in the browser") { app.isInBrowser }
        busy.open()
        try await waitUntil("looked at") { app.answered == app.links }
        XCTAssertEqual(log.taken().last, "notification dropped: a sign-in is in the browser")
        tap("a general")
        XCTAssertEqual(log.taken(), ["notification dropped: a sign-in is in the browser"])
        isAt("b")
        XCTAssertNil(app.roomRequest)
        gate.open()
        await run.value
        _ = log.taken()
    }

    // The wait

    /// Also a list that has loaded, of an account that is up to date, says nothing before.
    func testARoomThatNeverComesIsGivenUpAfterFifteenSeconds() async throws {
        try await start()
        app.open(.room(rid: "general"))
        let room = try XCTUnwrap(app.room("general"))
        try await open("a new")
        isAt("a", "general")
        try await givenUp()
        try toldNotFound()
        isAt("a", "general")
        XCTAssertTrue(app.room("general") === room)
        // The next one waits anew.
        try await open("a new")
        try await givenUp()
        try toldNotFound()
    }

    func testARoomThatComesLateOpens() async throws {
        try await start()
        app.open(.room(rid: "general"))
        try await open("a new")
        try await waitUntil("the wait") { isWaiting }
        clock.advance(by: .seconds(14))
        isAt("a", "general")
        try await publish(a, list(20, "general", "new"))
        isAt("a", "new")
        try await waitUntil("no wait") { !isWaiting }
        clock.advance(by: .seconds(5))
        try await quietWindow(0.05)
        XCTAssertNil(app.messages.current)
    }

    /// The list that came last is not complete: it is given up all the same.
    func testARoomThatNeverComesIntoAListThatIsStillLoading() async throws {
        b.set(list(3, loaded: false))
        try await start()
        try await open("b new")
        try await givenUp()
        try toldNotFound()
        isAt("b")
    }

    /// The core tells what came meanwhile only once it has gone on.
    func testTheWaitBeginsWhenTheCoreGoesOnAndAnewAfterTheBackground() async throws {
        try await start()
        try await FakeLife.returns("the background") { [app] in await app!.scene(.background)?.value }
        try await open("a new")
        try await quietWindow(0.05)
        XCTAssertFalse(isWaiting)
        app.scene(.active)
        try await waitUntil("the wait") { clock.waits.contains(.seconds(15)) }
        clock.advance(by: .seconds(10))
        try await FakeLife.returns("the background") { [app] in await app!.scene(.background)?.value }
        try await waitUntil("no wait") { !isWaiting }
        clock.advance(by: .seconds(100))
        app.scene(.active)
        try await givenUp()
        try toldNotFound()
    }

    /// Also one that is over by then says nothing under the question.
    func testAQuestionHoldsTheTapBack() async throws {
        try await start()
        app.leave.ask(.remove, serverId: "a")
        try await waitUntil("the question") { app.leave.ask?.step == .confirm }
        try await open("a new")
        try await quietWindow(0.05)
        XCTAssertFalse(isWaiting)
        app.leave.cancel()
        try await givenUp()
        try toldNotFound()
    }

    func testWhereNobodyIsSignedInItOpensAfterTheSignInOrIsGivenUpWithoutAWord() async throws {
        b.set(Records.state(3, id: "b"))
        try await start()
        try await open("b other")
        XCTAssertEqual(app.screen, .login(id: "b"))
        try await givenUp()
        try await quietWindow(0.05)
        XCTAssertNil(app.messages.current)
        XCTAssertEqual(app.screen, .login(id: "b"))
        try await open("b other")
        try await publish(b, .signedIn, user: "user-b")
        try await waitUntil("the room") { !app.places.isEmpty }
        isAt("b", "other")
    }

    // What takes its place

    func testWhateverThePersonDoesMeanwhileEndsIt() async throws {
        try await start()
        let acts: [(String, @MainActor () -> Void)] = [
            ("a row", { self.app.open(.room(rid: "general")) }), ("my account", { self.app.open(.account) }),
            ("add a workspace", { self.app.openAddServer() }), ("another workspace", { self.app.select("b") }),
            ("the search", { self.model(self.a).rooms.openSearch() }), ("another tap", { self.tap("b") }),
        ]
        for (number, (what, act)) in acts.enumerated() {
            app.select("a")
            try await open("a new")
            XCTAssertNotNil(app.roomRequest, what)
            act()
            try await waitUntil("ended by \(what)") { app.roomRequest == nil && app.answered == app.links }
            let navigator = app.navigator
            try await publish(a, list(UInt64(20 + 2 * number), "general", "new"))
            clock.advance(by: .seconds(20))
            try await quietWindow(0.02)
            XCTAssertEqual(app.navigator, navigator, what)
            XCTAssertNil(app.messages.current, what)
            try await publish(a, list(UInt64(21 + 2 * number), "general"))
        }
        app.select("a")
        try await open("a new")
        try await publish(a, .signedOut(reason: nil))
        XCTAssertNil(app.roomRequest)
    }

    /// As under a link; its wait ends by itself after the same time with a connection and without one.
    func testUnderARoomTheLineShowsAndTypingEndsIt() async throws {
        try await start()
        app.open(.room(rid: "general"))
        let room = try XCTUnwrap(app.room("general"))
        try await waitUntil("open") { room.phase == .open }
        try await open("a new")
        XCTAssertTrue(app.isOnTheWay)
        room.writing.composer.typed("half a wor", base: room.writing.composer.version)
        XCTAssertNil(app.roomRequest)
        XCTAssertFalse(app.isOnTheWay)
        isAt("a", "general")
        try await open("a new")
        try await givenUp()
        try toldNotFound()
        isAt("a", "general")
    }

    /// The core still looks at the first one when it has answered the second.
    /// The server is asked for the room of a link when the tap comes, which names a workspace only.
    func testATapEndsALinkWhoseRoomIsAskedFor() async throws {
        try await start()
        let gate = Gate()
        a.onTarget { _ in
            await gate.pass()
            return Records.timeline(rid: "outside", send: .notJoined)
        }
        core.onLink { _ in .openRoom(serverId: "a", rid: "outside", path: nil, messageId: nil) }
        app.handleLink("rocketchat://x")
        try await waitUntil("calm") { clock.waits.contains(.seconds(1)) }
        clock.advance(by: .seconds(1))
        try await waitUntil("asked") { a.targets.count == 1 }
        asked = 1
        push.tap(DeliveredPush(id: "of a workspace", date: .now, userInfo: "a"))
        try await waitUntil("looked at") { app.answered == app.links }
        gate.open()
        try await quietWindow(0.05)
        XCTAssertTrue(app.places.isEmpty)
    }

    /// Only the whole list tells whether the room is there.
    func testATapClosesTheSearch() async throws {
        try await start()
        model(a).rooms.openSearch()
        model(a).rooms.type("zzz")
        try await publish(a, RoomListSnapshot(revision: 20, filter: "zzz", loaded: true, sections: []))
        push.tap(DeliveredPush(id: "searched", date: .now, userInfo: "a random"))
        try await waitUntil("looked at") { app.answered == app.links }
        XCTAssertNil(model(a).rooms.searchText)
        XCTAssertNotNil(app.roomRequest)
        try await publish(a, list(21, "general", "random"))
        try await waitUntil("open") { app.places.last == .room(rid: "random") }
    }

    func testOfALinkAndATapTheLastWins() async throws {
        try await start()
        let gate = Gate()
        core.onLink { _ in
            await gate.pass()
            return .openRoom(serverId: "a", rid: "general", path: nil, messageId: nil)
        }
        app.handleLink("rocketchat://x")
        try await waitUntil("the link") { core.links.count == 1 }
        try await open("b other")
        isAt("b", "other")
        gate.open()
        try await waitUntil("both") { app.browser.linksUnderWay == 0 }
        isAt("b", "other")
        let busy = Busy()
        core.onNote { _ in
            busy.enter()
            return Records.note("b", "other")
        }
        tap("b other")
        try await waitUntil("the tap") { busy.entered == 1 }
        app.handleLink("rocketchat://x")
        try await waitUntil("the link's room") { app.selectedAccount?.id == "a" && !app.places.isEmpty }
        busy.open()
        try await quietWindow(0.05)
        isAt("a", "general")
        XCTAssertNil(app.roomRequest)
    }

    func testANotificationIsNeverARequestToTheServer() async {
        let request = RoomRequest(server: "s-7Hq", room: "rid-7Hq")
        XCTAssertNil(request.asked)
        XCTAssertNil(request.message)
        XCTAssertTrue(request.isFromList)
        XCTAssertFalse(RoomRequest(server: "s", rid: "r", path: nil).isFromList)
        var text = "\(request)" + String(reflecting: request)
        dump(request, to: &text)
        XCTAssertFalse(text.contains("7Hq"))
    }
}
