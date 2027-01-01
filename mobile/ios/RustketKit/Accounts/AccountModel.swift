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

    /// The changes of messages that are on their way.
    public let changes: MessageChanges
    /// The last ones that are done, oldest first, to be told by ear: two can end before anybody looks. That one failed
    /// is told here.
    public private(set) var lastDones: [ChangeDone] = []
    public var lastDone: ChangeDone? { lastDones.last }
    static let mostDones = 8

    /// The card of a person and the report.
    public let people: People
    public let encryption: EncryptionModel

    @ObservationIgnored private let composers: Composers
    @ObservationIgnored private let leftRooms: LeftRooms
    @ObservationIgnored private let files: AccountFiles
    /// The files that are loaded or loading, for all rooms.
    public var downloads: Downloads { files.downloads }
    @ObservationIgnored private let tracker: CallTracker
    @ObservationIgnored private let clock: ModelClock
    /// Which sign-out `signingOut` belongs to.
    @ObservationIgnored private var signOuts = 0
    @ObservationIgnored private let isOnTop: @MainActor (Chat) -> Bool
    @ObservationIgnored private let areThreadsOnTop: @MainActor (String) -> Bool
    @ObservationIgnored private let named: @MainActor (String) -> String
    @ObservationIgnored private let onShow: @MainActor () -> Void
    @ObservationIgnored private let onLeft: @MainActor () -> Void
    @ObservationIgnored private let onReachable: @MainActor () -> Void
    @ObservationIgnored private let onSignedIn: @MainActor () -> Void
    @ObservationIgnored private let tell: @MainActor (LocalizedText) -> Void
    @ObservationIgnored private let onUnseen: @MainActor () -> Void
    @ObservationIgnored private let notifies: @MainActor () -> Bool
    @ObservationIgnored private let onKeys: @MainActor () -> Void
    @ObservationIgnored private let log: @Sendable (String) -> Void
    /// Nil once closed: the core ends only with its last reference.
    @ObservationIgnored private var calls: (any AccountCalls)?
    @ObservationIgnored private var feed: AccountFeed?
    @ObservationIgnored private var isInFront = false

    /// The models' closures need this model before it is whole. They hold it weakly: it owns them.
    @MainActor
    private final class Owner {
        weak var account: AccountModel?
    }

    /// `onShow` runs after each state shown, `onSignedIn` before it when the account became signed in,
    /// `onLeft` when whoever was signed in no longer is, `onReachable` when somebody has signed in or the
    /// connection is back, `onList` after each list of rooms, with whether a room was read until later than the
    /// list before said; `onSearch` when the person opens the search;
    /// `onNotice` gets the notices once the state from before each is shown; `onLink` the address that the
    /// account's browser window gave back, with the window's number; `tell` posts a message; `onUnsaved`: the
    /// disk refuses, and something typed here goes with the process, or that is over; `openPages`: those of this
    /// room and its threads on which it is open; `isOnTop`: a page of this one is there and nothing lies over it;
    /// `areThreadsOnTop`: the same of the list of this room's threads; `openThreads`: the lists that are open;
    /// `named`: a room's name for a sentence that can stand over another workspace; `onUnseen`: a room that was before
    /// the person's eyes is not any more, and what is taken away for a room that is seen has to know it now;
    /// `onUploadFailed`: files were not sent there;
    /// `notifies`: the phone shows the notifications that servers send; `onKeys`: its encryption keys stand otherwise.
    init(
        calls: any AccountCalls, tracker: CallTracker, browser: BrowserDriver, clock: ModelClock = .system,
        sendingTime: (any SendingTime)? = nil, texts: (any TextFiles)? = nil, disk: any FileDisk = NoDisk(),
        sounds: SoundModel? = nil,
        outgoing: any OutgoingDisk = NoOutgoing(), cleaner: FileCleaner? = nil,
        openPages: @escaping @MainActor (String) -> [RoomModel] = { _ in [] },
        isOnTop: @escaping @MainActor (Chat) -> Bool = { _ in false },
        areThreadsOnTop: @escaping @MainActor (String) -> Bool = { _ in false },
        openThreads: @escaping @MainActor () -> [ThreadListModel] = { [] },
        named: @escaping @MainActor (String) -> String = { $0 },
        onShow: @escaping @MainActor () -> Void, onLeft: @escaping @MainActor () -> Void = {},
        onReachable: @escaping @MainActor () -> Void = {},
        onList: @escaping @MainActor (Bool) -> Void = { _ in },
        onSearch: @escaping @MainActor () -> Void = {},
        onSignedIn: @escaping @MainActor () -> Void,
        onNotice: @escaping @MainActor (AccountNotice) -> Void, onLink: @escaping @MainActor (String, Int) -> Void,
        tell: @escaping @MainActor (LocalizedText) -> Void,
        onUnsaved: @escaping @MainActor (Bool) -> Void = { _ in },
        onUploadFailed: @escaping @MainActor (Chat) -> Void = { _ in },
        onUnseen: @escaping @MainActor () -> Void = {},
        notifies: @escaping @MainActor () -> Bool = { false },
        onKeys: @escaping @MainActor () -> Void = {},
        log: @escaping @Sendable (String) -> Void
    ) {
        let owner = Owner()
        let state = calls.state()
        self.calls = calls
        self.tracker = tracker
        self.clock = clock
        let composers = Composers(
            clock: clock, time: sendingTime,
            store: TextStore(server: calls.serverId(), files: texts, asksCore: true, clock: clock, log: log), log: log)
        self.composers = composers
        composers.makeIds { [weak calls] in calls?.newMessageId() }
        composers.ask { [weak calls] in
            guard let calls, let user = Self.user(calls.state()) else { throw CancellationError() }
            let kept: [CoreMessage]
            do {
                kept = try await tracker.run { try await calls.keptMessages() }
            } catch {
                // At rest the core may not have opened what it saves, which is no fault.
                throw calls.state().phase == .suspended ? CancellationError() : error
            }
            // The state says that a session has ended before its messages are gone.
            guard Self.user(calls.state()) == user else { throw CancellationError() }
            return kept
        }
        let outgoing = OutgoingFiles(disk: outgoing, cleaner: cleaner, tracker: tracker, clock: clock, log: log)
        outgoing.onFailed = onUploadFailed
        outgoing.onLeft = { tell(L10n.mobile_send_files_left) }
        outgoing.threadGoes = { [weak composers] in composers?.threadIsGone($0) }
        composers.wordsWithFiles = { [weak outgoing] in outgoing?.threadIsGone($0) }
        composers.onListed = { [weak outgoing] in outgoing?.listed($0) }
        composers.onRoomGone = { tell(Self.goneWithMessage($0.map(named))) }
        leftRooms = LeftRooms(
            openPages: openPages, named: named, tell: tell, onSaidGone: { [weak composers] in composers?.saidGone($0) },
            threadIsGone: { [weak composers] in composers?.threadIsGone($0) })
        changes = MessageChanges(tracker: tracker, clock: clock, log: log)
        files = AccountFiles(
            downloads: Downloads(calls: calls, tracker: tracker, clock: clock, disk: disk, log: log),
            copies: SharedCopies(disk), disk: disk, sounds: sounds ?? SoundModel(nil), outgoing: outgoing)
        people = People(calls: PersonCalls(calls, tracker: tracker), clock: clock, log: log)
        encryption = EncryptionModel(calls: calls, tracker: tracker, clock: clock, tell: tell, log: log)
        self.isOnTop = isOnTop
        self.areThreadsOnTop = areThreadsOnTop
        self.named = named
        self.onShow = onShow
        self.onLeft = onLeft
        self.onReachable = onReachable
        self.onSignedIn = onSignedIn
        self.tell = tell
        self.onUnseen = onUnseen
        (self.notifies, self.onKeys) = (notifies, onKeys)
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
        composers.onThreads = { [weak composers] rid in
            guard let composers else { return }
            let (threads, hasAny) = (composers.threads(of: rid), composers.hasThreads(in: rid))
            for page in openPages(rid) { page.texts(in: threads, hasAny: hasAny) }
        }
        composers.onTexts = { for list in openThreads() { list.textsChanged() } }
        composers.onUnsaved = onUnsaved
        composers.isOnTop = isOnTop
        login = LoginModel(
            calls: calls, tracker: tracker, windows: browser, state: state,
            address: { owner.account?.info.url ?? "" }, readState: { owner.account?.readState() }, onLink: onLink,
            tell: tell, log: log)
        owner.account = self
        changes.told = { [weak self] in self?.changed($0) }
        encryption.readState = { [weak self] in self?.readState() }
        encryption.onChange = { [weak self] in self?.onKeys() }
        people.tell = { [weak self] in self?.tells($0, of: $1?.chat, named: $1?.name) }
        let feed = AccountFeed(
            calls: calls,
            onState: { [weak self] in self?.show($0) },
            onRoomList: {
                let isReadFurther = rooms.take($0)
                composers.take($0)
                onList(isReadFurther)
            },
            onNotice: { [weak self] in
                self?.noticed($0)
                onNotice($0)
            })
        self.feed = feed
        // The state already shown; the list comes with it when somebody is signed in.
        feed.offer(state)
        self.files.outgoing.onSent = { [weak self] in self?.readState() }
    }

    /// One at a time. Signs out on this device also when the server cannot be asked; the sentence
    /// of the message says that it did not confirm.
    public func signOut() async {
        guard let calls, !signingOut else { return }
        // Of the session that ends now.
        let mayStillCome = notificationsMayStillCome
        let isConfirmed = First<Bool>()
        underWay = (isConfirmed, mayStillCome)
        signingOut = true
        login.forgetUser()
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
            failure = Sentences.afterSignOut(error).map { mayStillCome ? L10n.mobile_push_may_still_come : $0 }
        }
        isConfirmed.come(failure == nil)
        guard self.calls != nil else { return }
        // Signed out before this call returned: the flag may be a later one's.
        if number == signOuts {
            signingOut = false
            underWay = nil
        }
        readState()
        // It was refused, and somebody is signed in still: what they type from now on is kept again.
        if number == signOuts, Self.isIn(state) {
            composers.entered()
            if let user = state.me?.userId { composers.signedIn(user) }
            changes.release()
            people.release()
        } else if number == signOuts {
            changes.drop()
            people.drop()
        }
        if let failure {
            isUnsaid = false
            tell(failure)
        }
    }

    /// How long a removal waits for the server's word on the sign-out.
    static let patience = Duration.seconds(10)

    /// A sign-out that the server has not answered yet: the sign-in is there before that, with "Remove workspace". A
    /// removal waits for the same answer. Ends with the next sign-in.
    private var underWay: (isConfirmed: First<Bool>, mayStillCome: Bool)?
    /// What the last removal would have said. It failed and said only that, so the next one says it.
    private var isUnsaid = false

    /// Between `removalBegins()` and the removal, which does not say whether the server has heard of the sign-out. What
    /// was typed stays as it is held. True: the server did not confirm in time, and its notifications may still come.
    func signOutToBeRemoved() async -> Bool {
        guard calls != nil else { return false }
        guard underWay != nil || Self.isIn(state) else { return isUnsaid }
        let (isConfirmed, mayStillCome) = underWay ?? (First<Bool>(), notificationsMayStillCome)
        let until = clock.now() + Self.patience
        if underWay == nil { Task { isConfirmed.come(await isSignedOut()) } }
        let limit = Task { [clock, log] in
            do { try await clock.wait(until) } catch { return }
            guard !Task.isCancelled else { return }
            log("sign-out not confirmed in time")
            isConfirmed.come(false)
        }
        defer { limit.cancel() }
        isUnsaid = await !isConfirmed.came() && mayStillCome
        return isUnsaid
    }

    /// Also true when there was nobody to sign out any more.
    private func isSignedOut() async -> Bool {
        guard let calls else { return true }
        do {
            try await tracker.run { try await calls.logout(everywhere: false) }
        } catch {
            log("sign-out not confirmed: \(ErrorName.of(error))")
            return Sentences.afterSignOut(error) == nil
        }
        return true
    }

    /// The server may hold the phone's address, and the phone shows what it sends.
    private var notificationsMayStillCome: Bool { notifies() && PushRules.mayBeHeld(state.push.status) }

    public func reconnect() {
        calls?.reconnect()
    }

    /// A picture of this workspace's server.
    func fetchAsset(_ address: String) async throws -> Asset {
        guard let calls else { throw FfiError.AccountStopped }
        return try await tracker.run { try await calls.fetchAsset(address) }
    }

    /// The same for a file that a row draws as it is: the viewer and "Share" find it on the disk then, and nobody asks
    /// the server for it again.
    func fetchWhole(_ address: String, _ file: WholeFile) async throws -> Asset {
        do {
            return try await files.downloads.asset(address, name: file.name)
        } catch FfiError.Storage {
            // A full disk takes no picture from a row.
            return try await fetchAsset(address)
        }
    }

    /// The message of this server that a link names; nil: it is for the browser.
    func linkTarget(_ link: String) async -> LinkTarget? {
        guard let calls else { return nil }
        return try? await tracker.run { await calls.linkTarget(link) }
    }

    /// Whoever asks closes the room, also when it is not wanted any more.
    func open(_ room: AskedRoom) async throws -> OpenedRoom {
        try await opened("room of a link") { try await $0.openTarget(room, observer: $1) }
    }

    /// The same, the direct message with this person.
    func openPerson(_ username: String) async throws -> OpenedRoom {
        try await opened("direct message") { try await $0.openPerson(username, observer: $1) }
    }

    /// `what`: for the log.
    private func opened(
        _ what: String,
        _ open: @Sendable (any AccountCalls, any RoomObserver) async throws -> any RoomCalls
    ) async throws -> OpenedRoom {
        guard let calls else { throw FfiError.AccountStopped }
        let feed = RoomFeed()
        do {
            let opened = try await tracker.run { try await open(calls, feed.relay) }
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
            log("\(what) not opened: \(ErrorName.of(error))")
            throw error
        }
    }

    /// Opens a room or a thread of this workspace, or goes on with the `opened` one. Whoever asks closes the model;
    /// `isInFront`: the room's page is on top of everything; `goesOn`, `elsewhere`: `RoomSurroundings`; `opener`,
    /// `onGone`, `onThreadGone`: `RoomModel`.
    func room(
        _ chat: Chat, by opener: String? = nil, opened: OpenedRoom? = nil, isInFront: @escaping @MainActor () -> Bool,
        goesOn: @escaping @MainActor () -> Void = {},
        elsewhere: @escaping @MainActor (FoundElsewhere) -> Void = { _ in },
        onGone: @escaping @MainActor () -> Void,
        onThreadGone: @escaping @MainActor (LocalizedText?) -> Void = { _ in }
    ) -> RoomModel? {
        guard let calls else {
            opened?.close()
            return nil
        }
        let around = RoomSurroundings(
            clock: clock, isInFront: isInFront, isOnTop: { [isOnTop] in isOnTop(chat) },
            row: { [rooms] in if case .shown(let row) = rooms.place(chat.rid) { row } else { nil } },
            named: named, unseen: onUnseen, tell: tell, goesOn: goesOn,
            deletes: { [weak composers] in composers?.deletes($0, in: chat) },
            saidLost: { [weak leftRooms] in leftRooms?.saidGone(chat) },
            lostByLeft: { [weak leftRooms] in leftRooms?.end(ofGone: chat) },
            isThreadOnTop: { [isOnTop] in isOnTop(Chat(rid: chat.rid, thread: $0)) },
            threadIsGone: { [weak composers] in composers?.threadIsGone(chat) }, elsewhere: elsewhere,
            isUnderPerson: { [weak people, weak encryption] in people?.over != nil || encryption?.hasPage == true },
            keys: { [weak encryption] in encryption?.now ?? KeysNow() })
        let desk = composers.desk(chat)
        let onGone = { [outgoing = files.outgoing] in
            outgoing.roomIsGone(chat.rid)
            onGone()
        }
        let model =
            if let opened {
                RoomModel(
                    opened, account: calls, tracker: tracker, around: around, desk: desk, changes: changes,
                    files: files, onGone: onGone, onThreadGone: onThreadGone, log: log)
            } else {
                RoomModel(
                    chat: chat, by: opener, account: calls, tracker: tracker, around: around, desk: desk,
                    changes: changes, files: files, onGone: onGone, onThreadGone: onThreadGone, log: log)
            }
        model.texts(in: composers.threads(of: chat.rid), hasAny: composers.hasThreads(in: chat.rid))
        return model
    }

    /// The list of the threads of a room, over its page `room`. Whoever asks closes the model; `goesOn`, `onEnd`:
    /// `ThreadListModel`.
    func threads(
        of rid: String, over room: RoomModel?, goesOn: @escaping @MainActor () -> Void,
        onEnd: @escaping @MainActor () -> Void
    ) -> ThreadListModel? {
        guard calls != nil else { return nil }
        let list = ThreadListModel(
            rid: rid, room: room?.calls, header: room?.newest?.header, tracker: tracker, clock: clock,
            changes: changes, texts: { [weak composers] in composers?.waiting(in: rid) ?? [] }, goesOn: goesOn,
            onEnd: onEnd, log: log)
        room?.threadList = list
        return list
    }

    /// Closes the model of a room whose page is gone. The room itself stays while something of it is on its way.
    func leave(_ room: RoomModel) {
        leftRooms.take(room)
        composers.left(room.chat)
    }

    /// The page of the room says that it is not there any more: the sentence for that. The messages of a room that is
    /// only out of the list, as a hidden or an archived one, stay: whoever hears of its end later still tells of them.
    func saysGone(_ rid: String, _ name: String?, hasEnded: Bool) -> LocalizedText {
        guard composers.losesMessage(rid, hasEnded: hasEnded) else { return L10n.mobile_room_closed_gone }
        leftRooms.saidGone(rid)
        composers.saidGone(rid)
        return Self.goneWithMessage(name.map(named))
    }

    private static func goneWithMessage(_ room: String?) -> LocalizedText {
        room.map { L10n.mobile_room_left_gone(room: $0) } ?? L10n.mobile_room_left_gone_unnamed
    }

    /// The room's name stands before the sentence wherever that is not on top. Nil: it is of no room, or has no name.
    private func tells(_ sentence: LocalizedText, of chat: Chat?, named name: String?) {
        guard let chat, let name, !isOnTop(chat) else { return tell(sentence) }
        tell(L10n.mobile_notice_in_room(room: named(name), text: sentence))
    }

    private func changed(_ told: ChangeTold) {
        switch told.end {
        case .done:
            if told.change == .delete { composers.deleted(told.message, in: told.chat.rid) }
            let number = (lastDone?.number ?? 0) + 1
            let one = ChangeDone(number: number, rid: told.chat.rid, message: told.message, change: told.change)
            lastDones = lastDones.suffix(Self.mostDones - 1) + [one]
        case .failed(_, let sentence):
            let isSeen = told.isOfList ? areThreadsOnTop(told.chat.rid) : isOnTop(told.chat)
            tell(isSeen ? sentence : L10n.mobile_notice_in_room(room: named(told.room), text: sentence))
        }
    }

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
        case .signedOut:
            changes.hold()
            people.hold()
        case .sessionEnded:
            changes.drop()
            people.drop()
        case .removed, .closed:
            changes.close()
            people.close()
        }
        switch end {
        case .signedOut, .removed: composers.signedOut()
        case .sessionEnded: composers.sessionEnded()
        case .closed: composers.close()
        }
        switch end {
        case .signedOut, .sessionEnded: encryption.drop()
        case .removed, .closed: encryption.close()
        }
        leftRooms.drop()
        files.copies.drop()
        files.sounds.stop(account: files.id)
        switch end {
        case .signedOut, .sessionEnded:
            files.downloads.drop()
            files.outgoing.drop()
        case .removed, .closed:
            files.downloads.close()
            files.outgoing.close()
        }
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

    /// Which of what was typed or chosen a sign-out or a removal would delete.
    func lostTexts() -> Set<LeaveLoss> { composers.lostTexts().union(files.outgoing.hasFiles ? [.files] : []) }

    /// After `close()`, when no call is under way any more: ends when all is on the disk, and no file of ours is left
    /// there.
    func textsWritten() async {
        await composers.idle()
        await files.outgoing.idle()
    }

    /// A sheet hands its files over just now.
    var sendsFiles: Bool { files.outgoing.isSending }

    /// Of all rooms. Nil once closed.
    func uploadsSummary() -> UploadsSummary? { calls?.uploadsSummary() }

    private func noticed(_ notice: AccountNotice) {
        switch notice {
        case .uploadFailed(let rid, let tmid): files.outgoing.failedUnseen(Chat(rid: rid, thread: tmid))
        case .uploadsCut: takesCut()
        default: break
        }
    }

    /// The files that the end of an earlier process cut off may not have been told of yet.
    @ObservationIgnored private var mayBeCut = true
    @ObservationIgnored private var isAskingForCut = false

    private func takesCut() {
        mayBeCut = true
        askForCut()
    }

    /// Each is named once: only when the person is there to read it.
    private func askForCut() {
        guard mayBeCut, !isAskingForCut, isInFront, state.phase == .signedIn, let calls else { return }
        (mayBeCut, isAskingForCut) = (false, true)
        Task {
            do {
                let files = try await tracker.run { try await calls.takeCutUploads() }
                if let words = CutWords.of(files) { tell(words) }
                isAskingForCut = false
                // A notice has come meanwhile.
                askForCut()
            } catch {
                log("cut uploads not named: \(ErrorName.of(error))")
                (mayBeCut, isAskingForCut) = (true, false)
            }
        }
    }

    /// The app came to the front or went to the background.
    func scene(inFront: Bool) {
        isInFront = inFront
        if inFront { askForCut() } else { rooms.letGo() }
        composers.scene(inFront: inFront)
        strip.scene(inFront: inFront)
        encryption.scene(inFront: inFront)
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
        if session == .entered { encryption.drop() }
        encryption.take(state)
        if session == .entered || session == .replaced {
            composers.entered()
            underWay = nil
            isUnsaid = false
        }
        composers.coreKeeps(state.keptRevision)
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
        askForCut()
        onShow()
    }

    private static func isIn(_ state: AccountSnapshot) -> Bool { [.signedIn, .suspended].contains(state.phase) }

    /// Nil: nobody is signed in, or it is not known who.
    private static func user(_ state: AccountSnapshot) -> String? { isIn(state) ? state.me?.userId : nil }

    private static func isOnline(_ state: AccountSnapshot) -> Bool {
        state.phase == .signedIn && state.connection == .online
    }
}

extension AccountModel: CustomReflectable {
    /// `dump` would print the server, the user and the rooms.
    public nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
