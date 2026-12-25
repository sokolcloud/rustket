import RustketCore
import XCTest

@testable import RustketKit

@MainActor
final class UnreadJumpTests: XCTestCase {
    private let clock = ManualClock()
    private var timeline: TimelineSnapshot?
    private var asked: [@MainActor (UnreadJump.Page) -> Void] = []
    private var ends: [UnreadJump.End] = []
    private var oldest = 100
    private var version: UInt64 = 1
    private var jumps: [UnreadJump] = []

    @discardableResult
    private func jump() -> UnreadJump {
        let jump = UnreadJump(
            clock: clock.model, timeline: { self.timeline }, page: { self.asked.append($0) },
            ended: { self.ends.append($0) })
        jumps.append(jump)
        jump.start()
        return jump
    }

    private func set(
        _ reading: RoomReading = .olderMessages, first: String? = nil, more: Bool = true, loading: Bool = false,
        loaded: Bool = true, error: Bool = false, epoch: UInt64 = 1
    ) {
        timeline = Records.timeline(
            (oldest...110).map { Records.message("\($0)") }, epoch: epoch, more: more, loading: loading, loaded: loaded,
            error: error ? ErrorInfo(kind: .network, reason: nil) : nil, reading: reading, first: first,
            version: version)
    }

    /// The last page that was asked for comes, ten messages long.
    private func page(_ jump: UnreadJump, _ reading: RoomReading = .olderMessages, first: String? = nil) throws {
        oldest -= 10
        version += 1
        try XCTUnwrap(asked.last)(.came(epoch: 1, version: version))
        set(reading, first: first)
        jump.changed()
    }

    private func waits(_ time: Duration) async throws {
        try await waitUntil("a wait") { clock.waits == [time] }
    }

    func testOverPagesToTheMessage() async throws {
        set()
        let jump = jump()
        XCTAssertEqual(asked.count, 1)
        try page(jump)
        XCTAssertEqual(asked.count, 2)
        XCTAssertEqual(ends, [])
        try page(jump, .firstUnread, first: "85")
        XCTAssertEqual(ends, [.message("85")])
        jump.changed()
        XCTAssertEqual(asked.count, 2)
        XCTAssertEqual(ends.count, 1)
    }

    func testAMessageThatIsLoaded() async {
        set(.firstUnread, first: "105")
        jump()
        XCTAssertEqual(ends, [.message("105")])
        XCTAssertEqual(asked.count, 0)
    }

    func testNoneIsNamed() async {
        set(more: false)
        jump()
        set(.notWaiting)
        jump()
        XCTAssertEqual(ends, [.oldest, .oldest])
    }

    /// Until then the core names none.
    func testTheFirstPageComesFirst() async {
        let jump = jump()
        set(loading: true, loaded: false)
        jump.changed()
        set(loaded: false)
        jump.changed()
        XCTAssertEqual(asked.count, 0)
        set(.firstUnread, first: "101")
        jump.changed()
        XCTAssertEqual(ends, [.message("101")])
    }

    /// The answer comes before the timeline that it brought.
    func testAnAnswerWaitsForItsTimeline() async throws {
        set()
        let jump = jump()
        asked[0](.came(epoch: 1, version: 5))
        version = 4
        set()
        jump.changed()
        XCTAssertEqual(asked.count, 1)
        version = 5
        set()
        jump.changed()
        XCTAssertEqual(asked.count, 2)
        // Another timeline has begun meanwhile.
        asked[1](.came(epoch: 1, version: 9))
        set(.firstUnread, first: "102", epoch: 2)
        jump.changed()
        XCTAssertEqual(ends, [.message("102")])
    }

    func testAPageThatFails() async {
        set()
        jump()
        asked[0](.failed)
        XCTAssertEqual(ends, [.failed(wasRefused: true)])
    }

    func testNoPageAndNothingMoves() async throws {
        set()
        let jump = jump()
        asked[0](.none)
        try await waits(.seconds(2))
        version += 1
        set()
        jump.changed()
        XCTAssertEqual(ends, [])
        clock.advance(by: .seconds(2))
        try await waitUntil("given up") { !ends.isEmpty }
        XCTAssertEqual(ends, [.failed(wasRefused: false)])
        XCTAssertEqual(asked.count, 1)
    }

    func testAnotherPageIsUnderWay() async throws {
        set()
        let jump = jump()
        asked[0](.none)
        try await waits(.seconds(2))
        set(loading: true)
        jump.changed()
        clock.advance(by: .seconds(2))
        try await waitUntil("no wait") { clock.waits.isEmpty }
        for _ in 0..<20 { await Task.yield() }
        XCTAssertEqual(ends, [])
        XCTAssertEqual(asked.count, 1)
        oldest = 80
        set(.firstUnread, first: "85")
        jump.changed()
        XCTAssertEqual(ends, [.message("85")])
    }

    func testTooFar() async throws {
        set()
        let jump = jump()
        for _ in 0..<40 {
            XCTAssertEqual(ends, [])
            version += 1
            oldest -= 1
            try XCTUnwrap(asked.last)(.came(epoch: 1, version: version))
            set()
            jump.changed()
        }
        XCTAssertEqual(asked.count, 40)
        XCTAssertEqual(ends, [.tooFar])
    }

    func testTooManyAtOnceIsNoEnd() async throws {
        set()
        let jump = jump()
        for (number, (ms, wait)) in [(UInt64(2_000), 2), (nil, 10), (60_000, 15)].enumerated() {
            asked[number](.limited(retryAfterMs: ms))
            // The server's refusal shows in the timeline too.
            set(error: true)
            jump.changed()
            try await waits(.seconds(wait))
            XCTAssertEqual(asked.count, number + 1)
            clock.advance(by: .seconds(wait))
            try await waitUntil("asked again") { asked.count == number + 2 }
        }
        XCTAssertEqual(ends, [])
        asked[3](.limited(retryAfterMs: 1))
        XCTAssertEqual(ends, [.failed(wasRefused: true)])
        XCTAssertEqual(clock.waits, [])
    }

    func testACancelledOneDoesNothingMore() async throws {
        set()
        let first = jump()
        first.cancel()
        asked[0](.came(epoch: 1, version: 1))
        first.changed()
        let second = jump()
        asked[1](.limited(retryAfterMs: 2_000))
        try await waits(.seconds(2))
        second.cancel()
        try await waitUntil("no wait") { clock.waits.isEmpty }
        clock.advance(by: .seconds(5))
        for _ in 0..<20 { await Task.yield() }
        XCTAssertEqual(asked.count, 2)
        XCTAssertEqual(ends, [])
    }
}
