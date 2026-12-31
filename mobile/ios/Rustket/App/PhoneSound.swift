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

    static func begins() {
        #if DEBUG
            isTaken = true
        #endif
        let session = AVAudioSession.sharedInstance()
        try? session.setCategory(.playback, mode: .default)
        try? session.setActive(true)
    }

    /// The music of another app goes on.
    static func ends() {
        #if DEBUG
            isTaken = false
        #endif
        try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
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

    override init() {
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
        let new = try await Task.detached { try Read(path, type) }.value
        guard number == self.number else { throw CancellationError() }
        player = new.player
        new.player.delegate = self
        return new.player.duration
    }

    /// Away from the main thread: a length may have to be counted over the whole file.
    private struct Read: @unchecked Sendable {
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
