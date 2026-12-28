import Observation
import RustketCore

/// One configured server.
@MainActor
@Observable
public final class AccountModel: Identifiable {
    /// The server's id.
    public let id: String
    /// Read again with every state: the server's version changes without a signal of its own.
    public private(set) var info: AccountInfo
    public private(set) var state: AccountSnapshot
    /// When `state` was shown: its `retryInMs` counts from then.
    public private(set) var stateSince: ContinuousClock.Instant
    public let rooms: RoomListModel
    public let strip: StripModel
    public let said = ConnectionSaid()
    public let login: LoginModel
    public private(set) var signingOut = false

    @ObservationIgnored private let composers: Composers
    @ObservationIgnored private let leftRooms: LeftRooms
    @ObservationIgnored private let tracker: CallTracker
    @ObservationIgnored private let clock: ModelClock
    /// Which sign-out `signingOut` belongs to.
    @ObservationIgnored private var signOuts = 0
    @ObservationIgnored private let isOnTop: @MainActor (String) -> Bool
    @ObservationIgnored private let named: @MainActor (String) -> String
    @ObservationIgnored private let onShow: @MainActor () -> Void
    @ObservationIgnored private let onLeft: @MainActor () -> Void
    @ObservationIgnored private let onReachable: @MainActor () -> Void
    @ObservationIgnored private let onSignedIn: @MainActor () -> Void
    @ObservationIgnored private let tell: @MainActor (LocalizedText) -> Void
    @ObservationIgnored private let log: @Sendable (String) -> Void
    /// Nil once closed: the core ends only with its last reference.
    @ObservationIgnored private var calls: (any AccountCalls)?
    @ObservationIgnored private var feed: AccountFeed?

    /// The models' closures need this model before it is whole. They hold it weakly: it owns them.
    @MainActor
    private final class Owner {
        weak var account: AccountModel?
    }

    /// `onShow` runs after each state shown, `onSignedIn` before it when the account became signed in,
    /// `onLeft` when whoever was signed in no longer is, `onReachable` when somebody has signed in or the
    /// connection is back, `onList` after each list of rooms, `onSearch` when the person opens the search;
    /// `onNotice` gets the notices once the state from before each is shown; `onLink` the address that the
    /// account's browser window gave back, with the window's number; `tell` posts a message, `takeBack` takes one
    /// away that is not true any more; `isOpen`: a page has this room open; `isOnTop`: and nothing lies over it;
    /// `named`: a room's name for a sentence that can stand over another workspace.
    init(
        calls: any AccountCalls, tracker: CallTracker, browser: BrowserDriver, clock: ModelClock = .system,
        sendingTime: (any SendingTime)? = nil, texts: (any TextFiles)? = nil,
        isOpen: @escaping @MainActor (String) -> Bool = { _ in false },
        isOnTop: @escaping @MainActor (String) -> Bool = { _ in false },
        named: @escaping @MainActor (String) -> String = { $0 },
        onShow: @escaping @MainActor () -> Void, onLeft: @escaping @MainActor () -> Void = {},
        onReachable: @escaping @MainActor () -> Void = {}, onList: @escaping @MainActor () -> Void = {},
        onSearch: @escaping @MainActor () -> Void = {},
        onSignedIn: @escaping @MainActor () -> Void,
        onNotice: @escaping @MainActor (AccountNotice) -> Void, onLink: @escaping @MainActor (String, Int) -> Void,
        tell: @escaping @MainActor (LocalizedText) -> Void,
        takeBack: @escaping @MainActor (LocalizedText) -> Void = { _ in },
        log: @escaping @Sendable (String) -> Void
    ) {
        let owner = Owner()
        let state = calls.state()
        self.calls = calls
        self.tracker = tracker
        self.clock = clock
        let composers = Composers(
            clock: clock, time: sendingTime,
            store: TextStore(server: calls.serverId(), files: texts, clock: clock, log: log), log: log)
        self.composers = composers
        leftRooms = LeftRooms(isOpen: isOpen, named: named, tell: tell)
        self.isOnTop = isOnTop
        self.named = named
        self.onShow = onShow
        self.onLeft = onLeft
        self.onReachable = onReachable
        self.onSignedIn = onSignedIn
        self.tell = tell
        self.log = log
        id = calls.serverId()
        info = calls.info()
        self.state = state
        stateSince = clock.now()
        let strip = StripModel(clock: clock)
        let rooms = RoomListModel(
            strip: strip, filter: FilterSender(calls: calls, tracker: tracker, clock: clock), onSearch: onSearch)
        self.strip = strip
        self.rooms = rooms
        composers.onMarks = { [weak rooms] in rooms?.offer(texts: $0) }
        composers.onUnsaved = { $0 ? tell(L10n.mobile_composer_unsaved) : takeBack(L10n.mobile_composer_unsaved) }
        composers.isOnTop = isOnTop
        composers.isThere = { [weak rooms] in rooms?.place($0) != .gone }
        login = LoginModel(
            calls: calls, tracker: tracker, windows: browser, state: state,
            address: { owner.account?.info.url ?? "" }, readState: { owner.account?.readState() }, onLink: onLink,
            tell: tell, log: log)
        owner.account = self
        let feed = AccountFeed(
            calls: calls,
            onState: { [weak self] in self?.show($0) },
            onRoomList: {
                rooms.take($0)
                composers.take($0)
                onList()
            },
            onNotice: onNotice)
        self.feed = feed
        // The state already shown; the list comes with it when somebody is signed in.
        feed.offer(state)
    }

