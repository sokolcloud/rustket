import Observation
import RustketCore

/// Notifications: the person's switch, the system's permission and the question for it. It owns what follows from them:
/// the phone's address (`PushTokens`), what goes from the Notification Center (`PushShelf`) and the number on the icon
/// (`BadgeModel`).
@MainActor
@Observable
public final class PushModel {
    /// Whether this build can receive notifications.
    public let isInBuild: Bool
    /// The person's switch, one for all workspaces. Nil until the core has started and it is read.
    public private(set) var isOn: Bool?
    /// Nil until the system has answered.
    public private(set) var permission: PushPermission?
    /// The system gave the phone no address when it was asked last.
    public private(set) var hasFailed = false

    @ObservationIgnored private let platform: (any PushPlatform)?
    @ObservationIgnored private let tracker: CallTracker
    /// Nil once closed: the core ends only with its last reference.
    @ObservationIgnored private var calls: (any CoreCalls)?
    @ObservationIgnored private var tokens: PushTokens?
    @ObservationIgnored private var shelf: PushShelf?
    @ObservationIgnored private var badge: BadgeModel?
    @ObservationIgnored private let termsAccepted: @MainActor () -> Bool
    @ObservationIgnored private let accounts: @MainActor () -> [PushAccount]
    @ObservationIgnored private let mayAsk: @MainActor () -> Bool

    /// Changed and not handed over yet: of a burst the last.
    @ObservationIgnored private var unsaved: Bool?
    @ObservationIgnored private var isSaving = false
    @ObservationIgnored private var hasBegun = false
    @ObservationIgnored private var isStarted = false
    /// Of the looks at the permission: how many began, and which one is shown. An older one that ends late says nothing.
    @ObservationIgnored private var looks = 0
    @ObservationIgnored private var shownLook = 0
    /// In this process. A person whose app ended under the question gets it again: the system still says `never`.
    @ObservationIgnored private var hasAsked = false
    @ObservationIgnored private var isAsking = false
    /// What the phases said when the tokens heard of them last.
    @ObservationIgnored private var signedIn: Bool?
    /// How many accounts were signed in at the last change.
    @ObservationIgnored private var signedInCount = 0
    /// Who was where when the shelf was looked at for it last.
    @ObservationIgnored private var known: [Known] = []

    private struct Known: Equatable, Unprinted {
        let id: String
        let phase: AccountPhase
        let user: String?
    }

    /// Without a platform or a `name` (`PushEnvironment`) this build cannot receive notifications. `mayAsk`: the rooms
    /// are in front and nothing of ours lies over them. The closures are kept after `close()`, so they must not hold the
    /// core.
    init(
        platform: (any PushPlatform)?, name: String?, calls: any CoreCalls, tracker: CallTracker,
        termsAccepted: @escaping @MainActor () -> Bool, accounts: @escaping @MainActor () -> [PushAccount],
        mayAsk: @escaping @MainActor () -> Bool, clock: ModelClock, log: @escaping @Sendable (String) -> Void
    ) {
        self.platform = name == nil ? nil : platform
        self.calls = calls
        self.tracker = tracker
        self.termsAccepted = termsAccepted
        self.accounts = accounts
        self.mayAsk = mayAsk
        isInBuild = platform != nil && name != nil
        guard let platform, let name else { return }
        tokens = PushTokens(
            platform: platform, name: name, calls: calls, tracker: tracker,
            isOn: { [weak self] in self?.isOn ?? false }, phases: { accounts().map(\.phase) },
            onFailed: { [weak self] in self?.failed($0) }, log: log)
        let isOn: @MainActor () -> Bool? = { [weak self] in self.flatMap { $0.isStarted ? $0.isOn : nil } }
        shelf = PushShelf(
            platform: platform, clock: clock, calls: calls, tracker: tracker, isOn: isOn, accounts: accounts)
        badge = BadgeModel(
            platform: platform, clock: clock, isOn: isOn,
            isAllowed: { [weak self] in self?.permission == .granted }, accounts: accounts)
    }

    /// Once whoever opens a tap is whole: one that waited comes before this returns. `tapped` is kept after `close()`,
    /// so it must not hold the core.
    func connect(tapped: @escaping @MainActor (DeliveredPush) -> Void) {
        platform?.connect(
            token: { [weak self] in self?.tokens?.send(.token($0)) },
            failed: { [weak self] in self?.tokens?.send(.failed) },
            arrived: { [weak self] in await self?.arrived($0) ?? false }, tapped: tapped)
    }

    /// Does nothing before the switch is read, nor in a build that cannot receive.
    public func set(on: Bool) {
        guard isInBuild, calls != nil, let isOn, isOn != on else { return }
        self.isOn = on
        unsaved = on
        // The person has asked for it: the question comes, also once more.
        if on { hasAsked = false } else { shelf?.look() }
        badge?.update()
        askIfDue()
        guard !isSaving else { return }
        isSaving = true
        Task {
            while let calls, let next = unsaved {
                unsaved = nil
                try? await tracker.run {
                    let now = calls.appSettings()
                    calls.setAppSettings(
                        AppSettings(theme: now.theme, language: now.language, clock: now.clock, notifications: next))
                }
                // Once the core has it, which writes it to the disk by itself and only logs a write that fails.
                tokens?.send(.switched)
            }
            isSaving = false
        }
    }

