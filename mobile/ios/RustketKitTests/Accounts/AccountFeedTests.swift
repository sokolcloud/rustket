import RustketCore
import XCTest

@testable import RustketKit

@MainActor
final class AccountFeedTests: XCTestCase {
    private var states: [AccountSnapshot] = []
    private var lists: [UInt64] = []
    private var notices: [AccountNotice] = []

    private func feed(_ account: FakeAccount) -> AccountFeed {
        AccountFeed(
            calls: account,
            onState: {
                XCTAssertTrue(Thread.isMainThread)
                self.states.append($0)
            },
            onRoomList: {
                XCTAssertTrue(Thread.isMainThread)
                self.lists.append($0.revision)
            },
            onNotice: {
                XCTAssertTrue(Thread.isMainThread)
                self.notices.append($0)
            })
    }

    func testCallsFromAnotherThreadReachTheMainActor() async throws {
        let account = FakeAccount()
        let feed = feed(account)
        defer { feed.close() }
        account.set(Records.state(2))
        account.set(Records.list(3))
        DispatchQueue.global().async {
            XCTAssertFalse(Thread.isMainThread)
            do {
                try account.publish()
                try account.notify(Records.notice(1))
            } catch {
                XCTFail("\(type(of: error))")
            }
        }
        try await waitUntil("all three") { !states.isEmpty && !lists.isEmpty && !notices.isEmpty }
        // The notice reads the state itself, so it can come twice.
        XCTAssertTrue(states.allSatisfy { $0 == Records.state(2) })
        XCTAssertEqual(lists, [3])
        XCTAssertEqual(notices, [Records.notice(1)])
    }

    /// What a stream still holds, since nobody could take it yet.
    func testNothingOfAnAccountIsPrinted() async throws {
        let account = FakeAccount()
        let feed = feed(account)
        defer { feed.close() }
        let secret = "Word-4kX"
        account.set(Records.state(2, user: secret))
        account.set(Records.list(3, Records.section("x", Records.row(secret))))
        try account.publish()
        let relay = try XCTUnwrap(account.observer)
        var printed = ""
        for value in [feed, relay] as [Any] {
            printed += "\(value)" + String(reflecting: value)
            dump(value, to: &printed)
        }
        XCTAssertFalse(printed.contains(secret))
    }

    func testAnOlderStateIsDroppedAndAnEqualOneTaken() async throws {
        let account = FakeAccount()
        let feed = feed(account)
        defer { feed.close() }
        feed.offer(Records.state(5))
        feed.offer(Records.state(4))
        feed.offer(Records.state(5, phase: .signedIn))
        XCTAssertEqual(states, [Records.state(5), Records.state(5, phase: .signedIn)])
        // From the stream: the older one is consumed before the newer one is sent.
        account.set(Records.state(3))
        account.set(Records.list(1))
        try account.publish()
        try await waitUntil("the list of the same call") { lists == [1] }
        try await quietWindow(0.1)
        account.set(Records.state(6))
        try account.publish()
        try await waitUntil("the newer state") { states.last?.revision == 6 }
        XCTAssertEqual(states.map(\.revision), [5, 5, 6])
    }

    func testOfManyStatesTheNewestIsShown() async throws {
        let account = FakeAccount()
        let feed = feed(account)
        defer { feed.close() }
        // The main actor is not left in between, so all of them wait.
        for revision: UInt64 in 1...50 {
            account.set(Records.state(revision))
            account.set(Records.list(revision))
            try account.publish()
        }
        try await waitUntil("the last") { states.last?.revision == 50 && lists.last == 50 }
        XCTAssertLessThan(states.count, 10)
        XCTAssertLessThan(lists.count, 10)
    }

    func testAnOlderListIsDroppedAndAnEqualOneTaken() async throws {
        let feed = feed(FakeAccount())
        defer { feed.close() }
        for revision: UInt64 in [5, 4, 5, 6] {
            feed.offer(Records.list(revision))
        }
        XCTAssertEqual(lists, [5, 5, 6])
    }

    func testEveryNoticeArrivesInOrder() async throws {
        let account = FakeAccount()
        let feed = feed(account)
        defer { feed.close() }
        // The main actor is not left in between, so all of them wait in the stream. Equal ones too.
        let sent = (0..<500).map { Records.notice($0 / 2) }
        for notice in sent {
            try account.notify(notice)
        }
        try await waitUntil("the last notice") { notices.count >= sent.count }
        XCTAssertEqual(notices, sent)
    }

    /// The facade publishes a state before the notice about it; the streams alone keep no order.
    func testTheStateBeforeANoticeIsShownFirst() async throws {
        let account = FakeAccount()
        var shown: [UInt64] = []
        let feed = AccountFeed(
            calls: account, onState: { shown.append($0.revision) }, onRoomList: { _ in },
            onNotice: { _ in shown.append(0) })
        defer { feed.close() }
        // The state is here, its way through the stream is not over yet.
        account.set(Records.state(7))
        try account.notify(Records.notice(1))
        try await waitUntil("the notice") { shown.contains(0) }
        XCTAssertEqual(shown, [7, 0])
        // An account that shows an older state than the stream brought changes nothing.
        feed.offer(Records.state(9))
        try account.notify(Records.notice(2))
        try await waitUntil("the second notice") { shown.filter { $0 == 0 }.count == 2 }
        XCTAssertEqual(shown, [7, 0, 9, 0])
    }

    func testAfterCloseNothingArrives() async throws {
        let account = FakeAccount()
        let feed = feed(account)
        let relay = try XCTUnwrap(account.observer)
        // Yielded, and not consumed: the main actor is not left before the close.
        try account.publish()
        try account.notify(Records.notice(1))
        feed.close()
        XCTAssertNil(account.observer)
        // A call that was under way on Rust's thread.
        try relay.onState(state: Records.state(9))
        try relay.onNotice(notice: Records.notice(2))
        feed.offer(Records.state(10))
        feed.offer(Records.list(10))
        // The consumers end, so nothing can arrive later.
        for consumer in feed.consumers {
            try await FakeLife.returns("the end of a consumer") { await consumer.value }
        }
        XCTAssertEqual(states, [])
        XCTAssertEqual(lists, [])
        XCTAssertEqual(notices, [])
        feed.close()
        XCTAssertEqual(account.calls, ["setObserver", "removeObserver"])
    }

    func testCloseLetsTheAccountGo() async throws {
        var account: FakeAccount? = FakeAccount()
        let held = FakeLife.Weak(object: account)
        let feed = feed(try XCTUnwrap(account))
        account = nil
        XCTAssertNotNil(held.object)
        feed.close()
        try await waitUntil("the account is let go") { held.object == nil }
        // The feed itself is still here.
        XCTAssertEqual(feed.consumers.count, 3)
    }
}
