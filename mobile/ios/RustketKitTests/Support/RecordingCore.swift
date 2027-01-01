import Foundation
import RustketCore

@testable import RustketKit

/// A real core whose lifecycle calls are recorded, then made, and whose refusals are kept as the
/// models got them. It can refuse to save the acceptance of the terms.
final class RecordingCore: CoreCalls, @unchecked Sendable {
    private let real: any CoreCalls
    private let lock = NSLock()
    private var recorded: [String] = []
    private var thrown: [any Error] = []
    private var refusal: (any Error)?
    private var seenLists: [RoomListSnapshot] = []
    private var seenTimelines: [TimelineSnapshot] = []
    private var openGate: Gate?
    private var givenDrafts: [String] = []
    private var sendGate: Gate?

    init(_ real: any CoreCalls) {
        self.real = real
    }

    /// "beginSuspended", "start", "suspend", "resume", and of the rooms "open", "older", "visible",
    /// "hidden", "renewed", "shown <id>", "markRead", "locate", "gone", "reveal", "detach", in order.
    var calls: [String] { lock.withLock { recorded } }

    func count(_ call: String) -> Int { calls.filter { $0 == call }.count }

    /// What the probes, the adds, the removals, the links and the calls of the sign-ins threw, in order.
    var errors: [any Error] { lock.withLock { thrown } }

    /// Every list that an account's observer got, in order: the stream after it keeps only the newest.
    var lists: [RoomListSnapshot] { lock.withLock { seenLists } }

    /// Every timeline that an observer of a room got, in order.
    var timelines: [TimelineSnapshot] { lock.withLock { seenTimelines } }

    /// The drafts that the core was given, in order.
    var drafts: [String] { lock.withLock { givenDrafts } }

    /// A room that is opened from now on is there only once the gate is open.
    func holdRooms(at gate: Gate) { lock.withLock { openGate = gate } }

    /// A send from now on reaches the core only once the gate is open. Nil: at once.
    func holdSends(at gate: Gate?) { lock.withLock { sendGate = gate } }

    /// Until it is nil `acceptTerms` throws this and saves nothing.
    func refuseTerms(with error: (any Error)?) { lock.withLock { refusal = error } }

    func beginSuspended() {
        record("beginSuspended")
        real.beginSuspended()
    }

    func start() async throws -> [AccountInfo] {
        record("start")
        return try await real.start()
    }

    func suspend() async throws {
        record("suspend")
        try await real.suspend()
    }

    func resume() {
        record("resume")
        real.resume()
    }

    func secretsStatus() async throws -> SecretsStatus {
        try await real.secretsStatus()
    }

    func termsPending() -> Bool { real.termsPending() }

    func acceptTerms() async throws {
        if let error = lock.withLock({ refusal }) { throw error }
        try await real.acceptTerms()
    }

    func probeServer(_ url: String) async throws -> any CandidateCalls {
        try await keepingErrors { try await real.probeServer(url) }
    }

    func addServer(_ candidate: any CandidateCalls) async throws -> any AccountCalls {
        try await keepingErrors { recording(try await real.addServer(candidate)) }
    }

    func appSettings() -> AppSettings { real.appSettings() }

    func accounts() -> [AccountInfo] { real.accounts() }

    func account(_ serverId: String) throws -> any AccountCalls {
        recording(try real.account(serverId))
    }

    func handleUrl(_ url: String) async throws -> LinkOutcome {
        try await keepingErrors { try await real.handleUrl(url) }
    }

    func removeServer(_ serverId: String) async throws {
        try await keepingErrors { try await real.removeServer(serverId) }
    }

    func networkChanged(online: Bool) { real.networkChanged(online: online) }

    func roomListPrefs() -> RoomListPrefs { real.roomListPrefs() }

    func setRoomListPrefs(_ prefs: RoomListPrefs) { real.setRoomListPrefs(prefs) }

    func markReadOnOpen() -> Bool { real.markReadOnOpen() }

    func setMarkReadOnOpen(_ on: Bool) { real.setMarkReadOnOpen(on) }

    func setAppSettings(_ settings: AppSettings) { real.setAppSettings(settings) }

    func setPushToken(_ token: PushToken, appName: String) async throws {
        try await keepingErrors { try await real.setPushToken(token, appName: appName) }
    }

    func clearPushToken() async throws { try await real.clearPushToken() }

    func pushNoteApple(_ userInfo: String) -> PushNote? { real.pushNoteApple(userInfo) }

    func pushExpected() -> Bool { real.pushExpected() }

