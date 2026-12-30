import RustketCore
import XCTest

@testable import RustketKit

/// Which notifications a room and a thread before the person's eyes take away. The `userInfo` is
/// "<account> <room> <thread>".
@MainActor
final class ThreadSeenPushTests: XCTestCase {
    private let account = FakeAccount("a")
    private let push = FakePush()
    private let clock = ManualClock()
    private var app: AppModel!

    private static let thread = Chat(rid: "general", thread: "p")
    private static let all = ["a general", "a general p", "a general q", "a random p"]

    override func tearDown() async throws {
        if let app { try await closeInTime(app) }
        app = nil
    }

    private func start() async throws {
        account.set(Records.state(2, id: "a", phase: .signedIn, connection: .online, user: "alice"))
        account.set(
            Records.list(2, loaded: true, caughtUp: true, Records.section("channels", Records.row("general"))))
        let core = FakeCore([account])
        core.onNote { info in
            let words = info.split(separator: " ").map(String.init)
            return Records.note(words[0], words[1], thread: words.count > 2 ? words[2] : nil)
        }
        account.onOpened { room in
            let info = room.chat.thread.map { Records.thread($0, parent: Records.message($0)) }
            room.set(Records.timeline([Records.message("m")], thread: info))
        }
        app = AppModel(core: core, clock: clock.model, push: push, pushName: "app", log: { _ in })
        app.launch()
        app.scene(.active)
        try await waitUntil("started") { app.screen == .home(id: "a") && push.registered > 0 }
        push.shelf = Self.all.map { DeliveredPush(id: $0, date: .now, userInfo: $0) }
    }

    private func see(_ chat: Chat) async throws -> ScreenList {
        let model = try XCTUnwrap(app.room(chat))
        model.draw(in: Records.setting())
        try await waitUntil("drawn") { model.view.lines.contains(where: \.isMessage) }
        let list = ScreenList(model)
        list.lay()
        return list
    }

    private func passes() async throws {
        try await waitUntil("the half second") { clock.waits.contains(PushShelf.pause) }
        clock.advance(by: PushShelf.pause)
    }

    private func left(_ ids: [String], line: UInt = #line) async throws {
        try await waitUntil("gone, line \(line)") { push.shelf.count <= ids.count }
        try await quietWindow(0.05)
        XCTAssertEqual(push.shelf.map(\.id), ids, line: line)
    }

    func testAThreadTakesOnlyItsOwnAwayAndItsRoomAllOfTheRoom() async throws {
        try await start()
        app.open(.chat(Self.thread))
        XCTAssertEqual(app.places.count, 2)
        let list = try await see(Self.thread)
        try await passes()
        // The room lies under it, and nobody sees it.
        try await left(["a general", "a general q", "a random p"])
        app.setPath([.room(rid: "general")], for: "a")
        list.lay()
        _ = try await see(Chat(rid: "general"))
        try await passes()
        try await left(["a random p"])
    }

    func testTheRule() async {
        let seen: [(Chat, String?, Bool)] = [
            (Chat(rid: "general"), nil, true), (Chat(rid: "general"), "p", true),
            (Self.thread, nil, false), (Self.thread, "p", true), (Self.thread, "q", false),
        ]
        for (number, (chat, thread, isSeen)) in seen.enumerated() {
            let note = Records.note("a", "general", thread: thread)
            for server in ["a", "b"] {
                let room = SeenRoom(server: server, chat: chat, showsAll: true)
                XCTAssertEqual(PushRules.isSeen(note, in: room), isSeen && server == "a", "case \(number)")
            }
        }
    }
}
