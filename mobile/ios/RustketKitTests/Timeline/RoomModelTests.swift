import Foundation
import RustketCore
import XCTest

@testable import RustketKit

@MainActor
final class RoomModelTests: XCTestCase {
    private let account = FakeAccount()
    private let tracker = CallTracker()
    private let log = FakeLog()
    private var gone = 0
    private var models: [RoomModel] = []

    override func tearDown() async throws {
        for model in models { model.close() }
        models = []
        try await waitUntil("every call back") { tracker.running == 0 }
    }

    private func made(draws: Bool = true) -> RoomModel {
        let log = log
        let model = RoomModel(
            chat: Chat(rid: "general"), account: account, tracker: tracker, onGone: { [weak self] in self?.gone += 1 },
            log: { log.write($0) })
        models.append(model)
        if draws { model.draw(in: Records.setting()) }
        return model
    }

    private func opened() async throws -> (model: RoomModel, room: FakeRoom) {
        let model = made()
        try await waitUntil("open") { model.phase == .open && model.view.number > 0 }
        return (model, try XCTUnwrap(account.opened.last))
    }

    private func rows(_ ids: String...) -> [MessageRow] {
        ids.enumerated().map { Records.message($1, at: Int64($0) * 1000) }
    }

    private func messages(_ model: RoomModel) -> [String] {
        model.view.lines.filter(\.isMessage).map { String($0.id.dropFirst(2)) }
    }

    private func publish(_ room: FakeRoom, _ timeline: TimelineSnapshot, on model: RoomModel) async throws {
        let ids = timeline.rows.map(\.id)
        try room.publish(timeline)
        try await waitUntil("drawn") {
            messages(model) == ids && model.top == TopState.of(timeline) && model.header == timeline.header
        }
    }

    // Opening

    func testARoomOpens() async throws {
        let gate = Gate()
        account.onOpen { _ in await gate.pass() }
        let model = made()
        XCTAssertEqual(model.phase, .opening)
        XCTAssertEqual(model.content, .loading)
        XCTAssertNil(model.header)
        try await waitUntil("asked") { account.asked == ["general"] }
        gate.open()
        try await waitUntil("open") { model.phase == .open }
        try await waitUntil("the first timeline") { model.header?.name == "Lounge" }
        XCTAssertEqual(model.content, .loading)
        let room = try XCTUnwrap(account.opened.first)
        try await publish(room, Records.timeline(rows("a", "b")), on: model)
        XCTAssertEqual(model.content, .lines)
        XCTAssertEqual(model.top, .start)
        XCTAssertEqual(room.calls, [])
    }

    func testARoomThatComesAfterTheEndIsDetachedAtOnce() async throws {
        let gate = Gate()
        account.onOpen { _ in await gate.pass() }
        let model = made()
        try await waitUntil("asked") { account.asked.count == 1 }
        model.close()
        XCTAssertEqual(tracker.running, 1)
        gate.open()
        try await waitUntil("detached") { account.opened.first?.calls == ["detach"] }
        XCTAssertEqual(model.phase, .opening)
        XCTAssertNil(model.header)
    }

    /// The call keeps no model that is closed.
    func testAModelIsFreedWhileItsRoomIsAwaited() async throws {
        let gate = Gate()
        account.onOpen { _ in await gate.pass() }
        let seen = FakeLife.Weak(object: made())
        try await waitUntil("asked") { account.asked.count == 1 }
        seen.object?.close()
        models = []
        try await waitUntil("freed") { seen.object == nil }
        gate.open()
        try await waitUntil("detached") { account.opened.first?.calls == ["detach"] }
    }

    func testAnOpeningThatFailsAndIsTriedAgain() async throws {
        account.onOpen { _ in throw FfiError.Network(reason: "host.example.com") }
        let model = made()
        try await waitUntil("failed") { model.phase != .opening }
        XCTAssertEqual(model.phase, .failed(L10n.mobile_room_open_failed(error: L10n.errors_network)))
        account.onOpen { _ in }
        model.retry()
        XCTAssertEqual(model.phase, .opening)
        model.retry()
        try await waitUntil("open") { model.phase == .open }
        XCTAssertEqual(account.asked.count, 2)
        model.retry()
        XCTAssertEqual(model.phase, .open)
        XCTAssertEqual(gone, 0)
        XCTAssertEqual(model.failures, 1)
        XCTAssertEqual(log.lines, ["room not opened: network"])
    }

