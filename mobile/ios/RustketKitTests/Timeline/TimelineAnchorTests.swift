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

    /// When all lines get other heights the one stays that lies over the upper end.
    func testWhichLineStaysForAnotherSize() {
        let messages = lines(10..<15)
        let day = [line(10, message: false)] + lines(11..<15)
        let cases: [(what: String, lines: [TimelineLine], top: CGFloat, id: String, at: CGFloat)] = [
            ("one lies over it", messages, 80, "10", 80),
            ("a point of it is left", messages, 41, "10", 41),
            ("nothing of it that one sees", messages, 40.3, "11", 100.3),
            ("one begins there", messages, 100, "10", 100),
            ("one begins there but for the rounding", messages, 99.7, "10", 99.7),
            ("a day lies over it", day, 80, "10", 80),
            ("nothing of the day that one sees", day, 40.3, "11", 100.3),
        ]
        for (what, old, top, id, at) in cases {
            XCTAssertEqual(
                TimelineAnchor.hold(standing(old, top: top), new: old, resized: true),
                .line(id: id, edge: .top, at: at), what)
        }
        XCTAssertEqual(TimelineAnchor.hold(standing(messages, atBottom: true), new: messages, resized: true), .bottom)
        // It has gone meanwhile.
        for old in [messages, day] {
            XCTAssertEqual(
                TimelineAnchor.hold(standing(old), new: lines(11..<15), resized: true),
                .line(id: "11", edge: .top, at: 140))
        }
        // An older page has come in under the day.
        XCTAssertEqual(
            TimelineAnchor.hold(standing(day), new: [day[0]] + lines(5..<10) + day[1...], resized: true),
            .line(id: "11", edge: .top, at: 140))
        // Under the day and the top line, both of which are in sight.
        let first = [line(9, message: false)] + day
        XCTAssertEqual(
            TimelineAnchor.hold(standing(first), new: first[..<2] + lines(5..<9) + first[2...], resized: true),
            .line(id: "11", edge: .top, at: 200))
        XCTAssertEqual(
            TimelineAnchor.hold(standing(first), new: first + lines(15..<17), resized: true),
            .line(id: "9", edge: .top, at: 80))
        // Below the newest message.
        let end = lines(9..<10) + [line(10, message: false)]
        XCTAssertEqual(
            TimelineAnchor.hold(standing(end, top: 20), new: end, resized: true), .line(id: "10", edge: .top, at: 80))
    }

    /// Other sizes and back again: the same lines are where they were, however high they are in between. Only what is left
    /// of a line that is down to half a point on the way, no more than the rounding allows for, can go.
    func testThereAndBackThroughOtherSizes() {
        for days in [[], [1], [0, 3, 4], Set(0..<8)] { thereAndBack(days: days) }
    }

    /// `days`: these lines are no messages.
    private func thereAndBack(days: Set<Int>) {
        let all = (0..<8).map { line($0, message: !days.contains($0)) }
        let heights: [CGFloat] = [60, 40, 700, 60, 90, 300, 60, 60]
        func stands(_ top: CGFloat, _ size: CGFloat) -> TimelineStanding {
            var next = top
            let placed = all.enumerated().map { index, line in
                let old = next
                next += heights[index] * size
                return TimelineStanding.Line(line, top: old, bottom: next)
            }
            return TimelineStanding(
                lines: placed.filter { $0.bottom > 0 && $0.top < 700 }, free: 100...700, isAtBottom: false)
        }
        /// Where the first line begins at the next size.
        func goOn(_ top: CGFloat, from size: CGFloat, to next: CGFloat) -> CGFloat? {
            let old = stands(top, size)
            guard let hold = TimelineAnchor.hold(old, new: all, resized: true), case .line(let id, _, _) = hold,
                let line = old.lines.first(where: { $0.line.id == id }), let index = Int(id),
                case .line(_, _, let at) = TimelineAnchor.hold(
                    hold, from: (line.bottom - line.top, old.free), to: (heights[index] * next, old.free))
            else { return nil }
            return at - heights[..<index].reduce(0, +) * next
        }
        for hidden in stride(from: CGFloat(1), to: 850, by: 7) {
            let first = 100 - hidden
            var (top, size) = (first, CGFloat(1))
            for next in [2, 8, 3, 0.5, 6, 1] as [CGFloat] {
                guard let place = goOn(top, from: size, to: next) else { return XCTFail("\(days), \(hidden)") }
                (top, size) = (place, next)
            }
            let smallest: CGFloat = 0.5
            let left = stands(first, 1).lines.map { $0.bottom - 100 }.first { $0 > 0 } ?? 0
            let isLost = left * smallest <= TimelineAnchor.tolerance
            XCTAssertEqual(top, first, accuracy: isLost ? left : 0.01, "days \(days), \(hidden) hidden")
        }
    }
}
