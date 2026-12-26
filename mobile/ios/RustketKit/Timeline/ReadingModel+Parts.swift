import RustketCore

extension ReadingModel {
    /// What of a timeline is drawn.
    struct Drawn: Unprinted {
        let number: Int
        let epoch: UInt64
        let version: UInt64
        /// The server's first page is among them.
        let hasPage: Bool
        let rows: LoadedRows
    }

    /// The message that a link or a quote names.
    struct Sought: Unprinted {
        let message: String
        let isQuote: Bool
    }

    static let litTime = Duration.seconds(3)
}

extension ReadingModel: CustomReflectable {
    /// `dump` would print the messages' ids.
    public nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
