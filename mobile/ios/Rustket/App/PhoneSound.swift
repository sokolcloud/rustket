import AVFoundation
import RustketKit
import UniformTypeIdentifiers

/// The phone's sound: the app has it only while something of it plays, as a player and so also with the ring switch off.
@MainActor
enum PhoneAudio {
    #if DEBUG
        /// For a test: whether the app has it.
        private(set) static var isTaken = false
    #endif
    /// Of the system. A test looks at what it is asked for.
    static var setActive: (Bool, AVAudioSession.SetActiveOptions) throws -> Void = {
        try AVAudioSession.sharedInstance().setActive($0, options: $1)
    }

    static func begins() {
        #if DEBUG
            isTaken = true
        #endif
        try? AVAudioSession.sharedInstance().setCategory(.playback, mode: .default)
        try? setActive(true, [])
    }

    /// The music of another app goes on.
    static func ends() {
        #if DEBUG
            isTaken = false
        #endif
        try? setActive(false, .notifyOthersOnDeactivation)
    }
}

/// Plays the sounds of messages from their files. It asks for no address.
@MainActor
final class PhoneSound: NSObject, SoundDriver, AVAudioPlayerDelegate {
    var told: @MainActor (SoundEvent) -> Void = { _ in }
    private var player: AVAudioPlayer?
    private var isTaken = false
    /// What is read counts only for the last one.
    private var number = 0
    /// The system cannot be told to stop reading: so many files it may read at once, whether or not somebody waits.
    private static let mostReads = 2
    private var reads = 0
    private let patience: Duration
    private let reader: Reader

    typealias Reader = @Sendable (_ path: String, _ type: String?) throws -> Read

    /// `patience`: so long a file may take to be read. `reader`: another one than the system for a test.
    init(patience: Duration = .seconds(10), reader: @escaping Reader = { try Read($0, $1) }) {
        (self.patience, self.reader) = (patience, reader)
        super.init()
        let center = NotificationCenter.default
        for name in [
            AVAudioSession.interruptionNotification, AVAudioSession.routeChangeNotification,
            AVAudioSession.mediaServicesWereResetNotification,
        ] {
            center.addObserver(self, selector: #selector(changed), name: name, object: nil)
        }
    }

    var position: Double { player?.currentTime ?? 0 }

    func open(_ path: String, type: String?) async throws -> Double {
        close()
        let number = number
        let new = try await read(path, type, number)
        guard number == self.number else { throw CancellationError() }
        player = new.player
        new.player.delegate = self
        return new.player.duration
    }

    /// On a thread of its own, since a file made for it takes the system hours: the app's other tasks go on.
    private func read(_ path: String, _ type: String?, _ number: Int) async throws -> Read {
        let end = ContinuousClock.now + patience
        while reads >= Self.mostReads, number == self.number {
            guard .now < end else { throw CocoaError(.fileReadUnknown) }
            try await Task.sleep(for: .milliseconds(50))
        }
        guard number == self.number else { throw CancellationError() }
        reads += 1
        return try await withCheckedThrowingContinuation { done in
            let answer = Answer(done)
            Thread.detachNewThread { [reader] in
                let read = Result {
                    guard SoundBoxes.areFew(path) else { throw CocoaError(.fileReadCorruptFile) }
                    return try reader(path, type)
                }
                Task { @MainActor in
                    self.reads -= 1
                    answer.comes(read)
                }
            }
            answer.wait = Task {
                do { try await Task.sleep(until: end) } catch { return }
                answer.comes(.failure(CocoaError(.fileReadUnknown)))
            }
        }
    }

    /// The first one counts.
    @MainActor
    private final class Answer {
        var wait: Task<Void, Never>?
        private var done: CheckedContinuation<Read, any Error>?

        init(_ done: CheckedContinuation<Read, any Error>) { self.done = done }

        func comes(_ read: Result<Read, any Error>) {
            wait?.cancel()
            done?.resume(with: read)
            done = nil
        }
    }

    /// Not on the main thread: a length may have to be counted over the whole file.
    struct Read: @unchecked Sendable {
        let player: AVAudioPlayer

        init(_ path: String, _ type: String?) throws {
            // The core's name for the file says nothing.
            let hint = type.flatMap { UTType(mimeType: $0) }?.identifier
            player = try AVAudioPlayer(contentsOf: URL(fileURLWithPath: path), fileTypeHint: hint)
            guard player.prepareToPlay() else { throw CocoaError(.fileReadCorruptFile) }
        }
    }

    func play() -> Bool {
        guard let player else { return false }
        if !isTaken {
            isTaken = true
            PhoneAudio.begins()
        }
        return player.play()
    }

    func pause() { player?.pause() }

    func seek(to seconds: Double) { player?.currentTime = seconds }

    func rest() {
        guard isTaken else { return }
        isTaken = false
        player?.pause()
        PhoneAudio.ends()
    }

    func close() {
        number += 1
        player?.stop()
        player = nil
        rest()
    }

    /// On any thread.
    @objc private nonisolated func changed(_ note: Notification) {
        let info = note.userInfo
        let event: SoundEvent?
        switch note.name {
        case AVAudioSession.interruptionNotification:
            let kind = info?[AVAudioSessionInterruptionTypeKey] as? UInt
            event = kind == AVAudioSession.InterruptionType.began.rawValue ? .held : nil
        case AVAudioSession.routeChangeNotification:
            let why = info?[AVAudioSessionRouteChangeReasonKey] as? UInt
            event = why == AVAudioSession.RouteChangeReason.oldDeviceUnavailable.rawValue ? .held : nil
        default: event = .broken
        }
        guard let event else { return }
        Task { @MainActor in if self.player != nil { self.told(event) } }
    }

    nonisolated func audioPlayerDidFinishPlaying(_ player: AVAudioPlayer, successfully flag: Bool) {
        tell(flag ? .ended : .broken, of: ObjectIdentifier(player))
    }

    nonisolated func audioPlayerDecodeErrorDidOccur(_ player: AVAudioPlayer, error: (any Error)?) {
        tell(.broken, of: ObjectIdentifier(player))
    }

    private nonisolated func tell(_ event: SoundEvent, of player: ObjectIdentifier) {
        Task { @MainActor in
            if let now = self.player, ObjectIdentifier(now) == player { self.told(event) }
        }
    }
}
