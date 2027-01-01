import Foundation
import RustketCore

@testable import RustketKit

extension AccountModel {
    /// For a test that looks at neither notices nor messages.
    convenience init(calls: any AccountCalls, tracker: CallTracker, log: @escaping @Sendable (String) -> Void) {
        self.init(
            calls: calls, tracker: tracker, browser: .none, onShow: {}, onSignedIn: {}, onNotice: { _ in },
            onLink: { _, _ in },
            tell: { _ in }, log: log)
    }
}

extension BrowserDriver {
    /// For a test without a browser sign-in.
    static var none: BrowserDriver {
        BrowserDriver(window: nil, mayOpen: { _ in false }, onSettled: {}, log: { _ in })
    }
}

/// An account whose calls the test answers. As in the facade, `state()` shows a call's result when
/// the call returns; the observer is told only by the test (`publish`, `notify`).
final class FakeAccount: AccountCalls, @unchecked Sendable {
    /// The number of the sign-in, from 1, and its password, which the fake itself never keeps.
    typealias Login = @Sendable (_ number: Int, _ password: String) async throws -> LoginOutcome

    typealias Begin = @Sendable (_ service: String?) async throws -> BrowserLoginRequest

    let id: String
    let people = FakePeople()
    private let lock = NSLock()
    private var shownInfo: AccountInfo
    private var shownState: AccountSnapshot
    private var shownList: RoomListSnapshot
    private var currentObserver: (any AccountObserver)?
    private var madeCalls: [String] = []
    private var readCount = 0
    private var users: [String] = []
    private var loginAnswer: Login?
    private var logoutAnswer: (@Sendable () async throws -> Void)?
    private var reloadAnswer: (@Sendable () async throws -> LoginOptions)?
    private var codeAnswer: (@Sendable (_ code: String) async throws -> LoginOutcome)?
    private var mailAnswer: (@Sendable () async throws -> Void)?
    private var pendingAnswer: (@Sendable () async throws -> Bool)?
    private var unlockAnswer: (@Sendable (_ password: String) async throws -> Void)?
    private var wordsAnswer: (@Sendable () async throws -> String)?
    private var savedAnswer: (@Sendable () async throws -> Void)?
    private var retryAnswer: (@Sendable () async throws -> Void)?
    private var beginAnswer: Begin?
    private var cancelHeld = false
    private var cancelOwed = false
    private var confirmAnswer: (@Sendable (_ id: UInt64, _ accept: Bool) async throws -> LoginOutcome)?
    private var begunServices: [String?] = []
    private var givenFilters: [String] = []
    private var filterAnswer: (@Sendable (_ filter: String) -> Void)?
    private var askedAssets: [String] = []
    private var assetAnswer: (@Sendable (_ url: String) async throws -> Asset)?
    private var askedDownloads: [DownloadAsk] = []
    private var downloadAnswer: (@Sendable (_ ask: DownloadAsk) async throws -> DownloadedFile)?
    private var openedRooms: [FakeRoom] = []
    /// Of all its rooms.
    let outbox = FakeOutbox()
    private var askedRooms: [String] = []
    private var askedBy: [String?] = []
    private var openChatAnswer: (@Sendable (_ chat: Chat) async throws -> Void)?
    private var openedAnswer: (@Sendable (_ room: FakeRoom) -> Void)?
    private var openAnswer: (@Sendable (_ rid: String) async throws -> Void)?
    private var firstTimeline: TimelineSnapshot?
    private var askedTargets: [AskedRoom] = []
    private var targetAnswer: (@Sendable (_ room: AskedRoom) async throws -> TimelineSnapshot)?
    private var askedLinks: [String] = []
    private var linkAnswer: (@Sendable (_ link: String) async -> LinkTarget?)?
    private var keptAnswer: (@Sendable () async throws -> [CoreMessage])?
    private var keptCount = 0
    private var hasAnswered = false
    private var takenCount = 0
    private var newIds = 0
    private var cutAnswer: (@Sendable () async throws -> [CutUpload])?
    private var summary = UploadsSummary(active: 0, sent: 0, total: 0, failures: 0, lastFailure: nil)