    private func recording(_ account: any AccountCalls) -> any AccountCalls {
        RecordingAccount(
            account, keep: { self.keep($0) }, see: { list in self.lock.withLock { self.seenLists.append(list) } },
            rooms: RecordingRooms(
                record: { self.record($0) },
                draft: { draft in self.lock.withLock { self.givenDrafts.append(draft) } },
                see: { timeline in self.lock.withLock { self.seenTimelines.append(timeline) } },
                passes: { await self.lock.withLock { self.openGate }?.pass() },
                sends: { await self.lock.withLock { self.sendGate }?.pass() }))
    }

    private func record(_ call: String) { lock.withLock { recorded.append(call) } }

    private func keep(_ error: any Error) { lock.withLock { thrown.append(error) } }

    private func keepingErrors<T>(_ call: () async throws -> T) async throws -> T {
        do {
            return try await call()
        } catch {
            keep(error)
            throw error
        }
    }
}

extension RecordingCore: CustomReflectable {
    /// The app's models are dumped by a test, and this with them.
    var customMirror: Mirror { Mirror(self, children: [:]) }
}

/// What becomes of the calls of open rooms.
private struct RecordingRooms: Sendable {
    let record: @Sendable (String) -> Void
    let draft: @Sendable (String) -> Void
    let see: @Sendable (TimelineSnapshot) -> Void
    /// Runs before an opened room is given to the app.
    let passes: @Sendable () async -> Void
    /// Runs before a message is given to the core.
    let sends: @Sendable () async -> Void
}

private final class RecordingRoomObserver: RoomObserver {
    private let real: any RoomObserver
    private let see: @Sendable (TimelineSnapshot) -> Void

    init(_ real: any RoomObserver, see: @escaping @Sendable (TimelineSnapshot) -> Void) {
        self.real = real
        self.see = see
    }

    func onTimeline(timeline: TimelineSnapshot) throws {
        see(timeline)
        try real.onTimeline(timeline: timeline)
    }

    func onClosed(reason: RoomClosedReason) throws { try real.onClosed(reason: reason) }

    func onUploads(uploads: [UploadRow]) throws { try real.onUploads(uploads: uploads) }
}

private final class RecordingRoom: RoomCalls {
    private let real: any RoomCalls
    private let record: @Sendable (String) -> Void
    private let draft: @Sendable (String) -> Void
    private let sends: @Sendable () async -> Void

    init(
        _ real: any RoomCalls, record: @escaping @Sendable (String) -> Void,
        draft: @escaping @Sendable (String) -> Void, sends: @escaping @Sendable () async -> Void
    ) {
        self.real = real
        self.record = record
        self.draft = draft
        self.sends = sends
    }

    func rid() -> String { real.rid() }
    func tmid() -> String? { real.tmid() }

    func snapshot() -> TimelineSnapshot { real.snapshot() }

    func loadOlder() async throws -> Bool {
        record("older")
        return try await real.loadOlder()
    }

    func setVisible(_ visible: Bool) {
        record(visible ? "visible" : "hidden")
        real.setVisible(visible)
    }

    func renewViewing() {
        record("renewed")
        real.renewViewing()
    }

    func messageShown(_ messageId: String, viewing: UInt64) {
        record("shown \(messageId)")
        real.messageShown(messageId, viewing: viewing)
    }

    func markRead(includeThreads: Bool) async throws {
        record(includeThreads ? "markReadWithThreads" : "markRead")
        try await real.markRead(includeThreads: includeThreads)
    }

    func locate(_ messageId: String) async throws -> MessagePlace {
        record("locate")
        return try await real.locate(messageId)
    }

    func threadIsGone(_ thread: String) async throws -> Bool {
        record("gone")
        return try await real.threadIsGone(thread)
    }

    func reveal(_ messageId: String, atMs: Int64) async throws -> Reveal {
        record("reveal")
        return try await real.reveal(messageId, atMs: atMs)
    }

    func quoteTarget(_ messageId: String, quoted: String) async throws -> LinkTarget? {
        try await real.quoteTarget(messageId, quoted: quoted)
    }

    func send(
        _ text: String, quoting: [String], alsoToRoom: Bool, onlyEncrypted: Bool, id: String?
    ) async throws -> String {
        record("send")
        await sends()
        return try await real.send(text, quoting: quoting, alsoToRoom: alsoToRoom, onlyEncrypted: onlyEncrypted, id: id)
    }

    func followThread(_ messageId: String, follow: Bool) async throws {
        record(follow ? "follow" : "unfollow")
        try await real.followThread(messageId, follow: follow)
    }

    func retrySend(_ id: String, onlyEncrypted: Bool) async throws {
        record("retry \(id)")
        try await real.retrySend(id, onlyEncrypted: onlyEncrypted)
    }

    func writeUnencrypted(_ why: UnencryptedReason) async throws {
        record("agree")
        try await real.writeUnencrypted(why)
    }

