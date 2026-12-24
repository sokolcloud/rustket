import Foundation
import Observation
import RustketCore

/// Gets a server's id and an address of that server.
typealias AssetFetch = @MainActor @Sendable (String, String) async throws -> Asset

/// What the app model tells the pictures of its accounts, whatever a picture is.
@MainActor
protocol AccountPictures: AnyObject {
    func connect(fetch: @escaping AssetFetch)
    /// Signed in, or online again: what failed for want of it is asked for again.
    func retry(_ server: String)
    /// Nothing of the last user stays.
    func drop(_ server: String)
    func changed(_ avatar: ChangedAvatar, of server: String)
    func scene(inFront: Bool)
    func close()
}

/// The avatars of all workspaces, in memory only. A viewer that asked is served, after failures too, until it
/// leaves. A download cannot be stopped: its answer is dropped when nobody may see it any more.
@MainActor
@Observable
public final class PictureLoader<Picture: Sendable> {
    public enum Shown: Sendable, Unprinted {
        case picture(Picture)
        /// The server's own letters, read in Rust: no decoder sees their SVG.
        case letter(LetterAvatar)
    }

    private struct Key: Hashable, Unprinted {
        let server, address: String
        let pixels: Int
    }

    private struct Wish: Unprinted {
        let key: Key
        let number: Int
        /// What the viewer shows stays with it when the cache is emptied.
        var shown: Shown?
    }

    private struct Kept: Unprinted {
        let shown: Shown
        let bytes: Int
        var used: Int
    }

    private struct Failure {
        let why: PictureFailure
        let attempts: Int
        /// Nil: not by itself.
        let until: ContinuousClock.Instant?
    }

    private final class Flight {}

    /// Grows when a picture has come or was forgotten: ask again.
    public private(set) var changes = 0

    @ObservationIgnored private let decode: @Sendable (Asset, Int) async -> Picture?
    @ObservationIgnored private let clock: ModelClock
    @ObservationIgnored private let limit: Int
    /// Nil once closed.
    @ObservationIgnored private var fetch: AssetFetch?
    @ObservationIgnored private var isInFront = true
    @ObservationIgnored private var wishes: [UUID: Wish] = [:]
    @ObservationIgnored private var kept: [Key: Kept] = [:]
    @ObservationIgnored private var failures: [Key: Failure] = [:]
    /// Those whose answer still counts.
    @ObservationIgnored private var flights: [Key: Flight] = [:]
    /// The downloads under way of each server, also those whose answer counts no more.
    @ObservationIgnored private var running: [String: Int] = [:]
    @ObservationIgnored private var steps = 0
    @ObservationIgnored private var waiting: (until: ContinuousClock.Instant, task: Task<Void, Never>)?

    /// Of one server: one that hangs does not hold up the others.
    private static var most: Int { 4 }

    /// `decode` makes a picture of at most so many pixels a side, off the main actor; nil: it cannot be shown.
    public convenience init(decode: @escaping @Sendable (Asset, Int) async -> Picture?) {
        self.init(clock: .system, decode: decode)
    }

    init(
        clock: ModelClock, limit: Int = 32 << 20, decode: @escaping @Sendable (Asset, Int) async -> Picture?
    ) {
        self.clock = clock
        self.limit = limit
        self.decode = decode
    }

    /// The picture for a viewer, if it is there; else it is fetched, until the viewer leaves or asks for
    /// another one. An empty address has none.
    public func ask(server: String, address: String, pixels: Int, for viewer: UUID) -> Shown? {
        guard fetch != nil, !address.isEmpty else {
            leave(viewer)
            return nil
        }
        let key = Key(server: server, address: address, pixels: pixels)
        let old = wishes[viewer].flatMap { $0.key == key ? $0 : nil }
        steps += 1
        kept[key]?.used = steps
        let shown = old?.shown ?? kept[key]?.shown
        wishes[viewer] = Wish(key: key, number: old?.number ?? steps, shown: shown)
        if shown == nil { start() }
        return shown
    }

    /// The viewer has gone. A picture that nobody waits for any more is not fetched, unless it is under way.
    public func leave(_ viewer: UUID) {
        guard wishes.removeValue(forKey: viewer) != nil else { return }
        // Another one may be due by now.
        start()
    }

    /// When the system wants memory. What is on screen stays.
    public func emptyCache() {
        kept = [:]
    }

    /// How much the cache holds.
    var bytes: Int { kept.values.reduce(0) { $0 + $1.bytes } }

