import Observation
import RustketCore

/// The whole app without its views: joins the start, the terms, the accounts and "add server" over
/// one core. Whoever makes it ends it with `close()`.
@MainActor
@Observable
public final class AppModel {
    public let lifecycle: LifecycleDriver
    public let terms: TermsModel
    public let addServer: AddServerModel
    /// In the core's order; empty before the start.
    public private(set) var accounts: [AccountModel] = []
    public private(set) var navigator = Navigator()

    /// Nil once `close()` has ended.
    @ObservationIgnored private var core: (any CoreCalls)?
    @ObservationIgnored private let tracker: CallTracker
    @ObservationIgnored private let network: NetworkLink
    @ObservationIgnored private let log: @Sendable (String) -> Void
    @ObservationIgnored private var scenes = SceneTracker()
    @ObservationIgnored private var lastSettings: AppSettings
    /// The end of `close()`, set by the first one.
    @ObservationIgnored private var closing: Task<Void, Never>?

    private var closed: Bool { closing != nil }

    /// The models' closures need the app model before it is whole. They hold it weakly: it owns them.
    @MainActor
    private final class Owner {
        weak var app: AppModel?
    }

    /// The core that `makeCore` gives ends with this model: the caller keeps no reference to it.
    public convenience init(log: @escaping @Sendable (String) -> Void, makeCore: () throws -> Rustket) throws {
        self.init(core: FacadeCore(try makeCore()), log: log)
    }

    init(core: any CoreCalls, log: @escaping @Sendable (String) -> Void) {
        let owner = Owner()
        let tracker = CallTracker()
        self.core = core
        self.tracker = tracker
        self.log = log
        network = NetworkLink(core)
        lastSettings = core.appSettings()
        lifecycle = LifecycleDriver(
            calls: core, tracker: tracker,
            termsPending: { owner.app?.terms.state.pending ?? true },
            started: { _ in
                owner.app?.terms.readAgain()
                owner.app?.refreshAccounts()
            },
            log: log)
        terms = TermsModel(
            calls: core, tracker: tracker,
            untilStarted: { await owner.app?.lifecycle.untilStarted() ?? false },
            accepted: { owner.app?.lifecycle.termsAccepted() },
            log: log)
        addServer = AddServerModel(
            calls: core, tracker: tracker,
            added: { owner.app?.enter($0) },
            log: log)
        owner.app = self
    }

    /// Before the first `scene(_:)`: a move to the background waits for the start, so also for this.
    public func launch() {
        lifecycle.launch()
    }

    public var screen: Screen {
        ScreenRules.decide(
            start: lifecycle.state, nav: navigator, accounts: accounts.map(\.id),
            phase: selectedAccount?.state.phase, terms: terms.state.pending)
    }

    public var selectedAccount: AccountModel? {
        let id = ScreenRules.selected(navigator, accounts: accounts.map(\.id))
        return accounts.first { $0.id == id }
    }

    /// Also before the start; once closed the last value read.
    public var settings: AppSettings {
        if !closed, let core { lastSettings = core.appSettings() }
        return lastSettings
    }

    /// Shows an account that exists and leaves "add server".
    public func select(_ id: String) {
        guard !closed, !terms.state.pending, accounts.contains(where: { $0.id == id }) else { return }
        if navigator.addServer { addServer.clear() }
        navigator = Navigator(selected: id)
    }

    public func openAddServer() {
        guard !closed, !terms.state.pending, !navigator.addServer else { return }
        addServer.clear()
        navigator.addServer = true
    }

    /// False when there is nothing to close.
    @discardableResult
    public func back() -> Bool {
        guard !closed, let next = ScreenRules.back(navigator, from: screen) else { return false }
        navigator = next
        addServer.clear()
        return true
    }

    /// The move has its place in the order when this returns. For a move to the background: a task
    /// that ends when the core is suspended, or cannot be now.
    @discardableResult
    public func scene(_ phase: SceneTracker.Phase) -> Task<Void, Never>? {
        guard !closed, let move = scenes.take(phase) else { return nil }
        switch move {
        case .foreground:
            lifecycle.foreground()
            return nil
        case .background:
            let move = lifecycle.moveToBackground()
            return Task { await move.finished() }
        }
    }

    /// From any thread, for a `NetworkReporter`: the core gets the reports in the caller's order.
    public nonisolated func networkChanged(online: Bool) {
        network.report(online: online)
    }

    /// Whether something from outside the app may go on. While the terms are pending it is dropped,
    /// not kept. `what` is a fixed word for the log ("link"), never the address or the content,
    /// which can carry a credential.
    public func fromOutside(_ what: String) -> Bool {
        guard !closed else { return false }
        if TermsRules.takesFromOutside(pending: terms.state.pending) { return true }
        log("\(what) dropped: the terms are pending")
        return false
    }

    /// A `rocketchat://` address the system opened the app with. It can carry a credential token:
    /// nothing of it is logged, not even its length or its scheme. It is dropped, not kept, also once
    /// the terms are accepted: no screen can answer its outcome yet.
    public func handleLink(_ address: String) {
        guard fromOutside("link") else { return }
        log("link dropped: no screen for it yet")
    }

    /// Ends everything and lets go of the core. Calls under way cannot be stopped: it waits for
    /// them. Every call returns at that same end; no other method does anything from the first on.
    /// Only a `networkChanged` under way on another thread is not waited for: it holds the core until
    /// it returns, which may be after this.
    public func close() async {
        if let closing { return await closing.value }
        network.close()
        // The models before the tracker: a task of theirs that has not begun its call then makes none.
        addServer.close()
        terms.close()
        for account in accounts {
            account.close()
        }
        lifecycle.close()
        let end = Task {
            await lifecycle.ended()
            await tracker.idle()
            core = nil
        }
        closing = end
        await end.value
    }

    /// An account that is there keeps its model. `opened`: the calls of an account just added.
    private func refreshAccounts(opened: (any AccountCalls)? = nil) {
        guard !closed, let core else { return }
        let next = core.accounts().compactMap { info in
            accounts.first { $0.id == info.serverId } ?? open(info.serverId, opened: opened, core: core)
        }
        let gone = accounts.filter { old in !next.contains { $0 === old } }
        accounts = next
        for account in gone {
            account.close()
        }
    }

    private func open(_ id: String, opened: (any AccountCalls)?, core: any CoreCalls) -> AccountModel? {
        if let opened, opened.serverId() == id {
            return AccountModel(calls: opened, tracker: tracker, log: log)
        }
        do {
            return AccountModel(calls: try core.account(id), tracker: tracker, log: log)
        } catch {
            log("account left out: \(ErrorName.of(error))")
            return nil
        }
    }

    private func enter(_ added: any AccountCalls) {
        refreshAccounts(opened: added)
        navigator = Navigator(selected: added.serverId())
    }
}
