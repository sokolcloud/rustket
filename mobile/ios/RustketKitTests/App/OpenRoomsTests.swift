import RustketCore
import XCTest

@testable import RustketKit

/// The model of an open room: when the app makes it, and every way it ends.
@MainActor
final class OpenRoomsTests: XCTestCase {
    private let log = FakeLog()
    private let a = FakeAccount("a")
    private let b = FakeAccount("b")
    private var core: FakeCore!
    private var app: AppModel!
    private var revision: UInt64 = 10

    /// Two workspaces, each signed in with the rooms "general" and "random".
    override func setUp() async throws {
        for account in [a, b] {
            account.set(Records.state(2, id: account.id, phase: .signedIn, connection: .online, user: "alice"))
            account.set(list(2, "general", "random"))
        }
        core = FakeCore([a, b])
        let log = log
        app = AppModel(core: core, log: { log.write($0) })
        app.launch()
        app.scene(.active)
        try await waitUntil("started") { app.screen == .home(id: "a") }
    }

    override func tearDown() async throws {
        try await closeInTime(app)
        app = nil
    }

    private func list(_ revision: UInt64, _ rids: String...) -> RoomListSnapshot {
        RoomListSnapshot(
            revision: revision, filter: "", loaded: true,
            sections: [
                RoomSection(
                    id: "channels", kind: nil, title: .verbatim(text: "x"), rooms: rids.map { Records.row($0) },
                    folded: nil)
            ])
    }

    private func publish(_ list: RoomListSnapshot) async throws {
        a.set(list)
        try a.observer?.onRoomList(list: list)
        try await waitUntil("the list") { app.accounts[0].rooms.latest.revision == list.revision }
    }

    private func publish(_ account: FakeAccount, _ phase: AccountPhase) async throws {
        revision += 1
        let next = revision
        account.set(Records.state(next, id: account.id, phase: phase, connection: .online, user: "alice"))
        try account.observer?.onState(state: account.state())
        try await waitUntil("the state") { app.accounts.first { $0.id == account.id }?.state.revision == next }
    }

    func testNothingOfTheAppIsPrinted() async throws {
        _ = try await opened()
        var printed = "\(app!)" + String(reflecting: app!)
        dump(app!, to: &printed)
        for word in ["general", "alice", "example"] { XCTAssertFalse(printed.contains(word)) }
    }

    private func opened(_ rid: String = "general") async throws -> (model: RoomModel, room: FakeRoom) {
        let before = a.opened.count
        app.open(.room(rid: rid))
        let model = try XCTUnwrap(app.room(rid))
        XCTAssertEqual(model.rid, rid)
        try await waitUntil("open") { model.phase == .open && a.opened.count == before + 1 }
        return (model, try XCTUnwrap(a.opened.last))
    }

    func testAPlaceHasItsRoomAtOnce() async throws {
        XCTAssertNil(app.room("general"))
        let (model, room) = try await opened()
        app.setPath([.room(rid: "general")], for: "a")
        app.open(.room(rid: "general"))
        XCTAssertTrue(app.room("general") === model)
        XCTAssertNil(app.room("random"))
        XCTAssertEqual(a.asked, ["general"])
        XCTAssertEqual(room.calls, [])
        app.setPath([], for: "a")
        XCTAssertNil(app.room("general"))
        XCTAssertEqual(room.calls, ["detach"])
        // Again it is another one.
        let next = try await opened()
        XCTAssertFalse(next.model === model)
        XCTAssertEqual(next.room.calls, [])
    }

    func testEveryWayAwayEndsTheRoom() async throws {
        let ways: [(String, @MainActor () async throws -> Void)] = [
            ("another workspace", { self.app.select("b") }),
            ("a new workspace", { self.app.openAddServer() }),
            ("signed out", { try await self.publish(self.a, .signedOut(reason: .forceLogout)) }),
        ]
        for (way, leave) in ways {
            let (_, room) = try await opened()
            try await leave()
            XCTAssertEqual(room.calls, ["detach"], way)
            XCTAssertNil(app.room("general"), way)
            app.back()
            app.select("a")
            if way == "signed out" { continue }
            XCTAssertEqual(app.places, [], way)
        }
        XCTAssertNil(app.messages.current)
    }

