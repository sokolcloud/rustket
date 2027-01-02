import Foundation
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
    public let readRule: ReadRuleModel
    public let push: PushModel
    /// The last link named another address of a known server.
    public private(set) var warning: LinkWarning?
    /// In the core's order; empty before the start.
    public private(set) var accounts: [AccountModel] = []
    /// The page about the encryption password; it lies over the whole app.
    public internal(set) var keysPage: KeysPage? { didSet { keysPageChanged(from: oldValue) } }
    public internal(set) var navigator = Navigator() {
        didSet {
            defer { openRooms.refresh() }
            guard oldValue.path != navigator.path else { return }
            let top = navigator.path?.places.last
            // Not when only a room under the page has gone.
            if oldValue.path?.places.last != top || oldValue.path?.server != navigator.path?.server {
                // A link from outside does not hang on the page: only the person ends its way (`dropRequest`).
                if way.request == nil { way.end() }
                closePeople()
                closeKeys()
            }
            if let old = oldValue.path { account(old.server)?.rooms.open(nil) }
            openRooms.follow(navigator.path, make: opened, makeThreads: openedThreads, leave: letGo)
            openRooms.covered(by: top)
        }
    }
    let openRooms = OpenRooms()
    let way = RoomWay()
    /// The room that a link or a notification names, until it is found, not found or given up. Never shown, never logged.
    var roomRequest: RoomRequest? {
        didSet {
            endCalm()
            endPatience()
            way.waits(roomRequest != nil)
        }
    }
    /// Counts how long the request's account has been up to date.
    @ObservationIgnored var calm: Task<Void, Never>?
    @ObservationIgnored var isCalm = false
    /// Counts how long the room of a notification is waited for, or that of a link under a page without a connection.
    @ObservationIgnored var patience: Task<Void, Never>?
    @ObservationIgnored var isPatienceOver = false
    /// The links from outside and the tapped notifications, and the newest one that the core has answered.
    @ObservationIgnored var links = 0
    @ObservationIgnored var answered = 0
    /// The newest one that has led somewhere.
    @ObservationIgnored var led = 0
    /// Of those who wait for the end of the uploads.
    @ObservationIgnored var uploadWaits: [First<Void>] = []
    /// Of the workspaces with something that the disk has refused: the message that says so.
    @ObservationIgnored private var unsavedTold: [String: Int] = [:]
    /// The ids of the servers being removed.
    public private(set) var removing: Set<String> = []

    /// Nil once `close()` has ended.
    @ObservationIgnored private var core: (any CoreCalls)?
    @ObservationIgnored private let tracker: CallTracker
    @ObservationIgnored private let network: NetworkLink
    /// The avatars.
    @ObservationIgnored private let avatars: (any AccountPictures)?
    /// These, the pictures of messages and the servers' own emoji.
    @ObservationIgnored let pictures: [any AccountPictures]
    @ObservationIgnored let clock: ModelClock
    @ObservationIgnored private let sendingTime: (any SendingTime)?
    @ObservationIgnored private let texts: (any TextFiles)?
    @ObservationIgnored private let disk: any FileDisk
    /// Of all rooms.
    @ObservationIgnored let sounds: SoundModel
    @ObservationIgnored private let outgoing: any OutgoingDisk
    @ObservationIgnored private let cleaner: FileCleaner?
    @ObservationIgnored private let log: @Sendable (String) -> Void
    @ObservationIgnored private var scenes = SceneTracker()
    @ObservationIgnored private var lastSettings: AppSettings
    @ObservationIgnored private var warnings = 0
    /// To be shown once the sign-in on screen lets go of the person.
    @ObservationIgnored var waiting: Waiting?
    /// The end of `close()`, set by the first one.
    @ObservationIgnored private var closing: Task<Void, Never>?

    var closed: Bool { closing != nil }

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

    /// The core that `makeCore` gives ends with this model: the caller keeps no reference to it. `pictures`, the
    /// avatars, `messagePictures` and `emojiPictures` are the caller's, for its views; this model tells them of the
    /// accounts and closes them. `texts`: a folder for what was typed and not sent, which only this model writes to;
    /// without one it goes with the process. `push` and `pushName` (`PushEnvironment`): without one of them there are
    /// no notifications. `shared`: a folder for the copies of files that are given to other apps, `shared` in the
    /// caches unless it is named; what is in it goes at each start. `outgoing`: the same for the files that are to be
    /// sent, `outgoing` in the caches; what is older than a day goes at a start. `cleaner`: takes the place out of
    /// pictures and films, but for those from "Files". `sound`: without one nothing is played.
    public convenience init<Picture>(
        log: @escaping @Sendable (String) -> Void, window: any BrowserWindow, pictures: PictureLoader<Picture>,
        messagePictures: PictureLoader<Picture>, emojiPictures: PictureLoader<Picture>,
        sendingTime: (any SendingTime)? = nil, texts: URL? = nil, shared: URL? = nil, outgoing: URL? = nil,
        cleaner: @escaping FileCleaner, sound: (any SoundDriver)? = nil,
        push: (any PushPlatform)? = nil, pushName: String? = nil, makeCore: () throws -> Rustket
    ) throws {
        self.init(
            core: FacadeCore(try makeCore()), window: window, pictures: pictures, messagePictures: messagePictures,
            emojiPictures: emojiPictures, sendingTime: sendingTime, texts: texts.map { TextFolder($0) },
            disk: (shared ?? Self.caches("shared")).map { SharedFolder($0) } ?? NoDisk(),
            outgoing: (outgoing ?? Self.caches("outgoing")).map { OutgoingFolder($0) } ?? NoOutgoing(),
            cleaner: cleaner, sound: sound, push: push, pushName: pushName, log: log)
    }

    /// Only where the caches are the app's own.
    private static func caches(_ name: String) -> URL? {
        #if os(iOS)
            FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask).first?
                .appendingPathComponent(name, isDirectory: true)
        #else
            nil
        #endif
    }

    /// Without a window a browser sign-in cannot open. `pictures`: the avatars.
    init(
        core: any CoreCalls, window: (any BrowserWindow)? = nil, pictures: (any AccountPictures)? = nil,
        messagePictures: (any AccountPictures)? = nil, emojiPictures: (any AccountPictures)? = nil,
        clock: ModelClock = .system, sendingTime: (any SendingTime)? = nil, texts: (any TextFiles)? = nil,
        disk: any FileDisk = NoDisk(), outgoing: any OutgoingDisk = NoOutgoing(), cleaner: FileCleaner? = nil,
        sound: (any SoundDriver)? = nil, push: (any PushPlatform)? = nil, pushName: String? = nil,
        log: @escaping @Sendable (String) -> Void
    ) {
        let owner = Owner()
        let tracker = CallTracker()
        self.core = core
        self.tracker = tracker
        self.clock = clock
        self.sendingTime = sendingTime
        self.texts = texts
        self.disk = disk
        sounds = SoundModel(sound)
        (self.outgoing, self.cleaner) = (outgoing, cleaner)
        self.log = log
        avatars = pictures
        self.pictures = [pictures, messagePictures, emojiPictures].compactMap { $0 }
        network = NetworkLink(core)
        roomPrefs = RoomPrefsModel(calls: core, tracker: tracker)
        readRule = ReadRuleModel(calls: core, tracker: tracker)
        self.push = PushModel(
            platform: push, name: pushName, calls: core, tracker: tracker,
            termsAccepted: { owner.app?.terms.state.pending == false },
            accounts: { owner.app?.accounts.map(PushAccount.init) ?? [] },
            mayAsk: { owner.app?.mayAskForNotifications ?? false }, clock: clock, log: log)
        lastSettings = core.appSettings()
        lifecycle = LifecycleDriver(
            calls: core, tracker: tracker,
            termsPending: { owner.app?.terms.state.pending ?? true },
            started: {
                owner.app?.sweepTexts(known: $0)
                owner.app?.sweepCopies()
                owner.app?.terms.readAgain()
                owner.app?.roomPrefs.read()
                owner.app?.readRule.read()
                owner.app?.refreshAccounts()
                owner.app?.push.read()
                if owner.app?.terms.state.pending == false { owner.app?.push.begin() }
            },
            // A link that came before is followed only now: the core asks for no message while it is suspended.
            resumed: { owner.app?.followRequest() },
            log: log)
        terms = TermsModel(
            calls: core, tracker: tracker,
            untilStarted: { await owner.app?.lifecycle.untilStarted() ?? false },
            accepted: {
                owner.app?.lifecycle.termsAccepted()
                owner.app?.push.begin()
            },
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
            texts: { owner.app?.account($0)?.lostTexts() ?? [] },
            password: { owner.app?.passwordLeft(in: $0) ?? .unsure },
            shown: { owner.app?.canAsk($0, $1) ?? false },
            showPassword: { owner.app?.showPassword(of: $0) },
            leave: { owner.app?.go($0, from: $1) },
            changed: { owner.app?.questionChanged($0) },
            log: log)
        browser = BrowserDriver(
            window: window,
            mayOpen: { owner.app?.showsLogin(of: $0) ?? false },
            onSettled: { owner.app?.settle() },
            log: log)
        owner.app = self
        openRooms.follow { owner.app?.chatInFront }
        followAsking()
        followSeen()
        self.push.connect { owner.app?.tapped($0) }
        for pictures in self.pictures {
            pictures.connect(
                whole: { server, address, file in
                    guard let account = owner.app?.account(server) else { throw FfiError.AccountStopped }
                    return try await account.fetchWhole(address, file)
                },
                fetch: { server, address in
                    guard let account = owner.app?.account(server) else { throw FfiError.AccountStopped }
                    return try await account.fetchAsset(address)
                })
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

    /// A room's name, with its workspace where there are several: many servers have a "general".
    func named(_ room: String, of id: String) -> String {
        guard accounts.count > 1, let account = account(id) else { return room }
        return "\(room) (\(label(account)))"
    }

    /// Also before the start; once closed the last value read.
    public var settings: AppSettings {
        if !closed, let core { lastSettings = core.appSettings() }
        return lastSettings
    }

    /// The move has its place in the order when this returns. For a move to the background: a task
    /// that ends when the core is suspended, or cannot be now.
    @discardableResult
    public func scene(_ phase: SceneTracker.Phase) -> Task<Void, Never>? {
        guard !closed else { return nil }
        let move = scenes.take(phase)
        if phase == .background {
            leaveWays()
            openRooms.letGoOfLists()
            sounds.hold()
        }
        // Hidden before the core is suspended: the lifecycle makes its calls later, in a loop of its own.
        openRooms.scene(isActive: phase == .active)
        push.sees(roomSeen)
        // Also under a sheet of the system, from which the app can be ended.
        let saved = phase == .active ? [] : accounts.map { $0.saveTexts() }
        if phase == .active { for account in accounts { account.readTexts() } }
        // After the move, which the core gets first.
        defer { browser.scene(active: phase == .active) }
        guard let move else {
            if phase == .active { push.checkPermission() }
            return nil
        }
        for account in accounts {
            account.scene(inFront: move == .foreground)
        }
        // The viewer keeps the small picture that the loader is about to drop.
        openRooms.scene(inFront: move == .foreground)
        for pictures in pictures { pictures.scene(inFront: move == .foreground) }
        switch move {
        case .foreground:
            lifecycle.foreground()
            push.scene(inFront: true)
            return nil
        case .background:
            push.scene(inFront: false)
            let move = lifecycle.moveToBackground()
            return Task { [push] in
                await move.finished()
                for texts in saved { await texts.value }
                await push.badgeIsSet()
            }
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
            guard takes("link") else { return }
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
        readRule.close()
        push.close()
        for pictures in pictures { pictures.close() }
        roomRequest = nil
        closeKeys()
        way.end()
        openRooms.close()
        for account in accounts {
            account.close()
        }
        lifecycle.close()
        let end = Task {
            await lifecycle.ended()
            await tracker.idle()
            for account in accounts { await account.textsWritten() }
            core = nil
        }
        closing = end
        for wait in uploadWaits { wait.come(()) }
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
            account.close(isRemoved: true)
            left(account.id)
        }
        leave.screenChanged()
        push.accountsChanged()
    }

    /// Of workspaces that are gone, as after a removal that the process did not outlive.
    private func sweepTexts(known: [AccountInfo]) {
        guard let texts else { return }
        Task { [log] in
            do {
                try await texts.sweep(known: Set(known.map(\.serverId)))
            } catch {
                log("texts not swept: \(ErrorName.of(error))")
            }
        }
    }

    /// The system wants memory. To be told before the loaders of pictures are: a viewer keeps the small one of its
    /// picture.
    public func memoryIsShort() { openRooms.memoryIsShort() }

    /// Of a process that ended while a file was shared or was to be sent.
    private func sweepCopies() {
        Task { [log, disk, outgoing] in
            do { try await disk.sweep() } catch { log("copies not swept: \(ErrorName.of(error))") }
            do { try await outgoing.sweep() } catch {
                log("outgoing files not swept: \(ErrorName.of(error))")
            }
        }
    }

    func account(_ id: String) -> AccountModel? { accounts.first { $0.id == id } }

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
        case .asked:
            dropRequest()
            closeKeys()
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
        guard !closed else { return }
        await account(id)?.removalBegins()
        guard !closed else { return }
        let mayStillCome = await account(id)?.signOutToBeRemoved() ?? false
        // Only now: nothing may hold the core during a wait that the tracker does not count.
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
        account(id)?.removalFailed()
        if wasSelected, account(id) == nil { navigator.selected = accounts.first?.id }
        // Without a workspace "add server" shows by itself: what a former visit left there goes, but
        // for an address that waits for the person.
        // Not when it showed already, after another removal: the person may be typing there.
        if accounts.isEmpty, !wasEmpty, !navigator.addServer { addServer.opens() }
        if let failure {
            messages.post(failure)
        } else if mayStillCome {
            messages.post(L10n.mobile_push_may_still_come)
        }
        settle()
    }

    private func model(_ calls: any AccountCalls) -> AccountModel {
        let id = calls.serverId()
        let account = AccountModel(
            calls: calls, tracker: tracker, browser: browser, clock: clock, sendingTime: sendingTime,
            texts: texts, disk: disk, sounds: sounds, outgoing: outgoing, cleaner: cleaner,
            openPages: { [weak self] in
                guard let self, let path = navigator.path, path.server == id else { return [] }
                return path.chats(of: $0).compactMap(openRooms.model).filter { $0.phase == .open }
            },
            isOnTop: { [weak self] in
                self?.navigator.path?.server == id && self?.places.last == .chat($0)
            },
            areThreadsOnTop: { [weak self] in
                self?.navigator.path?.server == id && self?.places.last == .threads(rid: $0)
            },
            openThreads: { [weak self] in
                self?.navigator.path?.server == id ? self?.openRooms.allThreads ?? [] : []
            },
            named: { [weak self] in self?.named($0, of: id) ?? $0 },
            onShow: { [weak self] in
                self?.leave.screenChanged()
                self?.keysScreenChanged()
                self?.settle()
                self?.followRequest()
                self?.push.accountsChanged()
            },
            onLeft: { [weak self] in self?.left(id) },
            onReachable: { [weak self] in
                for pictures in self?.pictures ?? [] { pictures.retry(id) }
            },
            onList: { [weak self] isReadFurther in
                self?.closeGoneRoom(of: id)
                self?.followRequest()
                self?.push.listChanged(isReadFurther: isReadFurther)
            },
            // The link has closed its own: this one is the person's.
            onSearch: { [weak self] in self?.dropRequest { $0 == id } },
            onSignedIn: { [weak self] in self?.lifecycle.signedIn() },
            onNotice: { [weak self] in self?.noticed($0, from: id) },
            onLink: { [weak self] in self?.handleLink($0, from: .window(serverId: id, number: $1)) },
            // What a workspace says while it is being removed is of no use any more.
            tell: { [weak self] in if self?.removing.contains(id) == false { self?.messages.post($0) } },
            onUnsaved: { [weak self] in self?.unsaved($0, in: id) },
            onUploadFailed: { [weak self] in self?.uploadFailed($0, of: id) },
            onUnseen: { [weak self] in
                guard let self else { return }
                push.sees(roomSeen)
            },
            notifies: { [weak self] in self?.push.isShowing ?? false },
            onKeys: { [weak self] in self?.keysChanged(of: id) },
            log: log)
        account.scene(inFront: scenes.inFront)
        return account
    }

    /// Each workspace takes back its own message, also when another one's stands there.
    private func unsaved(_ on: Bool, in id: String) {
        if let told = unsavedTold.removeValue(forKey: id) { messages.close(told) }
        if on { unsavedTold[id] = messages.post(L10n.mobile_composer_unsaved) }
    }

    private func noticed(_ notice: AccountNotice, from id: String) {
        guard let account = account(id) else { return }
        if case .loginProgress(let outcome) = notice { return bring(LinkRouter.progress(outcome, of: id)) }
        if case .avatarChanged(let username, let userId, let rid, let discussions) = notice {
            let rooms = Set(discussions + [rid].compactMap { $0 })
            avatars?.changed(ChangedAvatar(username: username, userId: userId, rooms: rooms), of: id)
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
    /// the question whether to leave it is not shown. Nobody is taken away from a page, nor is a link that is under way:
    /// a message tells of it then.
    private func bring(_ id: String) {
        guard leave.ask == nil else { return }
        let from = navigator.addServer ? nil : selectedAccount
        let isInBrowser = isInBrowser
        guard isInBrowser || from?.login.isAsked == true else { return show(id) }
        guard id != from?.id else { return }
        waiting = Waiting(
            id: id, from: from?.id, underQuestion: !isInBrowser, fromSignedIn: from?.login.isSettled == true)
    }

    private func show(_ id: String) {
        let isShown = id == selectedAccount?.id && !navigator.addServer
        let isLed = [roomRequest?.server, way.server].contains { $0 != nil && $0 != id }
        if !isShown, !places.isEmpty || isLed || keysPage != nil { tellReady(id) } else { turn(to: id) }
    }

    private func tellReady(_ id: String) {
        guard let account = account(id) else { return }
        messages.post(L10n.mobile_notice_workspace_ready(server: label(account)))
    }

    /// After every change of what a workspace may wait for. It falls away when the person has been signed in
    /// meanwhile where they are, or is asked something: by the sign-in from the browser, or whether they
    /// want to leave.
    private func settle() {
        defer { push.askIfDue() }
        guard !closed, let from = waiting.map({ $0.from.flatMap(account) }) else { return }
        // Whoever signs out and in again meanwhile stays there.
        if from?.login.isSettled != true { waiting?.fromSignedIn = false }
        guard let waiting, !isInBrowser else { return }
        if waiting.underQuestion, from?.login.isAsked == true { return }
        self.waiting = nil
        guard from?.login.isAsked != true, leave.ask == nil else { return }
        if from?.login.hasFollowed == true, !waiting.fromSignedIn { return }
        show(waiting.id)
    }

    /// From the tap on a browser sign-in until its window is gone and its link looked at, of any account.
    var isInBrowser: Bool {
        browser.isBusy || accounts.contains { $0.login.choice != nil || $0.login.returning }
    }

    /// `fromOutside`, and no sign-in is in the browser.
    func takes(_ what: String) -> Bool {
        guard fromOutside(what) else { return false }
        guard isInBrowser else { return true }
        logDropped(what)
        return false
    }

    private func logDropped(_ what: String) { log("\(what) dropped: a sign-in is in the browser") }

    /// A link from outside. Whichever is answered first: no older one's room takes the place of what a newer one
    /// has led to, and one that leads nowhere takes nothing away.
    private func follow(_ address: String, number: Int) async {
        defer {
            answered = max(answered, number)
            followRequest()
        }
        // Both may have changed before the start.
        guard await lifecycle.untilStarted(), takes("link"), let core else { return }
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
        guard !closed else { return }
        guard number > led || !route.leadsAway else { return late(route) }
        if route.leadsAway { led = number }
        apply(route)
    }

    /// A newer link has led somewhere meanwhile.
    private func late(_ route: LinkRoute) {
        guard route.room == nil else { return }
        // Nor does it take the place of a newer warning, or of the window that the person has asked for since.
        if let next = route.warning, warning == nil, !isInBrowser { warn(next) }
        if let id = route.cancelLogin { account(id)?.login.cancel() }
        if let message = route.message {
            messages.post(message)
        } else if let id = route.select, id != selectedAccount?.id || navigator.addServer {
            tellReady(id)
        }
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
            if route.leadsAway { logDropped("link") }
            if let message = route.message { messages.post(message) }
            return
        }
        if let next = route.warning {
            dropRequest()
            return warn(next)
        }
        if let room = route.room, stays(for: room) { return }
        let isKept = keepsPage(for: route.room)
        if let id = route.select, !isKept { turn(to: id) }
        if let address = route.addServer { offer(address) }
        if var room = route.room, selectedAccount?.id == room.server {
            // Only the whole list tells whether the room is there.
            account(room.server)?.rooms.closeSearch()
            way.end()
            room.isUnderPage = isKept
            roomRequest = room
        }
        if let id = route.cancelLogin { account(id)?.login.cancel() }
        if let message = route.message { messages.post(message) }
    }

    private func warn(_ next: LinkRoute.Warning) {
        warnings += 1
        openRooms.closeOvers()
        closePeople()
        closeKeys()
        warning = LinkWarning(id: warnings, title: next.title, body: next.body)
    }

    /// "Add a workspace" with a link's address. An add under way goes on as if there had been no link.
    private func offer(_ address: String) {
        guard !terms.state.pending, addServer.prefill(address) else { return }
        waiting = nil
        dropRequest()
        closeKeys()
        navigator = Navigator(selected: navigator.selected, addServer: true)
        leave.screenChanged()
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

extension AppModel: CustomReflectable {
    /// `dump` would print the ids of servers.
    public nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