    func testAnOpeningThatFailsAfterTheEndSaysNothing() async throws {
        let gate = Gate()
        account.onOpen { _ in
            await gate.pass()
            throw FfiError.UnknownRoom
        }
        let model = made()
        try await waitUntil("asked") { account.asked.count == 1 }
        model.close()
        gate.open()
        try await waitUntil("the answer") { tracker.running == 0 }
        try await quietWindow(0.1)
        XCTAssertEqual(gone, 0)
        XCTAssertEqual(model.phase, .opening)
        XCTAssertEqual(log.lines, [])
    }

    func testAnOpeningWithoutARoomOrASession() async throws {
        account.onOpen { _ in throw FfiError.UnknownRoom }
        let unknown = made()
        try await waitUntil("closed") { unknown.phase == .closed(L10n.mobile_room_closed_gone) }
        XCTAssertEqual(gone, 1)
        account.onOpen { _ in throw FfiError.NotSignedIn }
        let out = made()
        try await waitUntil("closed") { out.phase == .closed(L10n.mobile_room_closed_signed_out) }
        XCTAssertEqual(gone, 1)
        out.retry()
        XCTAssertEqual(account.asked.count, 2)
    }

    // The end

    func testTheCoreEndsTheRoom() async throws {
        for (reason, text) in [
            (RoomClosedReason.gone, L10n.mobile_room_closed_gone), (.signedOut, L10n.mobile_room_closed_signed_out),
        ] {
            let (model, room) = try await opened()
            try await publish(room, Records.timeline(rows("a")), on: model)
            try room.end(reason)
            try await waitUntil("closed") { model.phase == .closed(text) }
            XCTAssertEqual(room.calls, ["detach"])
            // What was read stays until the page is gone.
            XCTAssertEqual(messages(model), ["a"])
            model.close()
            XCTAssertEqual(room.calls, ["detach"])
        }
        XCTAssertEqual(gone, 1)
    }

    func testNothingHappensAfterTheEnd() async throws {
        let (model, room) = try await opened()
        try await publish(room, Records.timeline(rows("a"), more: true), on: model)
        let number = model.view.number
        try room.publish(Records.timeline(rows("a", "b"), more: true))
        model.close()
        model.close()
        model.draw(in: Records.setting(Records.context(1)))
        model.topReached(number)
        model.loadOlder()
        XCTAssertNil(model.handOver())
        try await quietWindow(0.1)
        XCTAssertEqual(room.calls, ["detach"])
        XCTAssertEqual(model.view.number, number)
        XCTAssertEqual(model.phase, .open)
    }

    // From one model to another

    func testARoomIsGivenAwayOpen() async throws {
        let (first, room) = try await opened()
        try await publish(room, Records.timeline(rows("a")), on: first)
        let opened = try XCTUnwrap(first.handOver())
        XCTAssertNil(first.handOver())
        // Between the two, and the first one goes.
        try room.publish(Records.timeline(rows("a", "b")))
        first.close()
        models = []
        try await quietWindow(0.05)
        XCTAssertEqual(messages(first), ["a"])
        let log = log
        let second = RoomModel(
            opened, account: account, tracker: tracker, onGone: { self.gone += 1 }, log: { log.write($0) })
        models = [second]
        XCTAssertEqual(second.phase, .open)
        XCTAssertEqual(second.rid, "general")
        second.draw(in: Records.setting())
        try await waitUntil("what came between") { messages(second) == ["a", "b"] }
        try await publish(room, Records.timeline(rows("a", "b", "c")), on: second)
        XCTAssertEqual(room.calls, [])
        XCTAssertEqual(account.asked.count, 1)
        try room.end(.gone)
        try await waitUntil("gone") { gone == 1 }
        XCTAssertEqual(room.calls, ["detach"])
        XCTAssertEqual(first.phase, .open)
    }

