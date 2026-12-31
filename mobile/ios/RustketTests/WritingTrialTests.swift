import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The lines go with the composer and the keyboard: watched in every frame.
final class WritingTrialTests: WritingTestCase {
    // 1

    func testTheKeyboardWithTheListAtItsEnd() async throws {
        try await open()
        print("writing: Reduce Motion is \(UIAccessibility.isReduceMotionEnabled ? "on" : "off")")
        for _ in 1...2 {
            recorder.clear()
            try await openKeyboard()
            try checkEnd("1 the keyboard opens")
            recorder.clear()
            try await closeKeyboard()
            try checkEnd("1 the keyboard closes")
        }
    }

    func testFewLinesGoWithTheKeyboard() async throws {
        for count in [1, 5] {
            try await open(100_000..<100_000 + count) {
                $0.lines = 1
                $0.hasFile = false
            }
            recorder.clear()
            try await openKeyboard()
            try checkEnd("1 the keyboard opens, \(count) lines")
            recorder.clear()
            try await closeKeyboard()
            try checkEnd("1 the keyboard closes, \(count) lines")
        }
    }

    /// The other way round before it has arrived.
    func testTheKeyboardTurnsBack() async throws {
        try await open()
        recorder.clear()
        midway { self.field.resignFirstResponder() }
        XCTAssertTrue(field.becomeFirstResponder())
        try await frames(10)
        try await waitUntil("no keyboard") { !self.isKeyboardUp }
        try await rest()
        try checkEnd("1 the keyboard turns back")
        try await openKeyboard()
        recorder.clear()
        midway { self.field.becomeFirstResponder() }
        field.resignFirstResponder()
        try await frames(10)
        try await waitUntil("the keyboard") { self.isKeyboardUp }
        try await rest()
        try checkEnd("1 the keyboard comes back")
    }

    private func grow(_ what: String, check: (String) throws -> Void) async throws {
        var heights = [field.bounds.height]
        for number in 1...7 {
            field.insertText(number == 1 ? "a" : "\na")
            try await frames(3)
            heights.append(field.bounds.height)
        }
        try await rest()
        try check("\(what), the field grows")
        XCTAssertEqual(Set(heights).count, 5, "one height for each number of lines")
        XCTAssertEqual(heights, heights.sorted())
        recorder.clear()
        for _ in 1...13 {
            field.deleteBackward()
            try await frames(3)
        }
        try await rest()
        try check("\(what), the field shrinks")
        XCTAssertEqual(field.bounds.height, heights[0])
        recorder.clear()
    }

    func testTheFieldGrowsUnderTheEnd() async throws {
        try await open()
        recorder.clear()
        try await grow("1 no keyboard") { try checkEnd($0, moves: false) }
        try await openKeyboard()
        recorder.clear()
        try await grow("1 over the keyboard") { try checkEnd($0, moves: false) }
        midway { self.field.insertText("a\na\na\na") }
        try await closeKeyboard()
        try checkEnd("1 it grows while the keyboard closes")
        recorder.clear()
        midway { self.field.send() }
        try await openKeyboard()
        XCTAssertTrue(field.text.isEmpty)
        try checkEnd("1 it is sent while the keyboard opens")
    }

    // 2

    func testTheKeyboardInTheMiddle() async throws {
        try await open()
        for number in 1...2 {
            try await goToTheMiddle()
            // The second time a line is cut by the upper edge.
            list.contentOffset.y += number == 1 ? 0 : 10
            try await frames(3)
            let id = try anchor()
            let place = try place(id)
            recorder.clear()
            try await openKeyboard()
            try checkAnchor("2 the keyboard opens", id, at: place)
            recorder.clear()
            try await grow("2 over the keyboard") { try checkAnchor($0, id, at: place, moves: false) }
            try await closeKeyboard()
            try checkAnchor("2 the keyboard closes", id, at: place)
        }
    }

