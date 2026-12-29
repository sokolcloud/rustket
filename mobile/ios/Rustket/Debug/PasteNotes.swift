#if DEBUG
    import Foundation
    @testable import RustketKit

    /// How far the last texts came to and from the pasteboard, for the walks: steps and numbers, never a word of a
    /// text. "Paste" of the system closes its menu and says nothing when no text comes.
    @MainActor
    enum PasteNotes {
        private(set) static var steps: [String] = []

        static func note(_ step: String) {
            guard FrameFile.current != nil else { return }
            steps = steps.suffix(7) + [step]
        }

        /// With what the pasteboard says of itself.
        static func noteBoard(_ step: String) {
            guard FrameFile.current != nil else { return }
            note("\(step), \(Clipboard.state)")
        }

        nonisolated static func noteLoaded(_ text: String?, _ error: (any Error)?) {
            let step = text.map { "loaded \($0.utf16.count)" } ?? "no text, \(error.map(name) ?? "no error")"
            Task { @MainActor in note(step) }
        }

        private nonisolated static func name(_ error: any Error) -> String {
            "\(ErrorName.of(error)) \((error as NSError).domain) \((error as NSError).code)"
        }
    }
#endif
