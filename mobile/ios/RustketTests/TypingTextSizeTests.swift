import SwiftUI
import UIKit
import XCTest

@testable import RustketApp

/// Who is typing, at every text size: the words grow with the text of the system and are whole in their line. The walks
/// count on it, see `Audit.swift`.
@MainActor
final class TypingTextSizeTests: RoomReadingTestCase {
    private static let sizes: [UIContentSizeCategory] = [
        .extraSmall, .small, .medium, .large, .extraLarge, .extraExtraLarge, .extraExtraExtraLarge,
        .accessibilityMedium, .accessibilityLarge, .accessibilityExtraLarge, .accessibilityExtraExtraLarge,
        .accessibilityExtraExtraExtraLarge,
    ]

    func testTheWordsGrowAndAreWhole() async throws {
        stage = try await RoomStage()
        var last = (font: CGFloat(0), height: CGFloat(0))
        for size in Self.sizes {
            stage.window.traitOverrides.preferredContentSizeCategory = size
            let host = UIHostingController(rootView: TypingWords(words: "leo is typing").frame(maxHeight: .infinity))
            stage.window.rootViewController = host
            try await waitUntil("the words") { Ear.element("room.typing", in: self.stage.window) != nil }
            let words = try XCTUnwrap(Ear.element("room.typing", in: stage.window)).object.accessibilityFrame
            // The three smallest sizes have one font.
            let traits = UITraitCollection(preferredContentSizeCategory: size)
            let font = UIFont.preferredFont(forTextStyle: .caption1, compatibleWith: traits).lineHeight
            XCTAssertEqual(words.height, font, accuracy: 1, size.rawValue)
            if font > last.font {
                XCTAssertGreaterThan(words.height, last.height + 0.5, size.rawValue)
            }
            let line = UIHostingController(
                rootView: TypingWords(words: nil).environment(\.dynamicTypeSize, DynamicTypeSize(size) ?? .large))
            line.safeAreaRegions = []
            let place = line.sizeThatFits(in: CGSize(width: stage.window.bounds.width, height: 10_000))
            XCTAssertLessThanOrEqual(words.height, place.height, size.rawValue)
            last = (font, words.height)
        }
        XCTAssertGreaterThan(last.height, 40)
    }
}
