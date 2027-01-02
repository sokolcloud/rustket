import Foundation
import Observation
import RustketCore

/// Gets a server's id and an address of that server.
typealias AssetFetch = @MainActor @Sendable (String, String) async throws -> Asset

/// The same for a file that a row draws as it is.
typealias WholeFetch = @MainActor @Sendable (String, String, WholeFile) async throws -> Asset

/// What the app model tells the pictures of its accounts, whatever a picture is.
@MainActor
protocol AccountPictures: AnyObject {
    /// `whole`: nil, and `fetch` has these too.
    func connect(whole: WholeFetch?, fetch: @escaping AssetFetch)
    /// Signed in, or online again: what failed for want of it is asked for again.
    func retry(_ server: String)
    /// Nothing of the last user stays.
    func drop(_ server: String)
    func changed(_ avatar: ChangedAvatar, of server: String)
    func scene(inFront: Bool)
    func close()
}

/// What is not the same for avatars, the pictures of messages and the server's own emoji.
public struct PictureKind<Picture: Sendable>: Sendable {
    typealias Decode = @Sendable (Asset, Int) async -> Picture?

    /// Makes a picture for a place of so many pixels, off the main actor; nil: it cannot be shown.
    let decode: Decode
    /// The memory of one that was made for so many pixels.
    let size: @Sendable (Picture, Int) -> Int
    /// The most memory of all that are kept.
    let limit: Int
    /// The server's own letters are drawn. Else they are a file like others, which a member can send too.
    let takesLetters: Bool
    /// What failed is asked for again after a pause. Else only when the account is reachable again or a person asks.
    let triesByItself: Bool

    /// Squares.
    public static func avatars(decode: @escaping @Sendable (Asset, Int) async -> Picture?) -> PictureKind {
        avatars(limit: 32 << 20, decode: decode)
    }

    static func avatars(limit: Int, decode: @escaping Decode) -> PictureKind {
        PictureKind(
            decode: decode, size: { 4 * $1 * $1 }, limit: limit, takesLetters: true, triesByItself: true)
    }

    /// Of any shape: `size` says what one takes.
    public static func messages(
        size: @escaping @Sendable (Picture) -> Int, decode: @escaping @Sendable (Asset, Int) async -> Picture?
    ) -> PictureKind {
        messages(limit: 64 << 20, size: size, decode: decode)
    }

    static func messages(
        limit: Int, size: @escaping @Sendable (Picture) -> Int, decode: @escaping Decode
    ) -> PictureKind {
        PictureKind(
            decode: decode, size: { picture, _ in size(picture) }, limit: limit, takesLetters: false,
            triesByItself: false)
    }

    /// The server's own emoji: as pictures of messages, with a small memory.
    public static func emoji(
        size: @escaping @Sendable (Picture) -> Int, decode: @escaping @Sendable (Asset, Int) async -> Picture?
    ) -> PictureKind {
        messages(limit: 8 << 20, size: size, decode: decode)
    }
}

/// The pictures of one kind of all workspaces, in memory only. A viewer that asked is served until it leaves.
/// A download cannot be stopped: its answer is dropped when nobody may see it any more.
@MainActor
@Observable
public final class PictureLoader<Picture: Sendable> {
    public enum Shown: Sendable, Unprinted {
        case picture(Picture)
        /// The server's own letters, read in Rust: no decoder sees their SVG.
        case letter(LetterAvatar)
    }

    /// What a viewer sees that wants to know why there is no picture.
    public enum Look: Sendable, Unprinted {
        case loading
        case there(Shown)
        /// It may pass, but not by itself for every kind: `again`.
        case failed
        /// What came can never be shown, and is not asked for again.
        case never

        public var shown: PictureShown {
            switch self {
            case .loading: return .loading
            case .there: return .bitmap
            case .failed: return .failed
            case .never: return .file
            }
        }
    }

    private struct Key: Hashable, Unprinted {
        let server, address: String
        let whole: WholeFile?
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

