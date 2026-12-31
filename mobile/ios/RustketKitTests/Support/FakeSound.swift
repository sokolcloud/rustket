import Foundation

@testable import RustketKit

/// Plays nothing and says what it was told.
@MainActor
final class FakeSound: SoundDriver {
    var told: @MainActor (SoundEvent) -> Void = { _ in }
    var position: Double = 0
    /// In order: "open /path", "play", "pause", "seek 3.0", "rest", "close".
    private(set) var calls: [String] = []
    private(set) var isPlaying = false
    var length: Double? = 80
    var plays = true
    var gate: Gate?

    func open(_ path: String, type: String?) async throws -> Double {
        calls.append("open \(path)")
        await gate?.pass()
        guard let length else { throw CocoaError(.fileReadCorruptFile) }
        return length
    }

    func play() -> Bool {
        calls.append("play")
        isPlaying = plays
        return plays
    }

    func pause() {
        calls.append("pause")
        isPlaying = false
    }

    func seek(to seconds: Double) {
        calls.append("seek \(seconds)")
        position = seconds
    }

    func rest() { calls.append("rest") }

    func close() {
        calls.append("close")
        (isPlaying, position) = (false, 0)
    }

    /// Since the last time.
    func take() -> [String] {
        defer { calls = [] }
        return calls
    }
}
