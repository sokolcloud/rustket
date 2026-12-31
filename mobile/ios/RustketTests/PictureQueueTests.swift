import XCTest

@testable import RustketApp

final class PictureQueueTests: XCTestCase {
    private final class Log: @unchecked Sendable {
        private let lock = NSLock()
        private var all: [String] = []
        private var running = 0
        private var most = 0

        func run(_ name: String) {
            lock.withLock {
                running += 1
                most = max(most, running)
                all.append(name)
            }
            usleep(2000)
            lock.withLock { running -= 1 }
        }

        var seen: (names: [String], most: Int) { lock.withLock { (all, most) } }
    }

    /// The viewer's go before the rows' that wait, each in their order, and never two at once.
    func testTheViewersGoFirst() async {
        let (queue, log) = (PictureQueue(), Log())
        let held = DispatchSemaphore(value: 0)
        let (runs, done) = (expectation(description: "the first one runs"), expectation(description: "all"))
        done.expectedFulfillmentCount = 6
        queue.add(.row) {
            runs.fulfill()
            held.wait()
            log.run("first")
            done.fulfill()
        }
        await fulfillment(of: [runs], timeout: 10)
        for name in ["row 1", "row 2", "row 3"] {
            queue.add(.row) {
                log.run(name)
                done.fulfill()
            }
        }
        for name in ["large 1", "large 2"] {
            queue.add(.viewer) {
                log.run(name)
                done.fulfill()
            }
        }
        held.signal()
        await fulfillment(of: [done], timeout: 10)
        XCTAssertEqual(log.seen.names, ["first", "large 1", "large 2", "row 1", "row 2", "row 3"])
        XCTAssertEqual(log.seen.most, 1)
    }
}
