import Foundation
import RustketCore

// The facade's calls that the models make, behind protocols that tests answer. No facade object
// leaves the Kit: a call that returns one returns a protocol too.

protocol LifeCalls: AnyObject, Sendable {
    func beginSuspended()
    func start() async throws -> [AccountInfo]
    func suspend() async throws
    func resume()
    func secretsStatus() async throws -> SecretsStatus
}

protocol TermsCalls: AnyObject, Sendable {
    /// Also answers before `start`.
    func termsPending() -> Bool
    /// Throws when the acceptance was not saved.
    func acceptTerms() async throws
}

/// A probed server that can be added.
protocol CandidateCalls: AnyObject, Sendable {
    func info() -> ServerCandidateInfo
}

protocol AddServerCalls: AnyObject, Sendable {
    func probeServer(_ url: String) async throws -> any CandidateCalls
    /// Blocks in the facade: made off the main actor.
    func addServer(_ candidate: any CandidateCalls) async throws -> any AccountCalls
}

protocol AccountCalls: AnyObject, Sendable {
    func serverId() -> String
    func info() -> AccountInfo
    func state() -> AccountSnapshot
    func roomList() -> RoomListSnapshot
    func setObserver(_ observer: (any AccountObserver)?)
    func loginPassword(user: String, password: String) async throws -> LoginOutcome
    func submitTwoFactorCode(_ code: String) async throws -> LoginOutcome
    func resendEmailCode() async throws
    func cancelLogin()
    /// Nil: the server's web app.
    func beginBrowserLogin(service: String?) async throws -> BrowserLoginRequest
    func confirmAccount(id: UInt64, accept: Bool) async throws -> LoginOutcome
    func reloadLoginOptions() async throws -> LoginOptions
    /// Whether an encryption password that a sign-out or a removal deletes was not saved yet.
    func encryptionPendingPassphrase() async throws -> Bool
    /// Returns once the state shows how it went. The password goes to the core and nowhere else.
    func encryptionUnlock(_ password: Secret) async throws
    /// The password that this phone made for the keys, while it waits to be saved.
    func encryptionPassphrase() async throws -> Secret
    /// The person has saved it, and the phone forgets it; returns once the state shows that. Runs to its end also when
    /// the session stops.
    func encryptionPassphraseSaved() async throws
    /// Loads the keys once more after they failed; returns once that has ended.
    func encryptionRetry() async throws
    func logout(everywhere: Bool) async throws
    func reconnect()
    /// No answer: a later list carries the filter.
    func setRoomFilter(_ filter: String)
    /// A picture of this server; at most 8 MiB, up to 120 s.
    func fetchAsset(_ url: String) async throws -> Asset
    /// A file of this server, written for the app to read; from the disk when it is there. An error that `listener`
    /// throws stops it. `maxBytes`: a larger one is refused. Only `Downloads` calls it.
    func download(
        _ url: String, name: String?, maxBytes: UInt64?, listener: any TransferListener
    ) async throws -> DownloadedFile
    /// The first timeline is given to `observer` before this returns; the first page follows by itself. The
    /// room is there until `detach()`, also one that nobody waits for any more.
    /// `message`: the thread is named by this one of it, which the core may have at hand.
    func openRoom(_ chat: Chat, by message: String?, observer: any RoomObserver) async throws -> any RoomCalls
    /// The message of this server that a link names. Nil: the link is for the browser. Asks the server nothing.
    func linkTarget(_ url: String) async -> LinkTarget?
    /// As `openRoom`, also of a room that is not in the list: one the user is no member of opens as a preview,
    /// a hidden one is in the list again.
    func openTarget(_ room: AskedRoom, observer: any RoomObserver) async throws -> any RoomCalls
    /// The direct message with the person of this user name, which the core begins on the server when there is none. Only
    /// "Message" on a card calls it, never a link.
    func openPerson(_ username: String, observer: any RoomObserver) async throws -> any RoomCalls
    /// As the server knows the person now. `rid`: the room that the card is opened from, for what may be done there.
    func userCard(_ who: UserRef, in rid: String?) async throws -> UserCard
    /// Blocks the person in the direct message of the two, or takes that back; with `rid` their messages in that room are
    /// ignored first. It can end half-way. Only `CardModel` calls it.
    func blockPerson(_ userId: String, username: String, in rid: String?, block: Bool) async throws -> BlockOutcome
    /// Only `ReportModel` calls it, as those of a room.
    func reportUser(_ userId: String, _ description: String) async throws
    /// The messages that the core has taken and not sent yet, once it has read what it keeps. Empty also when the session
    /// has ended: `state()` says that by then. `AccountSnapshot.keptRevision` tells when to ask again.
    func keptMessages() async throws -> [CoreMessage]
    /// The files that the end of an earlier process cut off, each named once.
    func takeCutUploads() async throws -> [CutUpload]
    /// Of all rooms.
    func uploadsSummary() -> UploadsSummary
    /// For `RoomCalls.send`, which makes one message of two calls with the same id.
    func newMessageId() -> String
}

