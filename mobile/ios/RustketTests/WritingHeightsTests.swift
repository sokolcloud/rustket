import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// How high the parts of the composer are, and what gives way in a room.
final class WritingHeightsTests: WritingTestCase {
    override func setUp() async throws { try Ear.listen() }

    private var composer: ComposerView { page.composer }

    private func value(_ change: (inout ComposerValue) -> Void = { _ in }) -> ComposerValue {
        var value = ComposerValue(words: ComposerValue.Words(field: "Message", send: "Send", hide: "Hide the keyboard"))
        change(&value)
        return value
    }

    private func line(_ kind: ComposerValue.Line.Kind, _ text: String) -> ComposerValue.Line {
        ComposerValue.Line(kind: kind, text: text)
    }

    /// The part of the composer with this id, by ear.
    private func part(_ id: String) -> Ear.Element? { Ear.element(id, in: page.view) }

    /// In a room: whether the list is covered does not hang on what lies over it, which comes and goes with the list.
    func testWhatLiesOverTheListNeverCoversIt() async throws {
        try await open()
        page.isTopOptional = true
        page.show(value())
        try await rest()
        let whole = window.frame
        window.frame.size.height = 300 + page.place.least
        for top in stride(from: CGFloat(0), through: 200, by: 10) {
            page.cover(top: top, bottom: 0)
            try await frames(2)
            XCTAssertFalse(room.controller.isCovered, "\(top) over it")
        }
        XCTAssertFalse(page.isTopShown)
        window.frame = whole
        try await rest()
        XCTAssertTrue(page.isTopShown)
    }

    /// The typing line has one row on a turned phone and two on one that stands.
    func testAHeightIsThatOfTheTurnedPhone() async throws {
        try await open(size: .accessibilityMedium)
        page.show(value { $0.typing = "Leo is typing" })
        func height() throws -> CGFloat {
            let first = composer.subviews.first { $0 is HostedView && !$0.isHidden && $0.frame.minY == 0 }
            return try XCTUnwrap(first).frame.height
        }
        let two = try height()
        try await turn(.landscapeRight)
        XCTAssertEqual(try height(), two / 2, accuracy: 1)
        try await turn(.portrait)
        XCTAssertEqual(try height(), two)
    }

    /// On a phone that turns the composer stands under a bar for a moment.
    func testABarIsNoPartOfAHeight() async throws {
        try await open()
        var heights: [CGFloat] = []
        for y in [CGFloat(300), 0, page.view.bounds.height - 40] {
            let view = HostedView()
            view.frame = CGRect(x: 0, y: y, width: 200, height: 40)
            page.view.addSubview(view)
            view.show(Text(verbatim: "so and so"))
            page.view.layoutIfNeeded()
            heights.append(view.size(width: 200).height)
            // Moved after it was asked.
            view.show(Text(verbatim: "so and so"))
            heights.append(view.size(width: 200).height)
            view.removeFromSuperview()
        }
        XCTAssertEqual(Set(heights).count, 1, "\(heights)")
    }

    /// It goes before the list does, and an error does not.
    func testALineThatGivesWay() async throws {
        try await open()
        let hint = value {
            $0.line = line(.note, "short")
            $0.line?.givesWay = true
        }
        page.show(hint)
        try await rest()
        XCTAssertNotNil(part("composer.line"))
        XCTAssertTrue(page.place.lineFits)
        let whole = window.frame
        let edges = page.view.safeAreaInsets
        window.frame.size.height = edges.top + LayoutRules.row + page.place.least + 10 + edges.bottom
        try await frames(5)
        XCTAssertNil(part("composer.line"))
        XCTAssertFalse(page.place.lineFits)
        XCTAssertFalse(room.controller.isCovered)
        page.show(value { $0.line = line(.error, "short") })
        try await frames(5)
        XCTAssertNotNil(part("composer.line"))
        XCTAssertTrue(page.place.lineFits)
        window.frame = whole
    }
}
