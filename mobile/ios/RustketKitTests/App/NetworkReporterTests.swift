import Foundation
import XCTest

@testable import RustketKit

final class NetworkReporterTests: XCTestCase {
    private final class Reports: @unchecked Sendable {
        private let lock = NSLock()
        private var taken: [Bool] = []

        var all: [Bool] { lock.withLock { taken } }

        func add(_ online: Bool) { lock.withLock { taken.append(online) } }
    }

    private final class Holder: @unchecked Sendable {
        var reporter: NetworkReporter<Int>?
    }

    private let reports = Reports()

    private func reporter(initial: Int?) -> NetworkReporter<Int> {
        let reports = reports
        return NetworkReporter(initial: initial) { reports.add($0) }
    }

    func testNetworkReportsOnlyChanges() {
        let reporter = reporter(initial: 1)
        reporter.available(1)  // the current network, announced once
        XCTAssertEqual(reports.all, [])
        reporter.available(1)
        reporter.lost(2)  // not the default one
        XCTAssertEqual(reports.all, [])
        reporter.available(2)  // handover to another network
        reporter.lost(2)
        reporter.available(3)
        XCTAssertEqual(reports.all, [true, false, true])
    }

    func testALossOfTheFirstNetworkIsReported() {
        let reporter = reporter(initial: 5)
        reporter.available(5)
        reporter.lost(5)
        reporter.available(5)
        XCTAssertEqual(reports.all, [false, true])
    }

    func testTheFirstNetworkAfterAnOfflineStartIsReported() {
        let reporter = reporter(initial: nil)
        reporter.available(1)
        XCTAssertEqual(reports.all, [true])
        reporter.available(1)
        XCTAssertEqual(reports.all, [true])
    }

    func testANetworkOtherThanTheFirstOneIsAChange() {
        let reporter = reporter(initial: 1)
        reporter.available(2)
        XCTAssertEqual(reports.all, [true])
    }

    func testTheFirstAnnouncementOfWhatIsIsNoChange() {
        for (first, next, expected) in [(1, 1, []), (1, 2, [true]), (nil, 1, [true]), (1, nil, [false])]
            as [(Int?, Int?, [Bool])]
        {
            let (reports, name) = (Reports(), "\(String(describing: first)), \(String(describing: next))")
            let reporter = NetworkReporter<Int> { reports.add($0) }
            reporter.now(first)
            XCTAssertEqual(reports.all, [], name)
            reporter.now(next)
            reporter.now(next)
            XCTAssertEqual(reports.all, expected, name)
        }
    }

    func testAPathIsItsNetworkAndTheTunnelsOverIt() {
        func network(_ interfaces: String..., satisfied: Bool = true) -> [String]? {
            NetworkPath.network(satisfied: satisfied, interfaces: interfaces.map { ($0, $0.hasPrefix("utun")) })
        }
        XCTAssertEqual(network("en0", "pdp_ip0"), network("en0"))
        XCTAssertNotEqual(network("en0", "pdp_ip0"), network("pdp_ip0"))
        XCTAssertNotEqual(network("utun3", "en0"), network("en0"))
        XCTAssertNotEqual(network("utun3", "en0"), network("utun3", "pdp_ip0"))
        XCTAssertEqual(network("en0", "utun3"), network("en0"))
        XCTAssertEqual(network("utun3"), ["utun3"])
        XCTAssertEqual(network(), [])
        XCTAssertNil(network("en0", satisfied: false))
    }

    /// The report is made without the lock: a call from inside it does not hang.
    func testAReportMayCallTheReporter() {
        let holder = Holder()
        let reports = reports
        let done = expectation(description: "both calls returned")
        holder.reporter = NetworkReporter(initial: nil) { online in
            reports.add(online)
            switch reports.all.count {
            case 1: holder.reporter?.lost(1)
            case 2: holder.reporter?.available(2)
            default: holder.reporter = nil
            }
        }
        DispatchQueue.global().async {
            holder.reporter?.available(1)
            done.fulfill()
        }
        wait(for: [done], timeout: 10)
        XCTAssertEqual(reports.all, [true, false, true])
    }
}
