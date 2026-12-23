import RustketCore

public enum Labels {
    /// The workspace's name, or its address when it has none or another one has the same. `all`: the
    /// names of every workspace, this one included.
    public static func workspace(name: String, url: String, all: [String]) -> String {
        SpokenRules.said(name) == nil || all.filter { $0 == name }.count > 1 ? url : name
    }

    /// Who is signed in: the session's user once it is known, before that the one saved with the
    /// server.
    public static func who(_ me: Me?, _ info: AccountInfo) -> String? {
        if let name = me?.name, SpokenRules.said(name) != nil { return name }
        return me?.username ?? info.username ?? me?.userId
    }
}

extension AccountModel {
    /// What the connection says at `now`: its countdown runs from `stateSince`.
    public func connectionLine(at now: ContinuousClock.Instant) -> StatusLine {
        state.connection.line(
            suspended: state.phase == .suspended, elapsedMs: stateSince.duration(to: now).wholeMilliseconds)
    }

    /// Nil: nothing to say, while idle without a connection.
    public func syncLine(at now: ContinuousClock.Instant) -> StatusLine? {
        state.sync.line(
            online: state.connection == .online, elapsedMs: stateSince.duration(to: now).wholeMilliseconds)
    }
}

extension Duration {
    /// For the facade's lines. The time since something that this process saw: it fits.
    var wholeMilliseconds: Int64 {
        let (seconds, attoseconds) = components
        return seconds * 1000 + attoseconds / 1_000_000_000_000_000
    }
}
