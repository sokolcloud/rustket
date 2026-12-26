import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The button to the newest message at every text size: the number in it grows with each step, and the page gives it
/// the room. The walks count on it, see `Audit.swift`.
final class NewestTextSizeTests: WritingTestCase {
    private static let sizes: [UIContentSizeCategory] = [
        .extraSmall, .small, .medium, .large, .extraLarge, .extraExtraLarge, .extraExtraExtraLarge,
        .accessibilityMedium, .accessibilityLarge, .accessibilityExtraLarge, .accessibilityExtraExtraLarge,
        .accessibilityExtraExtraExtraLarge,
    ]

    /// As large as the button wants to be with this number.
    private func wanted(_ count: Int, at size: UIContentSizeCategory) -> CGSize {
        let look = NewestLook(label: "To the newest", count: count) {}
        let host = UIHostingController(
            rootView: look.fixedSize().environment(\.dynamicTypeSize, DynamicTypeSize(size) ?? .large))
        host.safeAreaRegions = []
        return host.sizeThatFits(in: CGSize(width: 100_000, height: 100_000))
    }

    func testTheNumberGrowsWithEachStep() {
        var last: CGFloat = 0
        for size in Self.sizes {
            // The button is never narrower than a finger: only digits are between the two.
            let digits = wanted(888_888, at: size).width - wanted(88, at: size).width
            XCTAssertGreaterThan(digits, last + 0.5, size.rawValue)
            last = digits
        }
    }

    /// One button goes through all sizes.
    func testThePageGivesItTheRoom() async throws {
        try await open()
        var value = ComposerValue(words: ComposerValue.Words(field: "Message", send: "Send", hide: "Hide"))
        value.newest = ComposerValue.Newest(label: "To the newest", count: 88)
        page.show(value)
        let button = try XCTUnwrap(page.view.subviews.compactMap { $0 as? HostedView }.first)
        var shown = 0
        for size in Self.sizes + Self.sizes.reversed() {
            window.traitOverrides.preferredContentSizeCategory = size
            try await rest()
            guard !button.isHidden else { continue }
            shown += 1
            let wanted = wanted(88, at: size)
            XCTAssertEqual(button.bounds.width, wanted.width, accuracy: 1, size.rawValue)
            XCTAssertEqual(button.bounds.height, wanted.height, accuracy: 1, size.rawValue)
        }
        XCTAssertGreaterThanOrEqual(shown, 2 * 7, "not even at the sizes for everybody")
    }
}