    func testARoomThatIsNotOpenIsNotGivenAway() async throws {
        let gate = Gate()
        account.onOpen { _ in await gate.pass() }
        let model = made()
        XCTAssertNil(model.handOver())
        gate.open()
        try await waitUntil("open") { model.phase == .open }
    }

    // Timelines

    func testNothingIsDrawnWithoutASetting() async throws {
        let model = made(draws: false)
        try await waitUntil("open") { model.phase == .open }
        try await quietWindow(0.05)
        XCTAssertEqual(model.view.number, 0)
        XCTAssertNil(model.header)
        model.draw(in: Records.setting())
        try await waitUntil("drawn") { model.view.number == 1 }
        XCTAssertNotNil(model.header)
    }

    /// Whatever comes while rows are made, the newest one is drawn in the end, and each view is whole.
    func testTheNewestTimelineWins() async throws {
        let (model, room) = try await opened()
        for count in 1...200 {
            try room.publish(Records.timeline((0..<count).map { Records.message("\($0)", at: Int64($0)) }))
            if count % 20 == 0 { await Task.yield() }
            XCTAssertTrue(model.view.lines.allSatisfy { model.view.item($0.id) != nil })
        }
        try await waitUntil("the newest") { messages(model).count == 200 }
        try await quietWindow(0.05)
        XCTAssertEqual(messages(model).count, 200)
    }

    func testTheNumberGrowsOnlyWithTheList() async throws {
        let (model, room) = try await opened()
        try await publish(room, Records.timeline(rows("a", "b"), more: true), on: model)
        var number = model.view.number
        // Typing and the header are not the list's.
        try room.publish(Records.timeline(rows("a", "b"), name: "new", more: true, typing: L10n.app_yesterday))
        try await waitUntil("typing") { model.typing != nil }
        XCTAssertEqual(model.header?.name, "new")
        XCTAssertEqual(model.view.number, number)
        let changes = [
            Records.timeline(rows("a", "b"), more: true, loading: true),
            Records.timeline([Records.message("a"), Records.message("b", at: 1000, revision: 2)], more: true),
            Records.timeline(rows("a", "b"), more: true, divider: "b"),
            Records.timeline(rows("a", "b"), epoch: 2, more: true, divider: "b"),
        ]
        for (index, change) in changes.enumerated() {
            try room.publish(change)
            try await waitUntil("change \(index)") { model.view.number > number }
            number = model.view.number
        }
        model.draw(in: Records.setting(Records.context(1)))
        try await waitUntil("another context") { model.view.number > number }
        XCTAssertEqual(model.view.epoch, 2)
    }

    /// The words of days, of the divider and of the top depend on the language and the region too.
    func testAnotherContextDrawsEveryLineAnew() async throws {
        let (model, room) = try await opened()
        try await publish(room, Records.timeline(rows("a", "b"), more: true, divider: "b"), on: model)
        let old = model.view
        XCTAssertEqual(old.lines.map(\.id), ["top", "d:1970-01-01", "m:a", "unread:b", "m:b"])
        model.draw(in: Records.setting(Records.context(1)))
        try await waitUntil("drawn anew") { model.view.number > old.number }
        XCTAssertEqual(model.view.lines.map(\.id), old.lines.map(\.id))
        for (index, (one, other)) in zip(old.lines, model.view.lines).enumerated() {
            XCTAssertNotEqual(one, other, "line \(index)")
        }
        XCTAssertFalse(model.view.lines.contains { $0.opensSpoilers || $0.showsAnyway })
    }

    func testTheTopIsALineOfTheList() async throws {
        let (model, room) = try await opened()
        func top() -> TimelineItem? { model.view.lines.first.flatMap { model.view.item($0.id) } }
        try await publish(room, Records.timeline(rows("a"), more: true, loading: true), on: model)
        XCTAssertEqual(top(), .top(.loading, offersOlder: false))
        let error = ErrorInfo(kind: .timeout, reason: nil)
        try await publish(room, Records.timeline(rows("a"), more: true, error: error), on: model)
        XCTAssertEqual(top(), .top(.failed(L10n.errors_timeout), offersOlder: false))
        XCTAssertNil(model.view.item("m:nobody"))
    }

