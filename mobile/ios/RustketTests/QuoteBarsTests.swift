import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The bars of the quotes over the field: how much room they get, and what of them is in sight.
final class QuoteBarsTests: WritingTestCase {
    private static let sizes: [UIContentSizeCategory] = [
        .extraSmall, .small, .medium, .large, .extraLarge, .extraExtraLarge, .extraExtraExtraLarge,
        .accessibilityMedium, .accessibilityLarge, .accessibilityExtraLarge, .accessibilityExtraExtraLarge,
        .accessibilityExtraExtraExtraLarge,
    ]

    override func setUp() async throws { try Ear.listen() }

    private var composer: ComposerView { page.composer }
    private var area: HostedLine { page.composer.line }

    private func value(
        _ quotes: Range<Int>, chosen: Int? = nil, choice: Int = 1, _ change: (inout ComposerValue) -> Void = { _ in }
    ) -> ComposerValue {
        var value = ComposerValue(words: ComposerValue.Words(field: "Message", send: "Send", hide: "Hide the keyboard"))
        value.quotes = quotes.map(bar)
        value.chosen = chosen.map { ComposerModel.Chosen(id: "\($0)", number: choice) }
        change(&value)
        return value
    }

    private func bar(_ number: Int) -> ComposerValue.Bar {
        ComposerValue.Bar(
            id: "\(number)", title: "Quote of Leo", excerpt: "The build is green again, and the notes are there.",
            remove: "Remove the quote of Leo")
    }

    private func error(_ number: Int = 1) -> ComposerValue.Line {
        ComposerValue.Line(kind: .error, text: "The message did not go out, and here is why.", number: number)
    }

    private func bar(_ id: String) throws -> QuoteBar { try XCTUnwrap(area.bars.first { $0.value.id == id }) }

    /// Where the bar stands in the area.
    private func place(ofBar id: String) throws -> ClosedRange<CGFloat> {
        let frame = try bar(id).frame
        return frame.minY - area.contentOffset.y...frame.maxY - area.contentOffset.y
    }

    private func isInSight(_ id: String) throws -> Bool {
        let place = try place(ofBar: id)
        return place.lowerBound >= -0.5
            && place.lowerBound + min(place.upperBound - place.lowerBound, area.bounds.height)
                <= area.bounds.height + 0.5
    }

    private var isFieldWhole: Bool {
        [field, page.sendButton].allSatisfy { view in
            let shown = view.convert(view.bounds, to: page.view)
            return !view.isHidden && shown.minY >= page.view.safeAreaInsets.top - 0.5
                && shown.maxY <= page.view.keyboardLayoutGuide.layoutFrame.minY + 0.5
        } && field.bounds.height >= field.leastHeight
    }

    // The room

