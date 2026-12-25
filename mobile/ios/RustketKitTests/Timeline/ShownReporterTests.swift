import RustketCore
import XCTest

@testable import RustketKit

@MainActor
final class ShownReporterTests: XCTestCase {
    private let room = FakeRoom("general", observer: RoomFeed().relay)
    private let reporter = ShownReporter()
    private var rows = LoadedRows((0..<100).map { Records.message("\($0)", at: Int64($0)) })
    private var told = 0

    /// Begins on screen in a room that waits for `reading`.
    private func start(_ reading: RoomReading = .firstUnread) {
        reporter.begin(room)
        take(reading)
        reporter.show(true)
        take(reading)
        XCTAssertEqual(new(), ["visible"])
    }

    /// The core's newest timeline.
    private func take(_ reading: RoomReading) { reporter.take(reading, viewing: room.viewing) }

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

    private static let anew = ["hidden", "visible"]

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
        take(.firstUnread)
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
        take(.firstUnread)
        reporter.show(true)
        reporter.end()
        take(.firstUnread)
        report(1...2)
        reporter.show(false)
        reporter.show(true)
        reporter.pause()
        reporter.resume()
        XCTAssertEqual(new(), ["visible"])
    }

    /// Another timeline has begun that shows nothing yet.
    func testNothingWhileARoomIsHeld() async {
        start()
        report(90...92)
        _ = new()
        reporter.hold()
        report(80...89)
        reporter.pause()
        reporter.resume()
        XCTAssertEqual(new(), [])
        // Hiding can wait for nothing; showing can.
        reporter.show(false)
        reporter.show(true)
        XCTAssertEqual(new(), ["hidden"])
        take(.firstUnread)
        reporter.show(true)
        XCTAssertEqual(new(), ["visible"])
    }

    // The number

    /// The lines from before stay until those of the core's answer are laid out.
    func testNothingOfTheLinesFromBefore() async {
        reporter.begin(room)
        take(.firstUnread)
        let old = room.viewing
        reporter.show(true)
        report(90...92, viewing: old)
        report(90...92)
        XCTAssertEqual(new(), ["visible"], "nobody has heard of the new number")
        // A timeline that was on its way already.
        reporter.take(.firstUnread, viewing: old)
        report(90...92, viewing: old)
        XCTAssertEqual(new(), [])
        take(.firstUnread)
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
        take(.firstUnread)
        report(90...93, viewing: old)
        XCTAssertEqual(new(), [])
        report(90...92)
        XCTAssertEqual(new(), shown(90...92))
        XCTAssertFalse(reporter.hasBegunAnew)
    }

    /// The core can keep what it was told although the number changes: a message above it becomes the first unread one
    /// ("mark unread" elsewhere), or another handle of the room comes on screen.
    func testAGapToWhatWasToldWithAnotherNumber() async {
        start(.notWaiting)
        report(90...92)
        _ = new()
        room.beginViewing()
        take(.firstUnread)
        report(80...82)
        XCTAssertEqual(new(), Self.anew)
        take(.firstUnread)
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
        for reading in [RoomReading.firstUnread, .olderMessages, .catchingUp] {
            start(reading)
            report(90...92)
            report(93...95)
            XCTAssertFalse(reporter.hasBegunAnew)
            _ = new()
            let old = room.viewing
            report(80...82)
            XCTAssertEqual(new(), Self.anew)
            XCTAssertTrue(reporter.hasBegunAnew)
            // The list goes on over the old lines: that is no part of the new viewing.
            report(60...82, viewing: old)
            XCTAssertEqual(new(), [])
            take(reading)
            report(80...82)
            // Within the new one there is none.
            report(83...85)
            XCTAssertEqual(new(), shown(80...85))
            reporter.show(false)
            _ = new()
        }
    }

    /// Hiding the room would end the core's question.
    func testAGapWhileTheServerIsAsked() async {
        for next in [RoomReading.firstUnread, .catchingUp] {
            start(.askingServer)
            report(90...92)
            _ = new()
            report(80...82)
            report(79...93)
            XCTAssertEqual(new(), [], "a gap was behind it")
            take(.askingServer)
            XCTAssertEqual(new(), [])
            take(.notWaiting)
            report(70...72)
            XCTAssertEqual(new(), [])
            take(next)
            XCTAssertEqual(new(), Self.anew)
            report(70...72, viewing: room.viewing - 1)
            XCTAssertEqual(new(), [])
            take(next)
            report(70...72)
            XCTAssertEqual(new(), shown(70...72))
            // Without a gap it is told meanwhile.
            take(.askingServer)
            report(73...74)
            XCTAssertEqual(new(), shown(73...74))
            reporter.show(false)
            _ = new()
        }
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

    /// Nothing more is told, so nothing is covered; the new viewing begins once something waits.
    func testAGapWhereNothingWaits() async {
        for next in [RoomReading.firstUnread, .olderMessages, .catchingUp] {
            start(.notWaiting)
            report(90...92)
            _ = new()
            report(80...82)
            report(79...93)
            take(.notWaiting)
            report(80...82)
            XCTAssertEqual(new(), [])
            take(next)
            XCTAssertEqual(new(), Self.anew)
            take(next)
            report(80...82)
            XCTAssertEqual(new(), shown(80...82))
            reporter.show(false)
            _ = new()
        }
    }

    /// Off screen and back: that is a new viewing already.
    func testAGapWhereNothingWaitsThatTheScreenEnds() async {
        start(.notWaiting)
        report(90...92)
        report(80...82)
        reporter.show(false)
        reporter.show(true)
        _ = new()
        take(.notWaiting)
        report(80...82)
        take(.firstUnread)
        report(80...83)
        XCTAssertEqual(new(), shown(80...83))
    }

    // What was seen with an earlier number

    /// Another number with every message.
    func testReadingAlong() async {
        start()
        for last in 20...60 {
            room.beginViewing()
            take(.firstUnread)
            report(last - 9...last)
            XCTAssertEqual(new(), shown(last - 9...last))
        }
        // Back over all of them, and some more messages come meanwhile.
        for last in (10...59).reversed() {
            if last % 7 == 0 {
                room.beginViewing()
                take(.firstUnread)
            }
            report(last - 9...last)
        }
        for last in 10...60 { report(last - 9...last) }
        XCTAssertFalse(new().contains("hidden"))
    }

    /// "Mark unread" elsewhere: the core has dropped what was seen, and nobody sees it a second time.
    func testAFlingOverWhatWasSeenWithAnEarlierNumber() async {
        start(.notWaiting)
        for last in (70...95).reversed() { report(last - 9...last) }
        room.beginViewing()
        take(.firstUnread)
        report(61...70)
        XCTAssertFalse(new().contains("hidden"))
        report(86...95)
        XCTAssertEqual(new(), Self.anew)
    }

    // Movements by the app

    func testAMovementIsANewViewing() async {
        for reading in [RoomReading.firstUnread, .catchingUp] {
            start(reading)
            report(90...92)
            _ = new()
            reporter.pause()
            report(80...89)
            XCTAssertEqual(new(), [])
            reporter.resume()
            XCTAssertEqual(new(), Self.anew)
            report(93...95, viewing: room.viewing - 1)
            XCTAssertEqual(new(), [])
            take(reading)
            report(93...95)
            XCTAssertEqual(new(), shown(93...95))
            reporter.resume()
            XCTAssertEqual(new(), [])
            reporter.show(false)
            _ = new()
        }
    }

    /// The new viewing is put off, and nothing is told before it.
    func testAMovementWhileTheServerIsAsked() async {
        start(.askingServer)
        report(90...92)
        _ = new()
        reporter.pause()
        reporter.resume()
        report(80...82)
        XCTAssertEqual(new(), [])
        // Another movement: only after its end.
        reporter.pause()
        take(.firstUnread)
        XCTAssertEqual(new(), [])
        reporter.resume()
        XCTAssertEqual(new(), Self.anew)
        take(.firstUnread)
        report(80...82)
        XCTAssertEqual(new(), shown(80...82))
    }

    /// As a gap there.
    func testAMovementWhereNothingWaits() async {
        start(.notWaiting)
        report(90...92)
        _ = new()
        for _ in 0..<2 {
            reporter.pause()
            reporter.resume()
            report(93...95)
        }
        XCTAssertEqual(new(), [])
        XCTAssertFalse(reporter.hasBegunAnew)
        take(.firstUnread)
        XCTAssertEqual(new(), Self.anew)
        take(.firstUnread)
        report(93...95)
        XCTAssertEqual(new(), shown(93...95))
    }

    func testAMovementThatTheScreenEnds() async {
        start()
        reporter.pause()
        reporter.show(false)
        reporter.resume()
        reporter.show(true)
        take(.firstUnread)
        report(1...2)
        XCTAssertEqual(new(), ["hidden", "visible"] + shown(1...2))
        XCTAssertFalse(reporter.hasBegunAnew)
    }
}
