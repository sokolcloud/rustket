import Foundation
import RustketCore

/// The place of one file in the sheet while the system still brings it. The handler that the system gives the file to
/// calls `take` itself, on whatever thread it runs: the file is gone soon after it returns. One of `take` and `fail`
/// counts, the first.
public final class FileSeat: Sendable, CustomReflectable {
    /// With the file's name, where one is known.
    typealias Came = @Sendable (Result<StagedFile, FileProblem>, String?) -> Void

    private let disk: any OutgoingDisk
    private let limit: UInt64
    private let came: Came
    private let moved: @Sendable (Double) -> Void
    private let state = State()

    private final class State: @unchecked Sendable {
        private let lock = NSLock()
        private var isTaken = false
        private var isStopped = false
        private var stop: (@Sendable () -> Void)?

        /// True only once.
        func takes() -> Bool {
            lock.withLock {
                defer { isTaken = true }
                return !isTaken
            }
        }

        var stopped: Bool { lock.withLock { isStopped } }

        /// False: it is stopped already.
        func add(_ stop: @escaping @Sendable () -> Void) -> Bool {
            lock.withLock {
                if !isStopped { self.stop = stop }
                return !isStopped
            }
        }

        func end() -> (@Sendable () -> Void)? {
            lock.withLock {
                defer { (isStopped, stop) = (true, nil) }
                return stop
            }
        }
    }

    init(
        _ disk: any OutgoingDisk, limit: UInt64, came: @escaping Came, moved: @escaping @Sendable (Double) -> Void
    ) {
        (self.disk, self.limit, self.came, self.moved) = (disk, limit, came, moved)
    }

    /// Returns once the file is ours. `name`: nil for the file's own.
    public func take(_ file: URL, name: String? = nil, type: String?) { take(.file(file), name, type) }

    public func take(_ data: Data, name: String? = nil, type: String?) { take(.data(data), name, type) }

    /// The system could not bring it. `name`: how it calls the file, if it says so.
    public func fail(name: String? = nil) {
        if state.takes() { came(.failure(.unreadable), name.map { CopyName.of($0, type: nil) }) }
    }

    /// How much of it the system has brought, 0 to 1.
    public func progress(_ share: Double) { if !state.stopped { moved(share) } }

    /// What ends the system's work once nobody wants the file any more, at once when that is so already.
    public func onStop(_ stop: @escaping @Sendable () -> Void) { if !state.add(stop) { stop() } }

    func end() { state.end()?() }

    private func take(_ origin: FileOrigin, _ name: String?, _ type: String?) {
        guard state.takes() else { return }
        guard !state.stopped else { return came(.failure(.unreadable), nil) }
        do {
            let file = try disk.take(origin, name: name, type: type, limit: limit)
            came(.success(file), file.name)
        } catch {
            came(.failure(error as? FileProblem ?? .unreadable), CopyName.of(name ?? origin.name, type: type))
        }
    }

    public var customMirror: Mirror { Mirror(self, children: [:]) }
}
