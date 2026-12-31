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
        var atMs: Int64?
        var isOfThread = false
    }

    static let litTime = Duration.seconds(3)

    /// The menu of a row opens, or it has gone. What stands before the person's eyes meanwhile is not read, and the room
    /// stays shown: the divider stays where it is. No way goes on under the menu, as under a finger.
    public func menu(isOpen: Bool) {
        guard isOpen else { return reporter.resume(.menu) }
        reporter.pause(.menu)
        touched()
        around.goesOn()
    }
}

extension ReadingModel: CustomReflectable {
    /// `dump` would print the messages' ids.
    public nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