    /// One at a time. Signs out on this device also when the server cannot be asked; the sentence
    /// of the message says that it did not confirm.
    public func signOut() async {
        guard let calls, !signingOut else { return }
        signingOut = true
        end(.signedOut)
        signOuts += 1
        let number = signOuts
        var failure: LocalizedText?
        do {
            try await tracker.run { [composers] in
                await composers.deleted()
                try await calls.logout(everywhere: false)
            }
        } catch {
            log("sign-out not confirmed: \(ErrorName.of(error))")
            failure = Sentences.afterSignOut(error)
        }
        guard self.calls != nil else { return }
        // Signed out before this call returned: the flag may be a later one's.
        if number == signOuts { signingOut = false }
        readState()
        // It was refused, and somebody is signed in still: what they type from now on is kept again.
        if number == signOuts, Self.isIn(state) {
            composers.entered()
            if let user = state.me?.userId { composers.signedIn(user) }
        }
        if let failure { tell(failure) }
    }

    public func reconnect() {
        calls?.reconnect()
    }

    /// A picture of this workspace's server.
    func fetchAsset(_ address: String) async throws -> Asset {
        guard let calls else { throw FfiError.AccountStopped }
        return try await tracker.run { try await calls.fetchAsset(address) }
    }

    /// The message of this server that a link names; nil: it is for the browser.
    func linkTarget(_ link: String) async -> LinkTarget? {
        guard let calls else { return nil }
        return try? await tracker.run { await calls.linkTarget(link) }
    }

    /// Whoever asks closes the room, also when it is not wanted any more.
    func open(_ room: AskedRoom) async throws -> OpenedRoom {
        guard let calls else { throw FfiError.AccountStopped }
        let feed = RoomFeed()
        do {
            let opened = try await tracker.run { try await calls.openTarget(room, observer: feed.relay) }
            let room = OpenedRoom(calls: opened, feed: feed)
            guard self.calls != nil else {
                room.close()
                throw FfiError.AccountStopped
            }
            return room
        } catch {
            feed.close()
            // Nor is the app's own end a failure, or that there is no such room.
            guard self.calls != nil else { throw error }
            if case .unknownRoom? = (error as? FfiError)?.info().kind { throw error }
            log("room of a link not opened: \(ErrorName.of(error))")
            throw error
        }
    }

    /// Opens a room of this workspace, or goes on with the `opened` one. Whoever asks closes the model;
    /// `isInFront`: the room's page is on top of everything; `onGone`: the room is not there any more.
    func room(
        _ rid: String, opened: OpenedRoom? = nil, isInFront: @escaping @MainActor () -> Bool,
        onGone: @escaping @MainActor () -> Void
    ) -> RoomModel? {
        guard let calls else {
            opened?.close()
            return nil
        }
        let around = RoomSurroundings(
            clock: clock, isInFront: isInFront, isOnTop: { [isOnTop] in isOnTop(rid) },
            row: { [rooms] in if case .shown(let row) = rooms.place(rid) { row } else { nil } },
            named: named, tell: tell)
        if let opened {
            return RoomModel(
                opened, account: calls, tracker: tracker, around: around, desk: composers.desk(rid), onGone: onGone,
                log: log)
        }
        return RoomModel(
            rid: rid, account: calls, tracker: tracker, around: around, desk: composers.desk(rid), onGone: onGone,
            log: log)
    }