    private final class Flight {
        /// How often its server was reachable again before.
        let returns: Int

        init(_ returns: Int) { self.returns = returns }
    }

    /// Grows when a picture has come or was forgotten: ask again.
    public private(set) var changes = 0

    @ObservationIgnored private let kind: PictureKind<Picture>
    @ObservationIgnored private let clock: ModelClock
    /// Nil once closed.
    @ObservationIgnored private var fetch: AssetFetch?
    @ObservationIgnored private var fetchWhole: WholeFetch?
    @ObservationIgnored private var isInFront = true
    @ObservationIgnored private var wishes: [UUID: Wish] = [:]
    /// Of the viewers that want to hear of each change of their picture.
    @ObservationIgnored private var listeners: [UUID: (Look) -> Void] = [:]
    @ObservationIgnored private var kept: [Key: Kept] = [:]
    @ObservationIgnored private var failures: [Key: Failure] = [:]
    /// Those whose answer still counts.
    @ObservationIgnored private var flights: [Key: Flight] = [:]
    /// The downloads under way of each server, also those whose answer counts no more.
    @ObservationIgnored private var running: [String: Int] = [:]
    /// How often each server was reachable again.
    @ObservationIgnored private var returns: [String: Int] = [:]
    @ObservationIgnored private var steps = 0
    @ObservationIgnored private var waiting: (until: ContinuousClock.Instant, task: Task<Void, Never>)?

    /// Of one server: one that hangs does not hold up the others.
    private static var most: Int { 4 }

    public convenience init(_ kind: PictureKind<Picture>) { self.init(clock: .system, kind) }

    /// Of avatars.
    public convenience init(decode: @escaping @Sendable (Asset, Int) async -> Picture?) {
        self.init(.avatars(decode: decode))
    }

    convenience init(
        clock: ModelClock, limit: Int = 32 << 20, decode: @escaping @Sendable (Asset, Int) async -> Picture?
    ) {
        self.init(clock: clock, .avatars(limit: limit, decode: decode))
    }

    init(clock: ModelClock, _ kind: PictureKind<Picture>) {
        self.clock = clock
        self.kind = kind
    }

    /// The picture for a viewer, if it is there; else it is fetched, until the viewer leaves or asks for
    /// another one. An empty address has none.
    public func ask(
        server: String, address: String, whole: WholeFile? = nil, pixels: Int, for viewer: UUID
    ) -> Shown? {
        guard fetch != nil, !address.isEmpty else {
            leave(viewer)
            return nil
        }
        let key = Key(server: server, address: address, whole: whole, pixels: pixels)
        let old = wishes[viewer].flatMap { $0.key == key ? $0 : nil }
        steps += 1
        kept[key]?.used = steps
        let shown = old?.shown ?? kept[key]?.shown
        wishes[viewer] = Wish(key: key, number: old?.number ?? steps, shown: shown)
        if shown == nil { start() }
        return shown
    }

    /// As `ask`. `told` hears of each change of this picture until the viewer leaves.
    func look(
        server: String, address: String, whole: WholeFile? = nil, pixels: Int, for viewer: UUID,
        told: @escaping (Look) -> Void
    ) -> Look {
        _ = ask(server: server, address: address, whole: whole, pixels: pixels, for: viewer)
        guard let wish = wishes[viewer] else { return .loading }
        listeners[viewer] = told
        return look(wish)
    }

    private func look(_ wish: Wish) -> Look {
        if let shown = wish.shown { return .there(shown) }
        return switch failures[wish.key]?.why {
        case nil: .loading
        case .passing, .final: .failed
        case .lasting: .never
        }
    }

    private func tell(_ isMeant: (Key) -> Bool) {
        for (viewer, wish) in wishes where isMeant(wish.key) { listeners[viewer]?(look(wish)) }
    }

    /// Asks at once for the picture of this viewer that failed, unless it can never be shown.
    func again(_ viewer: UUID) {
        guard let key = wishes[viewer]?.key, let failure = failures[key], failure.why != .lasting else { return }
        failures[key] = nil
        tell { $0 == key }
        start()
    }

