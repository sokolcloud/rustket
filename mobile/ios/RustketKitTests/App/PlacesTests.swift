import RustketCore
import XCTest

@testable import RustketKit

/// What is open over a workspace's rooms, and every way it ends.
@MainActor
final class PlacesTests: XCTestCase {
    private let log = FakeLog()
    private let clock = ManualClock()
    private let a = FakeAccount("a")
    private let b = FakeAccount("b")
    private var core: FakeCore!
    private var app: AppModel!
    private let pictures = PictureLoader<Int> { _, _ in nil }
    private var revision: UInt64 = 10

    /// Two workspaces, each signed in with the rooms "general" and "random".
    override func setUp() async throws {
        for account in [a, b] {
            account.set(Records.state(2, id: account.id, phase: .signedIn, connection: .online, user: "alice"))
            account.set(rooms(2, "general", "random"))
        }
        core = FakeCore([a, b])
        let log = log
        app = AppModel(core: core, pictures: pictures, clock: clock.model, log: { log.write($0) })
        app.launch()
        app.scene(.active)
        try await waitUntil("started") { app.screen == .home(id: "a") }
    }

    override func tearDown() async throws {
        try await closeInTime(app)
        app = nil
    }

    private func rooms(_ revision: UInt64, loaded: Bool = true, _ rids: String...) -> RoomListSnapshot {
        RoomListSnapshot(
            revision: revision, filter: "", loaded: loaded,
            sections: [
                RoomSection(
                    id: "channels", kind: nil, title: .verbatim(text: "channels"), rooms: rids.map { Records.row($0) },
                    folded: nil)
            ])
    }

    private var room: HomePlace { .room(rid: "general") }
    private var model: AccountModel { app.accounts[0] }

    private func publish(
        _ account: FakeAccount, _ phase: AccountPhase, _ connection: Connection = .online, user: String? = nil
    ) async throws {
        revision += 1
        let next = revision
        account.set(Records.state(next, id: account.id, phase: phase, connection: connection, user: user))
        try account.observer?.onState(state: account.state())
        try await waitUntil("the state") { app.accounts.first { $0.id == account.id }?.state.revision == next }
    }

    private func publish(_ list: RoomListSnapshot) async throws {
        a.set(list)
        try a.observer?.onRoomList(list: list)
        try await waitUntil("the list") { model.rooms.latest.revision == list.revision }
    }

    func testOnlyTheShownWorkspacesPathCounts() async {
        let nav = Navigator(selected: "a", path: HomePath(server: "a", places: [room]))
        XCTAssertEqual(ScreenRules.places(nav, shown: "a"), [room])
        XCTAssertEqual(ScreenRules.places(nav, shown: "b"), [])
        XCTAssertEqual(ScreenRules.places(nav, shown: nil), [])
        XCTAssertEqual(ScreenRules.places(Navigator(selected: "a"), shown: "a"), [])
    }

    func testARoomOpensOnlyWhenItIsInTheList() async {
        app.open(.room(rid: "nobody"))
        XCTAssertEqual(app.places, [])
        app.open(room)
        XCTAssertEqual(app.places, [room])
        XCTAssertEqual(app.screen, .home(id: "a"))
        // A second tap on the row that is still under the finger.
        app.open(room)
        XCTAssertEqual(app.places, [room])
    }

    func testNothingOpensUnderAnotherScreen() async throws {
        app.openAddServer()
        app.open(.account)
        XCTAssertNil(app.navigator.path)
        app.back()
        try await publish(a, .signedOut(reason: nil))
        app.open(.account)
        XCTAssertNil(app.navigator.path)
    }

    func testWhatCoversTheRooms() async throws {
        XCTAssertTrue(app.showsRooms(of: "a"))
        XCTAssertFalse(app.showsRooms(of: "b"))
        app.open(room)
        XCTAssertFalse(app.showsRooms(of: "a"))
        app.setPath([], for: "a")
        XCTAssertTrue(app.showsRooms(of: "a"))
        app.openAddServer()
        XCTAssertFalse(app.showsRooms(of: "a"))
        app.back()
        app.leave.ask(.remove, serverId: "a")
        try await waitUntil("the question") { app.leave.ask != nil }
        XCTAssertFalse(app.showsRooms(of: "a"))
        app.select("b")
        XCTAssertFalse(app.showsRooms(of: "a"))
        XCTAssertTrue(app.showsRooms(of: "b"))
        await app.close()
        XCTAssertFalse(app.showsRooms(of: "b"))
    }

