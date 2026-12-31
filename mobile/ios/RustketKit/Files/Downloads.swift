import Foundation
import Observation
import RustketCore

/// A file that the core has written. It stays the core's: it is read or copied, never changed, moved or kept in mind
/// beyond the process, and the core may delete it.
public struct LocalFile: Equatable, Sendable, Unprinted {
    public let path: String
    /// The server's, lower case and without parameters.
    public let type: String?
    public let bytes: UInt64

    init(path: String, type: String?, bytes: UInt64) {
        self.path = path
        self.type = FileTypes.clean(type)
        self.bytes = bytes
    }
}

/// Why a file was not loaded.
public struct DownloadFailure: Equatable, Sendable, Unprinted {
    public let text: LocalizedText
    /// Another try can end otherwise.
    public let mayPass: Bool

    init(_ error: any Error) {
        switch error as? FfiError {
        case .Refused(let refusal)?:
            switch refusal {
            case .fileTooLarge, .fileHashMismatch, .fileKeyMissing, .imageTooLarge: text = Sentences.text(error)
            default: text = L10n.room_render_download_failed(error: Sentences.inRoom(error))
            }
            // Its address can be another one by then.
            mayPass = refusal == .fileKeyMissing
        case .Storage?:
            text = Sentences.text(error)
            mayPass = true
        case .NotSignedIn?, .AccountStopped?, .CleartextNotAllowed?, .InvalidArgument?, .InvalidUrl?:
            text = L10n.room_render_download_failed(error: Sentences.inRoom(error))
            mayPass = false
        default:
            text = L10n.room_render_download_failed(error: Sentences.inRoom(error))
            mayPass = true
        }
    }
}

public enum DownloadState: Equatable, Sendable, Unprinted {
    case idle
    /// `total`: nil when the server did not say it.
    case running(done: UInt64, total: UInt64?)
    case there(LocalFile)
    case failed(DownloadFailure)
}

/// Hears of one download on a thread of the core.
final class DownloadEar: TransferListener, @unchecked Sendable {
    typealias Word = (done: UInt64, total: UInt64?)

    private let lock = NSLock()
    private var isCancelled = false
    private var newest: Word?
    private let tell: @MainActor @Sendable (UInt64, UInt64?) -> Void
    private let hop: @Sendable (@escaping @MainActor @Sendable () -> Void) -> Void

    init(
        hop: @escaping @Sendable (@escaping @MainActor @Sendable () -> Void) -> Void = { work in
            Task { @MainActor in work() }
        }, tell: @escaping @MainActor @Sendable (UInt64, UInt64?) -> Void
    ) {
        self.hop = hop
        self.tell = tell
    }

    /// The core stops at its next word, also when it has not said one yet.
    func cancel() { lock.withLock { isCancelled = true } }

    /// One hop at most is on its way: what comes meanwhile goes with it.
    func onProgress(done: UInt64, total: UInt64?) throws {
        let (stops, hops) = lock.withLock {
            defer { newest = (done, total) }
            return (isCancelled, newest == nil)
        }
        if stops { throw FfiError.Cancelled }
        guard hops else { return }
        hop { [self] in
            let word = lock.withLock {
                defer { newest = nil }
                return newest
            }
            if let word { tell(word.done, word.total) }
        }
    }
}

extension DownloadEar: CustomReflectable {
    var customMirror: Mirror { Mirror(self, children: [:]) }
}

/// The downloads of one account: one for each address, whoever asks for it, with one state for all of them. One goes on
/// when its page has gone. One that failed begins again only when it is asked for.
@MainActor
public final class Downloads {
    /// The address that the message has now, for one whose key is gone.
    typealias Fresh = @MainActor () -> MessageFile?

    @MainActor
    fileprivate final class Run {
        /// Only the viewer wants it, who can give it up.
        var isLoose: Bool
        let most: UInt64?
        /// Somebody wants it whatever its size since it has begun with a limit.
        var isWantedWhole = false
        let fresh: Fresh?
        var ear: DownloadEar?
        var newest: DownloadEar.Word?
        var drawnAt: ContinuousClock.Instant?
        var pause: Task<Void, Never>?

        init(isLoose: Bool, most: UInt64?, fresh: Fresh?) {
            self.isLoose = isLoose
            self.most = most
            self.fresh = fresh
        }
    }

