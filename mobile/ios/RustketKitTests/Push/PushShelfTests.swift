import RustketCore
import XCTest

@testable import RustketKit

/// The looks at the Notification Center. The core reads "<account> <room> <sent> <thread>" as a note, the last two only
/// where they are, and nothing in what is JSON.
@MainActor
final class PushShelfTests: XCTestCase {
    private let push = FakePush()
    private let clock = ManualClock()
    private let core = FakeCore([])
    private let tracker = CallTracker()
    private var isOn: Bool? = true
    private var accounts = [Records.account("a", phase: .signedIn, user: "user-a")]
    private var shelf: PushShelf!

    override func setUp() async throws {
        core.onNote { info in
            guard !info.hasPrefix("{") else { return nil }
            let words = info.split(separator: " ").map(String.init)
            return Records.note(
                words[0], words[1], thread: words.count > 3 ? words[3] : nil,
                sent: words.count > 2 ? Int64(words[2]) : nil)
        }
        shelf = PushShelf(
            platform: push, clock: clock.model, calls: core, tracker: tracker, isOn: { [unowned self] in isOn },
            accounts: { [unowned self] in accounts })
        put("a general", "a random", of("user-a"), of("user-b"), "{}")
    }

    override func tearDown() async throws {
        shelf.close()
        shelf = nil
    }