    /// Everywhere the row, then 44 points of line and bar where there are so many, then the list's row.
    func testTheRoomAtEverySize() async throws {
        var (hidden, upright) = (0, 0)
        for size in Self.sizes {
            try await open(100_000..<100_060, size: size)
            page.isTopOptional = true
            page.show(value(0..<0))
            for isTurned in [false, true] {
                if isTurned { try await turn(.landscapeRight) }
                for isOpen in [false, true] {
                    if isOpen { try await openKeyboard() } else { try await closeKeyboard() }
                    let list = UIFontMetrics(forTextStyle: .body).scaledValue(
                        for: LayoutRules.row, compatibleWith: page.traitCollection)
                    let whole = page.view.keyboardLayoutGuide.layoutFrame.minY - page.view.safeAreaInsets.top
                    page.show(value(0..<0))
                    let row = composer.least
                    for (count, hasError) in [1, 3, 20].flatMap({ [($0, false), ($0, true)] }) {
                        let what = "\(size.rawValue), turned \(isTurned), keyboard \(isOpen), \(count), \(hasError)"
                        page.show(value(0..<0))
                        page.show(value(0..<count) { $0.line = hasError ? error() : nil })
                        XCTAssertTrue(isFieldWhole, "\(what): field or button")
                        XCTAssertLessThanOrEqual(composer.fitted, whole + 0.5, "\(what): under the keyboard")
                        XCTAssertEqual(composer.bounds.height, composer.fitted, accuracy: 0.5, what)
                        let least = min(44, whole - row)
                        if least < 44 {
                            hidden += 1
                            if !isTurned { upright += 1 }
                            XCTAssertTrue(area.isHidden, "\(what): a strip")
                        } else {
                            XCTAssertFalse(area.isHidden, "\(what): nothing of the bars")
                            XCTAssertGreaterThanOrEqual(area.bounds.height, 44, what)
                            XCTAssertEqual(area.contentOffset.y, 0, what)
                        }
                        let line = hasError ? area.lineHeight(width: composer.bounds.width) : 0
                        let first = area.barHeight(0, width: composer.bounds.width)
                        XCTAssertGreaterThanOrEqual(first, 44, what)
                        // The list loses its row to nothing but the line and 44 points of one bar.
                        let isLeft = whole - row - line - 44 >= list
                        if isLeft {
                            let most = min(line + first, whole - row - list)
                            XCTAssertGreaterThan(area.bounds.height, most - 1.5, "\(what): a bar gave way for nothing")
                        }
                        XCTAssertEqual(composer.leavesList, isLeft, what)
                        // Covered it is only once all has arrived on screen.
                        if !isLeft { try await waitUntil("no list") { self.room.controller.isCovered } }
                        try await frames(2)
                        XCTAssertEqual(room.controller.isCovered, !isLeft, "\(what): the list")
                        if isLeft { XCTAssertGreaterThanOrEqual(whole - composer.fitted, list - 0.5, what) }
                        let isLow = isTurned || size.isAccessibilityCategory
                        let most = isLow ? 1 : min(3, count)
                        XCTAssertLessThanOrEqual(
                            area.bounds.height, line + CGFloat(most) * area.bars.map(\.frame.height).max()! + 0.5, what)
                        if !isLow, !isOpen { XCTAssertEqual(area.bounds.height, line + CGFloat(most) * first, what) }
                        XCTAssertEqual(area.isScrollEnabled, area.contentSize.height > area.bounds.height, what)
                    }
                }
            }
            try await closeKeyboard()
            try await turn(.portrait)
        }
        print("writing: no room for a bar in \(hidden) cases, upright \(upright)")
        XCTAssertEqual(upright, 0)
    }

    /// The same heights and places as before there was a quote, and further lines of the field go before further bars.
    func testABarThatHasGoneLeavesNothing() async throws {
        for size in [UIContentSizeCategory.large, .accessibilityExtraLarge] {
            try await open(100_000..<100_060, size: size)
            for hasError in [false, true] {
                let plain = value(0..<0) { $0.line = hasError ? error() : nil }
                page.show(plain)
                let before = (composer.frame, field.frame, page.sendButton.frame, composer.least)
                page.show(value(0..<3) { $0.line = plain.line })
                XCTAssertGreaterThan(composer.frame.height, before.0.height)
                XCTAssertEqual(field.frame.size, before.1.size)
                page.show(plain)
                XCTAssertTrue(before == (composer.frame, field.frame, page.sendButton.frame, composer.least))
            }
        }
        try await open(100_000..<100_060)
        page.show(value(0..<3))
        try await openKeyboard()
        let shown = area.bounds.height
        let whole = window.frame
        let left = page.view.keyboardLayoutGuide.layoutFrame.minY - page.upperEnd - composer.fitted
        window.frame.size.height -= left - 60
        try await rest()
        XCTAssertEqual(area.bounds.height, shown)
        let line = field.bounds.height
        field.insertText("a\nb\nc\nd")
        XCTAssertGreaterThan(field.bounds.height, line)
        XCTAssertLessThan(area.bounds.height, shown, "the bars keep the field low")
        XCTAssertFalse(room.controller.isCovered)
        window.frame = whole
    }