    /// Whoever reads its state is drawn anew with this download and with no other.
    @MainActor
    @Observable
    fileprivate final class Entry {
        var state = DownloadState.idle
        /// It was given up for its size by whoever had a limit.
        var isOverLimit = false
        /// A session has ended, and the address has another entry now.
        var isOld = false
        @ObservationIgnored var run: Run?
    }

    /// Between two words that are drawn.
    static let pause = Duration.milliseconds(100)
    /// The core refuses a longer name.
    private static let longestName = 4096
    /// Of one that a row draws, as the core's own limit for a picture.
    private static let mostOfRow: UInt64 = 8 << 20

    private let tracker: CallTracker
    private let clock: ModelClock
    private let disk: any FileDisk
    private let log: @Sendable (String) -> Void
    /// Nil once closed.
    private var calls: (any AccountCalls)?
    private var entries: [String: Entry] = [:]
    /// Called with the address of each that has ended.
    private var watchers: [UUID: @MainActor (String) -> Void] = [:]

    init(
        calls: any AccountCalls, tracker: CallTracker, clock: ModelClock = .system, disk: any FileDisk,
        log: @escaping @Sendable (String) -> Void
    ) {
        self.calls = calls
        self.tracker = tracker
        self.clock = clock
        self.disk = disk
        self.log = log
    }

    public func state(of file: MessageFile) -> DownloadState {
        guard file.hasAddress else { return .idle }
        let entry = entry(file.address)
        // Read, so that who shows it reads the next one after `drop`.
        _ = entry.isOld
        return entry.state
    }

    /// It is larger than what the viewer loads by itself.
    func isOverLimit(_ file: MessageFile) -> Bool { file.hasAddress && entry(file.address).isOverLimit }

    /// The file is there now. One that the core has deleted meanwhile is not, and begins again when it is asked for.
    func isThere(_ file: MessageFile) -> Bool {
        if case .there(let local) = state(of: file) { disk.isThere(local.path) } else { false }
    }

    /// By a person, whatever its size. Nothing when it is there or under way.
    func start(_ file: MessageFile, fresh: Fresh? = nil) {
        begin(file, Run(isLoose: false, most: nil, fresh: fresh))
    }

    /// For the viewer: at most so many bytes, and only until `giveUp`, unless a person has asked for it.
    func look(_ file: MessageFile, most: UInt64, fresh: Fresh? = nil) {
        guard !isOverLimit(file) else { return }
        begin(file, Run(isLoose: true, most: most, fresh: fresh))
    }

    func giveUp(_ file: MessageFile) {
        if entries[file.address]?.run?.isLoose == true { cancel(file) }
    }

    /// Without a word. What comes of it afterwards is thrown away.
    public func cancel(_ file: MessageFile) {
        guard let entry = entries[file.address], entry.run != nil else { return }
        stop(entry)
        told(file.address)
    }

    /// Nothing of the last user stays.
    func drop() {
        let old = entries
        entries = [:]
        for (address, entry) in old {
            stop(entry)
            if entry.state != .idle { entry.state = .idle }
            entry.isOld = true
            told(address)
        }
    }

    func close() {
        watchers = [:]
        drop()
        calls = nil
    }

    func watch(_ id: UUID, _ told: (@MainActor (String) -> Void)?) { watchers[id] = told }

    private func told(_ address: String) { for told in watchers.values { told(address) } }

    private func entry(_ address: String) -> Entry {
        if let entry = entries[address] { return entry }
        let entry = Entry()
        if calls != nil { entries[address] = entry }
        return entry
    }

    private func stop(_ entry: Entry) {
        guard let run = entry.run else { return }
        run.ear?.cancel()
        run.pause?.cancel()
        entry.run = nil
        entry.state = .idle
    }

