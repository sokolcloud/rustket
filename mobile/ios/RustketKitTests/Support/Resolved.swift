import RustketCore
import XCTest

@testable import RustketKit

extension Texts {
    /// A text that is unknown or lacks an argument fails the test.
    static let english = Texts(directory: KitFiles.strings, language: .en) { XCTFail($0) }
}

/// Every text is one of the app's, with its arguments.
func assertResolvable(_ texts: [LocalizedText], line: UInt = #line) {
    for text in texts {
        XCTAssertNotEqual(Texts.english.resolve(text), text.key, line: line)
    }
}