    /// 80 units of an excerpt, or a name as long as a server takes it: the bar gives way before the list loses its row.
    func testAHighBarLeavesTheListItsRow() async throws {
        let words = String(repeating: "Eight or ", count: 9).trimmingCharacters(in: .whitespaces)
        let name = "Quote of " + String(repeating: "Long Name ", count: 25)
        func high(_ title: String, _ excerpt: String) -> ComposerValue {
            value(0..<0) {
                $0.quotes = [ComposerValue.Bar(id: "0", title: title, excerpt: excerpt, remove: "Remove")]
            }
        }
        var gave = 0
        for size in Self.sizes.suffix(7) {
            try await open(100_000..<100_060, size: size)
            page.isTopOptional = true
            for isOpen in [false, true] {
                if isOpen { try await openKeyboard() }
                for (title, excerpt) in [("Quote of Leo", words), (name, "So and so")] {
                    let what = "\(size.rawValue), keyboard \(isOpen), \(title.count)"
                    page.show(high(title, excerpt))
                    let list = UIFontMetrics(forTextStyle: .body).scaledValue(
                        for: LayoutRules.row, compatibleWith: page.traitCollection)
                    let whole = page.view.keyboardLayoutGuide.layoutFrame.minY - page.view.safeAreaInsets.top
                    let bar = try bar("0")
                    let row = composer.fitted - area.bounds.height
                    XCTAssertGreaterThanOrEqual(area.bounds.height, 44, what)
                    XCTAssertEqual(bar.frame.height, area.barHeight(0, width: composer.bounds.width), what)
                    if whole - row - 44 >= list {
                        XCTAssertTrue(composer.leavesList, "\(what): the list has gone")
                        XCTAssertGreaterThanOrEqual(whole - composer.fitted, list - 0.5, what)
                    }
                    if area.bounds.height < bar.frame.height {
                        gave += 1
                        XCTAssertTrue(area.isScrollEnabled, what)
                    }
                    let label = try XCTUnwrap(bar.words.subviews.first as? UILabel)
                    XCTAssertLessThan(label.bounds.height, 2.5 * label.font.lineHeight, "\(what): the name")
                    XCTAssertTrue(bar.words.accessibilityLabel?.hasPrefix(title) == true, "it is cut by ear")
                }
            }
            try await closeKeyboard()
        }
        XCTAssertGreaterThan(gave, 0)
    }

    // What is in sight

    /// Behind a line that fills the area nobody has seen a bar, whatever height the area has.
    func testABarIsSeenOnceItIsInSight() async throws {
        try await open(100_000..<100_060, size: .accessibilityExtraExtraExtraLarge)
        try await openKeyboard()
        let long = ComposerValue.Line(
            kind: .error, text: String(repeating: "Here is why it did not go out. ", count: 12), number: 1)
        for isScrolled in [false, true] {
            page.show(value(0..<0))
            page.show(value(0..<2) { $0.line = long })
            XCTAssertFalse(area.isHidden)
            XCTAssertEqual(area.inSight, [])
            XCTAssertEqual(composer.seenQuotes, [])
            let place = try bar("0").frame.minY
            // Not by its edge.
            area.contentOffset.y = place - area.bounds.height + 20
            area.layoutIfNeeded()
            XCTAssertEqual(composer.seenQuotes, [])
            if isScrolled {
                area.contentOffset.y = place - area.bounds.height + 25
            } else {
                composer.showUnseen()
            }
            area.layoutIfNeeded()
            XCTAssertEqual(area.inSight, ["0"])
            // The one behind it can be scrolled to.
            XCTAssertEqual(composer.seenQuotes, ["0", "1"])
            // One that comes back in front of them is another matter.
            page.show(
                value(0..<0) {
                    $0.line = long
                    $0.quotes = [bar(7), bar(0), bar(1)]
                })
            area.contentOffset.y = 0
            area.layoutIfNeeded()
            XCTAssertEqual(composer.seenQuotes, ["0", "1"])
        }
    }