/// A room that a link names. Never a person: the core would begin a direct message with them on the server.
enum AskedRoom: Equatable, Sendable, Unprinted {
    case id(String)
    case name(String)

    init?(_ target: RoomTarget) {
        switch target {
        case .room(let rid): self = .id(rid)
        case .name(let name): self = .name(name)
        case .user, .users: return nil
        }
    }
}

/// An open room. What the person has seen is told by `ShownReporter` alone: it marks the room as read.
protocol RoomCalls: AnyObject, Sendable {
    func rid() -> String
    /// The thread that is open; nil: the room itself.
    func tmid() -> String?
    /// As last published; copies every row.
    func snapshot() -> TimelineSnapshot
    /// False at the start and while a page is loading. True also when all that came is hidden.
    func loadOlder() async throws -> Bool
    /// Queued, as `messageShown`. By itself `true` already marks some rooms as read.
    func setVisible(_ visible: Bool)
    /// What was told so far counts no more, for a person who never left: the divider stays. The new number comes with the
    /// next timeline. Nothing while hidden.
    func renewViewing()
    /// All between the oldest and the newest message told of in this viewing counts as seen. `viewing`: of
    /// the timeline whose lines are laid out; with another number than the core's own it counts nothing.
    func messageShown(_ messageId: String, viewing: UInt64)
    /// From then on the room waits for nothing, also when this throws.
    func markRead(includeThreads: Bool) async throws
    /// Where a message of this room is shown. Also "message gone" for one that was removed and lives on as the first of
    /// its thread, and for one that the person may not read.
    func locate(_ messageId: String) async throws -> MessagePlace
    /// True only when the server says that the thread's first message is not there or stands in another room. False for
    /// one that was removed and has replies. What says nothing about it throws, never as "message gone".
    func threadIsGone(_ thread: String) async throws -> Bool
    /// Loads older pages until the message is a row of the timeline. A newer one ends it with `Cancelled`.
    func reveal(_ messageId: String, atMs: Int64) async throws -> Reveal
    /// Of a quote in the message. Nil: what it quotes is in this room, if anywhere.
    func quoteTarget(_ messageId: String, quoted: String) async throws -> LinkTarget?
    /// The id of the row, which is there before this returns; the network comes after it. A refusal leaves no row.
    /// Only `SendCall` calls it. `quoting`: ids of messages of the room; `id`: from `newMessageId`; `alsoToRoom`: a
    /// reply that the room shows too, nothing in the room itself; `onlyEncrypted`: the closed lock stood there at the
    /// tap, and it is refused (`encryptionChanged`) where it would go out readable.
    func send(
        _ text: String, quoting: [String], alsoToRoom: Bool, onlyEncrypted: Bool, id: String?
    ) async throws -> String
    /// The same message once more, by the same id. Nothing for one that is on its way. Only `SendCall` calls it.
    func retrySend(_ id: String, onlyEncrypted: Bool) async throws
    /// The person agreed to write readable text into a room that was encrypted, for the reason they were shown. The
    /// room takes messages when this returns; it sends nothing by itself. Only `SendCall` calls it.
    func writeUnencrypted(_ why: UnencryptedReason) async throws
    /// Takes a message that failed or is on its way from the timeline. One on its way can still arrive.
    func discard(_ id: String)
    /// The core's copy of what is typed, by which the room list has its mark. Queued; blank: there is none. Only
    /// `CoreDraft` calls it.
    func setDraft(_ text: String)
    /// Of a thread of this room that is gone, which the core does not check. In one step it throws away the replies there
    /// that failed and its own draft of the thread, and gives their texts: the replies, the oldest first, then `draft`,
    /// each on a line of its own, without quotes; nil: there was nothing. `draft`: what the thread's field holds; nil: the
    /// core's copy of it counts. The core keeps no drafts for us (`FacadeCore.keeps`): the text is in the answer alone,
    /// and the room's draft there stays as it is. When it throws nothing was changed.
    func recoverThread(_ thread: String, draft: String?) async throws -> String?
    /// What may be done with the message now, from the core's memory; empty: nothing.
    func messageActions(_ messageId: String) async throws -> [MessageAction]
    /// By reaction, from the core's memory.
    func whoReacted(_ messageId: String) async throws -> WhoReacted
    /// For the pasteboard alone: it names the server and the room.
    func messageLink(_ messageId: String) async throws -> String
    /// A change of a message is about to be asked for, by the task that is made next: a `detach()` from now on waits for
    /// its `endChange()`. Only `MessageChanges` calls these two and the changes themselves, `PersonCalls` for the three
    /// after them, and `UploadHandle` these two.
    func beginChange()
    func endChange()
    /// `reaction`: a key of the message's reactions, or an emoji. This and those below return once the server took it
    /// and the timeline that shows it is there.
    func react(_ messageId: String, reaction: String, on: Bool) async throws
    func pinMessage(_ messageId: String, pin: Bool) async throws
    func starMessage(_ messageId: String, star: Bool) async throws
    func deleteMessage(_ messageId: String) async throws
    /// The thread of a message that is a row here, by its parent's id or a reply's.
    func followThread(_ messageId: String, follow: Bool) async throws
    /// The text with which an edit begins. The core remembers how it began: once for each edit, never for one that goes
    /// on after a new start.
    func editSource(_ messageId: String) async throws -> String
    /// `base`: of `editSource`; nil: the text replaces whatever is there.
    func edit(_ messageId: String, text: String, base: String?) async throws
    /// The threads of the room that `filter` lets through and whose first message has these words. The first snapshot,
    /// which is loading, is given to `observer` before this returns, and the first page follows by itself. The list is
    /// there until its `detach()`, also one that nobody waits for any more, and does not need this handle any longer.
    func threadList(
        _ filter: ThreadFilter, words: String, observer: any ThreadListObserver
    ) async throws -> any ThreadListCalls
    /// The room is unread from the message on, in the list at once, and no open handle counts as seen any more.
    func markUnread(_ messageId: String) async throws
    /// What is done to a member of the room, and in a direct message to block the other one. Only `CardModel` calls it.
    func memberAction(_ userId: String, username: String, _ action: MemberAction) async throws
    func reportMessage(_ messageId: String, _ description: String) async throws
    func reportAuthor(ofMessage messageId: String, _ description: String) async throws
    /// The id of the row, which is in `uploads()` before this returns. A refusal leaves no row. The core reads the file by
    /// its path until its row has gone, also when this handle has. Only `UploadCall` calls it.
    func sendFile(_ file: FileToSend, _ options: FileOptions) async throws -> String
    /// The files of the room or of the thread that are on their way or have failed, in their order, as last published;
    /// empty before the first `onUploads`.
    func uploads() -> [UploadRow]
    /// These three only for `UploadStrip`. One that is on its way can still arrive.
    func cancelUpload(_ id: String) async throws
    /// One that may have arrived is looked for first.
    func retryUpload(_ id: String) async throws
    /// Of one that has failed.
    func discardUpload(_ id: String)
    /// No callback begins afterwards. While a change is under way it is done with the end of that.
    func detach()
}