    /// The lines around were never built: the keyboard opens where nobody has been.
    func testTheKeyboardOverLinesNeverMeasured() async throws {
        try await open()
        try await openKeyboard()
        for middle in [700, 300, 500, 200] {
            // Not into a line that fills the screen.
            let row = try XCTUnwrap(
                room.rows.indices.first { $0 > middle && room.rows[$0...].prefix(12).allSatisfy { $0.lines < 5 } })
            // At once, without a layout before.
            list.contentOffset.y =
                try XCTUnwrap(list.layoutAttributesForItem(at: IndexPath(item: row + 1, section: 0))).frame.minY
            list.layoutIfNeeded()
            let id = try anchor()
            let place = try place(id)
            recorder.clear()
            if isKeyboardUp { try await closeKeyboard() } else { try await openKeyboard() }
            try checkAnchor("2 lines never measured", id, at: place)
        }
    }

    /// Less is below than the keyboard covered: the list comes down with it, and no further than to its end.
    func testTheKeyboardClosesNearTheEnd() async throws {
        try await open()
        try await openKeyboard()
        list.contentOffset.y -= 100
        try await rest()
        let id = try anchor()
        let start = try place(id)
        recorder.clear()
        try await closeKeyboard()
        let tops = recorder.frames.compactMap { $0.list.lines[id]?.lowerBound }
        XCTAssertEqual(tops.count, recorder.frames.count)
        // The first frame of a busy machine is late, and the list no further than the composer.
        let before = try XCTUnwrap(recorder.before).composer.lowerBound
        let gone = try XCTUnwrap(recorder.frames.first).composer.lowerBound - before
        XCTAssertTrue((start - most...start + gone + most).contains(tops.first ?? 0), "it jumps")
        XCTAssertTrue(zip(tops, tops.dropFirst()).allSatisfy { $1 >= $0 - 0.1 }, "it goes to and fro")
        let hole = recorder.frames.map(\.hole).max() ?? 0
        let step = zip(tops, tops.dropFirst()).map { $1 - $0 }.max() ?? 0
        print(
            String(
                format: "writing: 2 closes 100 pt from the end: %.2f pt down, largest step %.2f, empty %.2f",
                (tops.last ?? 0) - start, step, hole))
        XCTAssertLessThanOrEqual(hole, most, "an empty place")
        let frame = try now()
        XCTAssertEqual(try XCTUnwrap(newest(frame)).upperBound, frame.composer.lowerBound, accuracy: most)
    }

    func testTheKeyboardTurnsBackNearTheEnd() async throws {
        try await open()
        try await openKeyboard()
        list.contentOffset.y -= 100
        try await rest()
        let id = try anchor()
        recorder.clear()
        midway { self.field.becomeFirstResponder() }
        field.resignFirstResponder()
        try await frames(10)
        try await waitUntil("the keyboard") { self.isKeyboardUp }
        try await rest()
        // Also what was there before: the first frame of a busy machine is late.
        let all = [try XCTUnwrap(recorder.before)] + recorder.frames
        // So much of the end the composer covers: all of it comes out bit by bit, whatever the keyboard does.
        let under = all.compactMap { frame in
            newest(frame).map { $0.upperBound - frame.composer.lowerBound }
        }
        let hole = recorder.frames.map(\.hole).max() ?? 0
        let between = under.filter { $0 > 1 && $0 < 99 }.count
        // From the last frame with all of it to the first with nothing: at any speed no less than it took.
        let from = under.lastIndex { $0 >= 99 }.map { all[$0].seen } ?? 0
        let to = under.firstIndex { $0 <= 1 }.map { all[$0].seen } ?? 0
        let way = to - from
        print(
            String(
                format: "writing: 2 turns back 100 pt from the end: %d frames and %.2f s on the way, empty %.2f",
                between, way, hole))
        XCTAssertEqual(under.count, all.count)
        XCTAssertEqual(under.first ?? 0, 100, accuracy: 2)
        XCTAssertTrue(zip(under, under.dropFirst()).allSatisfy { $1 <= $0 + 0.1 }, "it goes to and fro")
        XCTAssertGreaterThan(way, Self.leastWay, "it jumps")
        XCTAssertLessThanOrEqual(hole, most, "an empty place")
        let frame = try now()
        XCTAssertEqual(try XCTUnwrap(newest(frame)).upperBound, frame.composer.lowerBound, accuracy: most)
    }

