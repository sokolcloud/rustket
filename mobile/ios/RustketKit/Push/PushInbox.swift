import Foundation

/// The one place where a tapped notification waits until there is an app model to open it: the core may not have been
/// made yet. The newest wins.
@MainActor
public final class PushInbox {
    private var open: (@MainActor (DeliveredPush) -> Void)?
    private var waiting: DeliveredPush?
    /// Of the last tap. A repeated push has the same identifier and a later date: its tap is another one.
    private var last: (id: String, date: Date)?

    public init() {}

    /// Takes the place of an earlier one. What waits is handed over before this returns.
    public func connect(_ open: @escaping @MainActor (DeliveredPush) -> Void) {
        self.open = open
        guard let tap = waiting else { return }
        waiting = nil
        open(tap)
    }

    /// Nothing for a second report of the same tap.
    public func take(_ tap: DeliveredPush) {
        if let last, last == (tap.id, tap.date) { return }
        last = (tap.id, tap.date)
        if let open { open(tap) } else { waiting = tap }
    }
}

extension PushInbox: CustomReflectable {
    public nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
