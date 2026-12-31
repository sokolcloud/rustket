import RustketKit
import UIKit

/// The system's time for messages on their way: a background task for each start, apart from that of the suspension
/// (`BackgroundTime`).
@MainActor
final class SystemTime: SendingTime {
    /// The two calls of the system.
    struct Calls {
        var start: @MainActor (_ isOver: @escaping @MainActor @Sendable () -> Void) -> UIBackgroundTaskIdentifier
        var end: @MainActor (UIBackgroundTaskIdentifier) -> Void = { UIApplication.shared.endBackgroundTask($0) }
    }

    private let calls: Calls
    private var number = 0
    private var running: [Int: UIBackgroundTaskIdentifier] = [:]

    init(_ calls: Calls = Calls(name: "send")) { self.calls = calls }

    func start(_ isOver: @escaping @MainActor () -> Void) -> Int {
        number += 1
        let number = number
        let task = calls.start { [weak self] in
            isOver()
            // iOS ends an app that keeps a task whose time is over.
            self?.end(number)
        }
        if task != .invalid { running[number] = task }
        return number
    }

    func end(_ number: Int) {
        guard let task = running.removeValue(forKey: number) else { return }
        calls.end(task)
    }
}

extension SystemTime.Calls {
    /// Those of the system, under this name.
    init(name: String) {
        self.init(start: { UIApplication.shared.beginBackgroundTask(withName: name, expirationHandler: $0) })
    }
}
