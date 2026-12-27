import UIKit
import UniformTypeIdentifiers

/// The app's one way to the pasteboard. It writes there and never reads.
@MainActor
enum Clipboard {
    #if DEBUG
        /// For a test: gets what would be written, and nothing is. A simulator may share its pasteboard with the Mac.
        static var heard: ((_ words: String, _ staysHere: Bool) -> Void)?
    #endif

    /// `staysHere`: it goes to none of the person's other devices.
    static func put(_ words: String, staysHere: Bool) {
        #if DEBUG
            if let heard { return heard(words, staysHere) }
        #endif
        if staysHere {
            UIPasteboard.general.setItems([[UTType.utf8PlainText.identifier: words]], options: [.localOnly: true])
        } else {
            UIPasteboard.general.string = words
        }
    }
}