    /// The viewer has gone. A picture that nobody waits for any more is not fetched, unless it is under way.
    public func leave(_ viewer: UUID) {
        listeners[viewer] = nil
        guard wishes.removeValue(forKey: viewer) != nil else { return }
        // Another one may be due by now.
        start()
    }

    /// The largest one of this address that is there now, for a viewer or in the memory. Nothing is fetched for it.
    func kept(server: String, address: String) -> Picture? {
        _ = changes
        let all =
            kept.map { ($0.key, $0.value.shown) }
            + wishes.values.compactMap { wish in wish.shown.map { (wish.key, $0) } }
        let own = all.filter { $0.0.server == server && $0.0.address == address }
        guard case .picture(let picture)? = own.max(by: { $0.0.pixels < $1.0.pixels })?.1 else { return nil }
        return picture
    }

    /// One that is kept and was made for so many pixels. Nobody is drawn anew for it, and nothing is fetched.
    func inMemory(server: String, address: String, pixels: Int) -> Shown? {
        kept[Key(server: server, address: address, whole: nil, pixels: pixels)]?.shown
    }

    /// When the system wants memory. What is on screen stays.
    public func emptyCache() {
        kept = [:]
    }

    /// How many viewers wait for a picture or show one.
    var wanted: Int { wishes.count }

    /// How much the cache holds.
    var bytes: Int { kept.values.reduce(0) { $0 + $1.bytes } }

    /// The oldest wishes first, as many at once as may be.
    private func start() {
        while let fetch, isInFront, let key = next() {
            let flight = Flight(returns[key.server, default: 0])
            flights[key] = flight
            running[key.server, default: 0] += 1
            Task { [weak self, kind, fetchWhole] in
                let result = await Self.load(key, fetch, fetchWhole, kind)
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
        _ key: Key, _ fetch: AssetFetch, _ fetchWhole: WholeFetch?, _ kind: PictureKind<Picture>
    ) async -> Result<Shown, PictureFailure> {
        do {
            let asset =
                if let whole = key.whole, let fetchWhole {
                    try await fetchWhole(key.server, key.address, whole)
                } else {
                    try await fetch(key.server, key.address)
                }
            if kind.takesLetters, let letter = asset.letter { return .success(.letter(letter)) }
            guard PictureRules.mayDecode(asset), let picture = await kind.decode(asset, key.pixels) else {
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
            // It began before the server was reachable again: that is no failure of now.
            case .failure(let why) where why != .lasting && flight.returns != returns[key.server, default: 0]: break
            case .failure(let why):
                let attempts = (failures[key]?.attempts ?? 0) + 1
                let pause = kind.triesByItself ? PictureRules.pause(why, attempts: attempts) : nil
                failures[key] = Failure(why: why, attempts: attempts, until: pause.map { clock.now() + $0 })
            }
            tell { $0 == key }
        }
        start()
    }

    private func keep(_ shown: Shown, _ key: Key) {
        let size =
            switch shown {
            case .picture(let picture): kind.size(picture, key.pixels)
            case .letter: 256
            }
        steps += 1
        kept[key] = Kept(shown: shown, bytes: size, used: steps)
        var bytes = bytes
        while bytes > kind.limit, let oldest = kept.min(by: { $0.value.used < $1.value.used }) {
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
        tell(isGone)
        changes += 1
        start()
    }
}

extension PictureLoader: AccountPictures {
    func connect(whole: WholeFetch? = nil, fetch: @escaping AssetFetch) {
        (self.fetch, fetchWhole) = (fetch, whole)
        start()
    }

    func retry(_ server: String) {
        returns[server, default: 0] += 1
        let passed = failures.filter { $0.key.server == server && $0.value.why != .lasting }
        for key in passed.keys { failures[key] = nil }
        tell { passed[$0] != nil }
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
        (fetch, fetchWhole) = (nil, nil)
        wishes = [:]
        listeners = [:]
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
