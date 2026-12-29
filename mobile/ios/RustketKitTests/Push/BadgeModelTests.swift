import RustketCore
import XCTest

@testable import RustketKit

/// When the number is set, and how long a server that does not answer holds it back.
@MainActor
final class BadgeModelTests: XCTestCase {
    private let push = FakePush()
    private let clock = ManualClock()
    private var isOn: Bool? = true
    private var isAllowed = true
    private var accounts: [PushAccount] = []
    private var badge: BadgeModel!
    private var revision: UInt64 = 1

    override func setUp() async throws {
        badge = BadgeModel(
            platform: push, clock: clock.model, isOn: { [unowned self] in isOn },
            isAllowed: { [unowned self] in isAllowed }, accounts: { [unowned self] in accounts })
    }

    override func tearDown() async throws {
        badge.close()
        badge = nil
    }

    /// The next state and the next list of an account. `unread` nil: the list was never loaded.
    private func set(
        _ id: String, _ unread: UInt64?, isCaughtUp: Bool = true, _ connection: Connection = .online,
        phase: AccountPhase = .signedIn
    ) {
        revision += 1
        let next = Records.account(
            id, phase: phase, user: "user-\(id)", connection: connection, revision: revision,
            list: .init(
                revision: revision, isLoaded: unread != nil, isCaughtUp: isCaughtUp, unread: unread ?? 0,
                readUpTo: [:]))
        if let index = accounts.firstIndex(where: { $0.id == id }) {
            accounts[index] = next
        } else {
            accounts.append(next)
        }
        badge.update()
    }

    private func shows(_ numbers: Int..., line: UInt = #line) async throws {
        try await waitUntil("the number, line \(line)") { push.badges.count >= numbers.count }
        try await quietWindow(0.03)
        XCTAssertEqual(push.badges, numbers, line: line)
    }

    private let lost = Connection.reconnecting(attempt: 1, retryInMs: 1000, reason: nil)
    private let refused = Connection.reconnecting(attempt: 2, retryInMs: 2000, reason: nil)

    func testItIsSetWhenItChanges() async throws {
        badge.scene(inFront: true)
        try await shows(0)
        set("a", 3)
        try await shows(0, 3)
        set("a", 3)
        badge.update()
        set("b", 4)
        try await shows(0, 3, 7)
        isOn = false
        badge.update()
        try await shows(0, 3, 7, 0)
        isOn = true
        isAllowed = false
        badge.update()
        try await shows(0, 3, 7, 0)
        isAllowed = true
        badge.update()
        try await shows(0, 3, 7, 0, 7)
        set("b", nil, isCaughtUp: false, .offline, phase: .signedOut(reason: nil))
        try await shows(0, 3, 7, 0, 7, 3)
        XCTAssertEqual(clock.waits, [])
    }

    func testNothingBeforeTheStart() async throws {
        isOn = nil
        badge.scene(inFront: true)
        set("a", 3)
        try await quietWindow(0.03)
        XCTAssertEqual(push.settings, 0)
        isOn = true
        badge.update()
        try await shows(3)
    }

    /// A notification has changed the icon meanwhile. What was there at the return is of before.
    func testAfterAReturnItIsSetOnceTheServerHasBeenHeard() async throws {
        badge.scene(inFront: true)
        try await shows(0)
        set("a", 3)
        try await shows(0, 3)
        badge.scene(inFront: false)
        badge.scene(inFront: true)
        badge.update()
        try await quietWindow(0.03)
        XCTAssertEqual(push.badges, [0, 3])
        set("a", 3, isCaughtUp: false, .connecting)
        set("a", 3)
        try await shows(0, 3, 3)
    }

    func testASilentServerHoldsItBackForFifteenSeconds() async throws {
        set("b", 4, isCaughtUp: false, .connecting)
        set("a", 3)
        try await quietWindow(0.03)
        XCTAssertEqual(push.settings + clock.waits.count, 0, "the app is not in front")
        badge.scene(inFront: true)
        set("a", 5)
        try await waitUntil("the wait") { clock.waits.count == 2 || clock.waits == [.seconds(15)] }
        clock.advance(by: .seconds(15) - .milliseconds(1))
        try await quietWindow(0.03)
        XCTAssertEqual(push.settings, 0)
        clock.advance(by: .milliseconds(1))
        // The last list of the silent one, and the newest of the other.
        try await shows(9)
        set("a", 6)
        try await shows(9, 10)
        // It is back, with another number.
        set("b", 4, isCaughtUp: false)
        set("b", 1)
        try await shows(9, 10, 7)
        // Gone again: it holds the number back anew.
        set("b", 1, isCaughtUp: false, lost)
        set("a", 2)
        try await quietWindow(0.03)
        XCTAssertEqual(push.badges.last, 7)
        try await waitUntil("the wait") { clock.waits == [.seconds(15)] }
        clock.advance(by: .seconds(15))
        try await shows(9, 10, 7, 3)
    }