    func testTheRoomsAreNotInFrontUnderALinksWarning() async throws {
        core.onLink { _ in .otherOrigin(serverId: "a", url: "http://a.example.com:8080") }
        app.handleLink("rocketchat://x")
        try await waitUntil("the warning") { app.warning != nil }
        XCTAssertFalse(app.showsRooms(of: "a"))
    }

    func testARowThatIsNotInTheNewestListOpensNothing() async throws {
        model.rooms.touch(true)
        try await publish(rooms(11, "random"))
        XCTAssertNotNil(model.rooms.shown.row("general"))
        app.open(room)
        XCTAssertEqual(app.places, [])
    }

    func testTheNoticesOpenOnlyFromMyAccount() async {
        app.openNotices()
        XCTAssertEqual(app.places, [])
        app.open(.notices)
        XCTAssertEqual(app.places, [])
        app.open(room)
        app.openNotices()
        XCTAssertEqual(app.places, [room])
        app.setPath([], for: "a")
        app.open(.account)
        app.openNotices()
        XCTAssertEqual(app.places, [.account, .notices])
        // A second tap on the line that is still under the finger.
        app.openNotices()
        XCTAssertEqual(app.places, [.account, .notices])
        app.setPath([.account], for: "a")
        XCTAssertEqual(app.places, [.account])
        app.openNotices()
        app.select("b")
        XCTAssertEqual(app.places, [])
        app.select("a")
        XCTAssertEqual(app.places, [])
    }

    func testNoNoticesUnderAQuestionOrALinksWarning() async throws {
        app.open(.account)
        app.leave.ask(.remove, serverId: "a")
        try await waitUntil("the question") { app.leave.ask != nil }
        app.openNotices()
        XCTAssertEqual(app.places, [.account])
        app.leave.cancel()
        try await waitUntil("no question") { app.leave.ask == nil }
        core.onLink { _ in .otherOrigin(serverId: "a", url: "http://a.example.com:8080") }
        app.handleLink("rocketchat://x")
        try await waitUntil("the warning") { app.warning != nil }
        app.openNotices()
        XCTAssertEqual(app.places, [.account])
    }

    /// As "My account" itself.
    func testWhatClosesTheNotices() async throws {
        func enter() {
            app.open(.account)
            app.openNotices()
            XCTAssertEqual(app.places, [.account, .notices])
        }
        enter()
        core.onLink { _ in .openRoom(serverId: "a", rid: "random", path: nil, messageId: nil) }
        app.handleLink("rocketchat://x")
        try await waitUntil("the room of the link") { app.places == [.room(rid: "random")] }
        app.setPath([], for: "a")
        enter()
        // They do not hang on a room.
        try await publish(rooms(11, "random"))
        XCTAssertEqual(app.places, [.account, .notices])
        try await publish(a, .suspended, user: "alice")
        XCTAssertEqual(app.places, [.account, .notices])
        try await publish(a, .signedOut(reason: .forceLogout))
        XCTAssertNil(app.navigator.path)
    }

    /// Two quick taps, on a row and on one's own avatar.
    func testASecondTapReplacesNoPage() async throws {
        app.open(room)
        app.open(.account)
        XCTAssertEqual(app.places, [room])
    }

    func testAPushLetsTheListGo() async throws {
        model.rooms.touch(true)
        model.rooms.scroll(true)
        try await publish(rooms(11, "random", "general"))
        XCTAssertEqual(model.rooms.shown.revision, 2)
        app.open(room)
        XCTAssertEqual(model.rooms.shown.revision, 11)
    }

    func testTheBackSwipe() async throws {
        app.open(room)
        // The stack writes what it shows.
        app.setPath([room], for: "a")
        XCTAssertEqual(app.places, [room])
        // The stack of another workspace, still going.
        app.setPath([], for: "b")
        XCTAssertEqual(app.places, [room])
        app.setPath([.account], for: "a")
        XCTAssertEqual(app.places, [room])
        app.setPath([], for: "a")
        XCTAssertEqual(app.places, [])
        app.setPath([room], for: "a")
        XCTAssertEqual(app.places, [])
        // The remembered row went with the page.
        try await publish(rooms(11, loaded: false))
        XCTAssertEqual(model.rooms.place("general"), .waiting)
    }

