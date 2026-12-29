import RustketCore
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// "Paste" was chosen, and no text came.
final class PasteTests: WritingFieldCase {
    private var failures = 0

    private enum Part {
        case text(String)
        case error(any Error)

        var provider: NSItemProvider {
            let provider = NSItemProvider()
            provider.registerDataRepresentation(
                forTypeIdentifier: "public.utf8-plain-text", visibility: .all
            ) { done in
                switch self {
                case .text(let text): done(Data(text.utf8), nil)
                case .error(let error): done(nil, error)
                }
                return nil
            }
            return provider
        }
    }

    private static let failed = Part.error(CocoaError(.fileReadUnknown))

    func testAPasteThatBringsNoTextIsToldOnce() async throws {
        let owner = try await openField()
        field.pasteFailed = { [unowned self] in failures += 1 }
        owner.write("one two")
        field.selectedRange = NSRange(location: 0, length: 3)
        let stopped = Part.error(CocoaError(.userCancelled))
        let cases: [(name: String, parts: [Part], told: Int, text: String)] = [
            ("an error", [Self.failed], 1, "one two"), ("an empty text", [.text("")], 1, "one two"),
            ("two errors", [Self.failed, Self.failed], 1, "one two"), ("stopped", [stopped], 0, "one two"),
            ("one of two", [Self.failed, .text("six")], 0, "six two"), ("a text", [.text("ten")], 0, "sixten two"),
        ]
        for one in cases {
            failures = 0
            field.paste(itemProviders: one.parts.map(\.provider))
            try await waitUntil(one.name) { self.failures == one.told && self.field.text == one.text }
            // Only bounds the time in which nothing more may be told.
            try await Task.sleep(for: .milliseconds(200))
            XCTAssertEqual(failures, one.told, one.name)
            XCTAssertTrue(field.text == one.text && owner.text == one.text, "\(one.name): another text")
        }
    }
}