/// An open list of a room's threads. While it is there each thread of it can be opened without a request.
protocol ThreadListCalls: AnyObject, Sendable {
    /// As last published; copies every row.
    func snapshot() -> ThreadListSnapshot?
    /// Asks for the next page, also for one that failed. True also when it added no row. False at the end and while a
    /// page is loading.
    func loadMore() async throws -> Bool
    /// By the thread's id, for a row of the list, also one whose first message is deleted. Only `MessageChanges` calls
    /// this and the two below, which are as in `RoomCalls`.
    func followThread(_ id: String, follow: Bool) async throws
    func beginChange()
    func endChange()
    /// No callback begins afterwards. While a change is under way it is done with the end of that.
    func detach()
}

protocol CoreCalls: LifeCalls, TermsCalls, AddServerCalls {
    func appSettings() -> AppSettings
    /// Before `start` a change is ignored.
    func setAppSettings(_ settings: AppSettings)
    func accounts() -> [AccountInfo]
    func account(_ serverId: String) throws -> any AccountCalls
    /// The only reader of a `rocketchat://` address.
    func handleUrl(_ url: String) async throws -> LinkOutcome
    func removeServer(_ serverId: String) async throws
    func networkChanged(online: Bool)
    /// One set for all accounts. Before `start` the defaults, and a change is ignored.
    func roomListPrefs() -> RoomListPrefs
    func setRoomListPrefs(_ prefs: RoomListPrefs)
    /// Whether opening a room marks it as read, for all accounts. As with the prefs before `start`.
    func markReadOnOpen() -> Bool
    func setMarkReadOnOpen(_ on: Bool)
    /// The phone's address for notifications, for every account's server; `appName`: of `PushEnvironment`. Waits for no
    /// server, nor does the clear. Only `PushTokens` calls them.
    func setPushToken(_ token: PushToken, appName: String) async throws
    func clearPushToken() async throws
    /// What a notification says: its `userInfo` as JSON. Nil: it is of nobody here, or no news. Untrusted also when it
    /// names an account. Only `PushModel` calls it.
    func pushNoteApple(_ userInfo: String) -> PushNote?
    /// Whether anybody is here whom a notification can be for, also one who has to sign in again. Only `PushModel` calls
    /// it.
    func pushExpected() -> Bool
}

extension RoomCalls {
    var chat: Chat { Chat(rid: rid(), thread: tmid()) }
}