    func testTheDividerStaysWhereItWasDrawn() async throws {
        let (model, room) = try await opened()
        func hasDivider() -> Bool { model.view.lines.contains { model.view.item($0.id) == .divider } }
        try await publish(room, Records.timeline(rows("a", "b"), divider: "b"), on: model)
        XCTAssertTrue(hasDivider())
        try await publish(room, Records.timeline(rows("a", "b", "c")), on: model)
        XCTAssertTrue(hasDivider())
        try await publish(room, Records.timeline(rows("a", "b"), epoch: 2), on: model)
        XCTAssertFalse(hasDivider())
    }

    /// No room is said to be empty or at its beginning unless the server's page says so.
    func testWhatStandsInPlaceOfTheMessages() async throws {
        let (model, room) = try await opened()
        let failure = ErrorInfo(kind: .network, reason: nil)
        let cases: [(TimelineSnapshot, RoomContent, isStart: Bool)] = [
            (Records.timeline(more: true, loading: true, loaded: false), .loading, false),
            // A live message before the first page.
            (Records.timeline(rows("a"), more: true, loading: true, loaded: false), .loading, false),
            (Records.timeline(rows("a"), more: true, loading: true, loaded: false, saved: true), .lines, false),
            (Records.timeline(rows("a"), loaded: false, saved: true), .lines, false),
            (Records.timeline(more: true, loaded: false, error: failure), .lines, false),
            // A preview that nobody may read.
            (Records.timeline(loaded: false), .lines, false),
            (Records.timeline(more: true), .lines, false),
            (Records.timeline(), .empty, true),
            (Records.timeline(rows("a")), .lines, true),
        ]
        for (index, (timeline, content, isStart)) in cases.enumerated() {
            let mark = L10n.mobile_text(text: "\(index)")
            try room.publish(Records.marked(timeline, typing: mark))
            try await waitUntil("case \(index)") { model.typing == mark }
            XCTAssertEqual(model.content, content, "case \(index)")
            XCTAssertEqual(model.top == .start, isStart, "case \(index)")
            XCTAssertEqual(model.savedRows, timeline.savedRows, "case \(index)")
        }
    }

    /// The next timeline is drawn only once it has something to show; until then all of the old one stays.
    func testAnotherTimelineDoesNotBlankTheLines() async throws {
        let empty = Records.timeline(epoch: 2, name: "new", more: true, loading: true, loaded: false)
        let error = ErrorInfo(kind: .network, reason: nil)
        let locked = Records.timeline(
            epoch: 2, name: "new", more: true, loading: true, loaded: false, body: .enterPassphrase)
        let ends: [(String, TimelineSnapshot)] = [
            ("rows", Records.timeline(rows("a", "c"), epoch: 2, name: "new", more: true)),
            ("the page", Records.timeline(epoch: 2, name: "new")),
            ("an error", Records.timeline(epoch: 2, name: "new", more: true, loaded: false, error: error)),
            ("no key", locked),
        ]
        for (what, next) in ends {
            let (model, room) = try await opened()
            try await publish(
                room, Records.timeline(rows("a", "b"), more: true, loaded: false, saved: true), on: model)
            model.openSpoilers(of: "a")
            model.keep(.line(id: "m:a", edge: .top, at: 1), epoch: 1)
            let number = model.view.number
            try room.publish(empty)
            try await waitUntil("the empty one, \(what)") { model.isHeld }
            model.topReached(model.view.number)
            model.loadOlder()
            // Another setting draws the old lines again.
            model.draw(in: Records.setting(Records.context(1)))
            try await waitUntil("the old lines again") { model.view.number > number }
            XCTAssertEqual(messages(model), ["a", "b"], what)
            XCTAssertEqual(model.view.epoch, 1, what)
            XCTAssertEqual(model.header?.name, "Lounge", what)
            // Nothing of the old timeline can be asked for.
            XCTAssertEqual(model.top, .loading, what)
            XCTAssertEqual(model.content, .lines, what)
            XCTAssertTrue(model.savedRows, what)
            XCTAssertEqual(room.calls, [], what)
            try room.publish(next)
            try await waitUntil(what) { model.view.epoch == 2 }
            XCTAssertEqual(messages(model), next.rows.map(\.id), what)
            XCTAssertEqual(model.header, next.header, what)
            XCTAssertFalse(model.savedRows, what)
            XCTAssertNil(model.place, what)
            XCTAssertFalse(model.view.lines.contains { $0.opensSpoilers }, what)
            model.loadOlder()
            try await waitUntil("asked again") { room.calls == ["older"] }
        }
        // The end is never held back.
        let (model, room) = try await opened()
        try await publish(room, Records.timeline(rows("a")), on: model)
        try room.publish(empty)
        try room.end(.gone)
        try await waitUntil("closed") { model.phase == .closed(L10n.mobile_room_closed_gone) }
    }

