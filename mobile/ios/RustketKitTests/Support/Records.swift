import RustketCore

/// The facade's records with what a test cares about; the rest is empty.
enum Records {
    static func info(_ id: String = "a", username: String? = nil, version: String? = nil) -> AccountInfo {
        AccountInfo(
            serverId: id, url: "https://\(id).example.com", name: "Server \(id)", username: username,
            signedIn: username != nil, serverVersion: version)
    }

    static let options = LoginOptions(form: true, ldap: false, services: [])

    static func login(options: LoginOptions? = Records.options, error: ErrorInfo? = nil) -> LoginScreen {
        LoginScreen(
            siteName: "Chat", options: options, optionsError: error, busy: false, twoFactor: nil, browser: nil,
            confirmation: nil)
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
