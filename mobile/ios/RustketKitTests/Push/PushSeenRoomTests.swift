import RustketCore
import XCTest

@testable import RustketKit

/// When an open room takes its notifications from the Notification Center. The `userInfo` is "<account> <room>".
@MainActor
final class PushSeenRoomTests: XCTestCase {
    private let account = FakeAccount("a")
    private let push = FakePush()
    private let clock = ManualClock()
    private var core: FakeCore!
    private var app: AppModel!
    private var list: ScreenList!
    private var room: FakeRoom!
    private var revision: UInt64 = 2

    private let message = [Records.message("a")]

    /// The room is open and shows what `timeline` has.
    private func open(_ timeline: TimelineSnapshot? = nil, caughtUp: Bool = true) async throws {
        account.set(Records.state(2, id: "a", phase: .signedIn, connection: .online, user: "alice"))
        setList(caughtUp: caughtUp)
        core = FakeCore([account])
        core.onNote { info in
            let words = info.split(separator: " ").map(String.init)
            return Records.note(words[0], words[1])
        }
        app = AppModel(core: core, clock: clock.model, push: push, pushName: "app", log: { _ in })
        app.launch()
        app.scene(.active)
        try await waitUntil("started") { app.screen == .home(id: "a") && push.registered > 0 }
        put()
        app.open(.room(rid: "general"))
        let model = try XCTUnwrap(app.room("general"))
        model.draw(in: Records.setting())
        try await waitUntil("open") { model.phase == .open }
        room = try XCTUnwrap(account.opened.last)
        try room.publish(timeline ?? Records.timeline(message))
        try await waitUntil("drawn") { model.view.lines.contains(where: \.isMessage) }
        list = ScreenList(model)
        list.lay()
    }

    override func tearDown() async throws {
        try await closeInTime(app)
        app = nil
    }

    private func put() {
        push.shelf = ["a general", "a random"].map { DeliveredPush(id: $0, date: .now, userInfo: $0) }
    }

    private func setList(caughtUp: Bool) {
        revision += 1
        let section = Records.section("channels", Records.row("general"))
        account.set(Records.list(revision, loaded: true, caughtUp: caughtUp, section))
    }

    private var isCounting: Bool { clock.waits.contains(PushShelf.pause) }

    private func passes(line: UInt = #line) async throws {
        try await waitUntil("the half second, line \(line)") { isCounting }
        clock.advance(by: PushShelf.pause)
    }

    private func isGone(line: UInt = #line) async throws {
        try await waitUntil("gone, line \(line)") { push.shelf.count == 1 }
        XCTAssertEqual(push.shelf.map(\.id), ["a random"], line: line)
    }

    /// Enough time for the look that must not come.
    private func stays(_ what: String, line: UInt = #line) async throws {
        try await quietWindow(0.05)
        XCTAssertEqual(push.shelf.count, 2, what, line: line)
    }

    func testAfterHalfASecondBeforeThePersonsEyes() async throws {
        try await open()
        try await waitUntil("the half second") { isCounting }
        clock.advance(by: PushShelf.pause - .milliseconds(1))
        try await stays("too early")
        clock.advance(by: .milliseconds(1))
        try await isGone()
    }

    func testNotBeforeTheListHasCaughtUp() async throws {
        try await open(caughtUp: false)
        try await passes()
        try await stays("the list has not caught up")
        setList(caughtUp: true)
        try account.publish()
        try await isGone()
    }

    func testNotFromSavedRowsNorBeforeTheFirstPageNorWhileItCatchesUp() async throws {
        let early = [
            Records.timeline(message, saved: true), Records.timeline(message, loaded: false),
            Records.timeline(message, reading: .catchingUp),
        ]
        for (number, timeline) in early.enumerated() {
            if app != nil { try await closeInTime(app) }
            try await open(timeline)
            try await passes()
            try await stays("timeline \(number)")
            try room.publish(Records.timeline(message, version: 2))
            try await waitUntil("drawn") { app.room("general")?.newest?.version == 2 }
            try await waitUntil("laid out, timeline \(number)") {
                list.lay()
                return push.shelf.count == 1
            }
        }
    }

    /// Whatever lies over it, and whatever leads away from it.
    func testABreakBeginsAnew() async throws {
        try await open()
        try await passes()
        try await isGone()
        let breaks: [(String, begins: @MainActor () -> Void, ends: @MainActor () -> Void)] = [
            ("the scene", { self.app.scene(.inactive) }, { self.app.scene(.active) }),
            (
                "a sheet",
                {
                    self.list.place = .init(
                        isInKeyWindow: true, hasAppeared: true, isInTransition: false, isPresentedOver: true)
                },
                {
                    self.list.place = .init(
                        isInKeyWindow: true, hasAppeared: true, isInTransition: false, isPresentedOver: false)
                }
            ),
            ("another page", { self.app.navigator.addServer = true }, { self.app.navigator.addServer = false }),
            (
                "a request", { self.app.roomRequest = RoomRequest(server: "b", room: "elsewhere") },
                { self.app.roomRequest = nil }
            ),
            ("a way", { _ = self.app.way.begin(on: "a") }, { self.app.way.end() }),
        ]
        for (name, begins, ends) in breaks {
            begins()
            list.lay()
            try await quietWindow(0.02)
            put()
            XCTAssertFalse(isCounting, name)
            clock.advance(by: .seconds(1))
            app.push.check()
            try await stays(name)
            ends()
            list.lay()
            try await passes()
            try await isGone()
        }
    }

    /// The room is there before the app goes on: it is seen again after the background.
    func testAReturnLooksAgain() async throws {
        try await open()
        try await passes()
        try await isGone()
        try await FakeLife.returns("the background") { [app] in await app!.scene(.background)?.value }
        put()
        app.scene(.active)
        list.lay()
        try await passes()
        try await isGone()
    }

    /// Its last moment on screen ends before the page goes, and before any task has run.
    func testMarkUnreadTakesNoNotificationAway() async throws {
        try await open()
        try await waitUntil("the half second") { isCounting }
        app.markUnread("a", in: Chat(rid: "general"))
        XCTAssertFalse(isCounting)
        clock.advance(by: .seconds(1))
        app.push.check()
        try await waitUntil("asked") { room.calls.contains("unread a") && room.count("detach") == 1 }
        try await stays("marked as unread")
        // Hidden before it is marked, and never shown again.
        XCTAssertLessThan(
            try XCTUnwrap(room.calls.lastIndex(of: "hidden")), try XCTUnwrap(room.calls.firstIndex(of: "unread a")))
        XCTAssertEqual(room.count("visible"), 1)
    }

    func testNothingAfterTheEnd() async throws {
        try await open()
        try await waitUntil("the half second") { isCounting }
        try await closeInTime(app)
        XCTAssertFalse(isCounting)
        clock.advance(by: .seconds(1))
        try await stays("closed")
    }
}
