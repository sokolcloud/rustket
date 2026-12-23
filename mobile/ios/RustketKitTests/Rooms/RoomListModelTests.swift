import RustketCore
import XCTest

@testable import RustketKit

/// One account's rooms and strip through the states and lists that its model gets.
@MainActor
final class RoomListModelTests: XCTestCase {
    private let account = FakeAccount()
    private let clock = ManualClock()
    private var model: AccountModel!
    private var revision: UInt64 = 10
    private var left = 0

    override func setUp() async throws {
        model = AccountModel(
            calls: account, tracker: CallTracker(), browser: .none, clock: clock.model, onShow: {},
            onLeft: { self.left += 1 }, onSignedIn: {}, onNotice: { _ in }, onLink: { _, _ in }, tell: { _ in },
            log: { _ in })
        model.scene(inFront: true)
    }

    override func tearDown() async throws {
        model.close()
        model = nil
    }

    private var rooms: RoomListModel { model.rooms }
    private var ids: [String] { rooms.shown.items.map(\.id) }

    private func show(
        _ phase: AccountPhase, _ connection: Connection = .online, user: String? = nil, saved: SavedData? = nil
    ) async throws {
        revision += 1
        let next = revision
        account.set(Records.state(next, phase: phase, connection: connection, user: user, saved: saved))
        try account.observer?.onState(state: account.state())
        try await waitUntil("the state") { model.state.revision == next }
    }

    private func signIn(_ user: String = "alice", _ rooms: String...) async throws {
        try await show(.signedIn, user: user)
        try await list(rooms)
    }

    /// One section "channels" with these rooms.
    private func list(_ rids: [String], loaded: Bool = true, filter: String = "") async throws {
        revision += 1
        let next = revision
        let section = RoomSection(
            id: "channels", kind: nil, title: .verbatim(text: "channels"), rooms: rids.map { Records.row($0) },
            folded: nil)
        account.set(
            RoomListSnapshot(revision: next, filter: filter, loaded: loaded, sections: rids.isEmpty ? [] : [section]))
        try account.observer?.onRoomList(list: account.roomList())
        try await waitUntil("the list") { rooms.latest.revision == next }
    }

    func testTheListAndWhatTheAreaShows() async throws {
        XCTAssertEqual(rooms.content, .loading)
        try await show(.signedIn, user: "alice")
        XCTAssertEqual(rooms.content, .loading)
        try await list([], loaded: false)
        XCTAssertEqual(rooms.content, .loading)
        try await list(["a", "b"])
        XCTAssertEqual(rooms.content, .rooms)
        XCTAssertEqual(ids, ["s:channels", "r:a", "r:b"])
        try await list([])
        XCTAssertEqual(rooms.content, .noRooms)
    }

    func testTheRowsStayInTheBackground() async throws {
        try await signIn("alice", "a")
        model.scene(inFront: false)
        try await show(.suspended, .offline, user: "alice")
        XCTAssertEqual(ids, ["s:channels", "r:a"])
        model.scene(inFront: true)
        try await show(.signedIn, .connecting, user: "alice")
        XCTAssertEqual(ids, ["s:channels", "r:a"])
        XCTAssertEqual(rooms.content, .rooms)
        XCTAssertEqual(left, 0)
    }

    func testSectionsFoldAndUnfold() async throws {
        try await signIn("alice", "a")
        rooms.toggle("channels")
        XCTAssertEqual(ids, ["s:channels"])
        rooms.toggle("channels")
        XCTAssertEqual(ids, ["s:channels", "r:a"])
    }

    // The hold

    func testAFoldShowsWhileHeldAndLetsNoNewerListIn() async throws {
        try await signIn("alice", "a", "b")
        rooms.touch(true)
        try await list(["b", "a", "c"])
        XCTAssertEqual(ids, ["s:channels", "r:a", "r:b"])
        rooms.toggle("channels")
        XCTAssertEqual(ids, ["s:channels"])
        XCTAssertEqual(rooms.shown.roomCount, 2)
        rooms.touch(false)
        XCTAssertEqual(ids, ["s:channels"])
        XCTAssertEqual(rooms.shown.roomCount, 3)
        rooms.toggle("channels")
        XCTAssertEqual(ids, ["s:channels", "r:b", "r:a", "r:c"])
    }

