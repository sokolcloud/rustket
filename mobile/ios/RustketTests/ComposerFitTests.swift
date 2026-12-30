import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// `ComposerView.fit` in every size, without a screen. What lies over the list is there only while the list is: were
/// the list covered for it, both would come and go for ever.
@MainActor
final class ComposerFitTests: XCTestCase {
    private static let sizes: [UIContentSizeCategory] = [
        .extraSmall, .small, .medium, .large, .extraLarge, .extraExtraLarge, .extraExtraExtraLarge,
        .accessibilityMedium, .accessibilityLarge, .accessibilityExtraLarge, .accessibilityExtraExtraLarge,
        .accessibilityExtraExtraExtraLarge,
    ]

    private let words = ComposerValue.Words(field: "Message", send: "Send", hide: "Hide the keyboard")

    private func bars(_ count: Int) -> [ComposerValue.Bar] {
        (0..<count).map {
            ComposerValue.Bar(id: "\($0)", title: "Quote of Leo", excerpt: "So and so", remove: "Remove")
        }
    }

    private var values: [(String, ComposerValue)] {
        func value(_ change: (inout ComposerValue) -> Void) -> ComposerValue {
            var value = ComposerValue(words: words)
            change(&value)
            return value
        }
        let short = "Not sent"
        return [
            ("a field", value { _ in }),
            ("a line", value { $0.line = ComposerValue.Line(kind: .error, text: short) }),
            (
                "a line that gives way",
                value {
                    $0.typing = "Leo is typing"
                    $0.line = ComposerValue.Line(kind: .note, text: short, givesWay: true)
                }
            ),
            ("a quote", value { $0.quotes = bars(1) }),
            ("a box", value { $0.also = ComposerValue.Also(text: "Also send to channel", isOn: true) }),
            (
                "a box, quotes and a line",
                value {
                    $0.also = ComposerValue.Also(text: "Also send to channel", isOn: false)
                    $0.quotes = bars(2)
                    $0.line = ComposerValue.Line(kind: .error, text: short)
                }
            ),
            (
                "a high quote",
                value {
                    $0.quotes = [
                        ComposerValue.Bar(
                            id: "0", title: "Quote of " + String(repeating: "Leo ", count: 40),
                            excerpt: String(repeating: "words ", count: 13), remove: "Remove")
                    ]
                }
            ),
            (
                "quotes and a line",
                value {
                    $0.typing = "Leo is typing"
                    $0.quotes = bars(4)
                    $0.line = ComposerValue.Line(kind: .error, text: short)
                }
            ),
            (
                "quotes and a line that gives way",
                value {
                    $0.quotes = bars(3)
                    $0.line = ComposerValue.Line(kind: .note, text: short, givesWay: true)
                }
            ),
            (
                "a question",
                value {
                    $0.hasField = false
                    $0.question = ComposerValue.Question(why: .roomOff, yes: "Write unencrypted", waits: false)
                    $0.line = ComposerValue.Line(kind: .instead, text: "It is not encrypted any more.")
                }
            ),
            (
                "a question with a note",
                value {
                    $0.hasField = false
                    $0.question = ComposerValue.Question(why: .roomOff, yes: "Write unencrypted", waits: false)
                    $0.line = ComposerValue.Line(
                        kind: .instead, text: "It is not encrypted any more.", more: "This text stays only until then.")
                }
            ),
            (
                "no field",
                value {
                    $0.hasField = false
                    $0.line = ComposerValue.Line(kind: .instead, text: short)
                }
            ),
        ]
    }