    /// The oldest wishes first, as many at once as may be.
    private func start() {
        while let fetch, isInFront, let key = next() {
            let flight = Flight()
            flights[key] = flight
            running[key.server, default: 0] += 1
            Task { [weak self, decode] in
                let result = await Self.load(key, fetch, decode)
                self?.ended(key, flight, result)
            }
        }
        plan()
    }

    private func next() -> Key? {
        let now = clock.now()
        let open = wishes.values.filter { isOpen($0) && hasPlace($0.key) && isDue($0.key, now) }
        return open.min { $0.number < $1.number }?.key
    }

    private func isOpen(_ wish: Wish) -> Bool { wish.shown == nil && flights[wish.key] == nil }

    private func hasPlace(_ key: Key) -> Bool { running[key.server, default: 0] < Self.most }

    private func isDue(_ key: Key, _ now: ContinuousClock.Instant) -> Bool {
        guard let failure = failures[key] else { return true }
        return failure.until.map { $0 <= now } ?? false
    }

    private nonisolated static func load(
        _ key: Key, _ fetch: AssetFetch,
        _ decode: @Sendable (Asset, Int) async -> Picture?
    ) async -> Result<Shown, PictureFailure> {
        do {
            let asset = try await fetch(key.server, key.address)
            if let letter = asset.letter { return .success(.letter(letter)) }
            guard PictureRules.mayDecode(asset), let picture = await decode(asset, key.pixels) else {
                return .failure(.lasting)
            }
            return .success(.picture(picture))
        } catch {
            return .failure(PictureRules.failure(error))
        }
    }

    private func ended(_ key: Key, _ flight: Flight, _ result: Result<Shown, PictureFailure>) {
        running[key.server, default: 0] -= 1
        if flights[key] === flight {
            flights[key] = nil
            switch result {
            case .success(let shown):
                failures[key] = nil
                keep(shown, key)
                for (viewer, wish) in wishes where wish.key == key { wishes[viewer]?.shown = shown }
                changes += 1
            case .failure(let why):
                let attempts = (failures[key]?.attempts ?? 0) + 1
                let pause = PictureRules.pause(why, attempts: attempts)
                failures[key] = Failure(why: why, attempts: attempts, until: pause.map { clock.now() + $0 })
            }
        }
        start()
    }

    private func keep(_ shown: Shown, _ key: Key) {
        let size =
            switch shown {
            case .picture: 4 * key.pixels * key.pixels
            case .letter: 256
            }
        steps += 1
        kept[key] = Kept(shown: shown, bytes: size, used: steps)
        var bytes = bytes
        while bytes > limit, let oldest = kept.min(by: { $0.value.used < $1.value.used }) {
            bytes -= oldest.value.bytes
            kept[oldest.key] = nil
        }
    }

    /// Wakes up for the next picture whose pause ends.
    private func plan() {
        let next = fetch == nil || !isInFront ? nil : nextTry()
        guard next != waiting?.until else { return }
        waiting?.task.cancel()
        waiting = next.map { [clock] next in
            let task = Task { [weak self] in
                do { try await clock.wait(next) } catch { return }
                guard !Task.isCancelled else { return }
                self?.waiting = nil
                self?.start()
            }
            return (next, task)
        }
    }

    /// One that is due already waits for a free place, not for the clock.
    private func nextTry() -> ContinuousClock.Instant? {
        let now = clock.now()
        return wishes.values.filter(isOpen).compactMap { failures[$0.key]?.until }.filter { $0 > now }.min()
    }

    private func forget(_ isGone: (Key) -> Bool) {
        kept = kept.filter { !isGone($0.key) }
        failures = failures.filter { !isGone($0.key) }
        flights = flights.filter { !isGone($0.key) }
        for (viewer, wish) in wishes where isGone(wish.key) { wishes[viewer]?.shown = nil }
        changes += 1
        start()
    }
}

extension PictureLoader: AccountPictures {
    func connect(fetch: @escaping AssetFetch) {
        self.fetch = fetch
        start()
    }

    func retry(_ server: String) {
        failures = failures.filter { $0.key.server != server || $0.value.why == .lasting }
        start()
    }

    func drop(_ server: String) {
        forget { $0.server == server }
    }

    func changed(_ avatar: ChangedAvatar, of server: String) {
        forget { $0.server == server && avatar.has($0.address) }
    }

    /// Nothing new is fetched in the background, and the cache is emptied.
    func scene(inFront: Bool) {
        isInFront = inFront
        if !inFront { emptyCache() }
        start()
    }

    func close() {
        fetch = nil
        wishes = [:]
        kept = [:]
        failures = [:]
        flights = [:]
        plan()
    }
}

extension PictureLoader: CustomReflectable {
    /// `dump` would print the addresses.
    public nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