    func testTheBarThatIsChosenComesIntoSight() async throws {
        for size in [UIContentSizeCategory.large, .accessibilityExtraExtraExtraLarge] {
            try await open(100_000..<100_060, size: size)
            for count in 1...6 {
                page.show(value(0..<count, chosen: count - 1, choice: count))
                XCTAssertTrue(try isInSight("\(count - 1)"), "\(size.rawValue): the new one of \(count)")
            }
            // Chosen once more.
            page.show(value(0..<6, chosen: 0, choice: 7))
            XCTAssertTrue(try isInSight("0"))
            page.show(value(0..<6, chosen: 5, choice: 8))
            XCTAssertTrue(try isInSight("5"))
            // The keyboard comes back after the menu, and takes room of the bars.
            try await openKeyboard()
            XCTAssertTrue(try isInSight("5"), "\(size.rawValue): the keyboard has hidden it")
            try await turn(.landscapeRight)
            if !area.isHidden { XCTAssertTrue(try isInSight("5"), "\(size.rawValue): turned") }
            try await turn(.portrait)
            XCTAssertTrue(try isInSight("5"), "\(size.rawValue): turned back")
            try await closeKeyboard()
        }
    }

    func testANewErrorComesIntoSight() async throws {
        try await open(100_000..<100_060)
        page.show(value(0..<6, chosen: 5))
        XCTAssertGreaterThan(area.contentOffset.y, 0)
        for number in 1...2 {
            page.show(value(0..<6, chosen: 5) { $0.line = error(number) })
            XCTAssertEqual(area.contentOffset.y, 0, "the error is not seen")
            XCTAssertNotNil(Ear.element("composer.line", in: page.view))
            area.contentOffset.y = 90
            // The same value with something else in it.
            page.show(
                value(0..<6, chosen: 5) {
                    $0.line = error(number)
                    $0.send = .waits
                })
            XCTAssertEqual(area.contentOffset.y, 90)
        }
        // A note moves nobody away from a bar.
        page.show(value(0..<6, chosen: 5))
        area.contentOffset.y = 90
        let place = try place(ofBar: "2")
        page.show(value(0..<6, chosen: 5) { $0.line = ComposerValue.Line(kind: .note, text: "short") })
        XCTAssertEqual(try self.place(ofBar: "2").lowerBound, place.lowerBound, accuracy: 0.5)
    }

    func testARemovalKeepsThePlace() async throws {
        try await open(100_000..<100_060)
        func show(_ numbers: [Int]) {
            page.show(value(0..<0, chosen: 9) { $0.quotes = numbers.map(bar) })
        }
        show(Array(0...9))
        XCTAssertTrue(try isInSight("9"))
        area.contentOffset.y = try bar("3").frame.minY + 10
        area.layoutIfNeeded()
        // Under it.
        var before = try place(ofBar: "3")
        show([0, 1, 2, 3, 5, 6, 7, 8, 9])
        XCTAssertEqual(try place(ofBar: "3").lowerBound, before.lowerBound, accuracy: 0.5)
        // Over it, out of sight.
        show([0, 2, 3, 5, 6, 7, 8, 9])
        XCTAssertEqual(try place(ofBar: "3").lowerBound, before.lowerBound, accuracy: 0.5)
        // Itself: the next one comes to its place.
        show([0, 2, 5, 6, 7, 8, 9])
        XCTAssertEqual(try place(ofBar: "5").lowerBound, before.lowerBound, accuracy: 0.5)
        // At the end nothing empty is left.
        area.contentOffset.y = area.contentSize.height - area.bounds.height
        area.layoutIfNeeded()
        before = try place(ofBar: "7")
        show([0, 2, 5, 6, 7, 8])
        XCTAssertEqual(area.contentOffset.y, area.contentSize.height - area.bounds.height, accuracy: 0.5)
        show([0])
        XCTAssertEqual(area.contentOffset.y, 0)
        XCTAssertEqual(area.bounds.height, try bar("0").frame.height)
    }

