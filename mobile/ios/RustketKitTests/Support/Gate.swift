import Foundation

/// Holds whoever passes until it is opened, from any thread; then it stays open.
final class Gate: @unchecked Sendable {
    private let lock = NSLock()
    private var isOpen = false
    private var waiting: [CheckedContinuation<Void, Never>] = []

    func pass() async {
        await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
            let through: Bool = lock.withLock {
                if !isOpen { waiting.append(continuation) }
                return isOpen
            }
            if through { continuation.resume() }
        }
    }

    func open() {
        let ready: [CheckedContinuation<Void, Never>] = lock.withLock {
            isOpen = true
            defer { waiting = [] }
            return waiting
        }
        for continuation in ready {
            continuation.resume()
        }
    }
}