    init(_ id: String = "a", state: AccountSnapshot? = nil) {
        self.id = id
        shownInfo = Records.info(id)
        shownState = state ?? Records.state(id: id)
        shownList = Records.list()
    }

    // What the test sees.

    /// The calls that do something, in order: "setObserver", "removeObserver", "login", "logout",
    /// "logoutEverywhere", "reload", "reconnect", "code", "mail", "cancel", "pending", "begin", "accept",
    /// "refuse".
    var calls: [String] { lock.withLock { madeCalls } }
    /// How often the info, the state or the list was read.
    var reads: Int { lock.withLock { readCount } }
    /// The users of the sign-ins, in order.
    var signIns: [String] { lock.withLock { users } }
    /// The services of the browser sign-ins, in order; nil: the web app.
    var begun: [String?] { lock.withLock { begunServices } }
    /// The filters of the room list, in order.
    var filters: [String] { lock.withLock { givenFilters } }
    /// The addresses of the pictures asked for, in order.
    var assets: [String] { lock.withLock { askedAssets } }
    /// The rooms asked for, in order, and those that were opened.
    var asked: [String] { lock.withLock { askedRooms } }
    var opened: [FakeRoom] { lock.withLock { openedRooms } }
    /// The rooms of links asked for, and the links looked at, in order.
    var targets: [AskedRoom] { lock.withLock { askedTargets } }
    var links: [String] { lock.withLock { askedLinks } }
    var observer: (any AccountObserver)? { lock.withLock { currentObserver } }

    // What the test sets. An answer that is not set succeeds and changes the phase.

    func set(_ info: AccountInfo) { lock.withLock { shownInfo = info } }

    func set(_ state: AccountSnapshot) { lock.withLock { shownState = state } }

    func set(_ list: RoomListSnapshot) { lock.withLock { shownList = list } }

    /// `cancelLogin()` changes the state only later, as the facade may.
    var holdsCancel: Bool {
        get { lock.withLock { cancelHeld } }
        set { lock.withLock { cancelHeld = newValue } }
    }

    /// Does what a held `cancelLogin()` has left. The core takes its commands in order: before the next
    /// sign-in begins at the latest.
    func deliverCancel() {
        lock.withLock {
            guard cancelOwed else { return }
            cancelOwed = false
            guard shownState.login != nil else { return }
            shownState = Records.state(shownState.revision + 1, id: id, phase: .signedOut(reason: nil))
        }
    }

    /// The next revision of the state in another phase.
    func move(to phase: AccountPhase) {
        lock.withLock { shownState = Records.state(shownState.revision + 1, id: id, phase: phase) }
    }

    func onLogin(_ answer: @escaping Login) { lock.withLock { loginAnswer = answer } }

    func onLogout(_ answer: @escaping @Sendable () async throws -> Void) { lock.withLock { logoutAnswer = answer } }

    func onReload(_ answer: @escaping @Sendable () async throws -> LoginOptions) {
        lock.withLock { reloadAnswer = answer }
    }

    func onCode(_ answer: @escaping @Sendable (_ code: String) async throws -> LoginOutcome) {
        lock.withLock { codeAnswer = answer }
    }

    func onMail(_ answer: @escaping @Sendable () async throws -> Void) { lock.withLock { mailAnswer = answer } }

    /// Without an answer no encryption password waits.
    func onPending(_ answer: @escaping @Sendable () async throws -> Bool) {
        lock.withLock { pendingAnswer = answer }
    }

    /// Without an answer every password is right.
    func onUnlock(_ answer: @escaping @Sendable (_ password: String) async throws -> Void) {
        lock.withLock { unlockAnswer = answer }
    }

    /// The password that the phone made. Without an answer it is "maple cabin".
    func onWords(_ answer: (@Sendable () async throws -> String)?) { lock.withLock { wordsAnswer = answer } }

    /// Without an answer the password is forgotten.
    func onSaved(_ answer: (@Sendable () async throws -> Void)?) { lock.withLock { savedAnswer = answer } }

    /// Without an answer nothing changes.
    func onKeysRetry(_ answer: @escaping @Sendable () async throws -> Void) { lock.withLock { retryAnswer = answer } }