    // The list

    func testNoLineMovesForABar() async throws {
        let steps = [value(0..<1, chosen: 0), value(0..<3, chosen: 2, choice: 2), value(1..<3), value(0..<0)]
        for size in [UIContentSizeCategory.large, .accessibilityMedium] {
            for atEnd in [true, false] {
                try await open(size: size)
                page.show(value(0..<0))
                if !atEnd { try await goToTheMiddle() }
                for isOpen in [false, true] {
                    if isOpen { try await openKeyboard() }
                    // Below what the bars take. At the end no message need begin there, and the end is what stays.
                    let held = try atEnd ? nil : anchor()
                    let place = try held.map { try self.place($0) }
                    recorder.clear()
                    for step in steps {
                        page.show(step)
                        try await frames(3)
                    }
                    try await rest()
                    XCTAssertGreaterThan(Set(recorder.frames.map { $0.composer.lowerBound }).count, 1)
                    let what = "bars come and go, \(size.rawValue), keyboard \(isOpen)"
                    if let held, let place {
                        try checkAnchor(what, held, at: place, moves: false)
                    } else {
                        try checkEnd(what, moves: false)
                    }
                }
            }
        }
    }

    // By ear, and by the finger

    func testTheOrderByEar() async throws {
        try await open(100_000..<100_060)
        page.show(value(0..<5) { $0.line = error() })
        let ids = Ear.elements(composer).map(\.id)
        let bars = (1...5).flatMap { ["composer.quote.\($0)", "composer.quote.\($0).remove"] }
        XCTAssertEqual(ids, ["composer.line"] + bars + ["composer.field", "composer.send"])
        let first = try XCTUnwrap(Ear.element("composer.quote.1", in: composer))
        XCTAssertEqual(first.label, "Quote of Leo, The build is green again, and the notes are there.")
        XCTAssertEqual(Ear.element("composer.quote.1.remove", in: composer)?.label, "Remove the quote of Leo")
        // They are counted anew.
        page.show(value(3..<5))
        XCTAssertEqual(
            Ear.elements(composer).map(\.id), Array(bars.prefix(4)) + ["composer.field", "composer.send"])
    }

    func testATapFindsOnlyTheButton() async throws {
        for size in [UIContentSizeCategory.large, .accessibilityExtraExtraExtraLarge] {
            try await open(100_000..<100_060, size: size)
            page.show(value(0..<1))
            try await rest()
            let bar = try bar("0")
            XCTAssertGreaterThanOrEqual(min(bar.button.bounds.width, bar.button.bounds.height), 44)
            for (view, isButton) in [(bar.words, false), (bar.button, true)] {
                let point = view.convert(CGPoint(x: view.bounds.midX, y: 20), to: nil)
                let hit = try XCTUnwrap(window.hitTest(point, with: nil))
                XCTAssertTrue(hit.isDescendant(of: bar))
                XCTAssertEqual(hit is UIControl, isButton)
            }
            let words = bar.words.subviews.compactMap { $0 as? UILabel }
            XCTAssertEqual(words.count, 2)
            for label in words {
                XCTAssertGreaterThanOrEqual(
                    label.bounds.height + 0.5,
                    label.sizeThatFits(CGSize(width: label.bounds.width, height: .greatestFiniteMagnitude)).height)
                XCTAssertTrue(bar.words.bounds.insetBy(dx: 0, dy: -0.5).contains(label.frame))
                XCTAssertEqual([label.description, label.debugDescription], ["QuietLabel", "QuietLabel"])
            }
        }
    }
}
