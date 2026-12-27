import RustketCore
import XCTest

@testable import RustketKit

@MainActor
final class ShownReporterTests: XCTestCase {
    private let room = FakeRoom("general", observer: RoomFeed().relay)
    private let reporter = ShownReporter()
    private var rows = LoadedRows((0..<100).map { Records.message("\($0)", at: Int64($0)) })
    private var told = 0

    /// Begins on screen.
    private func start() {
        reporter.begin(room)
        take()
        reporter.show(true)
        take()
        XCTAssertEqual(new(), ["visible"])
    }

    /// The core's newest timeline.
    private func take() { reporter.take(viewing: room.viewing) }

    /// What the core was told since the last time.
    private func new() -> [String] {
        defer { told = room.calls.count }
        return Array(room.calls[told...])
    }

    /// Nil: of the lines of the newest timeline.
    private func report(_ numbers: some Sequence<Int>, viewing: UInt64? = nil) {
        reporter.report(numbers.map { "m:\($0)" }, of: rows, viewing: viewing ?? room.viewing)
    }

    private func shown(_ numbers: some Sequence<Int>) -> [String] { numbers.map { "shown \($0)" } }

    private static let anew = ["renewed"]

    func testOncePerViewing() async {
        start()
        report(90...92)
        XCTAssertEqual(new(), shown(90...92))
        report(90...92)
        report(90...93)
        XCTAssertEqual(new(), shown([93]))
        report(91...93)
        report(90...93)
        XCTAssertEqual(new(), shown([90]))
        // It leaves the screen, and what stands there then is a viewing of its own.
        reporter.show(false)
        report(90...93)
        XCTAssertEqual(new(), ["hidden"])
        reporter.show(true)
        take()
        report(10...11)
        XCTAssertEqual(new(), ["visible"] + shown(10...11))
    }

    func testNothingBeforeATimelineAndAfterTheEnd() async {
        reporter.show(true)
        reporter.begin(room)
        reporter.show(true)
        report(1...2)
        XCTAssertFalse(reporter.isVisible)
        XCTAssertEqual(new(), [])
        take()
        reporter.show(true)
        reporter.end()
        take()
        report(1...2)
        reporter.show(false)
        reporter.show(true)
        reporter.pause(.movement)
        reporter.resume(.movement)
        XCTAssertEqual(new(), ["visible"])
    }

    /// Another timeline has begun that shows nothing yet.
    func testNothingWhileARoomIsHeld() async {
        start()
        report(90...92)
        _ = new()
        reporter.hold()
        report(90...93)
        report(80...89)
        XCTAssertEqual(new(), [])
        // Hiding can wait for nothing; showing can.
        reporter.show(false)
        reporter.show(true)
        XCTAssertEqual(new(), ["hidden"])
        take()
        reporter.show(true)
        XCTAssertEqual(new(), ["visible"])
    }

    // The number

    /// The lines from before stay until those of the core's answer are laid out.
    func testNothingOfTheLinesFromBefore() async {
        reporter.begin(room)
        take()
        let old = room.viewing
        reporter.show(true)
        report(90...92, viewing: old)
        report(90...92)
        XCTAssertEqual(new(), ["visible"], "nobody has heard of the new number")
        // A timeline that was on its way already.
        reporter.take(viewing: old)
        report(90...92, viewing: old)
        XCTAssertEqual(new(), [])
        take()
        report(90...92, viewing: old)
        XCTAssertEqual(new(), [])
        report(90...92)
        XCTAssertEqual(new(), shown(90...92))
    }

    /// Another number: what stands there is told once more, and nothing of the lines with the one before.
    func testAnotherNumber() async {
        start()
        report(90...92)
        _ = new()
        let old = room.viewing
        room.beginViewing()
        take()
        report(90...93, viewing: old)
        XCTAssertEqual(new(), [])
        report(90...92)
        XCTAssertEqual(new(), shown(90...92))
    }

    /// The core can keep what it was told although the number changes: a message above it becomes the first unread one
    /// ("mark unread" elsewhere), or another handle of the room comes on screen.
    func testAGapToWhatWasToldWithAnotherNumber() async {
        start()
        report(90...92)
        _ = new()
        room.beginViewing()
        take()
        report(80...82)
        XCTAssertEqual(new(), Self.anew)
        take()
        report(80...82)
        XCTAssertEqual(new(), shown(80...82))
    }

    // What is told

    func testAMessageOnItsWay() async {
        start()
        rows = LoadedRows([Records.message("0", at: 0), Records.message("1", at: 1, delivery: .sending)])
        report(0...1)
        XCTAssertEqual(new(), shown([0]))
        rows = LoadedRows([Records.message("0", at: 0), Records.message("1", at: 1), Records.message("2", at: 2)])
        // It was seen: there is no gap.
        report([2])
        XCTAssertEqual(new(), shown([2]))
        report(1...2)
        XCTAssertEqual(new(), shown([1]))
    }

    func testARowThatIsNotLoadedIsNotTold() async {
        start()
        report([99, 100])
        XCTAssertEqual(new(), shown([99]))
    }

    // The gap