    /// Where a page failed there is no "Retry", which would do nothing, and nobody types.
    func testWhatIsHeldLoads() async throws {
        let failed = Records.timeline(
            rows("a"), more: true, loaded: false, error: ErrorInfo(kind: .network, reason: nil),
            typing: L10n.mobile_text(text: "x"), saved: true)
        let empty = Records.timeline(epoch: 2, more: true, loading: true, loaded: false)
        let (model, room) = try await opened()
        try await publish(room, failed, on: model)
        XCTAssertNotNil(model.typing)
        try room.publish(empty)
        try await waitUntil("held") { model.isHeld }
        XCTAssertEqual(messages(model), ["a"])
        XCTAssertEqual(model.view.item("top"), .top(.loading, offersOlder: false))
        XCTAssertEqual(model.top, .loading)
        XCTAssertNil(model.typing)
        try room.publish(Records.timeline(rows("a", "b"), epoch: 2, more: true))
        try await waitUntil("the next") { model.view.epoch == 2 }
        XCTAssertEqual(model.top, .more)
        // The old rows are still being made when the next timeline begins.
        let (late, other) = try await opened()
        let (builds, gate) = (FakeLog(), DispatchSemaphore(value: 0))
        let context = Records.context()
        late.draw(
            in: TimelineSetting(zone: .gmt, now: { Records.noon }) { _ in
                builds.write("a build")
                if builds.lines.count == 2 { _ = gate.wait(timeout: .now() + 10) }
                return context
            })
        try await waitUntil("the empty one") { builds.lines.count == 1 }
        try other.publish(failed)
        try await waitUntil("its rows") { builds.lines.count == 2 }
        try other.publish(empty)
        try await waitUntil("held") { late.isHeld }
        gate.signal()
        try await waitUntil("drawn") { messages(late) == ["a"] }
        XCTAssertEqual(late.top, .loading)
        XCTAssertNil(late.typing)
    }

    func testWhatStandsWhenNothingCanBeAskedFor() async throws {
        let (model, room) = try await opened()
        try await publish(room, Records.timeline(rows("a"), more: true), on: model)
        model.loadOlder()
        try await waitUntil("offered") { model.offersOlder }
        try room.publish(Records.timeline(epoch: 2, more: true, loading: true, loaded: false))
        try await waitUntil("held") { model.isHeld }
        XCTAssertFalse(model.offersOlder)
        XCTAssertEqual(model.view.item("top"), .top(.loading, offersOlder: false))
    }

