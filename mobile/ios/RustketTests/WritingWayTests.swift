import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The lines beside the composer while something else happens to the list too.
final class WritingWayTests: WritingTestCase {
    // A turn, and another size of the text

    /// The list still counts as resized: its lines get their heights.
    func testTheKeyboardRightAfterATurn() async throws {
        try await open()
        for to in [UIInterfaceOrientationMask.landscapeRight, .portrait] {
            try await turn(to, rests: false)
            try await waitUntil("the turn ends") { !self.page.isTurning }
            recorder.clear()
            _ = field.becomeFirstResponder()
            try await waitUntil("the keyboard") { self.isKeyboardUp }
            try await rest()
            try checkEnd("1 the keyboard opens right after a turn")
            try await closeKeyboard()
        }
    }

    /// The system turns the lines by themselves, so they are not above the composer on the way; then they are.
    func testATurn() async throws {
        try await open()
        for isOpen in [false, true] {
            if isOpen { try await openKeyboard() }
            for to in [UIInterfaceOrientationMask.landscapeRight, .portrait] {
                recorder.clear()
                try await turn(to)
                let hole = recorder.frames.map(\.hole).max() ?? 0
                let frame = try now()
                print(
                    String(
                        format: "writing: 1 a turn, upright %d, keyboard %d: empty %.0f pt on the way, %.2f at the end",
                        to == .portrait ? 1 : 0, isOpen ? 1 : 0, hole, frame.hole))
                XCTAssertEqual(try XCTUnwrap(newest(frame)).upperBound, frame.composer.lowerBound, accuracy: most)
                XCTAssertLessThanOrEqual(frame.hole, most)
            }
        }
    }

    func testAnotherTextSizeOnTheWay() async throws {
        for size in [UIContentSizeCategory.extraExtraLarge, .small] {
            try await open()
            recorder.clear()
            midway { self.window.traitOverrides.preferredContentSizeCategory = size }
            try await openKeyboard()
            try checkEnd("1 another text size while the keyboard opens")
        }
    }

    /// The system moves the keyboard in a way that is not known here: the list follows by the frame.
    func testAMovementThatCannotBeCopied() async throws {
        for atEnd in [true, false] {
            try await open()
            page.copiesNothing = true
            if !atEnd {
                try await openKeyboard()
                list.contentOffset.y -= 100
                try await rest()
            }
            for step in atEnd ? [openKeyboard, closeKeyboard] : [closeKeyboard] {
                recorder.clear()
                try await step()
                let away = recorder.frames.map { frame in
                    newest(frame).map { abs($0.upperBound - frame.composer.lowerBound) } ?? .infinity
                }
                // Where the list was put for the frame before.
                let steps = zip(recorder.frames, recorder.frames.dropFirst()).map {
                    abs($1.composer.lowerBound - $0.composer.lowerBound)
                }
                let holes = recorder.frames.map(\.hole)
                print(
                    String(
                        format: "writing: 1 by the frame, at the end %d: away %.1f pt, empty %.1f, a frame's step %.1f",
                        atEnd ? 1 : 0, away.max() ?? -1, holes.max() ?? -1, steps.max() ?? -1))
                XCTAssertGreaterThan(steps.filter { $0 > 1 }.count, 5)
                for (hole, step) in zip(holes.dropFirst(), steps) {
                    XCTAssertLessThanOrEqual(hole, step + most, "more than a frame behind")
                }
                XCTAssertEqual(try XCTUnwrap(newest(now())).upperBound, try now().composer.lowerBound, accuracy: most)
            }
        }
    }

    // A list that has no room left

    func testTheListStaysWhileThereIsRoom() async throws {
        try await open(100_000..<100_100, size: .accessibilityExtraExtraExtraLarge) { if $0.lines > 4 { $0.lines = 1 } }
        try await turn(.landscapeRight)
        let row = UIFontMetrics(forTextStyle: .body).scaledValue(
            for: LayoutRules.row, compatibleWith: page.traitCollection)
        for step in [openKeyboard, closeKeyboard] {
            recorder.clear()
            try await step()
            let roomy = recorder.frames.filter { $0.composer.lowerBound - $0.top >= row }
            let hole = roomy.map(\.hole).max() ?? 0
            print("writing: 8 on the way, \(roomy.count) frames with room for a row: empty \(hole) pt")
            // Few while it opens: the keyboard soon takes the room, and a busy machine draws less often.
            XCTAssertFalse(roomy.isEmpty)
            XCTAssertLessThanOrEqual(hole, most, "the list is gone while there is room")
        }
    }

    // To the end by the app

    func testTheListGoesToItsEndOnTheWay() async throws {
        for closes in [false, true] {
            try await open()
            if closes { try await openKeyboard() }
            try await goToTheMiddle()
            var from: Int?
            recorder.clear()
            midway {
                self.goToTheEnd()
                from = self.recorder.frames.count
            }
            if closes { try await closeKeyboard() } else { try await openKeyboard() }
            recorder.drop(try XCTUnwrap(from))
            try checkEnd("1 it goes to the end while the keyboard \(closes ? "closes" : "opens")", isSentThere: true)
        }
    }

    /// A line that the list goes to on the way stands still there, although the list went with the composer until then.
    func testTheListGoesToALineOnTheWay() async throws {
        try await open()
        let id = room.rows[500].id
        var from: Int?
        recorder.clear()
        midway {
            self.page.timeline?.go(to: ScrollTarget(number: 78, place: .line(id)))
            from = self.recorder.frames.count
        }
        try await openKeyboard()
        recorder.drop(try XCTUnwrap(from))
        let place = try place(id)
        try checkAnchor("1 it goes to a line while the keyboard opens", id, at: place)
        XCTAssertGreaterThanOrEqual(place, try now().top - most)
        XCTAssertLessThan(place, try now().composer.lowerBound)
    }

    private func goToTheEnd() { page.timeline?.go(to: ScrollTarget(number: 77, place: .newest)) }
}
