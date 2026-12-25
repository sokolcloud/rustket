@testable import RustketKit

/// The system's time for a send, counted.
@MainActor
final class FakeTime: SendingTime {
    private(set) var started = 0
    /// The numbers that ended, in order, also one that ended twice.
    private(set) var ended: [Int] = []
    private var running: [Int: @MainActor () -> Void] = [:]

    func start(_ isOver: @escaping @MainActor () -> Void) -> Int {
        started += 1
        running[started] = isOver
        return started
    }

    func end(_ number: Int) {
        ended.append(number)
        running[number] = nil
    }

    var isRunning: Bool { !running.isEmpty }

    /// The system takes it back. True: each was answered with its end.
    func takeBack() -> Bool {
        for isOver in running.values { isOver() }
        return running.isEmpty
    }
}