    func testAnotherWorkspaceStartsAtItsRooms() async {
        app.open(room)
        app.select("b")
        XCTAssertEqual(app.places, [])
        app.select("a")
        XCTAssertEqual(app.places, [])
        app.open(.account)
        app.select("a")
        XCTAssertEqual(app.places, [])
    }

    func testAddAWorkspaceClosesThePage() async {
        app.open(room)
        app.openAddServer()
        XCTAssertNil(app.navigator.path)
        app.back()
        XCTAssertEqual(app.places, [])
    }

    func testALinksOfferClosesThePage() async throws {
        core.onLink { _ in .offerAddServer(url: "https://chat.example.com") }
        app.open(room)
        app.handleLink("rocketchat://x")
        try await waitUntil("the offer") { app.navigator.addServer }
        XCTAssertNil(app.navigator.path)
    }

    func testASignOutClosesThePageAndASuspensionDoesNot() async throws {
        app.open(room)
        try await publish(a, .suspended, user: "alice")
        XCTAssertEqual(app.places, [room])
        try await publish(a, .signedIn, user: "alice")
        XCTAssertEqual(app.places, [room])
        // Another workspace's end is not this one's.
        try await publish(b, .signedOut(reason: .forceLogout))
        XCTAssertEqual(app.places, [room])
        try await publish(a, .signedOut(reason: .forceLogout))
        XCTAssertNil(app.navigator.path)
        try await publish(a, .signedIn, user: "alice")
        XCTAssertEqual(app.places, [])
    }

    func testAnotherUserStartsAtTheRooms() async throws {
        app.open(.account)
        a.set(rooms(11, loaded: false))
        try await publish(a, .signedIn, user: "bob")
        XCTAssertNil(app.navigator.path)
    }

    func testARoomThatIsGoneLeadsBackToTheList() async throws {
        app.open(room)
        let name = model.rooms.place("general")
        try await publish(rooms(11, loaded: false, "random"))
        XCTAssertEqual(app.places, [room])
        XCTAssertEqual(model.rooms.place("general"), name)
        try await publish(rooms(12, "random"))
        XCTAssertEqual(app.places, [])
        // "My account" does not hang on a room.
        app.open(.account)
        try await publish(rooms(13, "random"))
        XCTAssertEqual(app.places, [.account])
    }

    func testTheListOfAnotherWorkspaceClosesNoPage() async throws {
        app.open(room)
        let list = rooms(11, "random")
        b.set(list)
        try b.observer?.onRoomList(list: list)
        try await waitUntil("the list") { app.accounts[1].rooms.latest.revision == 11 }
        XCTAssertEqual(app.places, [room])
    }

    // Removing

    private func remove(_ id: String) async throws {
        app.leave.ask(.remove, serverId: id)
        try await waitUntil("the question") { app.leave.ask?.step == .confirm }
        app.leave.confirmed()
        try await waitUntil("removed") { !app.accounts.contains { $0.id == id } }
    }

    func testARemovalLeavesNothingOpenInTheNextWorkspace() async throws {
        for (id, place) in [("a", HomePlace.account), ("b", room)] {
            app.open(place)
            XCTAssertEqual(app.places, [place])
            try await remove(id)
            XCTAssertNil(app.navigator.path)
            XCTAssertEqual(app.places, [])
        }
        // The last one too.
        XCTAssertEqual(app.screen, .addServer(cancellable: false))
    }

    func testARemovalThatFailsLeavesThePageOpen() async throws {
        core.onRemove { throw FfiError.Timeout }
        app.open(.account)
        app.leave.ask(.remove, serverId: "a")
        try await waitUntil("the question") { app.leave.ask?.step == .confirm }
        app.leave.confirmed()
        try await waitUntil("refused") { app.messages.current != nil }
        XCTAssertEqual(app.places, [.account])
        XCTAssertEqual(log.lines, ["workspace not removed: timeout"])
    }