    /// The next revision of the state, with the keys so.
    func set(_ encryption: Encryption, insecure: Bool = false) {
        lock.withLock { shownState = Records.state(shownState, encryption, insecure: insecure) }
    }

    /// Without an answer a sign-in by link is pending, at the address `Records.page`.
    func onBegin(_ answer: @escaping Begin) { lock.withLock { beginAnswer = answer } }

    /// Without an answer accepting signs in and refusing ends the sign-in.
    func onConfirm(_ answer: @escaping @Sendable (_ id: UInt64, _ accept: Bool) async throws -> LoginOutcome) {
        lock.withLock { confirmAnswer = answer }
    }

    /// Runs in the call, off the main actor.
    func onFilter(_ answer: @escaping @Sendable (_ filter: String) -> Void) { lock.withLock { filterAnswer = answer } }

    /// Without an answer a picture is a PNG of no bytes.
    func onAsset(_ answer: @escaping @Sendable (_ url: String) async throws -> Asset) {
        lock.withLock { assetAnswer = answer }
    }

    /// What was asked to be downloaded, in order.
    var downloads: [DownloadAsk] { lock.withLock { askedDownloads } }

    /// Without an answer a file is there at once, a PNG of ten bytes.
    func onDownload(_ answer: @escaping @Sendable (_ ask: DownloadAsk) async throws -> DownloadedFile) {
        lock.withLock { downloadAnswer = answer }
    }

    /// Runs before the room is there; when it throws, there is none. Without one a room opens at once.
    func onOpen(_ answer: @escaping @Sendable (_ rid: String) async throws -> Void) {
        lock.withLock { openAnswer = answer }
    }

    /// What a room shows from the beginning, in place of an empty one that still loads.
    func opens(with timeline: TimelineSnapshot) { lock.withLock { firstTimeline = timeline } }

    /// What the room of a link shows once it is there. Without an answer there is no such room.
    func onTarget(_ answer: @escaping @Sendable (_ room: AskedRoom) async throws -> TimelineSnapshot) {
        lock.withLock { targetAnswer = answer }
    }

    /// Without an answer every link is for the browser.
    func onLink(_ answer: @escaping @Sendable (_ link: String) async -> LinkTarget?) {
        lock.withLock { linkAnswer = answer }
    }

    /// The next revision of the state, signed out, with this on the sign-in screen.
    func show(_ login: LoginScreen) {
        lock.withLock { shownState = Records.state(shownState.revision + 1, id: id, login: login) }
    }

    /// Gives the observer the state and the list as they are.
    func publish() throws {
        let (observer, state, list) = lock.withLock { (currentObserver, shownState, shownList) }
        try observer?.onState(state: state)
        try observer?.onRoomList(list: list)
    }

    func notify(_ notice: AccountNotice) throws {
        try observer?.onNotice(notice: notice)
    }

    // AccountCalls

    func serverId() -> String { id }

    func info() -> AccountInfo { read { shownInfo } }

    func state() -> AccountSnapshot {
        read {
            if hasAnswered { (hasAnswered, takenCount) = (false, takenCount + 1) }
            return shownState
        }
    }

    func roomList() -> RoomListSnapshot { read { shownList } }

    func setObserver(_ observer: (any AccountObserver)?) {
        let old = lock.withLock {
            madeCalls.append(observer == nil ? "removeObserver" : "setObserver")
            defer { currentObserver = observer }
            return currentObserver
        }
        // Let go outside the lock.
        _ = old
    }

    func loginPassword(user: String, password: String) async throws -> LoginOutcome {
        let (number, answer) = lock.withLock {
            madeCalls.append("login")
            users.append(user)
            return (users.count, loginAnswer)
        }
        if let answer { return try await answer(number, password) }
        move(to: .signedIn)
        return .signedIn
    }

    func submitTwoFactorCode(_ code: String) async throws -> LoginOutcome {
        let answer = lock.withLock {
            madeCalls.append("code")
            return codeAnswer
        }
        if let answer { return try await answer(code) }
        move(to: .signedIn)
        return .signedIn
    }

    func resendEmailCode() async throws {
        let answer = lock.withLock {
            madeCalls.append("mail")
            return mailAnswer
        }
        try await answer?()
    }

