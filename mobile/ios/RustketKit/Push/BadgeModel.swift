import RustketCore

/// Puts the number on the icon when it changes. What it shows is never read. While the app is away the system changes it
/// with each notification, so after a return it is set also when it is the one that was set last.
@MainActor
final class BadgeModel {
    /// How long a server that does not answer holds the number back.
    static let patience = Duration.seconds(15)

    /// Of an account that does not have what its server has.
    private struct Wait {
        var isOver = false
        var timer: Task<Void, Never>?
    }

    private struct Revisions {
        let state: UInt64
        let list: UInt64
    }

    private let platform: any PushPlatform
    private let clock: ModelClock
    private let isOn: @MainActor () -> Bool?
    private let isAllowed: @MainActor () -> Bool
    private let accounts: @MainActor () -> [PushAccount]

    private var isClosed = false
    private var isInFront = false
    private var waits: [String: Wait] = [:]
    /// What was there at the return. It is of before, whatever it says: that the core was suspended comes only then.
    private var before: [String: Revisions] = [:]
    /// The last one set or to be set; nil: none since the return.
    private var asked: Int?
    private var next: Int?
    private var isSetting = false
    private var waiting: [CheckedContinuation<Void, Never>] = []

    /// `isOn`: nil before the start. The closures are kept after `close()`, so they must not hold the core.
    init(
        platform: any PushPlatform, clock: ModelClock, isOn: @escaping @MainActor () -> Bool?,
        isAllowed: @escaping @MainActor () -> Bool, accounts: @escaping @MainActor () -> [PushAccount]
    ) {
        self.platform = platform
        self.clock = clock
        self.isOn = isOn
        self.isAllowed = isAllowed
        self.accounts = accounts
    }

    /// The app came to the front or went to the background.
    func scene(inFront: Bool) {
        guard !isClosed else { return }
        isInFront = inFront
        endWaits()
        guard inFront else { return }
        asked = nil
        before = accounts().reduce(into: [:]) { $0[$1.id] = Revisions(state: $1.revision, list: $1.list.revision) }
        update()
    }

    /// After every change of the switch, the permission, an account, its state or its list.
    func update() {
        guard !isClosed, let isOn = isOn() else { return }
        let isAllowed = isAllowed()
        // Nothing depends on the servers.
        if !isOn || !isAllowed { endWaits() }
        let accounts = isOn && isAllowed ? accounts() : []
        let here = accounts.filter { PushRules.isIn($0.phase) }.map(\.id)
        for id in waits.keys where !here.contains(id) { endWait(id) }
        let counted = accounts.map { BadgeRules.Account(phase: $0.phase, unread: unread(of: $0)) }
        guard let value = BadgeRules.value(accounts: counted, isOn: isOn, isAllowed: isAllowed), value != asked
        else { return }
        asked = value
        next = value
        set()
    }

    /// Ends when what is to be set is on the icon.
    func isSet() async {
        guard isSetting else { return }
        await withCheckedContinuation { waiting.append($0) }
    }

    /// One under way cannot be stopped; nobody waits for it any more.
    func close() {
        isClosed = true
        next = nil
        endWaits()
        release()
    }

    private func unread(of account: PushAccount) -> BadgeRules.Unread {
        guard PushRules.isIn(account.phase) else { return .awaited }
        let (list, before) = (account.list, before[account.id])
        if list.isCaughtUp, before.map({ list.revision > $0.list }) ?? true {
            endWait(account.id)
            return .known(list.unread)
        }
        guard isInFront else { return .awaited }
        if waits[account.id] == nil { waits[account.id] = Wait(timer: timer(account.id)) }
        if BadgeRules.hasFailed(account.connection), before.map({ account.revision > $0.state }) ?? true {
            waits[account.id]?.isOver = true
        }
        guard waits[account.id]?.isOver == true else { return .awaited }
        return .last(list.isLoaded ? list.unread : nil)
    }

    private func timer(_ id: String) -> Task<Void, Never> {
        let until = clock.now() + Self.patience
        return Task { [weak self, clock] in
            do { try await clock.wait(until) } catch { return }
            guard let self, !Task.isCancelled else { return }
            waits[id]?.isOver = true
            update()
        }
    }

    private func endWait(_ id: String) { waits.removeValue(forKey: id)?.timer?.cancel() }

    private func endWaits() {
        for id in waits.keys { endWait(id) }
    }

    /// One at a time, of a burst the last.
    private func set() {
        guard !isSetting else { return }
        isSetting = true
        Task {
            while let number = next {
                next = nil
                await platform.setBadge(number)
            }
            isSetting = false
            release()
        }
    }

    private func release() {
        let ready = waiting
        waiting = []
        for continuation in ready { continuation.resume() }
    }
}

extension BadgeModel: CustomReflectable {
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