    /// A drag begins under the finger and goes on without it.
    func testTheFingerAndTheScrollHoldEachForItself() async throws {
        try await signIn("alice", "a")
        rooms.touch(true)
        rooms.scroll(true)
        rooms.touch(false)
        try await list(["b"])
        XCTAssertEqual(ids, ["s:channels", "r:a"])
        rooms.touch(true)
        rooms.scroll(false)
        XCTAssertEqual(ids, ["s:channels", "r:a"])
        rooms.touch(false)
        XCTAssertEqual(ids, ["s:channels", "r:b"])
    }

    func testTheBackgroundAndLetGoEndEveryHold() async throws {
        try await signIn("alice", "a")
        rooms.touch(true)
        rooms.scroll(true)
        try await list(["b"])
        rooms.letGo()
        XCTAssertEqual(ids, ["s:channels", "r:b"])
        rooms.touch(true)
        rooms.scroll(true)
        try await list(["c"])
        model.scene(inFront: false)
        XCTAssertEqual(ids, ["s:channels", "r:c"])
    }

    func testTheStripStandsStillWithTheList() async throws {
        try await show(.signedIn, .offline, user: "alice")
        XCTAssertTrue(model.strip.isShown)
        rooms.touch(true)
        try await show(.signedIn, .online, user: "alice")
        XCTAssertTrue(model.strip.isShown)
        XCTAssertEqual(model.strip.lines(time: { _ in "" }).map(\.text), [L10n.connection_offline])
        rooms.touch(false)
        XCTAssertFalse(model.strip.isShown)
        rooms.scroll(true)
        try await show(.signedIn, .offline, user: "alice")
        XCTAssertFalse(model.strip.isShown)
        rooms.scroll(false)
        XCTAssertTrue(model.strip.isShown)
    }

    // The end of a session

    func testNothingOfTheLastUserStays() async throws {
        try await signIn("alice", "secret")
        rooms.toggle("channels")
        rooms.toggle("channels")
        rooms.open(rooms.row("secret"))
        rooms.touch(true)
        rooms.scroll(true)
        try await list(["newer"])
        try await show(.signedOut(reason: .forceLogout), .offline)
        XCTAssertEqual(rooms.shown, .empty)
        XCTAssertTrue(rooms.latest == .none, "the newest list")
        XCTAssertEqual(rooms.place("secret"), .waiting)
        XCTAssertFalse(model.strip.isShown)
        XCTAssertEqual(left, 1)
        // A list from before that was still on its way.
        revision += 1
        try account.observer?.onRoomList(
            list: Records.list(revision, loaded: true, Records.section("channels", Records.row("late"))))
        try await quietWindow(0.05)
        XCTAssertEqual(rooms.shown, .empty)
        revision += 1
        account.set(Records.list(revision))
        try await signIn("bob", "his")
        // Not held any more.
        XCTAssertEqual(ids, ["s:channels", "r:his"])
    }

    /// The states come through a buffer of one: the sign-out between two users may never be seen.
    func testAnotherUserWithoutASignOutInBetween() async throws {
        try await signIn("alice", "secret")
        rooms.toggle("channels")
        rooms.touch(true)
        account.set(Records.list(revision + 1, loaded: false))
        revision += 1
        try await show(.signedIn, .connecting, user: "bob")
        XCTAssertEqual(rooms.shown.items, [])
        XCTAssertEqual(rooms.content, .loading)
        XCTAssertNil(rooms.row("secret"))
        XCTAssertEqual(left, 1)
        try await list(["his"])
        XCTAssertEqual(ids, ["s:channels", "r:his"])
    }

