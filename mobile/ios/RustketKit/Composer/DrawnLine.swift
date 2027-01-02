import Observation
import RustketCore

/// What stands at the room's end as the page draws it. It follows the header that is drawn, but waits with what the
/// encryption alone changes and may take back at once: a field closes only after a while, and keys that load open no line
/// that was closed.
@MainActor
@Observable
final class DrawnLine {
    /// So long a field is held before it closes, and the keys load before that is said.
    static let patience = Duration.seconds(1)

    private(set) var line = ComposerLine.unknown
    /// The keys have been loading for a while, and the connection is there.
    private(set) var isLong = false
    /// The field that waits to close had no closed lock: none comes for that time.
    private(set) var isHeldOpen = false
    /// Of the header.
    private(set) var sending = SendEncryption.off

    @ObservationIgnored private(set) var header: RoomHeader?
    /// `line`, `sending` or `isHeldOpen` is another one.
    @ObservationIgnored var changed: @MainActor () -> Void = {}
    /// The line that the field gives way to, and when.
    @ObservationIgnored private var closing: (line: ComposerLine, at: ContinuousClock.Instant)?
    /// The closed line that stands there was the encryption's, other than for the password.
    @ObservationIgnored private var staysClosed = false
    /// Since when the keys load.
    @ObservationIgnored private var heldSince: ContinuousClock.Instant?
    /// Nil: the account is not online.
    @ObservationIgnored private var onlineSince: ContinuousClock.Instant?
    @ObservationIgnored private var wait: Task<Void, Never>?
    @ObservationIgnored private let clock: ModelClock

    init(clock: ModelClock, isOnline: Bool) {
        self.clock = clock
        onlineSince = isOnline ? clock.now() : nil
    }

    func online(_ on: Bool) {
        guard on != (onlineSince != nil) else { return }
        onlineSince = on ? clock.now() : nil
        looksAndTells()
    }

    func follow(_ header: RoomHeader) {
        self.header = header
        let old = (line, sending, isHeldOpen)
        if sending != header.encryption.sending { sending = header.encryption.sending }
        let next = ComposerLine.of(header)
        if next == .held {
            closing = nil
            if isHeldOpen { isHeldOpen = false }
            if !keepsWithoutKeys {
                if heldSince == nil { heldSince = clock.now() }
                shows(.held)
            }
        } else if line == .field || line == .held, ComposerLine.isClosedByKeys(header) {
            if line == .field, isHeldOpen != (old.1 != .encrypted) { isHeldOpen.toggle() }
            closing = (next, closing?.at ?? clock.now() + Self.patience)
            staysClosed = header.send != .encryptionRequired(block: .locked)
            shows(.held)
        } else {
            (closing, heldSince) = (nil, nil)
            if isHeldOpen { isHeldOpen = false }
            staysClosed =
                ComposerLine.isClosedByKeys(header) && header.send != .encryptionRequired(block: .locked)
            shows(next)
        }
        look()
        if old != (line, sending, isHeldOpen) { changed() }
    }

    /// Nobody can write there, and keys that load change nothing about it so far.
    private var keepsWithoutKeys: Bool {
        switch line {
        // It asks of a room that is not encrypted. In one that is again, its yes would do nothing.
        case .question: header?.encryption.encrypted != true
        case .closed: staysClosed
        case .unknown, .field, .held: false
        }
    }

    private func shows(_ next: ComposerLine) { if line != next { line = next } }

    private func look() {
        wait?.cancel()
        wait = nil
        let now = clock.now()
        if let end = closing, now >= end.at {
            (closing, heldSince) = (nil, nil)
            shows(end.line)
        }
        var since: ContinuousClock.Instant?
        if let heldSince, let onlineSince, line == .held { since = max(heldSince, onlineSince) + Self.patience }
        let isLong = since.map { now >= $0 } ?? false
        if self.isLong != isLong { self.isLong = isLong }
        guard let next = [closing?.at, isLong ? nil : since].compactMap(\.self).min() else { return }
        wait = Task { [weak self, clock] in
            do { try await clock.wait(next) } catch { return }
            guard let self, !Task.isCancelled else { return }
            looksAndTells()
        }
    }

    private func looksAndTells() {
        let old = line
        look()
        if old != line { changed() }
    }
}

extension DrawnLine: CustomReflectable {
    /// `dump` would print the header.
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
