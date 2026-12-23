import XCTest

@testable import RustketKit

/// The window by itself: its numbers, its end and its bound.
@MainActor
final class BrowserDriverTests: XCTestCase {
    private final class Owner: WindowOwner {
        let serverId: String
        var pending: BrowserPending? = Records.pending()
        private(set) var heard: [String] = []

        init(_ id: String) {
            serverId = id
        }

        func page() -> BrowserPending? { pending }
        func windowOpened(_ number: Int) { heard.append("opened") }
        func windowNotOpened(failed: Bool) { heard.append(failed ? "failed" : "not now") }
        func windowEnded(_ end: WindowEnd) {
            switch end {
            case .returned: heard.append("returned")
            case .closed: heard.append("closed")
            case .failed: heard.append("could not show")
            }
        }
        func windowGone() { heard.append("gone") }
    }

    private let window = FakeWindow()
    private let log = FakeLog()
    private let (a, b) = (Owner("a"), Owner("b"))
    private var onScreen: Set<String> = ["a", "b"]
    private var settled = 0
    private var driver: BrowserDriver!

    private func make(bound: Duration = .seconds(60), active: Bool = true) {
        let log = log
        driver = BrowserDriver(
            window: window, bound: bound, mayOpen: { self.onScreen.contains($0) },
            onSettled: { self.settled += 1 }, log: { log.write($0) })
        window.goesOnClose = false
        driver.scene(active: active)
    }

    override func tearDown() async throws {
        driver.close()
        driver = nil
    }

    func testAnEndedWindowIsUpUntilItIsGone() async {
        make()
        driver.open(for: a)
        XCTAssertTrue(driver.isUp)
        XCTAssertEqual(window.schemes, ["rocketchat"])
        window.end(.closed)
        XCTAssertTrue(driver.isUp)
        XCTAssertEqual(a.heard, ["opened", "closed"])
        // Nothing opens beside it, nor does it end twice.
        driver.open(for: b)
        window.end(.returned("x"))
        XCTAssertEqual(b.heard, ["not now"])
        window.leave()
        window.leave()
        XCTAssertFalse(driver.isUp)
        XCTAssertEqual(a.heard, ["opened", "closed", "gone"])
        XCTAssertEqual(window.opened.count, 1)
    }

    func testOurOwnCloseEndsItAtOnce() async {
        make()
        driver.open(for: a)
        // Somebody else's.
        driver.close(for: b)
        XCTAssertEqual(window.closes, 0)
        driver.close(for: a)
        driver.close(for: a)
        XCTAssertEqual(window.closes, 1)
        XCTAssertEqual(a.heard, ["opened", "closed"])
        XCTAssertTrue(driver.isUp)
        window.leave()
        XCTAssertFalse(driver.isUp)
        XCTAssertEqual(a.heard, ["opened", "closed", "gone"])
    }

    func testAWindowThatIsGoneWithoutAnEndWasClosed() async {
        make()
        driver.open(for: a)
        window.leave()
        XCTAssertEqual(a.heard, ["opened", "closed", "gone"])
        XCTAssertFalse(driver.isUp)
    }

    func testAWindowThatNeverGoesCountsAsGoneInTheEnd() async throws {
        make(bound: .milliseconds(20))
        driver.open(for: a)
        // Not counted while the person is in it.
        try await quietWindow(0.1)
        XCTAssertTrue(driver.isUp)
        XCTAssertEqual(log.lines, [])
        window.end(.closed)
        try await waitUntil("the bound") { !driver.isUp }
        XCTAssertEqual(a.heard, ["opened", "closed", "gone"])
        XCTAssertEqual(log.lines, ["the browser window ended and did not go in time"])
        // After our own close as well; the late answers of the first one do not touch the second.
        driver.open(for: b)
        window.leave(0)
        window.end(.closed, 0)
        XCTAssertTrue(driver.isUp)
        XCTAssertEqual(b.heard, ["opened"])
        driver.close(for: b)
        try await waitUntil("the bound") { !driver.isUp }
        XCTAssertEqual(b.heard, ["opened", "closed", "gone"])
    }

    func testTheBoundIsFiveSeconds() async {
        make()
        let usual = BrowserDriver(window: nil, mayOpen: { _ in true }, onSettled: {}, log: { _ in })
        XCTAssertEqual(usual.bound, .seconds(5))
    }

    func testAWindowWaitsForTheSceneAndLooksAgainThen() async {
        make(active: false)
        driver.open(for: a)
        XCTAssertEqual(window.opened.count, 0)
        XCTAssertTrue(driver.isBusy)
        XCTAssertFalse(driver.isUp)
        // The newest one counts.
        driver.open(for: b)
        XCTAssertEqual(a.heard, ["not now"])
        driver.scene(active: true)
        XCTAssertEqual(b.heard, ["opened"])
        window.finish(.closed)
        driver.scene(active: false)

        driver.open(for: a)
        a.pending = nil
        driver.scene(active: true)
        XCTAssertEqual(a.heard, ["not now", "not now"])
        a.pending = Records.pending()
        onScreen = ["b"]
        driver.open(for: a)
        XCTAssertEqual(a.heard, ["not now", "not now", "not now"])
        driver.scene(active: false)
        onScreen = ["a"]
        driver.open(for: a)
        driver.close(for: a)
        driver.scene(active: true)
        XCTAssertEqual(window.opened.count, 1)
        XCTAssertFalse(driver.isBusy)
    }

    func testAWindowThatCannotOpen() async {
        make()
        window.refuses = true
        driver.open(for: a)
        XCTAssertFalse(driver.isUp)
        XCTAssertEqual(a.heard, ["opened", "failed"])
    }

    func testTheEndOfAWindowIsHeardOnceItIsGone() async {
        make()
        driver.open(for: a)
        window.end(.returned("x"))
        XCTAssertEqual(settled, 0)
        XCTAssertTrue(driver.isBusy)
        window.leave()
        XCTAssertEqual(settled, 1)
        XCTAssertFalse(driver.isBusy)
    }

    func testNothingAfterTheClose() async {
        make()
        driver.open(for: a)
        driver.close()
        XCTAssertEqual(window.closes, 1)
        window.end(.returned("x"))
        window.leave()
        driver.scene(active: true)
        driver.open(for: b)
        XCTAssertEqual(a.heard, ["opened"])
        XCTAssertEqual(b.heard, ["not now"])
        driver.settled()
        XCTAssertEqual(settled, 0)
        XCTAssertEqual(window.opened.count, 1)
    }
}