    /// Not at the loss, which is told before the first try is made.
    func testTheFirstFailureEndsTheWait() async throws {
        badge.scene(inFront: true)
        set("a", 3)
        set("b", 4)
        try await waitUntil("both") { push.badges.last == 7 }
        let before = push.badges.count
        set("b", 4, isCaughtUp: false, lost)
        set("a", 5)
        try await quietWindow(0.03)
        XCTAssertEqual(push.settings, before)
        set("b", 4, isCaughtUp: false, refused)
        try await waitUntil("the number") { push.badges.last == 9 }
        // It stays so while the next try runs.
        set("b", 4, isCaughtUp: false, .connecting)
        set("a", 6)
        try await waitUntil("the number") { push.badges.last == 10 }
        // One from before the background counts for nothing after it.
        set("b", 4, isCaughtUp: false, refused)
        let settings = push.settings
        badge.scene(inFront: false)
        badge.scene(inFront: true)
        set("a", 7)
        try await quietWindow(0.03)
        XCTAssertEqual(push.settings, settings)
        set("b", 4, isCaughtUp: false, refused)
        try await waitUntil("the number") { push.badges.last == 11 }
    }

    func testAListThatNeverCameCountsAsNothing() async throws {
        badge.scene(inFront: true)
        try await shows(0)
        set("a", 3)
        set("b", nil, isCaughtUp: false, .failed(error: ErrorInfo(kind: .network, reason: nil)))
        try await shows(0, 3)
        set("c", nil, isCaughtUp: false, .connecting, phase: .restoring)
        set("a", 5)
        try await quietWindow(0.03)
        XCTAssertEqual(push.badges, [0, 3])
    }

    func testNothingEndsAWaitInTheBackground() async throws {
        set("a", 3, isCaughtUp: false, .connecting)
        badge.scene(inFront: true)
        let settings = push.settings
        try await waitUntil("the wait") { !clock.waits.isEmpty }
        badge.scene(inFront: false)
        try await waitUntil("no wait") { clock.waits.isEmpty }
        set("a", 3, isCaughtUp: false, refused, phase: .suspended)
        clock.advance(by: .seconds(20))
        try await quietWindow(0.03)
        XCTAssertEqual(push.settings, settings)
        XCTAssertEqual(clock.waits, [])
    }

    /// One at a time, of a burst the last; whoever goes to the background waits for that one.
    func testOneThatHangs() async throws {
        let gate = Gate()
        push.holdBadges(at: gate)
        set("a", 1)
        try await waitUntil("under way") { push.settings == 1 }
        for number in 2...4 { set("a", UInt64(number)) }
        let isSet = FakeLife.Outcome { await self.badge.isSet() }
        try await quietWindow(0.05)
        XCTAssertEqual(push.settings, 1)
        XCTAssertNil(isSet.value)
        gate.open()
        try await waitUntil("set") { isSet.value != nil }
        XCTAssertEqual(push.badges, [1, 4])
        try await FakeLife.returns("nothing to wait for") { await self.badge.isSet() }
    }

    func testNothingAfterTheEnd() async throws {
        let gate = Gate()
        push.holdBadges(at: gate)
        badge.scene(inFront: true)
        try await waitUntil("under way") { push.settings == 1 }
        set("a", 1)
        set("b", 1, isCaughtUp: false, .connecting)
        try await waitUntil("the wait") { !clock.waits.isEmpty }
        let isSet = FakeLife.Outcome { await self.badge.isSet() }
        try await quietWindow(0.02)
        badge.close()
        try await waitUntil("nobody waits") { isSet.value != nil && clock.waits.isEmpty }
        badge.scene(inFront: true)
        set("a", 2)
        gate.open()
        try await quietWindow(0.05)
        XCTAssertEqual(push.badges, [0])
        XCTAssertEqual(push.settings, 1)
    }
}
