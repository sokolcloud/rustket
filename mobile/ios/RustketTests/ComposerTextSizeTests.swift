import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The field for a message, also with a text that is only kept, the line over it and the one over unread messages, at every text size: one page goes through
/// all of them, and the text grows with each step. The walks count on it, see `Audit.swift`.
final class ComposerTextSizeTests: WritingTestCase {
    private static let sizes: [UIContentSizeCategory] = [
        .extraSmall, .small, .medium, .large, .extraLarge, .extraExtraLarge, .extraExtraExtraLarge,
        .accessibilityMedium, .accessibilityLarge, .accessibilityExtraLarge, .accessibilityExtraExtraLarge,
        .accessibilityExtraExtraExtraLarge,
    ]

    override func setUp() async throws { try Ear.listen() }

    private func height(_ style: UIFont.TextStyle, _ size: UIContentSizeCategory) -> CGFloat {
        UIFont.preferredFont(
            forTextStyle: style, compatibleWith: UITraitCollection(preferredContentSizeCategory: size)
        ).lineHeight
    }

    private func value(_ line: ComposerValue.Line? = nil) -> ComposerValue {
        var value = ComposerValue(words: ComposerValue.Words(field: "Message", send: "Send", hide: "Hide"))
        value.line = line
        return value
    }

    /// Upwards and back.
    private func eachSize(_ check: (UIContentSizeCategory) async throws -> Void) async throws {
        for size in Self.sizes + Self.sizes.reversed() {
            window.traitOverrides.preferredContentSizeCategory = size
            try await rest()
            try await check(size)
        }
    }

    func testTheField() async throws {
        try await open()
        page.show(value())
        field.insertText("so")
        try await expectTheText()
    }

    /// The same field in a room that is closed: nothing can be written.
    func testTheKeptText() async throws {
        try await open()
        page.show(value())
        field.insertText("so")
        var kept = value(ComposerValue.Line(kind: .instead, text: "so and so"))
        kept.hasField = false
        page.show(kept)
        try await waitUntil("no field") { !self.field.isEditable }
        XCTAssertEqual(field.accessibilityIdentifier, "composer.kept")
        try await expectTheText()
    }

    private func expectTheText() async throws {
        var widths: [UIContentSizeCategory: CGFloat] = [:]
        try await eachSize { size in
            XCTAssertEqual(try XCTUnwrap(field.font).lineHeight, height(.body, size), accuracy: 0.1, size.rawValue)
            // As it is drawn, not as it is set.
            field.layoutIfNeeded()
            let all = try XCTUnwrap(field.textRange(from: field.beginningOfDocument, to: field.endOfDocument))
            let drawn = field.firstRect(for: all)
            XCTAssertGreaterThanOrEqual(drawn.height, height(.body, size) - 1, size.rawValue)
            XCTAssertGreaterThanOrEqual(field.bounds.height, drawn.height, size.rawValue)
            if let last = widths[size] { XCTAssertEqual(drawn.width, last, accuracy: 0.5, size.rawValue) }
            widths[size] = drawn.width
        }
        expectSteps(widths, .body)
    }

    func testTheLineOverIt() async throws {
        for kind in [ComposerValue.Line.Kind.note, .error, .waiting] {
            try await open()
            page.show(value(ComposerValue.Line(kind: kind, text: "so and so")))
            var widths: [UIContentSizeCategory: CGFloat] = [:]
            try await eachSize { size in
                let what = "\(kind), \(size.rawValue)"
                let frame = try XCTUnwrap(Ear.element("composer.line", in: page.view)).object.accessibilityFrame
                XCTAssertGreaterThanOrEqual(frame.height, height(.footnote, size) - 1, what)
                if let last = widths[size] { XCTAssertEqual(frame.width, last, accuracy: 0.5, what) }
                widths[size] = frame.width
            }
            expectSteps(widths, .footnote)
        }
    }

    func testTheLineOverUnreadMessages() async throws {
        try await open()
        // The button that jumps, and the words alone.
        for canJump in [true, false] { try await expectTheBar(canJump: canJump) }
    }

    private func expectTheBar(canJump: Bool) async throws {
        var wide: [[UIContentSizeCategory: CGFloat]] = []
        for count in [88, 888_888] as [Int64] {
            let texts = Texts(directory: KitFiles.strings, language: .en) { XCTFail($0) }
            let bar = UnreadBar(count: count, canJump: canJump)
            let look = UnreadLine(bar: bar, isJumping: false, jump: {}, read: {}).fixedSize()
            let host = UIHostingController(rootView: look.environment(\.texts, texts))
            host.safeAreaRegions = []
            page.addChild(host)
            page.view.addSubview(host.view)
            var widths: [UIContentSizeCategory: CGFloat] = [:]
            try await eachSize { size in
                widths[size] = host.sizeThatFits(in: CGSize(width: 100_000, height: 100_000)).width
            }
            host.view.removeFromSuperview()
            host.removeFromParent()
            wide.append(widths)
        }
        // The arrow and the ticks grow too: only digits are between the two.
        expectSteps(wide[1].merging(wide[0]) { $0 - $1 }, .footnote)
    }

    /// The three smallest sizes have one font in some styles.
    private func expectSteps(
        _ widths: [UIContentSizeCategory: CGFloat], _ style: UIFont.TextStyle, line: UInt = #line
    ) {
        XCTAssertEqual(widths.count, Self.sizes.count, line: line)
        for (small, large) in zip(Self.sizes, Self.sizes.dropFirst()) {
            guard height(style, large) > height(style, small) else { continue }
            XCTAssertGreaterThan(widths[large] ?? 0, (widths[small] ?? 0) + 0.5, large.rawValue, line: line)
        }
        XCTAssertGreaterThan(
            widths[Self.sizes[11]] ?? 0, 2 * (widths[.large] ?? .infinity), "the largest size", line: line)
    }
}
