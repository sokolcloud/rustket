import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// What the tests of the field have in common.
class WritingFieldCase: WritingTestCase {
    /// What the later model does with the field.
    @MainActor
    final class Owner {
        private(set) var text = ""
        private(set) var version: UInt64 = 0
        private(set) var sent: [String] = []
        /// What it had been told of the text when that was sent.
        private(set) var known: [String] = []
        private let field: MessageField

        init(_ field: MessageField) {
            self.field = field
            field.typed = { [weak self] text, _, _ in self?.text = text }
            field.sent = { [weak self] text, _ in
                guard let self else { return }
                known.append(self.text)
                self.text = ""
                sent.append(text)
            }
        }

        func write(_ text: String) {
            version += 1
            self.text = text
            field.write(text, version: version)
        }

        func putInFront(_ front: String) { write(front + text) }
    }

    /// Letters as each keyboard composes them, and what it makes of them.
    static let words = [
        ("pinyin", "nihao", "你好"), ("hiragana", "にほんご", "日本語"), ("Hangul", "한국", "한국어"), ("Thai", "ที่นี่", "ที่นี่ปู่"),
    ]

    func openField() async throws -> Owner {
        try await open(100_000..<100_050)
        // Whichever keyboard was the last one: that of Pinyin ends a word by itself which a test composes in place of a
        // chosen one, in any text view.
        field.keyboardType = .asciiCapable
        try await openKeyboard()
        return Owner(field)
    }

    func mark(_ text: String) {
        field.setMarkedText(text, selectedRange: NSRange(location: (text as NSString).length, length: 0))
        XCTAssertNotNil(field.markedTextRange, "nothing is composed")
    }

    var cursorFromEnd: Int { (field.text as NSString).length - NSMaxRange(field.selectedRange) }

    /// As a key of the keyboard, which asks before.
    func key(_ letters: String) {
        if field.textView(field, shouldChangeTextIn: field.selectedRange, replacementText: letters) {
            field.insertText(letters)
        }
    }

    /// As the keyboard puts its correction in: the cursor stands behind the word.
    func correct(_ word: String, to new: String) {
        let place = NSRange(location: (field.text as NSString).length - word.utf16.count, length: word.utf16.count)
        guard field.textView(field, shouldChangeTextIn: place, replacementText: new),
            let start = field.position(from: field.endOfDocument, offset: -word.utf16.count),
            let range = field.textRange(from: start, to: field.endOfDocument)
        else { return }
        field.replace(range, withText: new)
    }

    func paste(_ provider: NSItemProvider) { field.paste(itemProviders: [provider]) }

    /// How long the main thread did not answer at most, in seconds.
    func hang(_ work: () async throws -> Void) async throws -> Double {
        final class Watch: @unchecked Sendable {
            private let lock = NSLock()
            private var worst = 0.0
            private var isOver = false
            func noted(_ time: Double) { lock.withLock { worst = max(worst, time) } }
            func end() -> Double {
                lock.withLock {
                    isOver = true
                    return worst
                }
            }
            var goesOn: Bool { lock.withLock { !isOver } }
        }
        let watch = Watch()
        Thread.detachNewThread {
            while watch.goesOn {
                let start = CACurrentMediaTime()
                DispatchQueue.main.sync {}
                watch.noted(CACurrentMediaTime() - start)
                Thread.sleep(forTimeInterval: 0.002)
            }
        }
        try await work()
        try await frames(10)
        return watch.end()
    }
}
