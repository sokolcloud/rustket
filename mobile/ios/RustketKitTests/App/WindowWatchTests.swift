import XCTest

@testable import RustketKit

/// When a sign-in window counts as taken away.
final class WindowWatchTests: XCTestCase {
    private func looks(_ looks: [(active: Bool, shown: Bool)]) -> [Bool] {
        var watch = WindowWatch()
        return looks.map { watch.isGone(active: $0.active, shown: $0.shown) }
    }

    func testAWindowIsGoneWhenItIsMissedTwice() {
        XCTAssertEqual(
            looks([(true, true), (true, false), (true, false)]), [false, false, true])
        // Seen again in between.
        XCTAssertEqual(
            looks([(true, true), (true, false), (true, true), (true, false), (true, false)]),
            [false, false, false, false, true])
    }

    func testAWindowThatWasNeverSeenIsNotJudged() {
        XCTAssertEqual(looks(Array(repeating: (true, false), count: 5)), Array(repeating: false, count: 5))
    }

    /// How often the loop looked and told, until `looks` ran out.
    @MainActor
    private func run(_ looks: [Bool]) async -> (looks: Int, told: Int) {
        var (left, count, told) = (looks[...], 0, 0)
        await WindowWatch.run(every: .zero) {
            guard let shown = left.popFirst() else { return nil }
            count += 1
            return (true, shown)
        } gone: {
            told += 1
        }
        return (count, told)
    }

    @MainActor
    func testTheLoopTellsOnceAndEnds() async {
        let gone = await run([true, true, false, false, false, false])
        XCTAssertEqual([gone.looks, gone.told], [4, 1])
        let ended = await run([true, false, true])
        XCTAssertEqual([ended.looks, ended.told], [3, 0])
    }

    func testNothingIsJudgedWhileTheAppIsNotInFront() {
        XCTAssertEqual(
            looks([(true, true), (false, false), (false, false), (true, false), (false, false), (true, false)]),
            Array(repeating: false, count: 6))
        // Seen behind the system's question.
        XCTAssertEqual(looks([(false, true), (true, false), (true, false)]), [false, false, true])
    }
}
