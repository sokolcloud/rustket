import Foundation

/// When a room's handle may be detached. The core refuses what is asked after that, and the task that makes a call need
/// not have run by then: a handle with a change on its way is detached once the change has been answered.
final class HeldDetach: @unchecked Sendable {
    private let lock = NSLock()
    private var changes = 0
    private var isAsked = false

    /// Before the task that asks is made.
    func beginChange() { lock.withLock { changes += 1 } }

    /// True: the handle is to be detached now.
    func endChange() -> Bool {
        lock.withLock {
            changes -= 1
            return isAsked && changes == 0
        }
    }

    /// The same; false: it follows with the end of the last change.
    func detach() -> Bool {
        lock.withLock {
            isAsked = true
            return changes == 0
        }
    }
}