    /// The core of an account ends only with its last reference.
    func testARemovedAccountIsFreed() async throws {
        core.servers.onAdd { _ in FakeAccount("d") }
        app.openAddServer()
        app.addServer.setAddress("https://chat.example.com")
        app.addServer.probe()
        try await waitUntil("found") { if case .found = app.addServer.phase { true } else { false } }
        app.addServer.add()
        try await waitUntil("added") { app.selectedAccount?.id == "d" }
        let account = FakeLife.Weak(object: app.selectedAccount)
        let calls = FakeLife.Weak(object: core.fake("d"))
        core.fake("d")?.set(Records.state(20, id: "d", phase: .signedIn, connection: .connecting, user: "alice"))
        core.fake("d")?.set(rooms(20, "general"))
        try core.fake("d")?.publish()
        try await waitUntil("signed in") { app.screen == .home(id: "d") }
        // Something of each model is under way: a wait, a hold, a page, a link, a search, a picture.
        try await waitUntil("the strip waits") { !clock.waits.isEmpty }
        app.open(room)
        try await waitUntil("a room") { app.room("general")?.phase == .open }
        let page = Gate()
        let open = FakeLife.Weak(object: core.fake("d")?.opened.first)
        open.object?.onOlder {
            await page.pass()
            return true
        }
        app.room("general")?.draw(in: Records.setting())
        try await waitUntil("its lines") { app.room("general").map { $0.view.number > 0 } ?? false }
        app.room("general")?.loadOlder()
        try await waitUntil("a page under way") { open.object?.calls == ["older"] }
        let model = FakeLife.Weak(object: app.room("general"))
        app.setPath([], for: "d")
        try await waitUntil("the room's model is freed") { model.object == nil }
        XCTAssertEqual(open.object?.calls, ["older", "detach"])
        // The next one is awaited until after the removal.
        let opening = Gate()
        core.fake("d")?.onOpen { _ in await opening.pass() }
        app.open(room)
        try await waitUntil("a room under way") { core.fake("d")?.asked.count == 2 }
        app.setPath([], for: "d")
        core.fake("d")?.set(rooms(21, loaded: false))
        try core.fake("d")?.publish()
        try await waitUntil("loading") { account.object?.rooms.latest.revision == 21 }
        core.onLink { _ in .openRoom(serverId: "d", rid: "later", path: nil, messageId: nil) }
        app.handleLink("rocketchat://x")
        try await waitUntil("the request") { app.roomRequest != nil }
        account.object?.rooms.scroll(true)
        account.object?.rooms.openSearch()
        account.object?.rooms.type("gen")
        try await waitUntil("the search waits") { clock.waits.contains(FilterSender.pause) }
        let picture = Gate()
        core.fake("d")?.onAsset { _ in
            await picture.pass()
            throw FfiError.Timeout
        }
        _ = pictures.ask(server: "d", address: "/avatar/x", pixels: 1, for: UUID())
        try await waitUntil("a picture under way") { core.fake("d")?.assets.count == 1 }
        XCTAssertNotNil(calls.object)
        try await remove("d")
        // The calls hold them until they return.
        picture.open()
        try await waitUntil("the model is freed") { account.object == nil }
        page.open()
        XCTAssertNotNil(calls.object)
        opening.open()
        try await waitUntil("the calls are freed") { calls.object == nil }
        try await waitUntil("the room is freed") { open.object == nil }
        XCTAssertEqual(clock.waits, [])
    }

    // The scene

    func testTheSceneReachesEveryAccount() async throws {
        try await publish(a, .signedIn, .offline, user: "alice")
        XCTAssertTrue(model.strip.isShown)
        model.rooms.touch(true)
        app.scene(.inactive)
        XCTAssertTrue(model.strip.isShown)
        app.scene(.background)
        XCTAssertFalse(model.strip.isShown)
        try await publish(rooms(12, "random"))
        XCTAssertEqual(model.rooms.shown.revision, 12)
        try await publish(a, .suspended, .offline, user: "alice")
        clock.advance(by: .seconds(600))
        app.scene(.active)
        XCTAssertFalse(model.strip.isShown)
        try await waitUntil("the wait") { clock.waits == [.seconds(2)] }
        clock.advance(by: .seconds(2))
        try await waitUntil("the strip again") { model.strip.isShown }
    }
}
