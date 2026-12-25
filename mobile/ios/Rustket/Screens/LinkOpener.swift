import SwiftUI

/// The system's opener for the links of a room. A link that it has not answered for yet is not opened again: a second
/// quick tap would bring a second window.
@MainActor
final class LinkOpener {
    private var opening: Set<URL> = []

    /// `opens` answers whether there is an app for the link; `refused` is called when there is none.
    func open(
        _ link: URL, _ opens: (URL, @escaping (Bool) -> Void) -> Void, refused: @escaping @MainActor () -> Void
    ) {
        guard opening.insert(link).inserted else { return }
        opens(link) { isOpened in
            MainActor.assumeIsolated {
                self.opening.remove(link)
                if !isOpened { refused() }
            }
        }
    }
}

extension LinkOpener: CustomReflectable {
    /// `dump` would print the links.
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