    /// Why nothing is shown although the switch is on; nil: the system does not stand in the way.
    public var blocked: LocalizedText? {
        guard isInBuild, let isOn, let permission else { return nil }
        return PushRules.blocked(isOn: isOn, permission: permission)
    }

    /// What there is to say of an account, one sentence under the other.
    public func lines(of account: AccountModel) -> [LocalizedText] {
        PushRules.lines(of: account.state.push, hasFailed: hasFailed)
    }

    /// The phone shows what the servers send.
    var isShowing: Bool { isInBuild && isOn == true && permission == .granted }

    /// Once the core has started: before that it answers with the default.
    func read() {
        Task {
            guard let read = await savedSwitch(), calls != nil else { return }
            isOn = read
            start()
            await look()
            askIfDue()
        }
    }

    /// The core has started and the terms are accepted.
    func begin() {
        hasBegun = true
        start()
        askIfDue()
    }

    /// The app came to the front or went to the background.
    func scene(inFront: Bool) {
        badge?.scene(inFront: inFront)
        if inFront { check() }
    }

    /// What may have changed while the app was away.
    func check() {
        shelf?.look()
        Task {
            await look()
            tokens?.send(.check)
            askIfDue()
        }
    }

    /// The scene is active again and was not away. Something of the system lay over the app: up to iOS 26 that can be
    /// Notification Center, where the person can take the permission away.
    func checkPermission() {
        // Our question is followed by a look of its own.
        guard !isAsking else { return }
        Task {
            let before = permission
            await look()
            guard permission != before else { return }
            tokens?.send(.check)
            askIfDue()
        }
    }

    /// After every change of the accounts or of a state of theirs.
    func accountsChanged() {
        let accounts = accounts()
        let known = accounts.map { Known(id: $0.id, phase: $0.phase, user: $0.user) }
        if known != self.known {
            self.known = known
            shelf?.look()
        }
        badge?.update()
        let next = PushRules.wanted(isOn: true, isAllowed: true, phases: accounts.map(\.phase))
        let count = accounts.count { PushRules.isIn($0.phase) }
        // One more is a reason to ask the system again when it gave no address.
        if next != signedIn || hasFailed && count > signedInCount {
            signedIn = next
            tokens?.send(.accounts)
        }
        signedInCount = count
        askIfDue()
    }

    /// After every list of rooms of an account. `isReadFurther`: it says that a room was read until later than the one
    /// before did; a busy workspace has many lists that do not.
    func listChanged(isReadFurther: Bool) {
        if isReadFurther { shelf?.look() }
        badge?.update()
    }

    /// The room before the person's eyes, with every change; nil: none.
    func sees(_ room: SeenRoom?) { shelf?.sees(room) }

    /// Ends when the last number is on the icon.
    func badgeIsSet() async { await badge?.isSet() }

    /// Puts the system's question when it is due and nothing holds it back. Called again when that may have changed.
    func askIfDue() {
        guard let platform, !isAsking, isDue else { return }
        isAsking = true
        Task {
            // Once more: what came in the same moment may hold it back, and calls again when it is over.
            guard isDue else {
                isAsking = false
                return
            }
            hasAsked = true
            _ = await platform.ask()
            // Whatever the answer was, and by ourselves: under the question the scene is only inactive, no move.
            await look()
            isAsking = false
            tokens?.send(.check)
        }
    }

    private var isDue: Bool {
        guard calls != nil, let isOn, let permission else { return false }
        return PushRules.asks(
            isOn: isOn, permission: permission, hasAsked: hasAsked, termsAccepted: termsAccepted()) && mayAsk()
    }

    /// What a notification says; nil: it is of nobody here, or no news. Also before the core has started.
    func note(_ userInfo: String) async -> PushNote? {
        guard let calls else { return nil }
        return try? await tracker.run { calls.pushNoteApple(userInfo) }
    }

    /// Whether a notification that came while the app is in front is shown.
    private func arrived(_ userInfo: String) async -> Bool {
        guard isStarted, termsAccepted(), let note = await note(userInfo) else { return false }
        // After the wait: any of them may be another by now.
        guard calls != nil, termsAccepted(), let isOn else { return false }
        return PushRules.shows(kind: note.kind, inForeground: true, isOn: isOn)
    }

    func close() {
        calls = nil
        unsaved = nil
        tokens?.close()
        tokens = nil
        shelf?.close()
        shelf = nil
        badge?.close()
        badge = nil
    }

    /// Apart, so that nothing holds the core during the look that follows.
    private func savedSwitch() async -> Bool? {
        guard let calls else { return nil }
        return try? await tracker.run { calls.appSettings().notifications }
    }

    private func start() {
        guard hasBegun, isOn != nil, !isStarted else { return }
        isStarted = true
        tokens?.send(.started)
        shelf?.look()
        badge?.update()
    }

    private func look() async {
        guard calls != nil, let platform else { return }
        looks += 1
        let look = looks
        let next = await platform.permission()
        guard calls != nil, look > shownLook else { return }
        shownLook = look
        if permission != next { permission = next }
        badge?.update()
    }

    private func failed(_ on: Bool) {
        if calls != nil, hasFailed != on { hasFailed = on }
    }
}

extension PushModel: CustomReflectable {
    public nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
