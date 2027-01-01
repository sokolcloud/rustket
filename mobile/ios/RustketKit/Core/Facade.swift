import Foundation
import RustketCore

/// The calls on the real library. The core ends with the last reference to its `Rustket`: this
/// object holds one, and so does each call under way. A panic of the core in a call that does not
/// throw ends the process here (the bindings say `try!`): the guard against it belongs on the Rust side.
final class FacadeCore: CoreCalls {
    private let rustket: Rustket

    init(_ rustket: Rustket) {
        self.rustket = rustket
        rustket.setKeepUnsent(keep: Self.keeps)
    }

    /// What the core saves of the unsent. The drafts are ours (`TextStore`), and iOS ends an app that touches a file
    /// while it is suspended. Of the files only which ones were cut off: none goes on in the next process.
    static let keeps = KeepUnsent(messages: true, drafts: false, uploads: true, whileSuspended: false)

    func beginSuspended() { rustket.beginSuspended() }

    func start() async throws -> [AccountInfo] { try await rustket.start() }

    func suspend() async throws { try await rustket.suspend() }

    func resume() { rustket.resume() }

    func secretsStatus() async throws -> SecretsStatus { try await rustket.secretsStatus() }

    func termsPending() -> Bool { rustket.termsPending() }

    func acceptTerms() async throws { try await rustket.acceptTerms() }

    func probeServer(_ url: String) async throws -> any CandidateCalls {
        FacadeCandidate(try await rustket.probeServer(url: url))
    }

    func addServer(_ candidate: any CandidateCalls) async throws -> any AccountCalls {
        guard let probed = candidate as? FacadeCandidate else {
            throw FfiError.InvalidArgument(reason: "not a candidate of this core")
        }
        let rustket = rustket
        return try await Task.detached {
            FacadeAccount(try rustket.addServer(candidate: probed.candidate))
        }.value
    }

    func appSettings() -> AppSettings { rustket.appSettings() }

    func setAppSettings(_ settings: AppSettings) { rustket.setAppSettings(settings: settings) }

    func accounts() -> [AccountInfo] { rustket.accounts() }

    func account(_ serverId: String) throws -> any AccountCalls {
        FacadeAccount(try rustket.account(serverId: serverId))
    }

    func handleUrl(_ url: String) async throws -> LinkOutcome { try await rustket.handleUrl(url: url) }

    func removeServer(_ serverId: String) async throws { try await rustket.removeServer(serverId: serverId) }

    func networkChanged(online: Bool) { rustket.networkChanged(online: online) }

    func roomListPrefs() -> RoomListPrefs { rustket.roomListPrefs() }

    func setRoomListPrefs(_ prefs: RoomListPrefs) { rustket.setRoomListPrefs(prefs: prefs) }

    func markReadOnOpen() -> Bool { rustket.markReadOnOpen() }

    func setMarkReadOnOpen(_ on: Bool) { rustket.setMarkReadOnOpen(on: on) }

    func setPushToken(_ token: PushToken, appName: String) async throws {
        try await rustket.setPushToken(kind: .apns, value: token.hex, appName: appName)
    }

    func clearPushToken() async throws { await rustket.clearPushToken() }

    func pushNoteApple(_ userInfo: String) -> PushNote? { rustket.pushNoteApple(userInfo: userInfo) }

    func pushExpected() -> Bool { rustket.pushExpected() }
}

final class FacadeCandidate: CandidateCalls {
    fileprivate let candidate: ServerCandidate

    init(_ candidate: ServerCandidate) {
        self.candidate = candidate
    }

    func info() -> ServerCandidateInfo { candidate.info() }
}

final class FacadeAccount: AccountCalls {
    private let account: Account

    init(_ account: Account) {
        self.account = account
    }

    func serverId() -> String { account.serverId() }

    func info() -> AccountInfo { account.info() }

    func state() -> AccountSnapshot { account.state() }

    func roomList() -> RoomListSnapshot { account.roomList() }

    func setObserver(_ observer: (any AccountObserver)?) { account.setObserver(observer: observer) }

    func loginPassword(user: String, password: String) async throws -> LoginOutcome {
        try await account.loginPassword(user: user, password: password)
    }

    func submitTwoFactorCode(_ code: String) async throws -> LoginOutcome {
        try await account.submitTwoFactorCode(code: code)
    }

    func resendEmailCode() async throws { try await account.resendEmailCode() }

    func cancelLogin() { account.cancelLogin() }

    func beginBrowserLogin(service: String?) async throws -> BrowserLoginRequest {
        try await account.beginBrowserLogin(service: service)
    }