    func discard(_ id: String) {
        record("discard \(id)")
        real.discard(id)
    }

    func setDraft(_ text: String) {
        draft(text)
        real.setDraft(text)
    }

    func recoverThread(_ thread: String, draft: String?) async throws -> String? {
        record("recover")
        defer { record("recovered") }
        return try await real.recoverThread(thread, draft: draft)
    }

    func messageActions(_ messageId: String) async throws -> [MessageAction] {
        try await real.messageActions(messageId)
    }

    func whoReacted(_ messageId: String) async throws -> WhoReacted { try await real.whoReacted(messageId) }

    func messageLink(_ messageId: String) async throws -> String { try await real.messageLink(messageId) }

    func beginChange() { real.beginChange() }

    func endChange() { real.endChange() }

    func react(_ messageId: String, reaction: String, on: Bool) async throws {
        record("react")
        try await real.react(messageId, reaction: reaction, on: on)
    }

    func pinMessage(_ messageId: String, pin: Bool) async throws {
        record("pin")
        try await real.pinMessage(messageId, pin: pin)
    }

    func starMessage(_ messageId: String, star: Bool) async throws {
        record("star")
        try await real.starMessage(messageId, star: star)
    }

    func deleteMessage(_ messageId: String) async throws {
        record("delete")
        try await real.deleteMessage(messageId)
    }

    func editSource(_ messageId: String) async throws -> String {
        record("source")
        return try await real.editSource(messageId)
    }

    func edit(_ messageId: String, text: String, base: String?) async throws {
        record("edit")
        try await real.edit(messageId, text: text, base: base)
    }

    func markUnread(_ messageId: String) async throws {
        record("unread")
        try await real.markUnread(messageId)
    }

    func sendFile(_ file: FileToSend, _ options: FileOptions) async throws -> String {
        record("sendFile")
        return try await real.sendFile(file, options)
    }

    func uploads() -> [UploadRow] { real.uploads() }

    func cancelUpload(_ id: String) async throws {
        record("cancelUpload")
        try await real.cancelUpload(id)
    }

    func retryUpload(_ id: String) async throws {
        record("retryUpload")
        try await real.retryUpload(id)
    }

    func discardUpload(_ id: String) {
        record("discardUpload")
        real.discardUpload(id)
    }

    func threadList(
        _ filter: ThreadFilter, words: String, observer: any ThreadListObserver
    ) async throws -> any ThreadListCalls {
        record("threads \(filter)")
        return RecordingThreadList(
            try await real.threadList(filter, words: words, observer: observer), record: record)
    }

    func memberAction(_ userId: String, username: String, _ action: MemberAction) async throws {
        record("member")
        try await real.memberAction(userId, username: username, action)
    }

    func reportMessage(_ messageId: String, _ description: String) async throws {
        record("report")
        try await real.reportMessage(messageId, description)
    }

    func reportAuthor(ofMessage messageId: String, _ description: String) async throws {
        record("reportAuthor")
        try await real.reportAuthor(ofMessage: messageId, description)
    }

    func detach() {
        record("detach")
        real.detach()
    }
}

private final class RecordingThreadList: ThreadListCalls {
    private let real: any ThreadListCalls
    private let record: @Sendable (String) -> Void

    init(_ real: any ThreadListCalls, record: @escaping @Sendable (String) -> Void) {
        (self.real, self.record) = (real, record)
    }

    func snapshot() -> ThreadListSnapshot? { real.snapshot() }

    func loadMore() async throws -> Bool {
        record("threads more")
        return try await real.loadMore()
    }

    func followThread(_ id: String, follow: Bool) async throws {
        record(follow ? "follow" : "unfollow")
        try await real.followThread(id, follow: follow)
    }

    func beginChange() { real.beginChange() }
    func endChange() { real.endChange() }

    func detach() {
        record("threads detach")
        real.detach()
    }
}

/// Gives each list to `see` before the app's observer gets it.
private final class RecordingObserver: AccountObserver {
    private let real: any AccountObserver
    private let see: @Sendable (RoomListSnapshot) -> Void

    init(_ real: any AccountObserver, see: @escaping @Sendable (RoomListSnapshot) -> Void) {
        self.real = real
        self.see = see
    }

    func onState(state: AccountSnapshot) throws { try real.onState(state: state) }

    func onRoomList(list: RoomListSnapshot) throws {
        see(list)
        try real.onRoomList(list: list)
    }

    func onNotice(notice: AccountNotice) throws { try real.onNotice(notice: notice) }
}

/// A real account that gives the errors of its sign-ins to `keep` and the lists it publishes to `see`.
private final class RecordingAccount: AccountCalls {
    private let real: any AccountCalls
    private let keep: @Sendable (any Error) -> Void
    private let see: @Sendable (RoomListSnapshot) -> Void
    private let rooms: RecordingRooms