    /// The prompt goes, as in the facade.
    func cancelLogin() {
        let isHeld = lock.withLock {
            madeCalls.append("cancel")
            if cancelHeld { cancelOwed = true }
            return cancelHeld
        }
        if !isHeld { move(to: .signedOut(reason: nil)) }
    }

    func beginBrowserLogin(service: String?) async throws -> BrowserLoginRequest {
        deliverCancel()
        let answer = lock.withLock {
            madeCalls.append("begin")
            begunServices.append(service)
            return beginAnswer
        }
        if let answer { return try await answer(service) }
        show(Records.login(browser: .deepLink))
        return Records.request()
    }

    func confirmAccount(id: UInt64, accept: Bool) async throws -> LoginOutcome {
        let answer = lock.withLock {
            madeCalls.append(accept ? "accept" : "refuse")
            return confirmAnswer
        }
        if let answer { return try await answer(id, accept) }
        move(to: accept ? .signedIn : .signedOut(reason: nil))
        if accept { return .signedIn }
        throw FfiError.Cancelled
    }

    func encryptionPendingPassphrase() async throws -> Bool {
        let answer = lock.withLock {
            madeCalls.append("pending")
            return pendingAnswer
        }
        return try await answer?() ?? false
    }

    func encryptionUnlock(_ password: Secret) async throws {
        let answer = lock.withLock {
            madeCalls.append("unlock")
            return unlockAnswer
        }
        if let answer { return try await answer(password.reveal()) }
        set(.ready)
    }

    func encryptionPassphrase() async throws -> Secret {
        let answer = lock.withLock {
            madeCalls.append("words")
            return wordsAnswer
        }
        return Secret(try await answer?() ?? "maple cabin")
    }

    func encryptionPassphraseSaved() async throws {
        let answer = lock.withLock {
            madeCalls.append("saved")
            return savedAnswer
        }
        if let answer { return try await answer() }
        set(.ready)
    }

    func encryptionRetry() async throws {
        let answer = lock.withLock {
            madeCalls.append("retryKeys")
            return retryAnswer
        }
        try await answer?()
    }

    func reloadLoginOptions() async throws -> LoginOptions {
        let answer = lock.withLock {
            madeCalls.append("reload")
            return reloadAnswer
        }
        return try await answer?() ?? Records.options
    }

    func logout(everywhere: Bool) async throws {
        let answer = lock.withLock {
            madeCalls.append(everywhere ? "logoutEverywhere" : "logout")
            return logoutAnswer
        }
        if let answer { return try await answer() }
        move(to: .signedOut(reason: nil))
    }

    func reconnect() { lock.withLock { madeCalls.append("reconnect") } }

    func setRoomFilter(_ filter: String) {
        let answer = lock.withLock { filterAnswer }
        answer?(filter)
        lock.withLock { givenFilters.append(filter) }
    }

    func fetchAsset(_ url: String) async throws -> Asset {
        let answer = lock.withLock {
            askedAssets.append(url)
            return assetAnswer
        }
        return try await answer?(url) ?? Records.asset()
    }

    func download(
        _ url: String, name: String?, maxBytes: UInt64?, listener: any TransferListener
    ) async throws -> DownloadedFile {
        let ask = DownloadAsk(url: url, name: name, most: maxBytes, listener: listener)
        let answer = lock.withLock {
            askedDownloads.append(ask)
            return downloadAnswer
        }
        return try await answer?(ask) ?? DownloadedFile(path: "/core/\(url)", contentType: "image/png", size: 10)
    }

    /// The messages by which the rooms and threads were asked for; nil: by themselves.
    var openers: [String?] { lock.withLock { askedBy } }

    /// As `onOpen`, and before it.
    func onOpenChat(_ answer: (@Sendable (_ chat: Chat) async throws -> Void)?) {
        lock.withLock { openChatAnswer = answer }
    }

    /// Runs with each room or thread before anybody has it.
    func onOpened(_ answer: (@Sendable (_ room: FakeRoom) -> Void)?) { lock.withLock { openedAnswer = answer } }