    /// Their list came before the state that names them, and nothing follows it.
    func testAnotherUsersListThatIsThereIsRead() async throws {
        try await signIn("alice", "secret")
        revision += 1
        account.set(Records.list(revision, loaded: true, Records.section("channels", Records.row("his"))))
        try await show(.signedIn, user: "bob")
        XCTAssertEqual(ids, ["s:channels", "r:his"])
    }

    /// The end of such a touch may never be told.
    func testATouchWithoutASessionHoldsNothing() async throws {
        rooms.touch(true)
        rooms.scroll(true)
        try await signIn("alice", "general")
        XCTAssertEqual(ids, ["s:channels", "r:general"])
    }

    /// The strip of the last session is not that of the next one.
    func testTheStripGoesWithTheSession() async throws {
        try await show(.signedIn, .offline, user: "alice")
        XCTAssertTrue(model.strip.isShown)
        try await show(.signedOut(reason: .forceLogout), .offline)
        XCTAssertFalse(model.strip.isShown)
        try await show(.signedIn, .connecting, user: "alice")
        XCTAssertFalse(model.strip.isShown)
    }

    func testTheSameUserGetsTheirFoldsBack() async throws {
        try await signIn("alice", "a")
        rooms.toggle("channels")
        try await show(.signedOut(reason: nil), .offline)
        try await signIn("bob", "b")
        XCTAssertEqual(ids, ["s:channels", "r:b"])
        try await show(.signedOut(reason: nil), .offline)
        try await signIn("alice", "a")
        XCTAssertEqual(ids, ["s:channels"])
        XCTAssertEqual(left, 2)
    }

    /// The user may be known only after the first states of a session.
    func testAUserWhoIsNotKnownYetIsNoOtherUser() async throws {
        try await show(.suspended, .offline)
        try await list(["a"], loaded: false)
        rooms.toggle("channels")
        try await show(.signedIn, .connecting, user: "alice")
        XCTAssertEqual(ids, ["s:channels"])
        try await show(.signedIn, .online)
        XCTAssertEqual(ids, ["s:channels"])
        XCTAssertEqual(left, 0)
    }

    /// The list that was published with the state is read, not waited for.
    func testASignInBringsTheListThatIsThere() async throws {
        account.set(Records.list(5, loaded: true, Records.section("channels", Records.row("a"))))
        try await show(.signedIn, user: "alice")
        XCTAssertEqual(ids, ["s:channels", "r:a"])
    }

    // Presence

    func testPresenceIsShownOnlyWhileItIsKnown() async throws {
        XCTAssertFalse(model.showsPresence)
        try await show(.signedIn, .connecting, user: "alice", saved: SavedData(atMs: nil))
        try await list(["a"], loaded: false)
        XCTAssertFalse(model.showsPresence)
        try await show(.signedIn, .online, user: "alice")
        try await list(["a"])
        XCTAssertTrue(model.showsPresence)
        try await show(.signedIn, .connecting, user: "alice")
        XCTAssertTrue(model.showsPresence)
        try await waitUntil("the delay") { !clock.waits.isEmpty }
        clock.advance(by: .seconds(2))
        try await waitUntil("the strip") { model.strip.isShown }
        XCTAssertFalse(model.showsPresence)
        try await show(.signedIn, .online, user: "alice")
        XCTAssertTrue(model.showsPresence)
    }

    /// The app leaves and comes back while the server is away: the strip waits again, the last states are as
    /// old as before.
    func testPresenceStaysAwayOverTheBackground() async throws {
        try await signIn("alice", "a")
        // A live session keeps it.
        model.scene(inFront: false)
        try await show(.suspended, .offline, user: "alice")
        model.scene(inFront: true)
        try await show(.signedIn, .connecting, user: "alice")
        XCTAssertTrue(model.showsPresence)

        try await show(.signedIn, .offline, user: "alice")
        XCTAssertTrue(model.strip.isShown)
        for _ in 1...2 {
            model.scene(inFront: false)
            XCTAssertFalse(model.showsPresence, "the picture for the app switcher")
            try await show(.suspended, .offline, user: "alice")
            model.scene(inFront: true)
            try await show(.signedIn, .connecting, user: "alice")
            XCTAssertFalse(model.strip.isShown)
            XCTAssertFalse(model.showsPresence)
        }
        try await show(.signedIn, .online, user: "alice")
        XCTAssertTrue(model.showsPresence)
    }

