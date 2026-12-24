import Foundation
import XCTest

@testable import RustketKit

#if canImport(CoreGraphics)
    import CoreGraphics
#endif

final class TimelineAnchorTests: XCTestCase {
    /// Lines of 60, the first of which begins at `top`; what covers the list leaves 100 to 700.
    private func standing(_ lines: [TimelineLine], top: CGFloat = 80, atBottom: Bool = false) -> TimelineStanding {
        TimelineStanding(
            lines: lines.enumerated().map {
                .init($1, top: top + CGFloat($0) * 60, bottom: top + CGFloat($0 + 1) * 60)
            }, free: 100...700, isAtBottom: atBottom)
    }

    private func line(_ number: Int, header: Bool = false, message: Bool = true) -> TimelineLine {
        TimelineLine(id: "\(number)", atMs: Int64(number), isMessage: message, startsGroup: header)
    }

    private func lines(_ numbers: some Sequence<Int>) -> [TimelineLine] { numbers.map { line($0) } }

    func testTheFirstMessageThatBeginsInSightStays() {
        let old = lines(10..<15)
        XCTAssertEqual(TimelineAnchor.hold(standing(old), new: lines(0..<20)), .line(id: "11", edge: .top, at: 140))
        // A day is no message.
        let day = [line(10), line(11, message: false), line(12)]
        XCTAssertEqual(TimelineAnchor.hold(standing(day), new: day), .line(id: "12", edge: .top, at: 200))
        XCTAssertEqual(TimelineAnchor.hold(standing(old, atBottom: true), new: old), .bottom)
        XCTAssertNil(TimelineAnchor.hold(standing([]), new: old))
    }

    func testALineThatFillsTheScreen() {
        let one = TimelineStanding(
            lines: [.init(line(1), top: -500, bottom: 900)], free: 100...700, isAtBottom: false)
        XCTAssertEqual(TimelineAnchor.hold(one, new: lines(0..<5)), .line(id: "1", edge: .top, at: -500))
    }

    func testTheTextStaysWhenTheNameAboveItGoesOrComes() {
        for header in [true, false] {
            let old = [line(1, header: header), line(2)]
            XCTAssertEqual(
                TimelineAnchor.hold(standing(old, top: 100), new: [line(0), line(1, header: !header), line(2)]),
                .line(id: "1", edge: .bottom, at: 160))
        }
    }

    func testTheNearestLineThatIsLeft() {
        let old = standing(lines(10..<15))
        func hold(without gone: Set<Int>) -> TimelineHold? {
            TimelineAnchor.hold(old, new: lines((0..<20).filter { !gone.contains($0) }))
        }
        XCTAssertEqual(hold(without: [11]), .line(id: "12", edge: .top, at: 200))
        XCTAssertEqual(hold(without: [11, 12]), .line(id: "13", edge: .top, at: 260))
        XCTAssertEqual(hold(without: [11, 12, 13, 14]), .line(id: "10", edge: .top, at: 80))
        // Nothing of what was on screen: by the time.
        XCTAssertEqual(hold(without: Set(10..<15)), .line(id: "15", edge: .top, at: 140))
        XCTAssertEqual(hold(without: Set(10..<20)), .line(id: "9", edge: .bottom, at: 140))
        XCTAssertNil(hold(without: Set(0..<20)))
    }

    /// At large text with a bar over the list only the top line and a day can lie in the free area.
    func testWithoutAMessageInSightTheNextOneStays() {
        func hold(_ old: [TimelineLine], free: ClosedRange<CGFloat>, new: [TimelineLine]) -> TimelineHold? {
            let all = standing(old, top: 100)
            return TimelineAnchor.hold(TimelineStanding(lines: all.lines, free: free, isAtBottom: false), new: new)
        }
        let top = [line(0, message: false), line(5, message: false)] + lines(6..<8)
        XCTAssertEqual(hold(top, free: 110...200, new: lines(1..<3) + top), .line(id: "6", edge: .top, at: 220))
        XCTAssertEqual(hold(top, free: 110...110, new: top), .line(id: "6", edge: .top, at: 220))
        // What stands below the newest message.
        let end = lines(6..<8) + [line(9, message: false)]
        XCTAssertEqual(
            hold(end, free: 230...270, new: lines(6..<9) + [line(9, message: false)]),
            .line(id: "9", edge: .top, at: 220))
        // An error in place of messages stays too, until the first of them come.
        let none = [line(0, message: false), line(9, message: false)]
        XCTAssertEqual(hold(none, free: 110...150, new: none), .line(id: "0", edge: .top, at: 100))
        XCTAssertNil(hold(none, free: 110...150, new: top))
    }