    func testWhatLiesOverTheListNeverTakesItsLastRow() throws {
        let composer = ComposerView()
        composer.frame.size.width = 402
        var fits = 0
        for size in Self.sizes {
            composer.traitOverrides.preferredContentSizeCategory = size
            composer.updateTraitsIfNeeded()
            XCTAssertEqual(composer.traitCollection.preferredContentSizeCategory, size)
            let row = UIFontMetrics(forTextStyle: .body).scaledValue(
                for: LayoutRules.row, compatibleWith: composer.traitCollection)
            for (what, value) in values {
                composer.show(value)
                for lines in 1...6 {
                    composer.field.text = Array(repeating: "a", count: lines).joined(separator: "\n")
                    let what = "\(size.rawValue), \(what), \(lines) lines"
                    var (circles, taken, others): ([String], [String], [String]) = ([], [], [])
                    for height in stride(from: CGFloat(150), through: 700, by: 10) {
                        /// Whether the list has its row.
                        func isThere(_ top: CGFloat) -> Bool {
                            let room = ComposerView.Room(height: height, top: top, list: row, isTopOptional: true)
                            _ = composer.fit(room)
                            fits += 1
                            let first = (composer.fitted, composer.topFits, composer.least, composer.lineFits)
                            if composer.fit(room)
                                || first != (composer.fitted, composer.topFits, composer.least, composer.lineFits)
                            {
                                others.append("\(height)/\(top)")
                            }
                            return height - (composer.topFits ? top : 0) - composer.fitted >= row
                        }
                        let isAlone = isThere(0)
                        // Every other one, by turns.
                        let first: CGFloat = height.truncatingRemainder(dividingBy: 20) == 0 ? 13 : 26
                        for top in stride(from: first, through: 260, by: 26) {
                            let isBeside = isThere(top)
                            if isAlone, !isBeside { circles.append("\(height)/\(top)") }
                            let isLetIn = composer.topFits && height - top - composer.least >= row
                            if isLetIn, !isBeside { taken.append("\(height)/\(top)") }
                        }
                    }
                    XCTAssertEqual(circles.prefix(3), [], "\(what): the list goes for what lies over it")
                    XCTAssertEqual(taken.prefix(3), [], "\(what): a part takes the list's row")
                    XCTAssertEqual(others.prefix(3), [], "\(what): the same room twice")
                }
            }
        }
        print("fits: \(fits)")
    }

    /// In steps smaller than a pixel, about the height at which the list has just its row.
    func testWhatLiesOverTheListDoesNotChangeWhetherItIsThere() throws {
        let composer = ComposerView()
        composer.frame.size.width = 402
        for (what, value) in values {
            composer.show(value)
            composer.field.text = "a"
            _ = composer.fit(ComposerView.Room(height: 700, top: 0, list: LayoutRules.row, isTopOptional: true))
            let least = composer.least
            var answers: Set<Bool> = []
            for list in [LayoutRules.row, 130.0 + 1.0 / 3] {
                for step in stride(from: CGFloat(-1.05), through: 1.05, by: 0.05) {
                    let height = least + list + step
                    let there = [CGFloat(0), 13, 44, 52.0 + 1.0 / 3, 100].map { top in
                        _ = composer.fit(
                            ComposerView.Room(height: height, top: top, list: list, isTopOptional: true))
                        XCTAssertEqual(composer.least, least, what)
                        return composer.leavesList
                    }
                    XCTAssertEqual(Set(there).count, 1, "\(what), \(step): it hangs on what lies over the list")
                    answers.formUnion(there)
                }
            }
            XCTAssertEqual(answers.count, 2, "\(what): there is no such height")
        }
    }

    /// It says where the text goes: only the row stays longer.
    func testTheBoxGivesWayOnlyToTheRow() throws {
        let composer = ComposerView()
        composer.frame.size.width = 402
        composer.show(try XCTUnwrap(values.first { $0.0 == "a box, quotes and a line" }).1)
        composer.field.text = "a"
        var (box, line): (CGFloat?, CGFloat?)
        for height in stride(from: CGFloat(40), through: 400, by: 1) {
            _ = composer.fit(ComposerView.Room(height: height, top: 0, list: LayoutRules.row, isTopOptional: true))
            composer.layoutIfNeeded()
            if box == nil, !composer.also.isHidden { box = height }
            if line == nil, !composer.line.isHidden { line = height }
            XCTAssertLessThanOrEqual(composer.fitted, max(height, 52), "\(height)")
        }
        XCTAssertEqual(box, 52 + 44)
        XCTAssertGreaterThan(try XCTUnwrap(line), try XCTUnwrap(box))
    }

    /// What was typed is told of as what else gives way to nothing, wherever it is shown.
    func testAKeptTextCounts() throws {
        let composer = ComposerView()
        composer.frame.size.width = 402
        composer.show(try XCTUnwrap(values.first { $0.0 == "a question" }).1)
        composer.field.text = "a"
        let room = ComposerView.Room(height: 400, top: 0, list: LayoutRules.row, isTopOptional: true)
        _ = composer.fit(room)
        let kept = composer.least
        composer.field.text = ""
        _ = composer.fit(room)
        XCTAssertEqual(kept - composer.least, 52, "one line of the text")
        composer.field.text = "a"
        _ = composer.fit(ComposerView.Room(height: kept - 1, top: 0, list: LayoutRules.row, isTopOptional: true))
        XCTAssertEqual(kept - composer.least, 52, "there is no room for it")
        XCTAssertEqual(composer.least, composer.fitted)
    }
}
