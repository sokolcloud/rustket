/// The first of several values to come, for one who waits; the others count for nothing.
@MainActor
final class First<Value: Sendable> {
    private var value: Value?
    private var waiting: CheckedContinuation<Value, Never>?

    func come(_ value: Value) {
        guard self.value == nil else { return }
        self.value = value
        waiting?.resume(returning: value)
        waiting = nil
    }

    func came() async -> Value {
        if let value { return value }
        return await withCheckedContinuation { waiting = $0 }
    }
}
