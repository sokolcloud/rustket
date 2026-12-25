import RustketCore

/// The composers of one account, one for each room, each with the room's line: a room's model ends when somebody
/// leaves the room, the text does not, nor what is on its way.
@MainActor
final class Composers {
    struct Desk: Unprinted {
        let composer: ComposerModel
        let line: OutLine
    }

    private var desks: [String: Desk] = [:]
    private var isInFront = true
    private let clock: ModelClock
    private let time: (any SendingTime)?
    private let log: @Sendable (String) -> Void

    init(
        clock: ModelClock = .system, time: (any SendingTime)? = nil, log: @escaping @Sendable (String) -> Void
    ) {
        self.clock = clock
        self.time = time
        self.log = log
    }

    /// The same one until `drop()`.
    func desk(_ rid: String) -> Desk {
        if let desk = desks[rid] { return desk }
        let desk = Desk(
            composer: ComposerModel(log: log), line: OutLine(clock: clock, time: time, isInFront: isInFront))
        desks[rid] = desk
        return desk
    }

    func of(_ rid: String) -> ComposerModel { desk(rid).composer }

    /// The app came to the front or went to the background.
    func scene(inFront: Bool) {
        isInFront = inFront
        for desk in desks.values { desk.line.scene(inFront: inFront) }
    }

    /// The texts go, and nothing goes out any more: whoever typed them is not signed in here any more, or the
    /// account ends.
    func drop() {
        let all = desks.values
        desks = [:]
        // The composers first: what the lines break off then brings no text back.
        for desk in all { desk.composer.drop() }
        for desk in all { desk.line.drop() }
    }
}

extension Composers: CustomReflectable {
    /// `dump` would print the rooms.
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
