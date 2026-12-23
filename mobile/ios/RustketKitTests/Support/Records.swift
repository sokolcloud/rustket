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
        prompt: TwoFactorPrompt? = nil, browser: BrowserCompletion? = nil, confirmation: AccountConfirmation? = nil
    ) -> LoginScreen {
        LoginScreen(
            siteName: "Chat", options: options, optionsError: error, busy: busy, twoFactor: prompt, browser: browser,
            confirmation: confirmation)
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
        connection: Connection = .offline, login: LoginScreen? = Records.login()
    ) -> AccountSnapshot {
        let shown: LoginScreen?
        switch phase {
        case .signedOut, .restoring, .waitingForSecrets: shown = login
        case .signedIn, .suspended, .failed: shown = nil
        }
        return AccountSnapshot(
            revision: revision, serverId: id, phase: phase, connection: connection, sync: .idle, me: nil, login: shown,
            abilities: Abilities(
                createChannel: false, createPrivate: false, createDirect: false, directoryRooms: false,
                directoryPeople: false),
            encryption: .off, push: PushState(status: .noToken, officialGateway: nil))
    }

    static func list(_ revision: UInt64 = 1, loaded: Bool = false) -> RoomListSnapshot {
        RoomListSnapshot(revision: revision, filter: "", loaded: loaded, sections: [])
    }

    static func notice(_ number: Int) -> AccountNotice {
        .avatarChanged(username: "user\(number)", userId: nil, rid: nil, discussions: [])
    }

    static func candidate(_ url: String = "https://chat.example.com") -> ServerCandidateInfo {
        ServerCandidateInfo(url: url, version: "8.9", siteName: "Chat", login: options, existingServerId: nil)
    }
}
