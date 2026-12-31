import Foundation
import Observation
import RustketCore

/// What happens to a sound without the person's doing.
public enum SoundEvent: Hashable, CaseIterable, Sendable {
    case ended
    /// It cannot go on.
    case broken
    /// A call has come, or the headphones have gone.
    case held
}

/// Plays one sound of the phone at a time.
@MainActor
public protocol SoundDriver: AnyObject {
    /// Of the sound that is open.
    var told: @MainActor (SoundEvent) -> Void { get set }
    /// In seconds.
    var position: Double { get }

    /// Reads a file in place of the last one. Its length in seconds, whatever it says; an error: it is no sound that the
    /// phone knows, or `close()` came meanwhile. `type`: the server's.
    func open(_ path: String, type: String?) async throws -> Double
    /// False: it does not play now.
    func play() -> Bool
    func pause()
    func seek(to seconds: Double)
    /// Other apps can go on with their sounds.
    func rest()
    /// Lets go of the file too.
    func close()
}

/// The one sound that the app plays, of whichever room.
@MainActor
@Observable
public final class SoundModel {
    public enum Phase: Hashable, CaseIterable, Sendable {
        case loading, playing, paused
        /// The phone does not play it.
        case failed
    }

    /// Whose sound it is.
    struct Track: Equatable, Unprinted {
        /// The account's files, and those of one page.
        let account: UUID
        let page: UUID
        var place: FilePlace
    }

    private(set) var track: Track?
    private(set) var phase = Phase.loading
    /// In seconds; nil: the file does not say one that can be believed.
    private(set) var length: Double?
    /// Grows with each step that is not of the sound itself.
    private var steps = 0

    @ObservationIgnored private let driver: (any SoundDriver)?
    /// What is opened counts only for the last one.
    @ObservationIgnored private var number = 0

    /// Without a driver nothing can be played.
    init(_ driver: (any SoundDriver)?) {
        self.driver = driver
        driver?.told = { [weak self] in self?.happened($0) }
    }

    /// Of one that has failed.
    public nonisolated static let words = L10n.mobile_audio_unplayable

    /// More than this is no length of a sound.
    nonisolated static let longest: Double = 7 * 24 * 3600

    /// Nil: it is another one's, or there is none.
    func phase(of track: Track) -> Phase? { self.track == track ? phase : nil }

    /// Between nothing and its length. Whoever shows a sound that plays asks again and again.
    var position: Double {
        _ = steps
        guard let driver, phase == .playing || phase == .paused else { return 0 }
        let now = driver.position
        return now.isFinite ? min(max(now, 0), length ?? .greatestFiniteMagnitude) : 0
    }

    /// In place of whatever plays. `failed`: the phone does not play it.
    func start(_ track: Track, _ file: LocalFile, failed: @escaping @MainActor () -> Void) {
        stop()
        self.track = track
        let number = number
        Task { [weak self, driver] in
            let length = try? await driver?.open(file.path, type: file.type)
            guard let self, self.number == number else { return }
            guard let length else {
                breaks()
                return failed()
            }
            self.length = length.isFinite && length > 0 && length <= Self.longest ? length : nil
            plays()
        }
    }

    /// One that was opened is no broken one: during a call the phone plays nothing. A tap tries again.
    private func plays() {
        if driver?.play() == true {
            phase = .playing
        } else {
            phase = .paused
            driver?.rest()
        }
    }

    /// A tap on this one. False: it is to be started.
    func toggle(_ track: Track) -> Bool {
        guard self.track == track else { return false }
        switch phase {
        case .loading: stop()
        case .playing:
            driver?.pause()
            phase = .paused
        case .paused: plays()
        case .failed: return false
        }
        return true
    }

    func seek(_ track: Track, to seconds: Double) {
        guard self.track == track, phase == .playing || phase == .paused, let length, seconds.isFinite else { return }
        // At its very end it would be over under the finger.
        driver?.seek(to: min(max(seconds, 0), max(0, length - 0.1)))
        steps += 1
    }

    /// The app goes to the background, or the phone needs the sound itself: it does not go on by itself.
    func hold() {
        switch phase {
        case .loading: stop()
        case .playing:
            driver?.pause()
            phase = .paused
            driver?.rest()
        case .paused: driver?.rest()
        case .failed: break
        }
    }

    func stop() {
        number += 1
        guard track != nil else { return }
        (track, length, phase) = (nil, nil, .loading)
        driver?.close()
    }

    func stop(page: UUID) { if track?.page == page { stop() } }

    func stop(account: UUID) { if track?.account == account { stop() } }

    /// Its message has another number for it now.
    func moves(to number: Int) {
        guard let place = track?.place, place.number != number else { return }
        track?.place = FilePlace(message: place.message, number: number)
    }

    private func breaks() {
        number += 1
        (length, phase) = (nil, .failed)
        driver?.close()
    }

    private func happened(_ event: SoundEvent) {
        guard track != nil, phase == .playing || phase == .paused else { return }
        switch event {
        case .ended:
            phase = .paused
            driver?.seek(to: 0)
            steps += 1
            driver?.rest()
        case .broken: breaks()
        case .held: hold()
        }
    }
}

extension SoundModel: CustomReflectable {
    public nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}

/// The times of a sound.
public enum SoundTimes {
    /// "1:05", "1:02:03".
    public static func digits(_ seconds: Double) -> String {
        let all = whole(seconds)
        let (hours, minutes, rest) = (all / 3600, all / 60 % 60, all % 60)
        func two(_ number: Int) -> String { number < 10 ? "0\(number)" : "\(number)" }
        return hours > 0 ? "\(hours):\(two(minutes)):\(two(rest))" : "\(minutes):\(two(rest))"
    }

    /// "0:05 of 1:20"; without a length only the first.
    public static func shown(_ position: Double, of length: Double?) -> LocalizedText? {
        length.map { L10n.mobile_audio_time(length: digits($0), position: digits(position)) }
    }

    /// "1 minute, 5 seconds", for the ear.
    public static func words(_ seconds: Double, in texts: Texts) -> String {
        Duration.seconds(whole(seconds)).formatted(
            .units(allowed: [.hours, .minutes, .seconds], width: .wide)
                .locale(Locale(identifier: texts.language.rawValue)))
    }

    /// Of one step of VoiceOver.
    public static func step(_ length: Double) -> Double { max(1, length / 10) }

    private static func whole(_ seconds: Double) -> Int {
        seconds.isFinite ? Int(min(max(seconds, 0), SoundModel.longest)) : 0
    }
}
