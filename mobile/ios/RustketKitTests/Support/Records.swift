import Foundation
import RustketCore

@testable import RustketKit

/// The facade's records with what a test cares about; the rest is empty.
enum Records {
    static func info(_ id: String = "a", name: String? = nil, username: String? = nil, version: String? = nil)
        -> AccountInfo
    {
        AccountInfo(
            serverId: id, url: "https://\(id).example.com", name: name ?? "Server \(id)", username: username,
            signedIn: username != nil, serverVersion: version)
    }

    static let options = LoginOptions(form: true, ldap: false, services: [])

    static func login(
        options: LoginOptions? = Records.options, error: ErrorInfo? = nil, busy: Bool = false,
        prompt: TwoFactorPrompt? = nil, browser: BrowserCompletion? = nil, confirmation: AccountConfirmation? = nil,
        lost: LostUnsent? = nil
    ) -> LoginScreen {
        LoginScreen(
            siteName: "Chat", options: options, optionsError: error, busy: busy, twoFactor: prompt, browser: browser,
            confirmation: confirmation, lost: lost)
    }

    /// The address of a browser sign-in; its token is invented.
    static let page = "https://a.example.com/home?credentialToken=inventedPageToken"

    static func request(_ url: String = Records.page, _ completion: BrowserCompletion = .deepLink)
        -> BrowserLoginRequest
    {
        BrowserLoginRequest(url: url, callbackScheme: "rocketchat", completion: completion)
    }

    static func pending(_ address: String = Records.page, offersContinue: Bool = false, since: UInt64 = 3)
        -> BrowserPending
    {
        BrowserPending(
            offerContinue: offersContinue, address: address, scheme: "rocketchat", service: nil, sinceRevision: since)
    }

    static func confirmation(_ number: UInt64 = 1, server id: String = "a") -> AccountConfirmation {
        AccountConfirmation(id: number, serverId: id, username: "maya", name: "Maya Chen", avatarUrl: nil)
    }

    static func service(_ name: String, _ kind: LoginServiceKind = .oAuth, offersContinue: Bool = false)
        -> LoginService
    {
        LoginService(
            name: name, label: name, kind: kind, buttonColor: nil, textColor: nil, offerBrowserContinue: offersContinue)
    }

    static func prompt(
        _ method: TwoFactorMethod = .email, who: String? = "carol@example.com", sent: Bool = true, expires: Int64? = nil
    ) -> TwoFactorPrompt {
        TwoFactorPrompt(
            method: method, available: [method], emailOrUsername: who, codeSent: sent, expiresAtMs: expires)
    }

    /// `login` is used only in the phases that have a login screen.
    static func state(
        _ revision: UInt64 = 1, id: String = "a", phase: AccountPhase = .signedOut(reason: nil),
        connection: Connection = .offline, sync: SyncStatus = .idle, user: String? = nil, saved: SavedData? = nil,
        login: LoginScreen? = Records.login(), push: PushStatus = .noToken,
        uploads: UInt32 = 0
    ) -> AccountSnapshot {
        let shown: LoginScreen?
        switch phase {
        case .signedOut, .restoring, .waitingForSecrets: shown = login
        case .signedIn, .suspended, .failed: shown = nil
        }
        return AccountSnapshot(
            revision: revision, serverId: id, phase: phase, connection: connection, sync: sync, me: user.map { me($0) },
            login: shown,
            abilities: Abilities(
                createChannel: false, createPrivate: false, createDirect: false, directoryRooms: false,
                directoryPeople: false),
            savedData: saved, encryption: .off, push: PushState(status: push, officialGateway: nil),
            uploadsActive: uploads)
    }

    /// The next one, with this number of the core's messages.
    static func state(_ now: AccountSnapshot, kept: UInt64) -> AccountSnapshot {
        AccountSnapshot(
            revision: now.revision + 1, serverId: now.serverId, phase: now.phase, connection: now.connection,
            sync: now.sync, me: now.me, login: now.login, abilities: now.abilities, savedData: now.savedData,
            encryption: now.encryption, push: now.push, uploadsActive: now.uploadsActive, keptRevision: kept)
    }

    /// The next one, with the encryption keys so.
    static func state(_ now: AccountSnapshot, _ encryption: Encryption, insecure: Bool = false) -> AccountSnapshot {
        AccountSnapshot(
            revision: now.revision + 1, serverId: now.serverId, phase: now.phase, connection: now.connection,
            sync: now.sync, me: now.me, login: now.login, abilities: now.abilities, savedData: now.savedData,
            encryption: encryption, insecure: insecure, push: now.push, uploadsActive: now.uploadsActive,
            keptRevision: now.keptRevision)
    }