    func openRoom(_ chat: Chat, by message: String?, observer: any RoomObserver) async throws -> any RoomCalls {
        let (answer, chatAnswer, first) = lock.withLock {
            askedRooms.append(chat.rid)
            askedBy.append(message)
            return (openAnswer, openChatAnswer, firstTimeline)
        }
        try await chatAnswer?(chat)
        try await answer?(chat.rid)
        let room = FakeRoom(chat.rid, thread: chat.thread, outbox: outbox, observer: observer)
        lock.withLock { openedAnswer }?(room)
        try room.publish(first ?? room.snapshot())
        lock.withLock { openedRooms.append(room) }
        return room
    }

    /// Without an answer none was cut off.
    func onCut(_ answer: @escaping @Sendable () async throws -> [CutUpload]) { lock.withLock { cutAnswer = answer } }

    func takeCutUploads() async throws -> [CutUpload] {
        let answer = lock.withLock {
            madeCalls.append("cut")
            return cutAnswer
        }
        return try await answer?() ?? []
    }

    /// The next revision of the state, with so many files on their way.
    func set(uploads active: UInt32) {
        lock.withLock {
            summary = UploadsSummary(active: active, sent: 0, total: 0, failures: 0, lastFailure: nil)
            shownState = Records.state(
                shownState.revision + 1, id: id, phase: shownState.phase, connection: shownState.connection,
                user: shownState.me?.userId, uploads: active)
        }
    }

    func uploadsSummary() -> UploadsSummary { lock.withLock { summary } }

    func linkTarget(_ url: String) async -> LinkTarget? {
        let answer = lock.withLock {
            askedLinks.append(url)
            return linkAnswer
        }
        return await answer?(url)
    }

    /// How often it was asked for its messages.
    var askedForKept: Int { read { keptCount } }

    /// How many answers the account has taken in, errors aside: after each it reads the state, and goes on with the answer
    /// within the same step.
    var takenKept: Int { read { takenCount } }

    /// Without an answer the core has none.
    func answerKept(_ answer: @escaping @Sendable () async throws -> [CoreMessage]) {
        lock.withLock { keptAnswer = answer }
    }

    /// The next revision of the state, with this number of the core's messages.
    func set(kept number: UInt64) {
        lock.withLock { shownState = Records.state(shownState, kept: number) }
    }

    /// The ids "own-1", "own-2" and so on.
    func newMessageId() -> String {
        lock.withLock {
            newIds += 1
            return "own-\(newIds)"
        }
    }

    func keptMessages() async throws -> [CoreMessage] {
        let answer = lock.withLock {
            keptCount += 1
            return keptAnswer
        }
        let kept = try await answer?() ?? []
        lock.withLock { hasAnswered = true }
        return kept
    }

    func openTarget(_ room: AskedRoom, observer: any RoomObserver) async throws -> any RoomCalls {
        let answer = lock.withLock {
            askedTargets.append(room)
            return targetAnswer
        }
        guard let answer else { throw FfiError.UnknownRoom }
        let timeline = try await answer(room)
        let opened = FakeRoom(timeline.rid, observer: observer)
        try opened.publish(timeline)
        lock.withLock { openedRooms.append(opened) }
        return opened
    }

    func openPerson(_ username: String, observer: any RoomObserver) async throws -> any RoomCalls {
        let timeline = try await people.open(username)
        let opened = FakeRoom(timeline.rid, observer: observer)
        try opened.publish(timeline)
        lock.withLock { openedRooms.append(opened) }
        return opened
    }

    func userCard(_ who: UserRef, in rid: String?) async throws -> UserCard { try await people.card(who, rid) }

    func blockPerson(_ userId: String, username: String, in rid: String?, block: Bool) async throws -> BlockOutcome {
        try await people.block(userId, username, rid, block)
    }

    func reportUser(_ userId: String, _ description: String) async throws {
        try await people.report(.reportUser(userId), description)
    }

    private func read<T>(_ value: () -> T) -> T {
        lock.withLock {
            readCount += 1
            return value()
        }
    }
}

/// One download that the core was asked for.
struct DownloadAsk: Sendable {
    let url: String
    let name: String?
    let most: UInt64?
    let listener: any TransferListener
}