    func testARemovalAndTheEndOfTheApp() async throws {
        let (_, room) = try await opened()
        app.leave.ask(.remove, serverId: "a")
        try await waitUntil("the question") { app.leave.ask?.step == .confirm }
        app.leave.confirmed()
        try await waitUntil("removed") { app.accounts.count == 1 }
        XCTAssertEqual(room.calls, ["detach"])
        app.open(.room(rid: "general"))
        let model = try XCTUnwrap(app.room("general"))
        try await waitUntil("open") { model.phase == .open }
        try await closeInTime(app)
        XCTAssertEqual(b.opened.first?.calls, ["detach"])
        XCTAssertNil(app.room("general"))
    }

    /// `close()` of the app waits for the opening and the room is let go of before it returns.
    func testTheAppEndsWhileARoomIsAwaited() async throws {
        let gate = Gate()
        a.onOpen { _ in await gate.pass() }
        app.open(.room(rid: "general"))
        try await waitUntil("asked") { a.asked.count == 1 }
        let end = FakeLife.Outcome { await self.app.close() }
        try await quietWindow(0.05)
        XCTAssertNil(end.value)
        gate.open()
        try await waitUntil("closed") { end.value != nil }
        XCTAssertEqual(a.opened.first?.calls, ["detach"])
    }

    func testTheBackgroundLeavesItOpen() async throws {
        let (model, room) = try await opened()
        app.scene(.background)
        try await publish(a, .suspended)
        app.scene(.active)
        try await publish(a, .signedIn)
        XCTAssertTrue(app.room("general") === model)
        XCTAssertEqual(room.calls, [])
    }

    /// Whichever tells it first, it is said once and leads back to the list.
    func testARoomThatIsGoneIsSaidOnce() async throws {
        for isListFirst in [true, false] {
            let (model, room) = try await opened()
            let next = list(revision * 100, "random")
            if isListFirst {
                try await publish(next)
                // Queued by the core before the room was let go of.
                try room.end(.gone)
            } else {
                try room.end(.gone)
                try await waitUntil("closed") { model.phase == .closed(L10n.mobile_room_closed_gone) }
                try await publish(next)
            }
            try await quietWindow(0.05)
            XCTAssertEqual(app.places, [])
            XCTAssertNil(app.room("general"))
            let said = try XCTUnwrap(app.messages.current)
            XCTAssertEqual(said.text, L10n.mobile_room_closed_gone)
            app.messages.close(said.id)
            XCTAssertNil(app.messages.current)
            XCTAssertEqual(room.calls, ["detach"])
            revision += 1
            try await publish(list(revision * 100, "general", "random"))
        }
    }

    /// The person is somewhere else by then.
    func testARoomThatWasLeftIsNotSaidToBeGone() async throws {
        app.open(.room(rid: "general"))
        app.setPath([], for: "a")
        app.open(.room(rid: "random"))
        let random = try XCTUnwrap(app.room("random"))
        try await waitUntil("open") { random.phase == .open }
        try await publish(list(20, "random"))
        XCTAssertEqual(app.places, [.room(rid: "random")])
        XCTAssertNil(app.messages.current)
        XCTAssertTrue(app.room("random") === random)
    }

    func testARoomThatStaysUnderAnotherPageStaysOpen() async throws {
        let rooms = OpenRooms()
        var made: [String] = []
        let account = a
        func follow(_ places: [HomePlace], server: String = "a") {
            rooms.follow(places.isEmpty ? nil : HomePath(server: server, places: places)) { chat in
                made.append(chat.rid)
                return RoomModel(
                    chat: chat, account: account, tracker: CallTracker(), onGone: {}, log: { _ in })
            }
        }
        let (general, random) = (HomePlace.room(rid: "general"), HomePlace.room(rid: "random"))
        follow([general])
        let first = rooms.model(Chat(rid: "general"))
        follow([general, .account])
        follow([general, random])
        XCTAssertTrue(rooms.model(Chat(rid: "general")) === first)
        XCTAssertEqual(made, ["general", "random"])
        follow([general])
        XCTAssertNil(rooms.model(Chat(rid: "random")))
        // A room of another workspace may have the same id.
        follow([general], server: "b")
        XCTAssertFalse(rooms.model(Chat(rid: "general")) === first)
        XCTAssertEqual(made, ["general", "random", "general"])
        rooms.close()
        XCTAssertNil(rooms.model(Chat(rid: "general")))
        try await waitUntil("all let go of") { a.opened.count == 3 && a.opened.allSatisfy { $0.calls == ["detach"] } }
    }
}
