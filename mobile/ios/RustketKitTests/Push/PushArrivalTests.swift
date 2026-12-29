import RustketCore
import XCTest

@testable import RustketKit

/// A notification that comes while the app is in front: whether it is shown.
@MainActor
final class PushArrivalTests: XCTestCase {
    private let core = FakeCore([FakeAccount("a", state: Records.state(phase: .signedIn))])
    private let push = FakePush()
    private var app: AppModel!

    override func setUp() async throws {
        core.onNote { info in
            switch info {
            case "plain": Records.note(nil, kind: .plain)
            case "message": Records.note("a", "general")
            case "idOnly": Records.note("a", kind: .idOnly)
            default: nil
            }
        }
    }

    override func tearDown() async throws {
        if let app { try await closeInTime(app) }
        app = nil
    }

    private func launch() {
        app = AppModel(core: core, push: push, pushName: "app", log: { _ in })
        app.launch()
        app.scene(.active)
    }

    private func shown() async -> [String] {
        var shown: [String] = []
        for info in ["plain", "message", "idOnly", "nobody"] where await push.arrive(info) { shown.append(info) }
        return shown
    }

    func testOnlyAPushWithoutARoomIsShownAndOnlyWhileTheSwitchIsOn() async throws {
        launch()
        try await waitUntil("read") { push.registered > 0 }
        var all = await shown()
        XCTAssertEqual(all, ["plain"])
        app.push.set(on: false)
        all = await shown()
        XCTAssertEqual(all, [])
    }

    func testNothingBeforeTheStart() async throws {
        let gate = Gate()
        core.life.hold(.start, at: gate)
        launch()
        let early = await shown()
        XCTAssertEqual(early, [])
        gate.open()
        try await waitUntil("read") { push.registered > 0 }
        let late = await shown()
        XCTAssertEqual(late, ["plain"])
    }

    func testNothingUnderTheTerms() async throws {
        core.set(pending: true)
        launch()
        try await waitUntil("read") { app.push.isOn != nil }
        let early = await shown()
        XCTAssertEqual(early, [])
        app.terms.accept()
        try await waitUntil("accepted") { push.registered > 0 }
        let late = await shown()
        XCTAssertEqual(late, ["plain"])
    }

    /// What is so when the note has been read counts.
    func testTheSwitchIsReadAgainAfterTheNote() async throws {
        launch()
        try await waitUntil("read") { push.registered > 0 }
        let busy = Busy()
        core.onNote { _ in
            busy.enter()
            return Records.note(nil, kind: .plain)
        }
        let push = push
        let arrival = Task { await push.arrive("plain") }
        try await waitUntil("being read") { busy.entered == 1 }
        app.push.set(on: false)
        busy.open()
        let isShown = await arrival.value
        XCTAssertFalse(isShown)
        XCTAssertFalse(busy.wasOnMain)
    }

    func testNothingAfterTheEnd() async throws {
        launch()
        try await waitUntil("read") { push.registered > 0 }
        let busy = Busy()
        core.onNote { _ in
            busy.enter()
            return Records.note(nil, kind: .plain)
        }
        let push = push
        let arrival = Task { await push.arrive("plain") }
        try await waitUntil("being read") { busy.entered == 1 }
        let closing = Task { [app] in await app!.close() }
        try await waitUntil("closing") { app.closed }
        busy.open()
        let isShown = await arrival.value
        XCTAssertFalse(isShown)
        try await FakeLife.returns("the close") { await closing.value }
        let after = await push.arrive("plain")
        XCTAssertFalse(after)
        push.tap(DeliveredPush(id: "1", date: .now, userInfo: "plain"))
        try await quietWindow(0.05)
        XCTAssertEqual(busy.entered, 1)
    }
}