    /// The states come back with the strip's end, not under a finger.
    func testPresenceComesBackTogetherWithTheStripsEnd() async throws {
        try await signIn("alice", "a")
        try await show(.signedIn, .offline, user: "alice")
        rooms.touch(true)
        try await show(.signedIn, .online, user: "alice")
        XCTAssertFalse(model.showsPresence)
        // Lost again before the finger is up.
        try await show(.signedIn, .offline, user: "alice")
        rooms.touch(false)
        model.scene(inFront: false)
        XCTAssertFalse(model.showsPresence)
        model.scene(inFront: true)
        XCTAssertFalse(model.showsPresence)
    }

    func testANewSessionShowsPresenceAsSoonAsItsListHasLoaded() async throws {
        try await signIn("alice", "a")
        try await show(.signedIn, .offline, user: "alice")
        try await show(.signedOut(reason: nil), .offline)
        account.set(Records.list(revision + 1))
        revision += 1
        try await show(.signedIn, .connecting, user: "bob")
        XCTAssertFalse(model.showsPresence)
        try await list(["b"])
        XCTAssertTrue(model.showsPresence)
    }

    // The page of a room

    func testThePageFindsItsRoomOrLeaves() async throws {
        XCTAssertEqual(rooms.place("a"), .waiting)
        try await signIn("alice", "a", "b")
        let row = try XCTUnwrap(rooms.row("a"))
        XCTAssertEqual(rooms.place("a"), .shown(row))
        XCTAssertEqual(rooms.place("x"), .gone)
        rooms.open(row)
        // A filter hides it, or nothing is loaded: the page keeps its name.
        try await list(["b"], filter: "b")
        XCTAssertEqual(rooms.place("a"), .shown(row))
        XCTAssertEqual(rooms.place("x"), .waiting)
        try await list(["b"], loaded: false)
        XCTAssertEqual(rooms.place("a"), .shown(row))
        try await list(["b"])
        XCTAssertEqual(rooms.place("a"), .gone)
    }

    func testThePageKeepsTheNewestRowOfItsRoom() async throws {
        try await signIn("alice", "a")
        rooms.open(rooms.row("a"))
        revision += 1
        let next = revision
        let renamed = Records.row("a", name: "renamed")
        account.set(Records.list(next, loaded: true, Records.section("channels", renamed)))
        try account.observer?.onRoomList(list: account.roomList())
        try await waitUntil("the list") { rooms.latest.revision == next }
        try await list([], loaded: false)
        XCTAssertEqual(rooms.place("a"), .shown(renamed))
    }

    // The end

    func testNothingMovesAfterClose() async throws {
        try await signIn("alice", "a")
        rooms.touch(true)
        model.close()
        rooms.toggle("channels")
        rooms.touch(true)
        rooms.scroll(true)
        rooms.letGo()
        model.scene(inFront: false)
        model.scene(inFront: true)
        XCTAssertEqual(ids, ["s:channels", "r:a"])
        XCTAssertEqual(clock.waits, [])
    }

    func testNothingOfARoomIsPrinted() async throws {
        try await signIn("alice-7Hq", "room-7Hq")
        rooms.touch(true)
        rooms.open(rooms.row("room-7Hq"))
        try await show(.signedIn, .offline, user: "alice-7Hq")
        for value in [rooms, model.strip, model.said, model as AnyObject] {
            var text = "\(value)" + String(reflecting: value)
            dump(value, to: &text)
            XCTAssertFalse(text.contains("7Hq"), "\(type(of: value))")
        }
    }
}