    /// A finger takes the list while the keyboard opens: nothing jumps when all has arrived.
    func testAFingerOnTheWay() async throws {
        try await open()
        recorder.clear()
        midway {
            self.room.controller.scrollViewWillBeginDragging(self.list)
            self.list.contentOffset.y -= 80
        }
        try await openKeyboard()
        // How many lines the keyboard leaves on screen is a matter of their heights.
        let staying = room.rows.map(\.id).filter { id in recorder.frames.allSatisfy { $0.list.lines[id] != nil } }
        XCTAssertFalse(staying.isEmpty, "no line is there in every frame")
        for id in staying {
            var steps: [CGFloat] = []
            for (one, two) in zip(recorder.frames, recorder.frames.dropFirst()) {
                let (old, new) = (try XCTUnwrap(one.list.lines[id]), try XCTUnwrap(two.list.lines[id]))
                steps.append(new.lowerBound - old.lowerBound - two.composer.lowerBound + one.composer.lowerBound)
            }
            let jumps = steps.map(abs).filter { $0 > 0.5 }
            let line = room.rows.first { $0.id == id }
            print(
                "writing: 2 a finger while the keyboard opens, line \(line?.number ?? 0), picture "
                    + "\(line?.hasFile == true): \(jumps.count) step(s) beside the composer, \(jumps)")
            XCTAssertEqual(jumps.count, 1, "only the finger's own")
            XCTAssertEqual(jumps.first ?? 0, 80, accuracy: most)
        }
        room.controller.scrollViewDidEndDragging(list, willDecelerate: false)
        try await rest()
    }

    // 1b

    private var changes: [(String, () -> Void)] {
        [
            ("a new message", { self.room.append() }),
            ("50 older ones", { self.room.page() }),
            ("the newest one grows", { self.room.change(self.room.rows.last!.id) { $0.lines += 6 } }),
            ("one above grows", { self.room.change(self.room.rows[self.room.rows.count - 3].id) { $0.lines += 6 } }),
        ]
    }

    func testChangesOnTheWayAtTheEnd() async throws {
        for (what, change) in changes {
            try await open()
            var isMade = 0
            recorder.clear()
            midway {
                isMade += 1
                change()
            }
            try await openKeyboard()
            try checkEnd("1b \(what) while the keyboard opens")
            recorder.clear()
            midway {
                isMade += 1
                change()
            }
            try await closeKeyboard()
            try checkEnd("1b \(what) while the keyboard closes")
            XCTAssertEqual(isMade, 2)
        }
    }

    func testChangesOnTheWayInTheMiddle() async throws {
        for (what, change) in changes[..<2] + [("the line above grows", {}), ("the line below grows", {})] {
            try await open()
            try await goToTheMiddle()
            let id = try anchor()
            let place = try place(id)
            let index = try XCTUnwrap(room.rows.firstIndex { $0.id == id })
            let other = what.contains("above") ? room.rows[index - 1].id : room.rows[index + 1].id
            var isMade = 0
            let make = {
                isMade += 1
                if what.hasPrefix("the line") { self.room.change(other) { $0.lines += 6 } } else { change() }
            }
            recorder.clear()
            midway(make)
            try await openKeyboard()
            try checkAnchor("1b \(what) while the keyboard opens, in the middle", id, at: place)
            recorder.clear()
            midway(make)
            try await closeKeyboard()
            try checkAnchor("1b \(what) while the keyboard closes, in the middle", id, at: place)
            XCTAssertEqual(isMade, 2)
        }
    }

    // The reading

    /// No line counts as seen before all has arrived; then it does.
    func testNothingIsReadOnTheWay() async throws {
        for atEnd in [true, false] {
            try await open()
            if !atEnd { try await goToTheMiddle() }
            var (early, underWay, settled) = (0, 0, 0)
            room.controller.witness.heard = { [unowned self] isSettled in
                if page.isUnderWay {
                    underWay += 1
                    early += isSettled ? 1 : 0
                } else {
                    settled += isSettled ? 1 : 0
                }
            }
            for step in [openKeyboard, closeKeyboard] {
                (underWay, settled) = (0, 0)
                // A list in which nothing changes tells nothing on the way.
                midway { self.room.append() }
                try await step()
                try await waitUntil("a settled list") { settled > 0 }
                XCTAssertGreaterThan(underWay, 0)
                XCTAssertEqual(early, 0, "read on the way")
            }
            room.controller.witness.heard = nil
        }
    }
}