    func testWhichTimelineIsWaitedFor() async {
        let shown = Records.timeline(rows("a"))
        let error = ErrorInfo(kind: .network, reason: nil)
        let cases: [(Bool, TimelineSnapshot, TimelineSnapshot)] = [
            (true, shown, Records.timeline(epoch: 2, more: true, loading: true, loaded: false)),
            (false, shown, Records.timeline(epoch: 1, more: true, loading: true, loaded: false)),
            (false, shown, Records.timeline(rows("b"), epoch: 2, more: true, loading: true, loaded: false)),
            (false, shown, Records.timeline(epoch: 2, more: true, loaded: false)),
            (false, shown, Records.timeline(epoch: 2, more: true, loading: true)),
            (false, shown, Records.timeline(epoch: 2, more: true, loading: true, loaded: false, error: error)),
            (false, shown, Records.timeline(epoch: 2, loading: true, loaded: false, body: .enterPassphrase)),
            (false, Records.timeline(), Records.timeline(epoch: 2, more: true, loading: true, loaded: false)),
        ]
        for (index, (keeps, shown, next)) in cases.enumerated() {
            XCTAssertEqual(ResetRules.keeps(shown, over: next), keeps, "case \(index)")
        }
    }

    func testWhetherAMessageWaitsForAKey() async throws {
        let (model, room) = try await opened()
        func shows(_ reason: EncryptedReason, _ body: EncryptedBody? = nil) async throws -> Bool {
            let row = Records.message("a", revision: UInt64(model.view.number + 2), body: .encrypted(reason: reason))
            let number = model.view.number
            try room.publish(Records.timeline([Records.message("b"), row], body: body))
            try await waitUntil("drawn") { model.view.number > number }
            return model.hasLocked
        }
        var shown: [Bool] = []
        for reason in [EncryptedReason.locked, .waiting, .noKey] { shown.append(try await shows(reason)) }
        shown.append(try await shows(.locked, .enterPassphrase))
        XCTAssertEqual(shown, [true, true, false, false])
    }

    // What is kept

    func testATapOpensALineUntilAnotherTimeline() async throws {
        let (model, room) = try await opened()
        try await publish(room, Records.timeline(rows("a", "b")), on: model)
        func line(_ id: String) -> TimelineLine? { model.view.lines.first { $0.id == "m:\(id)" } }
        let number = model.view.number
        model.openSpoilers(of: "a")
        XCTAssertEqual(model.view.number, number + 1)
        XCTAssertEqual(model.view.tapped, "m:a")
        XCTAssertEqual(line("a")?.opensSpoilers, true)
        model.openSpoilers(of: "a")
        XCTAssertEqual(model.view.number, number + 1)
        model.showAnyway("b")
        XCTAssertEqual(model.view.tapped, "m:b")
        XCTAssertEqual(line("b")?.showsAnyway, true)
        XCTAssertEqual(line("b")?.opensSpoilers, false)
        model.keep(.bottom, epoch: 1)
        // Newer rows keep them, and no tap brought these.
        try await publish(room, Records.timeline(rows("a", "b", "c")), on: model)
        XCTAssertEqual(line("a")?.opensSpoilers, true)
        XCTAssertEqual(line("b")?.showsAnyway, true)
        XCTAssertNil(model.view.tapped)
        XCTAssertEqual(model.place, .bottom)
        try await publish(room, Records.timeline(rows("a", "b"), epoch: 2), on: model)
        XCTAssertEqual(line("a")?.opensSpoilers, false)
        XCTAssertEqual(line("b")?.showsAnyway, false)
        XCTAssertNil(model.place)
        model.keep(.bottom, epoch: 1)
        XCTAssertNil(model.place)
    }

    func testNothingIsPrinted() async throws {
        let (model, room) = try await opened()
        let secret = "Word-4kX"
        try await publish(
            room, Records.timeline([Records.message(secret, text: secret)], name: secret, divider: secret), on: model)
        model.keep(.line(id: secret, edge: .top, at: 1), epoch: 1)
        var printed = ""
        let values: [Any] =
            [
                model, model.view, model.phase, model.content, model.top, model.place as Any, Records.setting(),
                PagePlace(room.snapshot()), PagingTrigger(), try XCTUnwrap(model.handOver()),
            ] + model.view.lines + model.view.lines.compactMap { model.view.item($0.id) }
        for value in values {
            printed += "\(value)" + String(reflecting: value)
            dump(value, to: &printed)
        }
        XCTAssertFalse(printed.contains(secret))
        XCTAssertFalse(printed.contains(model.rid))
    }
}