    static func me(_ id: String, status: PresenceStatus = .online) -> Me {
        Me(userId: id, username: id, name: nil, status: status, avatarUrl: nil)
    }

    static func list(
        _ revision: UInt64 = 1, loaded: Bool = false, filter: String = "", unread: UInt64 = 0, caughtUp: Bool = false,
        _ sections: RoomSection...
    ) -> RoomListSnapshot {
        RoomListSnapshot(
            revision: revision, filter: filter, loaded: loaded, sections: sections, unreadTotal: unread,
            caughtUp: caughtUp)
    }

    static func section(_ id: String, _ rooms: RoomRow..., folded: FoldedMark? = nil) -> RoomSection {
        RoomSection(id: id, kind: nil, title: .verbatim(text: id), rooms: rooms, folded: folded)
    }

    static let quiet = Indicator(count: 0, variant: nil, dot: false, highlighted: false, marked: false)

    static func row(
        _ rid: String, name: String? = nil, roomName: String? = nil, kind: RoomKind = .channel,
        indicator: Indicator = Records.quiet, marks: Set<RowMark> = [], status: PresenceStatus? = nil,
        preview: String? = nil, lastSeen: Int64? = nil, lastMessage: Int64? = nil, isOwn: Bool = false
    ) -> RoomRow {
        RoomRow(
            rid: rid, kind: kind, name: name ?? rid, roomName: roomName ?? name ?? rid,
            avatarUrl: "https://a.example.com/avatar/room/\(rid)", indicator: indicator,
            favorite: marks.contains(.favorite), muted: marks.contains(.muted), readOnly: false,
            encrypted: marks.contains(.encrypted), invited: marks.contains(.invited), hasDraft: marks.contains(.draft),
            dmStatus: status, lastActivityMs: 1000,
            preview: preview.map { RoomPreview(kind: .text, text: L10n.mobile_text(text: $0), tsMs: 1000) },
            read: !indicator.marked, lastSeenMs: lastSeen, lastMessageMs: lastMessage, lastMessageOwn: isOwn,
            unsent: marks.contains(.notSent) ? .failed : marks.contains(.waiting) ? .waiting : nil)
    }

    static func asset(_ text: String = "", type: String? = "image/png", letter: LetterAvatar? = nil) -> Asset {
        Asset(bytes: Data(text.utf8), contentType: type, letter: letter)
    }

    /// What the core reads in a notification.
    static func note(
        _ account: String? = "a", _ room: String? = nil, thread: String? = nil, kind: PushNoteKind = .message,
        isCall: Bool = false, isInThread: Bool = false, sent: Int64? = nil
    ) -> PushNote {
        PushNote(
            accountId: account, accountName: account, kind: kind, roomId: room, roomKind: nil, roomName: nil,
            threadId: thread, messageId: "m1", senderName: nil, senderUsername: nil, encrypted: false, title: "title",
            text: "text", group: 0, call: isCall, inThread: isInThread || thread != nil,
            userId: account.map { "user-\($0)" }, sentMs: sent)
    }

    /// What the rules of notifications ask of an account.
    static func account(
        _ id: String, phase: AccountPhase, user: String?, connection: Connection = .online, revision: UInt64 = 1,
        list: PushAccount.List = .init(revision: 1, isLoaded: true, isCaughtUp: true, unread: 0, readUpTo: [:])
    ) -> PushAccount {
        PushAccount(
            id: id, url: "https://\(id).example.com", phase: phase, user: user, connection: connection,
            revision: revision, list: list)
    }

    static func notice(_ number: Int) -> AccountNotice {
        .avatarChanged(username: "user\(number)", userId: nil, rid: nil, discussions: [])
    }

    static func candidate(_ url: String = "https://chat.example.com") -> ServerCandidateInfo {
        ServerCandidateInfo(url: url, version: "8.9", siteName: "Chat", login: options, existingServerId: nil)
    }
}

// Most tests have rooms and no thread.

extension AppModel {
    func room(_ rid: String) -> RoomModel? { room(Chat(rid: rid)) }
}

extension Composers {
    func desk(_ rid: String) -> Desk { desk(Chat(rid: rid)) }
    func of(_ rid: String) -> ComposerModel { of(Chat(rid: rid)) }
}