    func testATappedLineKeepsItsTop() {
        let old = standing(lines(10..<15), atBottom: true)
        XCTAssertEqual(
            TimelineAnchor.hold(old, new: lines(10..<15), tapped: "10"), .line(id: "10", edge: .top, at: 80))
        XCTAssertEqual(TimelineAnchor.hold(old, new: lines(11..<15), tapped: "10"), .bottom)
    }

    private func room(_ content: CGFloat, bottomInset: CGFloat = 34) -> ScrollRoom {
        ScrollRoom(content: content, list: 800, topInset: 100, bottomInset: bottomInset)
    }

    func testWhereToScroll() {
        let line = CGRect(x: 0, y: 1000, width: 300, height: 60)
        XCTAssertEqual(
            TimelineAnchor.offset(.line(id: "1", edge: .top, at: 140), line: line, in: room(5000)), 860)
        XCTAssertEqual(
            TimelineAnchor.offset(.line(id: "1", edge: .bottom, at: 140), line: line, in: room(5000)), 920)
        XCTAssertEqual(TimelineAnchor.offset(.bottom, line: nil, in: room(5000)), 4234)
        // What comes over the lower end moves the end alone.
        XCTAssertEqual(TimelineAnchor.offset(.bottom, line: nil, in: room(5000, bottomInset: 334)), 4534)
        XCTAssertEqual(
            TimelineAnchor.offset(
                .line(id: "1", edge: .top, at: 140), line: line, in: room(5000, bottomInset: 334)), 860)
        // As far as the list can be scrolled, or as it was pulled.
        XCTAssertEqual(TimelineAnchor.offset(.line(id: "1", edge: .top, at: 600), line: line, in: room(1060)), 294)
        let first = CGRect(x: 0, y: 0, width: 300, height: 60)
        XCTAssertEqual(
            TimelineAnchor.offset(.line(id: "0", edge: .top, at: 180), line: first, in: room(5000)), -100)
        XCTAssertEqual(
            TimelineAnchor.offset(.line(id: "0", edge: .top, at: 180), line: first, in: room(5000), pull: -80), -180)
        XCTAssertEqual(
            TimelineAnchor.offset(.line(id: "1", edge: .top, at: 640), line: line, in: room(1060), pull: 66), 360)
    }

    func testFewLinesStandAtTheEnd() {
        XCTAssertEqual(TimelineAnchor.lead(300, list: 800, topInset: 100, bottomInset: 34), 366)
        XCTAssertEqual(TimelineAnchor.lead(300, list: 800, topInset: 160, bottomInset: 34), 306)
        XCTAssertEqual(TimelineAnchor.lead(700, list: 800, topInset: 100, bottomInset: 34), 0)
        XCTAssertTrue(TimelineAnchor.isAtBottom(4232, in: room(5000)))
        XCTAssertFalse(TimelineAnchor.isAtBottom(4231, in: room(5000)))
        XCTAssertTrue(TimelineAnchor.isAtBottom(-100, in: room(666)))
    }

    /// Turned, or with another text size.
    func testAnotherSize() {
        let from = (height: CGFloat(60), free: CGFloat(100)...700)
        func hold(at: CGFloat, height: CGFloat, free: ClosedRange<CGFloat>) -> TimelineHold {
            TimelineAnchor.hold(.line(id: "1", edge: .top, at: at), from: from, to: (height, free))
        }
        XCTAssertEqual(hold(at: 140, height: 200, free: 60...380), .line(id: "1", edge: .top, at: 100))
        XCTAssertEqual(hold(at: 600, height: 40, free: 60...380), .line(id: "1", edge: .top, at: 340))
        XCTAssertEqual(hold(at: 600, height: 900, free: 60...380), .line(id: "1", edge: .top, at: 60))
        // Half of it was hidden.
        XCTAssertEqual(hold(at: 70, height: 200, free: 60...380), .line(id: "1", edge: .top, at: -40))
        XCTAssertEqual(TimelineAnchor.hold(.bottom, from: from, to: from), .bottom)
    }
}