    func testAGapBeginsANewViewing() async {
        start()
        report(90...92)
        report(93...95)
        XCTAssertEqual(new(), shown(90...95))
        let old = room.viewing
        report(80...82)
        XCTAssertEqual(new(), Self.anew)
        // The list goes on over the old lines: that is no part of the new viewing.
        report(60...82, viewing: old)
        XCTAssertEqual(new(), [])
        take()
        report(80...82)
        // Within the new one there is none.
        report(83...85)
        XCTAssertEqual(new(), shown(80...85))
    }

    /// The core orders them by their ids, and so do the lines: what stands right above a line was not seen with it.
    func testMessagesOfOneTime() async {
        let times: [Int64] = [1, 2, 5, 5, 5, 6, 7]
        rows = LoadedRows(times.enumerated().map { Records.message("\($0)", at: $1) })
        start()
        report(4...6)
        XCTAssertEqual(new(), shown(4...6))
        report(3...5)
        XCTAssertEqual(new(), shown([3]))
        // 2 was passed.
        report([1])
        XCTAssertEqual(new(), Self.anew)
    }

    /// Off screen and back before the core has answered.
    func testAGapThatTheScreenEnds() async {
        start()
        report(90...92)
        report(80...82)
        _ = new()
        reporter.show(false)
        reporter.show(true)
        take()
        report(80...83)
        XCTAssertEqual(new(), ["hidden", "visible"] + shown(80...83))
    }

    // What was seen with an earlier number

    /// Another number with every message.
    func testReadingAlong() async {
        start()
        for last in 20...60 {
            room.beginViewing()
            take()
            report(last - 9...last)
            XCTAssertEqual(new(), shown(last - 9...last))
        }
        // Back over all of them, and some more messages come meanwhile.
        for last in (10...59).reversed() {
            if last % 7 == 0 {
                room.beginViewing()
                take()
            }
            report(last - 9...last)
        }
        for last in 10...60 { report(last - 9...last) }
        XCTAssertFalse(new().contains("renewed"))
    }

    /// "Mark unread" elsewhere: the core has dropped what was seen, and nobody sees it a second time.
    func testAFlingOverWhatWasSeenWithAnEarlierNumber() async {
        start()
        for last in (70...95).reversed() { report(last - 9...last) }
        room.beginViewing()
        take()
        report(61...70)
        XCTAssertFalse(new().contains("renewed"))
        report(86...95)
        XCTAssertEqual(new(), Self.anew)
    }

    // Movements by the app

    func testAMovementIsANewViewing() async {
        start()
        report(90...92)
        _ = new()
        reporter.pause(.movement)
        report(80...89)
        room.beginViewing()
        take()
        report(80...89)
        XCTAssertEqual(new(), [])
        reporter.resume(.movement)
        XCTAssertEqual(new(), Self.anew)
        report(93...95, viewing: room.viewing - 1)
        XCTAssertEqual(new(), [])
        take()
        report(93...95)
        XCTAssertEqual(new(), shown(93...95))
        reporter.resume(.movement)
        XCTAssertEqual(new(), [])
    }

    func testAMovementThatTheScreenEnds() async {
        start()
        reporter.pause(.movement)
        reporter.show(false)
        reporter.resume(.movement)
        reporter.show(true)
        take()
        report(1...2)
        XCTAssertEqual(new(), ["hidden", "visible"] + shown(1...2))
    }

    // The menu of a row

    /// The room stays shown, so that the divider stays, and nothing that comes into sight meanwhile is read.
    func testUnderTheMenuNothingIsRead() async {
        start()
        report(90...92)
        _ = new()
        reporter.pause(.menu)
        report(80...92)
        // The app moved the list before, and that ends now.
        reporter.pause(.movement)
        reporter.resume(.movement)
        report(80...92)
        XCTAssertEqual(new(), [])
        XCTAssertTrue(reporter.isVisible)
        reporter.resume(.menu)
        XCTAssertEqual(new(), Self.anew)
        take()
        report(90...92)
        XCTAssertEqual(new(), shown(90...92))
        reporter.resume(.menu)
        XCTAssertEqual(new(), [])
    }

    func testAMovementOutlivesTheMenu() async {
        start()
        reporter.pause(.movement)
        reporter.pause(.menu)
        reporter.resume(.menu)
        report(90...92)
        XCTAssertEqual(new(), [])
        reporter.resume(.movement)
        XCTAssertEqual(new(), Self.anew)
    }

    /// Whatever begins anew under the menu: only its own end ends it.
    func testOnlyItsEndEndsTheMenu() async {
        let changes: [(String, @MainActor () -> Void)] = [
            (
                "off the screen and back",
                {
                    self.reporter.show(false)
                    self.reporter.show(true)
                }
            ),
            (
                "a preview and none",
                {
                    self.reporter.take(isPreview: true)
                    self.reporter.take(isPreview: false)
                }
            ),
            (
                "another timeline",
                {
                    self.reporter.hold()
                    self.room.beginViewing()
                }
            ),
        ]
        start()
        for (name, change) in changes {
            reporter.pause(.menu)
            change()
            take()
            _ = new()
            report(1...2)
            XCTAssertEqual(new(), [], name)
            reporter.resume(.menu)
            take()
            _ = new()
            report(1...2)
            XCTAssertEqual(new(), shown(1...2), name)
        }
    }
}
