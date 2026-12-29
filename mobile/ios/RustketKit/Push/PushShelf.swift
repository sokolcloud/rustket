import RustketCore

/// The room or the thread before the person's eyes. `showsAll`: with what the server has.
struct SeenRoom: Equatable, Sendable, Unprinted {
    let server: String
    let chat: Chat
    let showsAll: Bool

    func isSame(as other: SeenRoom?) -> Bool { server == other?.server && chat == other?.chat }
}

/// What goes from the Notification Center by itself: everything while the switch is off, what belongs to nobody here, and
/// what the person has read, here or on another device. The rules are in `PushRules` and `ReadElsewhere`. One look at a
/// time; one asked for meanwhile comes after it.
@MainActor
final class PushShelf {
    /// How long a room is before the person's eyes, without a break, until it counts as seen.
    static let pause = Duration.milliseconds(500)

    private let platform: any PushPlatform
    private let clock: ModelClock
    private let tracker: CallTracker
    /// Nil once closed: the core ends only with its last reference.
    private var calls: (any CoreCalls)?
    private let isOn: @MainActor () -> Bool?
    private let accounts: @MainActor () -> [PushAccount]

    private var isLooking = false
    private var isAsked = false
    private var room: SeenRoom?
    /// Grows whenever another room, or none, is before the person's eyes.
    private var stay = 0
    private var hasStayed = false
    private var timer: Task<Void, Never>?

    /// `isOn`: nil before the start. The closures are kept after `close()`, so they must not hold the core.
    init(
        platform: any PushPlatform, clock: ModelClock, calls: any CoreCalls, tracker: CallTracker,
        isOn: @escaping @MainActor () -> Bool?, accounts: @escaping @MainActor () -> [PushAccount]
    ) {
        self.platform = platform
        self.clock = clock
        self.calls = calls
        self.tracker = tracker
        self.isOn = isOn
        self.accounts = accounts
    }

    func look() {
        guard calls != nil, isOn() != nil else { return }
        isAsked = true
        guard !isLooking else { return }
        isLooking = true
        Task {
            while isAsked, calls != nil {
                isAsked = false
                await lookOnce()
            }
            isLooking = false
        }
    }

    /// The room before the person's eyes, with every change. Its notifications go once it has been there for a moment and
    /// shows all, and again when that comes true again.
    func sees(_ next: SeenRoom?) {
        guard calls != nil else { return }
        let showedAll = room?.showsAll == true
        let isSame = next.map { $0.isSame(as: room) } ?? (room == nil)
        room = next
        if isSame {
            if hasStayed, !showedAll, next?.showsAll == true { look() }
            return
        }
        stay += 1
        hasStayed = false
        timer?.cancel()
        timer = nil
        guard next != nil else { return }
        let until = clock.now() + Self.pause
        timer = Task { [weak self, clock, stay] in
            do { try await clock.wait(until) } catch { return }
            guard let self, !Task.isCancelled, self.stay == stay else { return }
            hasStayed = true
            if room?.showsAll == true { look() }
        }
    }

    func close() {
        calls = nil
        isAsked = false
        room = nil
        timer?.cancel()
        timer = nil
    }

    private var seen: SeenRoom? { hasStayed && room?.showsAll == true ? room : nil }

    private func lookOnce() async {
        let (seen, stay) = (seen, stay)
        let all = await platform.delivered()
        guard calls != nil, !all.isEmpty, let isOn = isOn() else { return }
        guard isOn else { return await platform.removeAll() }
        guard let read = await read(all), calls != nil else { return }
        // As it is now: a wait can last as long as the app is away.
        let accounts = accounts()
        let room = stay == self.stay ? seen : nil
        // Also with a list from before the wait: what came after the reading has a later time.
        let elsewhere = ReadElsewhere.rooms(of: read.compactMap(\.note), accounts: accounts)
        let gone = read.filter { one in
            if let note = one.note {
                if let room, PushRules.isSeen(note, in: room) { return true }
                return ReadElsewhere.room(of: note).map(elsewhere.contains) ?? false
            }
            return PushRules.isNobodys(one.origin, accounts: accounts, isKept: one.isKept)
        }
        if !gone.isEmpty { platform.remove(gone.map(\.id)) }
    }

    private struct Read: Sendable, Unprinted {
        let id: String
        let note: PushNote?
        let origin: PushOrigin
        /// The core has its user still, or somebody where it names none.
        let isKept: Bool
    }

    /// In one call, off the main actor.
    private func read(_ all: [DeliveredPush]) async -> [Read]? {
        guard let calls else { return nil }
        let servers = accounts().map(\.url)
        return try? await tracker.run {
            all.map { push in
                let origin = PushOrigin(push.userInfo)
                let note = calls.pushNoteApple(push.userInfo)
                let isKept = note == nil && origin.isOfRoom && Self.keeps(origin.user, servers, calls)
                return Read(id: push.id, note: note, origin: origin, isKept: isKept)
            }
        }
    }

    /// `servers`: of all accounts. One that begins to wait for a new sign-in meanwhile is shown as signed out later.
    private nonisolated static func keeps(_ user: String?, _ servers: [String], _ calls: any CoreCalls) -> Bool {
        guard let user else { return calls.pushExpected() }
        return servers.contains { url in
            PushOrigin.asking(for: user, at: url).flatMap(calls.pushNoteApple) != nil
        }
    }
}

extension PushShelf: CustomReflectable {
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