    private func of(_ user: String) -> String { #"{"ejson":"{}","userId":"\#(user)"}"# }

    private func put(_ infos: String...) {
        push.shelf = infos.enumerated().map { DeliveredPush(id: "\($0.offset)", date: .now, userInfo: $0.element) }
    }

    private var left: [String] { push.shelf.map(\.id) }

    private func room(_ rid: String = "general", showsAll: Bool = true) -> SeenRoom {
        SeenRoom(server: "a", chat: Chat(rid: rid), showsAll: showsAll)
    }

    /// The half second is asked for, and is over.
    private func stays(_ time: Duration = PushShelf.pause) async throws {
        try await waitUntil("the wait") { clock.waits == [time] }
        clock.advance(by: time)
    }

    func testALookTakesWhatIsOfNobodyHere() async throws {
        shelf.look()
        try await waitUntil("looked") { !push.removals.isEmpty }
        XCTAssertEqual(push.removals, [["3"]])
        shelf.look()
        try await waitUntil("looked again") { push.shelfLooks == 2 }
        try await quietWindow(0.03)
        XCTAssertEqual(push.removals.count, 1)
        XCTAssertEqual(push.clearings, 0)
    }

    func testTheSwitchOffTakesAll() async throws {
        isOn = nil
        shelf.look()
        try await quietWindow(0.03)
        XCTAssertEqual(push.shelfLooks, 0)
        isOn = false
        shelf.look()
        try await waitUntil("cleared") { push.clearings == 1 }
        XCTAssertEqual(left, [])
    }

    /// As it is after the wait: the account whose notification it is may have come meanwhile.
    func testTheAccountsAreReadAgainAfterTheNotes() async throws {
        accounts = []
        let busy = Busy()
        core.onNote { _ in
            busy.enter()
            return nil
        }
        shelf.look()
        try await waitUntil("being read") { busy.entered == 1 }
        accounts = [Records.account("b", phase: .signedIn, user: "user-b")]
        busy.open()
        try await waitUntil("looked") { !push.removals.isEmpty }
        XCTAssertEqual(push.removals, [["2"]])
        XCTAssertFalse(busy.wasOnMain)
    }

    func testWhileAnAccountIsRestoringNobodysStays() async throws {
        accounts.append(Records.account("b", phase: .restoring, user: nil))
        shelf.look()
        try await waitUntil("looked") { push.shelfLooks == 1 }
        try await quietWindow(0.03)
        XCTAssertEqual(push.removals, [])
        accounts[1] = Records.account("b", phase: .signedOut(reason: .rejected), user: nil)
        shelf.look()
        try await waitUntil("looked") { !push.removals.isEmpty }
        XCTAssertEqual(push.removals, [["3"]])
    }

    /// The core is asked by the address of the one that is signed out, and has the user still.
    func testWhoWaitsForANewSignInKeepsTheirs() async throws {
        accounts.append(Records.account("b", phase: .signedOut(reason: nil), user: nil))
        core.onNote { info in
            guard info.contains("message-id-only") else { return nil }
            return info.contains("b.example.com") && info.contains("user-b") ? Records.note("b") : nil
        }
        put(of("user-b"), of("user-c"))
        shelf.look()
        try await waitUntil("looked") { !push.removals.isEmpty }
        XCTAssertEqual(push.removals, [["1"]])
        // One that names nobody.
        accounts = [accounts[1]]
        put(#"{"ejson":"{}"}"#)
        core.set([FakeAccount("b")])
        core.keepUser()
        shelf.look()
        try await waitUntil("looked") { push.shelfLooks == 2 }
        try await quietWindow(0.03)
        XCTAssertEqual(left, ["0"])
    }

    // The room

    /// It has lost its token while the notes were read: the core still has its user.
    func testWhoBeginsToWaitForASignInDuringTheReadingKeepsTheirs() async throws {
        let busy = Busy()
        core.onNote { info in
            busy.enter()
            guard info.contains("message-id-only") else { return nil }
            return info.contains("b.example.com") && info.contains("user-b") ? Records.note("b") : nil
        }
        accounts.append(Records.account("b", phase: .restoring, user: nil))
        put(of("user-b"), of("user-c"))
        shelf.look()
        try await waitUntil("being read") { busy.entered == 1 }
        accounts[1] = Records.account("b", phase: .signedOut(reason: nil), user: nil)
        busy.open()
        try await waitUntil("looked") { !push.removals.isEmpty }
        XCTAssertEqual(left, ["0"])
    }

    func testARoomIsSeenAfterHalfASecond() async throws {
        shelf.sees(room())
        try await waitUntil("the wait") { clock.waits == [.milliseconds(500)] }
        clock.advance(by: .milliseconds(499))
        shelf.sees(room())
        try await quietWindow(0.03)
        XCTAssertEqual(push.shelfLooks, 0)
        clock.advance(by: .milliseconds(1))
        try await waitUntil("gone") { !push.removals.isEmpty }
        XCTAssertEqual(push.removals, [["0", "3"]])
        shelf.sees(room())
        try await quietWindow(0.03)
        XCTAssertEqual(push.shelfLooks, 1)
    }

    /// A break, and another room in its place.
    func testTheHalfSecondIsWithoutABreak() async throws {
        shelf.sees(room())
        try await waitUntil("the wait") { !clock.waits.isEmpty }
        clock.advance(by: .milliseconds(400))
        shelf.sees(nil)
        try await waitUntil("no wait") { clock.waits.isEmpty }
        shelf.sees(room())
        try await waitUntil("the wait") { !clock.waits.isEmpty }
        clock.advance(by: .milliseconds(400))
        shelf.sees(room("random"))
        try await stays()
        try await waitUntil("gone") { !push.removals.isEmpty }
        XCTAssertEqual(push.removals, [["1", "3"]])
    }

    func testWhatIsNotAllShownTakesNothingBeforeItIs() async throws {
        shelf.sees(room(showsAll: false))
        try await stays()
        try await quietWindow(0.03)
        XCTAssertEqual(push.shelfLooks, 0)
        shelf.sees(room())
        try await waitUntil("gone") { !push.removals.isEmpty }
        XCTAssertEqual(push.removals, [["0", "3"]])
        // Once more when that comes true again.
        put("a general")
        shelf.sees(room(showsAll: false))
        try await quietWindow(0.03)
        XCTAssertEqual(left, ["0"])
        shelf.sees(room())
        try await waitUntil("gone") { left.isEmpty }
    }

    /// The app can be away for hours between two steps of one look.
    func testARoomThatWasLeftDuringTheLookTakesNothing() async throws {
        let gate = Gate()
        push.holdShelf(at: gate)
        shelf.sees(room())
        try await stays()
        try await waitUntil("looking") { push.shelfLooks == 1 }
        shelf.sees(nil)
        shelf.sees(room())
        gate.open()
        try await waitUntil("looked") { !push.removals.isEmpty }
        XCTAssertEqual(push.removals, [["3"]])
    }

    // Read elsewhere

    private func reads(_ readUpTo: [String: Int64], of id: String = "a") -> PushAccount {
        Records.account(
            id, phase: .signedIn, user: "user-\(id)",
            list: .init(revision: 1, isLoaded: true, isCaughtUp: true, unread: 0, readUpTo: readUpTo))
    }

    func testAReadingTakesOnlyItsRooms() async throws {
        accounts = [reads(["general": 20]), reads(["random": 20], of: "b")]
        put("a general 10", "a random 10", "b general 10", "a general 10 thread", "a general 20", "b random 20")
        shelf.look()
        try await waitUntil("gone") { !push.removals.isEmpty }
        XCTAssertEqual(push.removals, [["0", "4", "5"]])
    }

    func testTheNewerOfTwoHoldsBoth() async throws {
        accounts = [reads(["general": 20])]
        put("a general 10", "a general 30", "a general 40 thread")
        shelf.look()
        try await waitUntil("looked") { push.shelfLooks == 1 }
        try await quietWindow(0.03)
        XCTAssertEqual(left, ["0", "1", "2"])
        accounts = [reads(["general": 30])]
        shelf.look()
        try await waitUntil("gone") { !push.removals.isEmpty }
        XCTAssertEqual(left, ["2"])
    }

    func testAPushWithoutItsTimeHoldsTheRooms() async throws {
        accounts = [reads(["general": 20, "random": 20])]
        put("a general 10", "a general", "a random 10")
        shelf.look()
        try await waitUntil("gone") { !push.removals.isEmpty }
        XCTAssertEqual(left, ["0", "1"])
    }

    /// The decision is made with what is known after the notes were read.
    func testAReadingDuringALookCounts() async throws {
        let busy = Busy()
        core.onNote { _ in
            busy.enter()
            return Records.note("a", "general", sent: 10)
        }
        put("a general 10")
        shelf.look()
        try await waitUntil("being read") { busy.entered == 1 }
        accounts = [reads(["general": 20])]
        busy.open()
        try await waitUntil("gone") { left.isEmpty }
        XCTAssertEqual(push.shelfLooks, 1)
    }

    func testAReadingTakesNothingAfterTheEnd() async throws {
        let busy = Busy()
        core.onNote { _ in
            busy.enter()
            return Records.note("a", "general", sent: 10)
        }
        accounts = [reads(["general": 20])]
        shelf.look()
        try await waitUntil("being read") { busy.entered == 1 }
        shelf.close()
        busy.open()
        try await FakeLife.returns("the reading") { await self.tracker.idle() }
        try await quietWindow(0.03)
        XCTAssertEqual(push.removals, [])
    }

    // One at a time

    func testALookAskedForDuringALookComesOnceAfterIt() async throws {
        let gate = Gate()
        push.holdShelf(at: gate)
        shelf.look()
        try await waitUntil("looking") { push.shelfLooks == 1 }
        for _ in 0..<3 { shelf.look() }
        try await quietWindow(0.03)
        XCTAssertEqual(push.shelfLooks, 1)
        gate.open()
        try await waitUntil("again") { push.shelfLooks == 2 }
        try await quietWindow(0.03)
        XCTAssertEqual(push.shelfLooks, 2)
    }

    func testNothingAfterTheEnd() async throws {
        let gate = Gate()
        push.holdShelf(at: gate)
        shelf.sees(room())
        shelf.look()
        try await waitUntil("looking") { push.shelfLooks == 1 && !clock.waits.isEmpty }
        shelf.look()
        shelf.close()
        try await waitUntil("no wait") { clock.waits.isEmpty }
        gate.open()
        shelf.look()
        shelf.sees(room("random"))
        try await quietWindow(0.05)
        XCTAssertEqual(push.shelfLooks, 1)
        XCTAssertEqual(push.removals, [])
        XCTAssertEqual(clock.waits, [])
    }

    /// Nor one that ends while the notes are read.
    func testNothingGoesWhenTheEndComesDuringTheReading() async throws {
        let busy = Busy()
        core.onNote { _ in
            busy.enter()
            return nil
        }
        shelf.look()
        try await waitUntil("being read") { busy.entered == 1 }
        XCTAssertEqual(tracker.running, 1)
        shelf.close()
        busy.open()
        try await FakeLife.returns("the reading") { await self.tracker.idle() }
        try await quietWindow(0.03)
        XCTAssertEqual(push.removals, [])
    }
}
