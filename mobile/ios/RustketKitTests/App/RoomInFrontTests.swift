import RustketCore
import XCTest

@testable import RustketKit

/// When an open room is before the person's eyes as far as the app knows.
@MainActor
final class RoomInFrontTests: XCTestCase {
    private let account = FakeAccount("a")
    private var core: FakeCore!
    private var app: AppModel!
    private var list: ScreenList!
    private var room: FakeRoom!
    private var told = 0

    override func setUp() async throws {
        account.set(Records.state(2, id: "a", phase: .signedIn, connection: .online, user: "alice"))
        account.set(
            RoomListSnapshot(
                revision: 2, filter: "", loaded: true,
                sections: [
                    RoomSection(
                        id: "channels", kind: nil, title: .verbatim(text: "x"), rooms: [Records.row("general")],
                        folded: nil)
                ]))
        core = FakeCore([account])
        app = AppModel(core: core, log: { _ in })
        app.launch()
        app.scene(.active)
        try await waitUntil("started") { app.screen == .home(id: "a") }
        app.open(.room(rid: "general"))
        let model = try XCTUnwrap(app.room("general"))
        model.draw(in: Records.setting())
        try await waitUntil("open") { model.phase == .open }
        room = try XCTUnwrap(account.opened.last)
        try room.publish(Records.timeline([Records.message("a")], reading: .firstUnread, first: "a"))
        try await waitUntil("drawn") { model.view.lines.contains(where: \.isMessage) }
        list = ScreenList(model)
        try await list.stand()
        XCTAssertEqual(new(), ["visible", "shown a"])
    }

    override func tearDown() async throws {
        try await closeInTime(app)
        app = nil
    }

    private func new() -> [String] {
        defer { told = room.calls.count }
        return Array(room.calls[told...])
    }

    private func isBack(_ what: String, line: UInt = #line) async throws {
        try await waitUntil("visible after \(what)") { room.calls.count > told }
        try await list.stand()
        XCTAssertEqual(new(), ["visible", "shown a"], what, line: line)
    }

    func testTheScene() async throws {
        app.scene(.inactive)
        XCTAssertEqual(new(), ["hidden"])
        try await list.stand()
        XCTAssertEqual(new(), [])
        app.scene(.active)
        try await isBack("Notification Center")
        app.scene(.inactive)
        await app.scene(.background)?.value
        XCTAssertEqual(new(), ["hidden"])
        app.scene(.inactive)
        app.scene(.active)
        try await isBack("the background")
    }

    func testAQuestionOverIt() async throws {
        app.leave.ask(.remove, serverId: "a")
        try await waitUntil("the question") { app.leave.ask?.step == .confirm }
        try await waitUntil("hidden") { room.calls.last == "hidden" }
        XCTAssertEqual(new(), ["hidden"])
        try await list.stand()
        XCTAssertEqual(new(), [])
        app.leave.cancel()
        try await isBack("the question")
    }

    func testAnotherPage() async throws {
        app.openAddServer()
        XCTAssertEqual(new(), ["hidden", "detach"])
        try await list.stand()
        XCTAssertEqual(new(), [])
        XCTAssertNil(app.roomInFront)
    }

    /// The path stays: only where the person has gone says that the room is covered. Told in that very moment.
    func testAnotherScreenOverThePath() async throws {
        app.navigator.addServer = true
        XCTAssertEqual(new(), ["hidden"])
        app.navigator.addServer = false
        XCTAssertEqual(new(), ["visible"])
    }

    /// What was missed may belong between the lines on screen: the timeline says what the core waits for.
    func testAConnectionThatIsBackTellsNothing() async throws {
        for (revision, connection) in [(UInt64(3), Connection.offline), (4, .online)] {
            account.set(Records.state(revision, id: "a", phase: .signedIn, connection: connection, user: "alice"))
            try account.publish()
            try await waitUntil("the state") { app.accounts[0].state.revision == revision }
            try await list.stand()
        }
        XCTAssertEqual(new(), [])
    }

    func testTheEndOfTheApp() async throws {
        try await closeInTime(app)
        app.scene(.inactive)
        app.scene(.active)
        try await list.stand()
        XCTAssertEqual(new(), ["hidden", "detach"])
    }
}
