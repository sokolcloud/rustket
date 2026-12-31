import RustketKit
import UIKit

/// What is asked of the app's model about files on their way.
@MainActor
protocol UploadsUnderWay: AnyObject {
    var hasUploads: Bool { get }
    /// Returns also when its task is cancelled.
    func uploadsAreOver() async
}

extension AppModel: UploadsUnderWay {}

/// The system's time for files on their way: one background task from the way out until they are over, the system takes
/// the time back, or the app is in front again. Nothing has failed when it ends: the core goes on at the return.
@MainActor
final class UploadTime {
    private let calls: SystemTime.Calls
    private var task = UIBackgroundTaskIdentifier.invalid
    private var waiting: Task<Void, Never>?
    /// Another one after each way out: the end of an older time ends no newer one.
    private var number = 0

    init(_ calls: SystemTime.Calls = SystemTime.Calls(name: "uploads")) { self.calls = calls }

    func away(_ uploads: any UploadsUnderWay) {
        guard task == .invalid, uploads.hasUploads else { return }
        number += 1
        let number = number
        task = calls.start { [weak self] in self?.end(number) }
        guard task != .invalid else { return }
        waiting = Task { [weak self, weak uploads] in
            await uploads?.uploadsAreOver()
            self?.end(number)
        }
    }

    func back() { end(number) }

    private func end(_ number: Int) {
        guard number == self.number, task != .invalid else { return }
        let old = task
        task = .invalid
        waiting?.cancel()
        waiting = nil
        calls.end(old)
    }
}
