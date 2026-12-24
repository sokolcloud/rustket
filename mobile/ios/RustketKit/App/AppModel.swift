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
    public let leave: LeaveGuard
    public let messages = Messages()
    public let browser: BrowserDriver
    public let roomPrefs: RoomPrefsModel
    /// The last link named another address of a known server.
    public private(set) var warning: LinkWarning?
    /// In the core's order; empty before the start.
    public private(set) var accounts: [AccountModel] = []
    public private(set) var navigator = Navigator() {
        didSet {
            guard let old = oldValue.path, old != navigator.path else { return }
            account(old.server)?.rooms.open(nil)
        }
    }
    /// The room a link names, until it is found, not found or given up. Never shown, never logged.
    @ObservationIgnored private(set) var roomRequest: RoomRequest? {
        didSet { endCalm() }
    }
    /// Counts how long the request's account has been up to date.
    @ObservationIgnored private var calm: Task<Void, Never>?
    @ObservationIgnored private var isCalm = false
    /// The links from outside, and the newest one that the core has answered.
    @ObservationIgnored private var links = 0
    @ObservationIgnored private var answered = 0
    /// The newest link that has led somewhere.
    @ObservationIgnored private var led = 0
    /// The ids of the servers being removed.
    public private(set) var removing: Set<String> = []

    /// Nil once `close()` has ended.
    @ObservationIgnored private var core: (any CoreCalls)?
    @ObservationIgnored private let tracker: CallTracker
    @ObservationIgnored private let network: NetworkLink
    @ObservationIgnored private let pictures: (any AccountPictures)?
    @ObservationIgnored private let clock: ModelClock
    @ObservationIgnored private let log: @Sendable (String) -> Void
    @ObservationIgnored private var scenes = SceneTracker()
    @ObservationIgnored private var lastSettings: AppSettings
    @ObservationIgnored private var warnings = 0
    /// To be shown once the sign-in on screen lets go of the person.
    @ObservationIgnored private(set) var waiting: Waiting?
    /// The end of `close()`, set by the first one.
    @ObservationIgnored private var closing: Task<Void, Never>?

    private var closed: Bool { closing != nil }

    struct Waiting {
        let id: String
        /// The workspace that was on screen; nil: "add server".
        let from: String?
        /// It came while that one asked something, with no sign-in in the browser.
        let underQuestion: Bool
        /// That one was signed in already, and has been since.
        var fromSignedIn: Bool
    }

    /// The models' closures need the app model before it is whole. They hold it weakly: it owns them.
    @MainActor
    private final class Owner {
        weak var app: AppModel?
    }

    /// The core that `makeCore` gives ends with this model: the caller keeps no reference to it. `pictures`
    /// is the caller's, for its views; this model tells it of the accounts and closes it.
    public convenience init<Picture>(
        log: @escaping @Sendable (String) -> Void, window: any BrowserWindow, pictures: PictureLoader<Picture>,
        makeCore: () throws -> Rustket
    ) throws {
        self.init(core: FacadeCore(try makeCore()), window: window, pictures: pictures, log: log)
    }

    /// Without a window a browser sign-in cannot open.
    init(
        core: any CoreCalls, window: (any BrowserWindow)? = nil, pictures: (any AccountPictures)? = nil,
        clock: ModelClock = .system,
        log: @escaping @Sendable (String) -> Void
    ) {
        let owner = Owner()
        let tracker = CallTracker()
        self.core = core
        self.tracker = tracker
        self.clock = clock
        self.log = log
        self.pictures = pictures
        network = NetworkLink(core)
        roomPrefs = RoomPrefsModel(calls: core, tracker: tracker)
        lastSettings = core.appSettings()
        lifecycle = LifecycleDriver(
            calls: core, tracker: tracker,
            termsPending: { owner.app?.terms.state.pending ?? true },
            started: { _ in
                owner.app?.terms.readAgain()
                owner.app?.roomPrefs.read()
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
        leave = LeaveGuard(
            pending: { id in
                guard let account = owner.app?.account(id) else { throw FfiError.UnknownServer }
                return try await account.pendingPassphrase()
            },
            shown: { owner.app?.canAsk($0, $1) ?? false },
            leave: { owner.app?.go($0, from: $1) },
            changed: { owner.app?.questionChanged($0) },
            log: log)
        browser = BrowserDriver(
            window: window,
            mayOpen: { owner.app?.showsLogin(of: $0) ?? false },
            onSettled: { owner.app?.settle() },
            log: log)
        owner.app = self
        pictures?.connect { server, address in
            guard let account = owner.app?.account(server) else { throw FfiError.AccountStopped }
            return try await account.fetchAsset(address)
        }
    }

    /// Before the first `scene(_:)`: a move to the background waits for the start, so also for this.
    public func launch() {
        lifecycle.launch()
    }

    public var screen: Screen {
        ScreenRules.decide(
            start: lifecycle.state, nav: navigator, accounts: accounts.map(\.id),
            phase: selectedAccount?.state.phase, terms: terms.state.pending, removing: removing)
    }

    public var selectedAccount: AccountModel? {
        let id = ScreenRules.selected(navigator, accounts: accounts.map(\.id))
        return accounts.first { $0.id == id }
    }

    /// The account's name, or its address where the name does not tell it from the others.
    public func label(_ account: AccountModel) -> String {
        Labels.workspace(name: account.info.name, url: account.info.url, all: accounts.map(\.info.name))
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
        waiting = nil
        dropRequest { $0 != id }
        for account in accounts where account.id != id { account.rooms.closeSearch() }
        navigator = Navigator(selected: id)
        leave.screenChanged()
    }

    public func openAddServer() {
        guard !closed, !terms.state.pending, !navigator.addServer else { return }
        addServer.clear()
        waiting = nil
        dropRequest()
        navigator = Navigator(selected: navigator.selected, addServer: true)
        leave.screenChanged()
    }

    /// What is open over the shown workspace's rooms.
    public var places: [HomePlace] { ScreenRules.places(navigator, shown: selectedAccount?.id) }

    /// Whether the workspace's rooms are on top with nothing over them: a tap that comes late does nothing.
    public func showsRooms(of id: String) -> Bool {
        !closed && screen == .home(id: id) && places.isEmpty && !browser.isUp && leave.ask == nil && warning == nil
    }

    /// From the rooms of the shown workspace, while they are in front; a room only when it is in the list.
    public func open(_ place: HomePlace) {
        guard case .home(let id) = screen, showsRooms(of: id), let rooms = account(id)?.rooms else { return }
        var row: RoomRow?
        if case .room(let rid) = place {
            row = rooms.row(rid)
            guard row != nil else { return }
        }
        dropRequest()
        show(place, row, of: id)
    }

    private func show(_ place: HomePlace, _ row: RoomRow?, of id: String) {
        guard let rooms = account(id)?.rooms else { return }
        navigator.path = HomePath(server: id, places: [place])
        rooms.open(row)
        rooms.letGo()
    }

    /// What the back swipe leaves of the places. Anything else that a stack writes is out of date.
    public func setPath(_ places: [HomePlace], for server: String) {
        guard !closed, let path = navigator.path, path.server == server, path.places != places,
            path.places.starts(with: places)
        else { return }
        navigator.path = places.isEmpty ? nil : HomePath(server: server, places: places)
    }

    /// Whoever was signed in no longer is, or the workspace is gone.
    private func left(_ id: String) {
        if navigator.path?.server == id { navigator.path = nil }
        dropRequest { $0 == id }
        pictures?.drop(id)
    }

    /// The person left the open room elsewhere, or it was deleted.
    private func closeGoneRoom(of id: String) {
        guard let path = navigator.path, path.server == id, case .room(let rid)? = path.places.last,
            account(id)?.rooms.place(rid) == .gone
        else { return }
        navigator.path = nil
    }

    /// False when there is nothing to close.
    @discardableResult
    public func back() -> Bool {
        guard !closed, let next = ScreenRules.back(navigator, from: screen) else { return false }
        navigator = next
        waiting = nil
        addServer.clear()
        leave.screenChanged()
        return true
    }

    /// The move has its place in the order when this returns. For a move to the background: a task
    /// that ends when the core is suspended, or cannot be now.
    @discardableResult
    public func scene(_ phase: SceneTracker.Phase) -> Task<Void, Never>? {
        guard !closed else { return nil }
        let move = scenes.take(phase)
        // After the move, which the core gets first.
        defer { browser.scene(active: phase == .active) }
        guard let move else { return nil }
        for account in accounts {
            account.scene(inFront: move == .foreground)
        }
        pictures?.scene(inFront: move == .foreground)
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

    public func dismissWarning() {
        warning = nil
    }

    /// A `rocketchat://` address the system opened the app with. It can carry a credential token:
    /// nothing of it is logged, not even its length or its scheme. Dropped, not kept, while the terms
    /// are pending and from the tap on a browser sign-in until that window is gone.
    public func handleLink(_ address: String) {
        handleLink(address, from: .outside)
    }

    /// Every link comes through here, unread, and goes to the core: only that decides what it may do.
    func handleLink(_ address: String, from source: LinkSource) {
        switch source {
        case .outside:
            guard takesLink() else { return }
            links += 1
            Task { [links] in await follow(address, number: links) }
        case .window(let id, let number):
            guard !closed else { return }
            Task { await answer(address, ofWindow: number, of: id) }
        }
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
        leave.close()
        browser.close()
        roomPrefs.close()
        pictures?.close()
        roomRequest = nil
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
            left(account.id)
        }
        leave.screenChanged()
    }

    private func account(_ id: String) -> AccountModel? { accounts.first { $0.id == id } }

    /// Whether a screen of this workspace shows that can be left so: it is not being removed, and for a
    /// sign-out not signed out already. Never under the browser window.
    private func canAsk(_ leave: Leave, _ id: String) -> Bool {
        guard !browser.isUp, !navigator.addServer, let account = selectedAccount, account.id == id,
            !removing.contains(id)
        else {
            return false
        }
        switch (leave, account.state.phase) {
        case (.signOut, .signedOut), (.signOut, .failed): return false
        case (.signOut, _), (.remove, _): return true
        }
    }

    private func questionChanged(_ change: LeaveGuard.Change) {
        switch change {
        // Whoever is asked now has gone on from the link to something else.
        case .asked: dropRequest()
        case .stayed: followRequest()
        }
    }

    private func go(_ leave: Leave, from id: String) {
        guard !closed else { return }
        dropRequest { $0 == id }
        switch leave {
        case .signOut:
            guard let account = account(id) else { return }
            Task { await account.signOut() }
        case .remove:
            guard removing.insert(id).inserted else { return }
            Task { await remove(id) }
        }
    }

    /// Runs to its end whatever the screen does.
    private func remove(_ id: String) async {
        // Closed before this task ran.
        guard !closed, let core else { return }
        var failure: LocalizedText?
        do {
            try await tracker.run { try await core.removeServer(id) }
        } catch {
            log("workspace not removed: \(ErrorName.of(error))")
            failure = Sentences.told(error)
        }
        guard !closed else { return }
        let wasSelected = selectedAccount?.id == id
        let wasEmpty = accounts.isEmpty
        removing.remove(id)
        refreshAccounts()
        if wasSelected, account(id) == nil { navigator.selected = accounts.first?.id }
        // Without a workspace "add server" shows by itself: what a former visit left there goes.
        // Not when it showed already, after another removal: the person may be typing there.
        if accounts.isEmpty, !wasEmpty, !navigator.addServer { addServer.clear() }
        if let failure { messages.post(failure) }
        settle()
    }

    private func model(_ calls: any AccountCalls) -> AccountModel {
        let id = calls.serverId()
        let account = AccountModel(
            calls: calls, tracker: tracker, browser: browser, clock: clock,
            onShow: { [weak self] in
                self?.leave.screenChanged()
                self?.settle()
                self?.followRequest()
            },
            onLeft: { [weak self] in self?.left(id) },
            onReachable: { [weak self] in self?.pictures?.retry(id) },
            onList: { [weak self] in
                self?.closeGoneRoom(of: id)
                self?.followRequest()
            },
            // The link has closed its own: this one is the person's.
            onSearch: { [weak self] in self?.dropRequest { $0 == id } },
            onSignedIn: { [weak self] in self?.lifecycle.signedIn() },
            onNotice: { [weak self] in self?.noticed($0, from: id) },
            onLink: { [weak self] in self?.handleLink($0, from: .window(serverId: id, number: $1)) },
            tell: { [weak self] in self?.messages.post($0) },
            log: log)
        account.scene(inFront: scenes.inFront)
        return account
    }

    private func noticed(_ notice: AccountNotice, from id: String) {
        guard let account = account(id) else { return }
        if case .loginProgress(let outcome) = notice { return bring(LinkRouter.progress(outcome, of: id)) }
        if case .avatarChanged(let username, let userId, let rid, let discussions) = notice {
            let rooms = Set(discussions + [rid].compactMap { $0 })
            pictures?.changed(ChangedAvatar(username: username, userId: userId, rooms: rooms), of: id)
        }
        let text = NoticeText.of(notice, server: label(account), inBrowser: account.login.lastInBrowser)
        if let text { messages.post(text) }
    }

    // The browser window and the links

    /// Whether a browser window for this account's sign-in would lie over its own screen, with nothing
    /// asked there.
    private func showsLogin(of id: String) -> Bool {
        !closed && screen == .login(id: id) && leave.ask == nil && warning == nil
    }

    /// Shows a workspace that has something new, which the person did not ask for just now: under a sign-in
    /// in the browser, or while the workspace on screen asks something, it waits. The newest counts. Under
    /// the question whether to leave it is not shown.
    private func bring(_ id: String) {
        guard leave.ask == nil else { return }
        let from = navigator.addServer ? nil : selectedAccount
        let isInBrowser = isInBrowser
        guard isInBrowser || from?.login.isAsked == true else { return select(id) }
        guard id != from?.id else { return }
        waiting = Waiting(
            id: id, from: from?.id, underQuestion: !isInBrowser, fromSignedIn: from?.login.isSettled == true)
    }

    /// After every change of what a workspace may wait for. It falls away when the person has been signed in
    /// meanwhile where they are, or is asked something: by the sign-in from the browser, or whether they
    /// want to leave.
    private func settle() {
        guard !closed, let from = waiting.map({ $0.from.flatMap(account) }) else { return }
        // Whoever signs out and in again meanwhile stays there.
        if from?.login.isSettled != true { waiting?.fromSignedIn = false }
        guard let waiting, !isInBrowser else { return }
        if waiting.underQuestion, from?.login.isAsked == true { return }
        self.waiting = nil
        guard from?.login.isAsked != true, leave.ask == nil else { return }
        if from?.login.hasFollowed == true, !waiting.fromSignedIn { return }
        select(waiting.id)
    }

    /// From the tap on a browser sign-in until its window is gone and its link looked at, of any account.
    var isInBrowser: Bool {
        browser.isBusy || accounts.contains { $0.login.choice != nil || $0.login.returning }
    }

    private func takesLink() -> Bool {
        guard fromOutside("link") else { return false }
        guard isInBrowser else { return true }
        logDroppedLink()
        return false
    }

    private func logDroppedLink() { log("link dropped: a sign-in is in the browser") }

    /// A link from outside. Whichever is answered first: no older one's room takes the place of what a newer one
    /// has led to, and one that leads nowhere takes nothing away.
    private func follow(_ address: String, number: Int) async {
        defer {
            answered = max(answered, number)
            followRequest()
        }
        // Both may have changed before the start.
        guard await lifecycle.untilStarted(), takesLink(), let core else { return }
        browser.linksUnderWay += 1
        defer { browser.linksUnderWay -= 1 }
        let before = pendingInBrowser
        let route: LinkRoute
        do {
            let outcome = try await tracker.run { try await core.handleUrl(address) }
            readStates()
            route = LinkRouter.route(outcome) { account($0)?.info.url ?? "" }
        } catch {
            log("link failed: \(ErrorName.of(error))")
            readStates()
            // It does not name the account. One that the core has ended by itself was the one that was meant.
            let now = pendingInBrowser
            let meant = isInBrowser || before.count != 1 ? nil : before.first { now[$0.key] == $0.value }?.key
            // A sign-in that this link has ended under its window does not go on.
            let goesOn = isInBrowser && !accounts.contains { $0.login.isCutOff }
            route = LinkRouter.failed(Self.info(error), meant: meant, othersGoOn: goesOn || !now.isEmpty)
        }
        guard !closed, route.room == nil || number > led else { return }
        if route.leadsAway { led = max(led, number) }
        apply(route)
    }

    /// The accounts with a browser sign-in of ours, and which one it is.
    private var pendingInBrowser: [String: UInt64] {
        accounts.reduce(into: [:]) { $0[$1.id] = $1.login.browser?.sinceRevision }
    }

    /// The link that the account's own window gave back: the answer shows there alone and leads nowhere. The
    /// core looks at the pending sign-ins of all accounts, so the link may end another one's or ask there.
    private func answer(_ address: String, ofWindow number: Int, of id: String) async {
        guard !closed, let core else { return }
        browser.linksUnderWay += 1
        defer { browser.linksUnderWay -= 1 }
        let answer: WindowAnswer
        do {
            answer = .outcome(try await tracker.run { try await core.handleUrl(address) })
        } catch {
            log("link of the window failed: \(ErrorName.of(error))")
            answer = .error(Self.info(error))
        }
        guard !closed, let account = account(id) else { return }
        account.readState()
        account.login.answered(answer, of: number)
    }

    private static func info(_ error: any Error) -> ErrorInfo {
        (error as? FfiError)?.info() ?? ErrorInfo(kind: .internal, reason: nil)
    }

    /// A call of the core shows in the states when it returns; the observers bring it later.
    private func readStates() {
        for account in accounts { account.readState() }
    }

    private func apply(_ route: LinkRoute) {
        // A browser sign-in began while the link was looked at: the person's own tap wins.
        if isInBrowser {
            if route.leadsAway { logDroppedLink() }
            if let message = route.message { messages.post(message) }
            return
        }
        if let next = route.warning {
            dropRequest()
            warnings += 1
            warning = LinkWarning(id: warnings, title: next.title, body: next.body)
            return
        }
        if let id = route.select { select(id) }
        if let address = route.addServer { offer(address) }
        if let room = route.room, selectedAccount?.id == room.server {
            // Only the whole list tells whether the room is there.
            account(room.server)?.rooms.closeSearch()
            roomRequest = room
        }
        if let id = route.cancelLogin { account(id)?.login.cancel() }
        if let message = route.message { messages.post(message) }
    }

    /// "Add a workspace" with a link's address. An add under way goes on as if there had been no link.
    private func offer(_ address: String) {
        guard !terms.state.pending, addServer.prefill(address) else { return }
        waiting = nil
        dropRequest()
        navigator = Navigator(selected: navigator.selected, addServer: true)
        leave.screenChanged()
    }

    /// Opens the room a link names once the list has it, or says that it does not. A link that came under the
    /// question whether to leave waits for its end.
    private func followRequest() {
        // A newer link that is being looked at may name another room.
        guard !closed, answered == links, leave.ask == nil, let request = roomRequest,
            let account = account(request.server)
        else { return }
        let (state, list) = (account.state, account.rooms.latest)
        watchCalm(state.phase == .signedIn && state.connection == .online && state.sync == .idle)
        // The list stays loaded while the account is away, and does not know yet what came meanwhile.
        let isComplete = list.loaded && isCalm
        let isIn = [.signedIn, .suspended].contains(state.phase)
        switch RoomLinks.decide(request, list: list, loaded: isComplete, signedIn: isIn) {
        case .wait: return
        case .open(let row):
            roomRequest = nil
            show(.room(rid: row.rid), row, of: request.server)
        case .notFound:
            roomRequest = nil
            messages.post(L10n.mobile_link_room_not_found)
        }
    }

    /// The state comes before the list of the same change: it must last a moment.
    private func watchCalm(_ isUpToDate: Bool) {
        guard isUpToDate else { return endCalm() }
        guard calm == nil else { return }
        calm = Task { [weak self, clock] in
            do { try await clock.wait(clock.now() + .seconds(1)) } catch { return }
            guard let self, !Task.isCancelled else { return }
            isCalm = true
            followRequest()
        }
    }

    private func endCalm() {
        calm?.cancel()
        calm = nil
        isCalm = false
    }

    /// The person went elsewhere: the link does not take over the screen when the list comes.
    private func dropRequest(_ isOf: (String) -> Bool = { _ in true }) {
        if let request = roomRequest, isOf(request.server) { roomRequest = nil }
    }

    private func open(_ id: String, opened: (any AccountCalls)?, core: any CoreCalls) -> AccountModel? {
        if let opened, opened.serverId() == id {
            return model(opened)
        }
        do {
            return model(try core.account(id))
        } catch {
            log("account left out: \(ErrorName.of(error))")
            return nil
        }
    }

    private func enter(_ added: any AccountCalls) {
        refreshAccounts(opened: added)
        let id = added.serverId()
        // The person's own tap on the screen in front of them: it does not wait for another one's link.
        if navigator.addServer, !browser.isBusy, leave.ask == nil { select(id) } else { bring(id) }
    }
}