    private func begin(_ file: MessageFile, _ run: Run) {
        guard let calls, file.hasAddress else { return }
        let entry = entry(file.address)
        if let old = entry.run {
            if !run.isLoose { (old.isLoose, old.isWantedWhole) = (false, true) }
            return
        }
        guard !isThere(file) else { return }
        let ear = DownloadEar { [weak self, weak entry, weak run] done, total in
            guard let self, let entry, let run, entry.run === run else { return }
            run.newest = (done, total)
            hears(entry, run)
        }
        run.ear = ear
        entry.run = run
        entry.isOverLimit = false
        entry.state = .running(done: 0, total: nil)
        let name = Self.asked(file.name)
        Task { [weak self, tracker, address = file.address, most = run.most] in
            let end: Result<DownloadedFile, any Error>
            do {
                end = .success(
                    try await tracker.run {
                        try await calls.download(address, name: name, maxBytes: most, listener: ear)
                    })
            } catch {
                end = .failure(error)
            }
            self?.ended(file, entry, run, end)
        }
    }

    /// The name is a part of where the core keeps the file: the same one finds it again.
    private static func asked(_ name: String?) -> String? {
        name.flatMap { $0.utf8.count > longestName ? nil : $0 }
    }

    /// The bytes of a small file for a row, which has no state here. The core keeps the file, and answers the next one
    /// who asks for it from the disk.
    func asset(_ address: String, name: String?) async throws -> Asset {
        guard let calls else { throw FfiError.AccountStopped }
        let ear = DownloadEar { _, _ in }
        let file = try await tracker.run {
            try await calls.download(
                address, name: Self.asked(name), maxBytes: Self.mostOfRow, listener: ear)
        }
        guard let bytes = await disk.whole(file.path) else { throw FfiError.Storage(failure: .other) }
        return Asset(bytes: bytes, contentType: file.contentType, letter: nil)
    }

    /// Draws the newest word, or does so once the pause after the last one is over.
    private func hears(_ entry: Entry, _ run: Run) {
        guard run.pause == nil else { return }
        guard let last = run.drawnAt, last + Self.pause > clock.now() else { return draw(entry, run) }
        run.pause = Task { [weak self, weak entry, weak run, clock] in
            do { try await clock.wait(last + Self.pause) } catch { return }
            guard let self, let entry, let run, entry.run === run else { return }
            run.pause = nil
            draw(entry, run)
        }
    }

    private func draw(_ entry: Entry, _ run: Run) {
        guard let word = run.newest else { return }
        run.drawnAt = clock.now()
        let next = DownloadState.running(done: word.done, total: word.total)
        if entry.state != next { entry.state = next }
    }

    private func ended(_ file: MessageFile, _ entry: Entry, _ run: Run, _ end: Result<DownloadedFile, any Error>) {
        guard entry.run === run else { return }
        entry.run = nil
        run.pause?.cancel()
        switch end {
        case .success(let file):
            entry.state = .there(LocalFile(path: file.path, type: file.contentType, bytes: file.size))
        case .failure(let error): failed(file, entry, run, error)
        }
        told(file.address)
    }

    private func failed(_ file: MessageFile, _ entry: Entry, _ run: Run, _ error: any Error) {
        switch error as? FfiError {
        case .Cancelled?: entry.state = .idle
        case .Refused(.fileTooLarge)? where run.most != nil:
            // The limit is the viewer's: for the row it was not begun.
            entry.state = .idle
            entry.isOverLimit = true
            if run.isWantedWhole { start(file, fresh: run.fresh) }
        case .Refused(.fileKeyMissing)?:
            // The second try takes no other one.
            if let next = run.fresh?(), next.hasAddress, next.address != file.address {
                entry.state = .idle
                begin(next, Run(isLoose: run.isLoose, most: run.most, fresh: nil))
            } else {
                fails(entry, error)
            }
        default: fails(entry, error)
        }
    }

    private func fails(_ entry: Entry, _ error: any Error) {
        log("file not loaded: \(ErrorName.of(error))")
        entry.state = .failed(DownloadFailure(error))
    }
}

extension Downloads: CustomReflectable {
    /// `dump` would print the addresses.
    public nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
