import RustketKit
import UIKit
import UniformTypeIdentifiers

/// The app's one way to the pasteboard. It writes there and never reads.
@MainActor
enum Clipboard {
    #if DEBUG
        /// For a test: gets what would be written, and nothing is. A simulator may share its pasteboard with the Mac.
        static var heard: ((Copy) -> Void)?

        /// Numbers only. To ask for them shows the person nothing.
        static var state: String {
            "items \(UIPasteboard.general.numberOfItems), change \(UIPasteboard.general.changeCount)"
        }
    #endif

    /// All that the pasteboard is given.
    struct Copy: Unprinted {
        let words: String
        var options: [UIPasteboard.OptionsKey: Any] = [:]

        var staysHere: Bool { options[.localOnly] as? Bool == true }
    }

    private static func write(_ copy: Copy) {
        #if DEBUG
            if let heard { return heard(copy) }
        #endif
        UIPasteboard.general.setItems([[UTType.utf8PlainText.identifier: copy.words]], options: copy.options)
    }

    /// `staysHere`: it goes to none of the person's other devices.
    static func put(_ words: String, staysHere: Bool) {
        write(Copy(words: words, options: staysHere ? [.localOnly: true] : [:]))
        #if DEBUG
            if heard == nil { PasteNotes.noteBoard("copied \(words.utf16.count)") }
        #endif
    }

    /// A password: on this device alone, and the system takes it away after `lasts`, also when the app has ended. Nothing
    /// is noted of it, nor its length.
    static func put(_ secret: Secret, lasts: Duration) {
        let end = Date.now.addingTimeInterval(TimeInterval(lasts.components.seconds))
        write(Copy(words: secret.reveal(), options: [.localOnly: true, .expirationDate: end]))
    }
}
