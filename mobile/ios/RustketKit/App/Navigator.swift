import RustketCore

/// Where the person has gone; what is shown follows from it in `ScreenRules`.
public struct Navigator: Equatable, Sendable {
    /// The chosen server's id. It may name a server that is gone: `ScreenRules.selected` decides.
    public var selected: String?
    /// "Add server" is open over the account.
    public var addServer: Bool
    /// Nil: a workspace shows its rooms.
    public var path: HomePath?

    public init(selected: String? = nil, addServer: Bool = false, path: HomePath? = nil) {
        self.selected = selected
        self.addServer = addServer
        self.path = path
    }
}

/// A screen over a workspace's rooms.
public enum HomePlace: Hashable, Sendable, Unprinted {
    case chat(Chat)
    case account

    /// The page of the room itself.
    public static func room(rid: String) -> HomePlace { .chat(Chat(rid: rid)) }
}

/// What is open over the rooms of `server`, first to last.
public struct HomePath: Equatable, Sendable, Unprinted {
    public let server: String
    public let places: [HomePlace]

    /// The pages of this room, first to last.
    func chats(of rid: String) -> [Chat] {
        places.compactMap { if case .chat(let chat) = $0, chat.rid == rid { chat } else { nil } }
    }
}

enum PathRules {
    /// The places with this chat on top. One that is open is gone back to: none is there twice. A thread stands on its
    /// room, in place of whatever was over that.
    static func reaching(_ chat: Chat, from places: [HomePlace]) -> [HomePlace] {
        if let at = places.firstIndex(of: .chat(chat)) { return Array(places[...at]) }
        guard chat.thread != nil else { return places + [.chat(chat)] }
        return reaching(Chat(rid: chat.rid), from: places) + [.chat(chat)]
    }
}

public enum Screen: Equatable, Sendable {
    case starting
    case startFailed(LocalizedText)
    case terms
    case addServer(cancellable: Bool)
    case removing(id: String)
    case restoring(id: String)
    case waitingForSecrets(id: String)
    case login(id: String)
    case home(id: String)
    case failed(id: String, error: ErrorInfo)
}

public enum ScreenRules {
    /// The account on screen: the chosen one while it exists, else the first.
    public static func selected(_ nav: Navigator, accounts: [String]) -> String? {
        if let id = nav.selected, accounts.contains(id) { return id }
        return accounts.first
    }

    /// What is open over the rooms of the workspace `shown`; never another one's.
    public static func places(_ nav: Navigator, shown: String?) -> [HomePlace] {
        guard let path = nav.path, path.server == shown else { return [] }
        return path.places
    }

    /// `phase` is the selected account's, nil while its state is not known yet; `terms`: they are pending;
    /// `removing`: the servers being removed.
    public static func decide(
        start: StartState, nav: Navigator, accounts: [String], phase: AccountPhase?, terms: Bool,
        removing: Set<String>
    ) -> Screen {
        switch start {
        case .starting: return .starting
        case .failed(let error): return .startFailed(error)
        case .started: break
        }
        // While the terms are pending nothing else shows, whatever the navigation holds.
        if terms { return .terms }
        guard let id = selected(nav, accounts: accounts) else { return .addServer(cancellable: false) }
        if nav.addServer { return .addServer(cancellable: true) }
        // Whatever the account goes through meanwhile.
        if removing.contains(id) { return .removing(id: id) }
        switch phase {
        case nil, .restoring?: return .restoring(id: id)
        case .waitingForSecrets?: return .waitingForSecrets(id: id)
        case .signedOut?: return .login(id: id)
        case .signedIn?, .suspended?: return .home(id: id)
        case .failed(let error)?: return .failed(id: id, error: error)
        }
    }

    /// The navigation after "back"; nil: nothing to close.
    public static func back(_ nav: Navigator, from screen: Screen) -> Navigator? {
        guard case .addServer(cancellable: true) = screen else { return nil }
        var next = nav
        next.addServer = false
        return next
    }
}