    func confirmAccount(id: UInt64, accept: Bool) async throws -> LoginOutcome {
        try await account.confirmAccount(confirmationId: id, accept: accept)
    }

    func reloadLoginOptions() async throws -> LoginOptions { try await account.reloadLoginOptions() }

    func encryptionPendingPassphrase() async throws -> Bool { try await account.encryptionPendingPassphrase() }

    func encryptionUnlock(_ password: Secret) async throws {
        try await account.encryptionUnlock(passphrase: password.reveal())
    }

    func encryptionPassphrase() async throws -> Secret { Secret(try await account.encryptionPassphrase()) }

    func encryptionPassphraseSaved() async throws { try await account.encryptionPassphraseSaved() }

    func encryptionRetry() async throws { try await account.encryptionRetry() }

    func logout(everywhere: Bool) async throws { try await account.logout(everywhere: everywhere) }

    func reconnect() { account.reconnect() }

    func setRoomFilter(_ filter: String) { account.setRoomFilter(filter: filter) }

    func fetchAsset(_ url: String) async throws -> Asset { try await account.fetchAsset(url: url) }

    func download(
        _ url: String, name: String?, maxBytes: UInt64?, listener: any TransferListener
    ) async throws -> DownloadedFile {
        try await account.download(url: url, name: name, maxBytes: maxBytes, listener: listener)
    }

    func openRoom(_ chat: Chat, by message: String?, observer: any RoomObserver) async throws -> any RoomCalls {
        guard let thread = chat.thread else {
            return FacadeRoom(try await account.openRoom(rid: chat.rid, observer: observer))
        }
        return FacadeRoom(try await account.openThread(rid: chat.rid, messageId: message ?? thread, observer: observer))
    }

    func linkTarget(_ url: String) async -> LinkTarget? { await account.linkTarget(url: url) }

    func openTarget(_ room: AskedRoom, observer: any RoomObserver) async throws -> any RoomCalls {
        let target: RoomTarget =
            switch room {
            case .id(let rid): .room(rid: rid)
            case .name(let name): .name(name: name)
            }
        return FacadeRoom(try await account.openTarget(target: target, observer: observer))
    }

    func openPerson(_ username: String, observer: any RoomObserver) async throws -> any RoomCalls {
        FacadeRoom(try await account.openTarget(target: .user(username: username), observer: observer))
    }

    func userCard(_ who: UserRef, in rid: String?) async throws -> UserCard {
        try await account.userCard(who: who, rid: rid)
    }

    func blockPerson(_ userId: String, username: String, in rid: String?, block: Bool) async throws -> BlockOutcome {
        try await account.blockPerson(userId: userId, username: username, rid: rid, block: block)
    }

    func reportUser(_ userId: String, _ description: String) async throws {
        try await account.reportUser(userId: userId, description: description)
    }

    func keptMessages() async throws -> [CoreMessage] {
        try await account.keptMessages().map {
            CoreMessage(
                chat: Chat(rid: $0.rid, thread: $0.tmid), id: $0.id, isOnDisk: $0.onDisk, isRoomGone: $0.roomGone,
                roomName: $0.roomName, isSettled: $0.settled, isFailed: $0.failed)
        }
    }

    func takeCutUploads() async throws -> [CutUpload] { try await account.takeCutUploads() }

    func uploadsSummary() -> UploadsSummary { account.uploadsSummary() }

    func newMessageId() -> String { RustketCore.newMessageId() }
}

final class FacadeRoom: RoomCalls {
    private let room: Room
    private let held = HeldDetach()

    init(_ room: Room) {
        self.room = room
    }

    func rid() -> String { room.rid() }

    func tmid() -> String? { room.tmid() }

    func snapshot() -> TimelineSnapshot { room.snapshot() }

    func loadOlder() async throws -> Bool { try await room.loadOlder() }

    func setVisible(_ visible: Bool) { room.setVisible(visible: visible) }

    func renewViewing() { room.renewViewing() }

    func messageShown(_ messageId: String, viewing: UInt64) {
        room.messageShown(messageId: messageId, viewing: viewing)
    }

    func markRead(includeThreads: Bool) async throws { try await room.markRead(includeThreads: includeThreads) }

    func locate(_ messageId: String) async throws -> MessagePlace { try await room.locate(messageId: messageId) }

    func threadIsGone(_ thread: String) async throws -> Bool { try await room.threadIsGone(threadId: thread) }

