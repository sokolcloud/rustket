import RustketCore

/// A text of the person's that waits in a thread, from the store alone.
struct WaitingText: Equatable, Sendable, Unprinted {
    let thread: String
    /// On one line, and no longer than a row shows.
    let line: String
    /// It is a message that the core did not send.
    let isFailed: Bool

    /// In characters, as a row's preview.
    static let longest = 400

    init(thread: String, text: String, isFailed: Bool) {
        self.thread = thread
        self.isFailed = isFailed
        // More than a line of single words can need. The text can be very long.
        let start = String(FieldRules.trimmed(text).unicodeScalars.prefix(4 * Self.longest))
        let words = start.split(whereSeparator: \.isWhitespace).joined(separator: " ")
        let isCut = start.unicodeScalars.count == 4 * Self.longest || words.count > Self.longest
        line = isCut ? words.prefix(Self.longest) + "…" : words
    }
}