    /// Closes the model of a room whose page is gone. The room itself stays while something of it is on its way.
    func leave(_ room: RoomModel) { leftRooms.take(room) }

    /// The page of the room has said that it is not there any more.
    func saidGone(_ rid: String) { leftRooms.saidGone(rid) }

    /// How it ends for what was typed here. In each case the memory is emptied and no room is waited for.
    private enum End {
        /// By the person: nothing stays, also on the disk.
        case signedOut
        /// By the server, or somebody else is here now: it is kept for the same person.
        case sessionEnded
        /// The core has removed the workspace.
        case removed
        /// The app's model ends: all is written and nothing deleted.
        case closed
    }

    private func end(_ end: End) {
        switch end {
        case .signedOut, .removed: composers.signedOut()
        case .sessionEnded: composers.sessionEnded()
        case .closed: composers.close()
        }
        leftRooms.drop()
    }

    /// Before the core is asked to remove the workspace: what was typed is on the disk, and nothing is written from now
    /// on.
    func removalBegins() async { await composers.hold() }

    func removalFailed() { composers.release() }

    /// Whoever is about to leave the app may not come back. Ends when what was typed is on the disk.
    @discardableResult
    func saveTexts() -> Task<Void, Never> { composers.save() }

    /// The app is in front.
    func readTexts() { composers.readAgain() }

    /// Which of what was typed a sign-out or a removal would delete. What belongs to a room that is not in the list any
    /// more nobody could read.
    func lostTexts() -> Set<LeaveLoss> { composers.lostTexts { rooms.place($0) != .gone } }

    /// After `close()`, when no call is under way any more: ends when all is on the disk.
    func textsWritten() async { await composers.idle() }

    /// The app came to the front or went to the background.
    func scene(inFront: Bool) {
        if !inFront { rooms.letGo() }
        composers.scene(inFront: inFront)
        strip.scene(inFront: inFront)
    }

    /// Whether an encryption password that leaving would delete was not saved yet.
    func pendingPassphrase() async throws -> Bool {
        guard let calls else { throw FfiError.AccountStopped }
        return try await tracker.run { try await calls.encryptionPendingPassphrase() }
    }

    /// `isRemoved`: the core has no such workspace any more.
    func close(isRemoved: Bool = false) {
        end(isRemoved ? .removed : .closed)
        feed?.close()
        feed = nil
        login.close()
        rooms.close()
        strip.close()
        calls = nil
    }

    /// The facade's state shows a call's result when the call returns; the observer brings it later.
    func readState() {
        guard let calls else { return }
        feed?.offer(calls.state())
    }

    private func show(_ state: AccountSnapshot) {
        guard let calls else { return }
        // Empty for a server that is gone: what was shown stays.
        let next = calls.info()
        if !next.url.isEmpty { info = next }
        // A call that changed nothing brings the same state again: its times go on.
        if state.revision != self.state.revision { stateSince = clock.now() }
        let entered = state.phase == .signedIn && self.state.phase != .signedIn
        let isBack = Self.isOnline(state) && !Self.isOnline(self.state)
        self.state = state
        let session = rooms.take(state)
        if session == .left || session == .replaced {
            strip.drop()
            said.drop()
            end(.sessionEnded)
            onLeft()
        }
        if session == .entered || session == .replaced { composers.entered() }
        if Self.isIn(state), let user = state.me?.userId {
            composers.signedIn(user)
        } else {
            composers.nobodyKnown()
        }
        composers.online(Self.isOnline(state))
        if session != .left, Self.isIn(state) { strip.show(state, at: stateSince) }
        if session == .entered || session == .replaced { feed?.readList() }
        if isBack || session == .entered || session == .replaced { onReachable() }
        if case .signedOut = state.phase { signingOut = false }
        login.show(state)
        if entered { onSignedIn() }
        onShow()
    }

    private static func isIn(_ state: AccountSnapshot) -> Bool { [.signedIn, .suspended].contains(state.phase) }

    private static func isOnline(_ state: AccountSnapshot) -> Bool {
        state.phase == .signedIn && state.connection == .online
    }
}

extension AccountModel: CustomReflectable {
    /// `dump` would print the server, the user and the rooms.
    public nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