    func reveal(_ messageId: String, atMs: Int64) async throws -> Reveal {
        try await room.reveal(messageId: messageId, tsMs: atMs)
    }

    func quoteTarget(_ messageId: String, quoted: String) async throws -> LinkTarget? {
        try await room.quoteTarget(messageId: messageId, quotedMessageId: quoted)
    }

    func send(
        _ text: String, quoting: [String], alsoToRoom: Bool, onlyEncrypted: Bool, id: String?
    ) async throws -> String {
        try await room.send(
            text: text,
            options: SendOptions(quoting: quoting, alsoToRoom: alsoToRoom, id: id, onlyEncrypted: onlyEncrypted))
    }

    func followThread(_ messageId: String, follow: Bool) async throws {
        try await room.followThread(messageId: messageId, follow: follow)
    }

    func threadList(
        _ filter: ThreadFilter, words: String, observer: any ThreadListObserver
    ) async throws -> any ThreadListCalls {
        FacadeThreadList(try await room.threadList(filter: filter, text: words, observer: observer))
    }

    func retrySend(_ id: String, onlyEncrypted: Bool) async throws {
        try await room.retrySend(messageId: id, onlyEncrypted: onlyEncrypted)
    }

    func writeUnencrypted(_ why: UnencryptedReason) async throws { try await room.writeUnencrypted(why: why) }

    func discard(_ id: String) { room.discard(messageId: id) }

    func setDraft(_ text: String) { room.setDraft(text: text) }

    /// `restored` never: no draft of the core is from before the start, so none can be newer than the text of our file.
    func recoverThread(_ thread: String, draft: String?) async throws -> String? {
        try await room.recoverThread(threadId: thread, draft: draft, restored: false)
    }

    func messageActions(_ messageId: String) async throws -> [MessageAction] {
        try await room.messageActions(messageId: messageId)
    }

    func whoReacted(_ messageId: String) async throws -> WhoReacted { try await room.whoReacted(messageId: messageId) }

    func messageLink(_ messageId: String) async throws -> String { try await room.messageLink(messageId: messageId) }

    func beginChange() { held.beginChange() }

    func endChange() { if held.endChange() { room.detach() } }

    func react(_ messageId: String, reaction: String, on: Bool) async throws {
        try await room.react(messageId: messageId, reaction: reaction, on: on)
    }

    func pinMessage(_ messageId: String, pin: Bool) async throws {
        try await room.pinMessage(messageId: messageId, pin: pin)
    }

    func starMessage(_ messageId: String, star: Bool) async throws {
        try await room.starMessage(messageId: messageId, star: star)
    }

    func deleteMessage(_ messageId: String) async throws { try await room.deleteMessage(messageId: messageId) }

    func editSource(_ messageId: String) async throws -> String { try await room.editSource(messageId: messageId) }

    func edit(_ messageId: String, text: String, base: String?) async throws {
        try await room.edit(messageId: messageId, text: text, base: base)
    }

    func markUnread(_ messageId: String) async throws { try await room.markUnread(messageId: messageId) }

    func memberAction(_ userId: String, username: String, _ action: MemberAction) async throws {
        try await room.memberAction(userId: userId, username: username, action: action)
    }

    func reportMessage(_ messageId: String, _ description: String) async throws {
        try await room.reportMessage(messageId: messageId, description: description)
    }

    func reportAuthor(ofMessage messageId: String, _ description: String) async throws {
        try await room.reportAuthor(messageId: messageId, description: description)
    }

    func sendFile(_ file: FileToSend, _ options: FileOptions) async throws -> String {
        try await room.sendFile(file: file, options: options)
    }

    func uploads() -> [UploadRow] { room.uploads() }

    func cancelUpload(_ id: String) async throws { try await room.cancelUpload(id: id) }

    func retryUpload(_ id: String) async throws { try await room.retryUpload(id: id) }

    func discardUpload(_ id: String) { room.discardUpload(id: id) }

    func detach() { if held.detach() { room.detach() } }
}

final class FacadeThreadList: ThreadListCalls {
    private let list: ThreadList
    private let held = HeldDetach()

    init(_ list: ThreadList) {
        self.list = list
    }

    func snapshot() -> ThreadListSnapshot? { list.snapshot() }

    func loadMore() async throws -> Bool { try await list.loadMore() }

    func followThread(_ id: String, follow: Bool) async throws { try await list.followThread(tmid: id, follow: follow) }

    func beginChange() { held.beginChange() }

    func endChange() { if held.endChange() { list.detach() } }

    func detach() { if held.detach() { list.detach() } }
}