    init(
        _ real: any AccountCalls, keep: @escaping @Sendable (any Error) -> Void,
        see: @escaping @Sendable (RoomListSnapshot) -> Void, rooms: RecordingRooms
    ) {
        self.real = real
        self.keep = keep
        self.see = see
        self.rooms = rooms
    }

    func serverId() -> String { real.serverId() }

    func info() -> AccountInfo { real.info() }

    func state() -> AccountSnapshot { real.state() }

    func roomList() -> RoomListSnapshot { real.roomList() }

    func setObserver(_ observer: (any AccountObserver)?) {
        real.setObserver(observer.map { RecordingObserver($0, see: see) })
    }

    func loginPassword(user: String, password: String) async throws -> LoginOutcome {
        try await keepingErrors { try await real.loginPassword(user: user, password: password) }
    }

    func submitTwoFactorCode(_ code: String) async throws -> LoginOutcome {
        try await keepingErrors { try await real.submitTwoFactorCode(code) }
    }

    func resendEmailCode() async throws { try await keepingErrors { try await real.resendEmailCode() } }

    func cancelLogin() { real.cancelLogin() }

    func beginBrowserLogin(service: String?) async throws -> BrowserLoginRequest {
        try await keepingErrors { try await real.beginBrowserLogin(service: service) }
    }

    func confirmAccount(id: UInt64, accept: Bool) async throws -> LoginOutcome {
        try await keepingErrors { try await real.confirmAccount(id: id, accept: accept) }
    }

    func encryptionPendingPassphrase() async throws -> Bool { try await real.encryptionPendingPassphrase() }

    func encryptionUnlock(_ password: Secret) async throws { try await real.encryptionUnlock(password) }

    func encryptionPassphrase() async throws -> Secret { try await real.encryptionPassphrase() }

    func encryptionPassphraseSaved() async throws { try await real.encryptionPassphraseSaved() }

    func encryptionRetry() async throws { try await real.encryptionRetry() }

    func reloadLoginOptions() async throws -> LoginOptions { try await real.reloadLoginOptions() }

    func logout(everywhere: Bool) async throws { try await real.logout(everywhere: everywhere) }

    func keptMessages() async throws -> [CoreMessage] { try await real.keptMessages() }

    func newMessageId() -> String { real.newMessageId() }

    func takeCutUploads() async throws -> [CutUpload] { try await real.takeCutUploads() }

    func uploadsSummary() -> UploadsSummary { real.uploadsSummary() }

    func reconnect() { real.reconnect() }

    func setRoomFilter(_ filter: String) { real.setRoomFilter(filter) }

    func fetchAsset(_ url: String) async throws -> Asset { try await real.fetchAsset(url) }

    func download(
        _ url: String, name: String?, maxBytes: UInt64?, listener: any TransferListener
    ) async throws -> DownloadedFile {
        try await real.download(url, name: name, maxBytes: maxBytes, listener: listener)
    }

    func openRoom(_ chat: Chat, by message: String?, observer: any RoomObserver) async throws -> any RoomCalls {
        let observer = RecordingRoomObserver(observer, see: rooms.see)
        return await opened(try await real.openRoom(chat, by: message, observer: observer))
    }

    func linkTarget(_ url: String) async -> LinkTarget? { await real.linkTarget(url) }

    func openTarget(_ room: AskedRoom, observer: any RoomObserver) async throws -> any RoomCalls {
        try await keepingErrors {
            await opened(try await real.openTarget(room, observer: RecordingRoomObserver(observer, see: rooms.see)))
        }
    }

    func openPerson(_ username: String, observer: any RoomObserver) async throws -> any RoomCalls {
        try await keepingErrors {
            await opened(
                try await real.openPerson(username, observer: RecordingRoomObserver(observer, see: rooms.see)))
        }
    }

    func userCard(_ who: UserRef, in rid: String?) async throws -> UserCard {
        try await real.userCard(who, in: rid)
    }

    func blockPerson(_ userId: String, username: String, in rid: String?, block: Bool) async throws -> BlockOutcome {
        try await real.blockPerson(userId, username: username, in: rid, block: block)
    }

    func reportUser(_ userId: String, _ description: String) async throws {
        try await real.reportUser(userId, description)
    }

    private func opened(_ room: any RoomCalls) async -> any RoomCalls {
        await rooms.passes()
        rooms.record("open")
        return RecordingRoom(room, record: rooms.record, draft: rooms.draft, sends: rooms.sends)
    }

    private func keepingErrors<T>(_ call: () async throws -> T) async throws -> T {
        do {
            return try await call()
        } catch {
            keep(error)
            throw error
        }
    }
}
