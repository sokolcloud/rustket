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
                keyboardTold = []
                try await turn(to)
                let what = "upright \(to == .portrait), keyboard \(isOpen)"
                let atOnce = places()
                // On a busy machine the keyboard of the phone as it stands now can come after the turn. Nothing else is
                // waited for: a list that is wrong and then right would pass.
                if isOpen {
                    try await waitUntil("\(what): the keyboard tells. After the turn: \(atOnce). Now: \(places())") {
                        self.toldTop != nil
                    }
                }
                try await rest()
                let now = "\(what). After the turn: \(atOnce). Now: \(places())"
                XCTAssertFalse(room.controller.isCovered, "the list has no room, \(now)")
                if isOpen {
                    XCTAssertEqual(page.composer.frame.maxY, try XCTUnwrap(toldTop), accuracy: most, now)
                }
                let hole = recorder.frames.map(\.hole).max() ?? 0
                let frame = try self.now()
                print(
                    String(
                        format: "writing: 1 a turn, upright %d, keyboard %d: empty %.0f pt on the way, %.2f at the end",
                        to == .portrait ? 1 : 0, isOpen ? 1 : 0, hole, frame.hole))
                XCTAssertEqual(
                    try XCTUnwrap(newest(frame), "\(what): \(places())").upperBound, frame.composer.lowerBound,
                    accuracy: most)
                XCTAssertLessThanOrEqual(frame.hole, most)
            }
        }
        try await checkWayDown("1 the keyboard closes after two turns")
    }

    func testTheKeyboardClosesAfterATurn() async throws {
        try await open()
        try await openKeyboard()
        keyboardTold = []
        try await turn(.landscapeRight)
        try await waitUntil("the keyboard tells. \(places())") { self.toldTop != nil }
        try await rest()
        try await checkWayDown("1 the keyboard closes after a turn")
    }

    /// The keyboard can tell where it goes before its guide does: the composer is not at its end at once, and not there
    /// and back.
    private func checkWayDown(_ what: String, line: UInt = #line) async throws {
        recorder.clear()
        try await closeKeyboard()
        try checkEnd(what, line: line)
        let places = ([recorder.before].compactMap { $0 } + recorder.frames).map(\.composer.upperBound)
        let back = zip(places, places.dropFirst()).map { $0 - $1 }.max() ?? 0
        XCTAssertLessThanOrEqual(back, most, "\(what): the composer went up again", line: line)
    }

    /// The keyboard's guide as iOS 26.5 leaves it after a turn, see `heedKeyboard`: the composer goes by the keyboard's
    /// own word, and by the guide again once that changes.
    func testAGuideThatIsWrong() async throws {
        let guide = UILayoutGuide()
        var parts: [NSLayoutConstraint] = []
        func put(_ place: CGRect) {
            for (part, value) in zip(parts, [place.minX, place.minY, place.width, place.height]) {
                part.constant = value
            }
        }
        makeGuide = { view in
            view.addLayoutGuide(guide)
            parts = [
                guide.leftAnchor.constraint(equalTo: view.leftAnchor),
                guide.topAnchor.constraint(equalTo: view.topAnchor),
                guide.widthAnchor.constraint(equalToConstant: 0), guide.heightAnchor.constraint(equalToConstant: 0),
            ]
            put(CGRect(x: 0, y: view.bounds.height - 34, width: view.bounds.width, height: 34))
            NSLayoutConstraint.activate(parts)
            return guide
        }
        func stands(on top: CGFloat, _ what: String, line: UInt = #line) async throws {
            try await waitUntil("\(what): \(top). \(places())", line: line) {
                abs(self.page.composer.frame.maxY - top) <= self.most && !self.page.isUnderWay
            }
            let frame = try now()
            XCTAssertFalse(room.controller.isCovered, what, line: line)
            XCTAssertEqual(
                try XCTUnwrap(newest(frame), what, line: line).upperBound, frame.composer.lowerBound, accuracy: most,
                what, line: line)
            XCTAssertLessThanOrEqual(frame.hole, most, what, line: line)
        }
        func putRight(on top: CGFloat) {
            let size = page.view.bounds.size
            put(CGRect(x: 0, y: top, width: size.width, height: size.height - top))
        }
        try await open()
        XCTAssertTrue(field.becomeFirstResponder())
        try await waitUntil("the keyboard") { self.isKeyboardUp && self.toldTop != nil }
        // The last one as after a turn of the phone itself.
        var low = CGRect.zero
        for (to, wrong) in [
            (UIInterfaceOrientationMask.landscapeRight, CGRect(x: 0, y: -472, width: 204, height: 874)),
            (.portrait, CGRect(x: 539, y: 472, width: 335, height: 402)), (.landscapeLeft, nil),
        ] {
            putRight(on: try XCTUnwrap(toldTop))
            try await stands(on: XCTUnwrap(toldTop), "before the turn")
            put(wrong ?? low)
            try await turn(to)
            try await waitUntil("the keyboard tells") { self.toldTop != nil }
            let top = try XCTUnwrap(toldTop)
            XCTAssertGreaterThan(abs(guide.layoutFrame.minY - top), 3, "nothing is wrong with the guide")
            if to == .landscapeRight {
                low = CGRect(x: 0, y: top + 4, width: page.view.bounds.width, height: page.view.bounds.height - top - 4)
            }
            try await stands(on: top, "after the turn")
            putRight(on: top)
            try await stands(on: top, "the guide is right again")
            // As under a finger, of which the keyboard tells nothing.
            putRight(on: top + 20)
            try await stands(on: top + 20, "the guide goes on")
        }
        put(CGRect(x: 539, y: 472, width: 335, height: 402))
        try await turn(.portrait)
        try await waitUntil("the keyboard tells") { self.toldTop != nil }
        try await stands(on: XCTUnwrap(toldTop), "wrong once more")
        let (size, own) = (page.view.bounds.size, try XCTUnwrap(toldTop))
        func tell(of height: CGFloat, isLocal: Bool) {
            NotificationCenter.default.post(
                name: UIResponder.keyboardWillChangeFrameNotification, object: nil,
                userInfo: [
                    UIResponder.keyboardFrameEndUserInfoKey: CGRect(
                        x: 0, y: size.height - height, width: size.width, height: height),
                    UIResponder.keyboardIsLocalUserInfoKey: isLocal,
                ])
        }
        // That of another app goes.
        tell(of: 0, isLocal: false)
        try await rest()
        try await stands(on: own, "another app's keyboard")
        // Another one, as high as the bar of one with keys of its own.
        tell(of: 100, isLocal: true)
        try await stands(on: size.height - 100, "another keyboard")
        // Closed over a guide that still does not know.
        field.resignFirstResponder()
        try await stands(on: size.height - page.view.safeAreaInsets.bottom, "without a keyboard")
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
                checkWay("1 by the frame")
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
            let what = "1 it goes to the end while the keyboard \(closes ? "closes" : "opens")"
            checkWay(what)
            recorder.drop(try XCTUnwrap(from))
            try checkEnd(what, moves: false, isSentThere: true)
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
        let what = "1 it goes to a line while the keyboard opens"
        checkWay(what)
        recorder.drop(try XCTUnwrap(from))
        let place = try place(id)
        try checkAnchor(what, id, at: place, moves: false)
        XCTAssertGreaterThanOrEqual(place, try now().top - most)
        XCTAssertLessThan(place, try now().composer.lowerBound)
    }

    private func goToTheEnd() { page.timeline?.go(to: ScrollTarget(number: 77, place: .newest)) }
}
