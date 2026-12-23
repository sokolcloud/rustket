/// Keeps what is on screen still while a finger is on it: a newer value waits until it is let go. What
/// is newer goes by arrival, not by comparing.
struct ListHold<Value>: Unprinted {
    private(set) var shown: Value
    private(set) var isHeld = false
    private var waiting: Value?

    init(_ value: Value) {
        shown = value
    }

    /// Whether `shown` changed.
    mutating func offer(_ value: Value) -> Bool {
        waiting = value
        return release()
    }

    /// Whether `shown` changed.
    mutating func hold(_ held: Bool) -> Bool {
        isHeld = held
        return release()
    }

    private mutating func release() -> Bool {
        guard !isHeld, let value = waiting else { return false }
        shown = value
        waiting = nil
        return true
    }
}
