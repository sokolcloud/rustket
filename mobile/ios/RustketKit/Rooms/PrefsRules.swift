import RustketCore

/// Which name of a person the list shows.
public enum NameMode: Hashable, CaseIterable, Sendable {
    /// As the server is set.
    case server
    case real, usernames
}

/// The choices of "Room list display", in the order of the sheet.
public enum PrefsRules {
    public static let sorts: [RoomSort] = [.activity, .activityAsc, .alphabetical]
    public static let names: [NameMode] = [.server, .real, .usernames]

    public static func text(_ sort: RoomSort) -> LocalizedText {
        switch sort {
        case .activity: return L10n.settings_sort_newest
        case .activityAsc: return L10n.settings_sort_oldest
        case .alphabetical: return L10n.settings_sort_alpha
        }
    }

    public static func text(_ names: NameMode) -> LocalizedText {
        switch names {
        case .server: return L10n.settings_names_server
        case .real: return L10n.settings_names_real
        case .usernames: return L10n.settings_names_usernames
        }
    }
}

/// The facade's fields cannot be set one by one.
extension RoomListPrefs {
    public var groupsByType: Bool {
        get { groupByType }
        set { self = with(groupByType: newValue) }
    }

    public var unreadFirst: Bool {
        get { unreadOnTop }
        set { self = with(unreadOnTop: newValue) }
    }

    public var order: RoomSort {
        get { sort }
        set { self = with(sort: newValue) }
    }

    public var names: NameMode {
        get { realNames.map { $0 ? .real : .usernames } ?? .server }
        set {
            let real: Bool? =
                switch newValue {
                case .server: nil
                case .real: true
                case .usernames: false
                }
            self = RoomListPrefs(groupByType: groupByType, unreadOnTop: unreadOnTop, sort: sort, realNames: real)
        }
    }

    private func with(groupByType: Bool? = nil, unreadOnTop: Bool? = nil, sort: RoomSort? = nil) -> RoomListPrefs {
        RoomListPrefs(
            groupByType: groupByType ?? self.groupByType, unreadOnTop: unreadOnTop ?? self.unreadOnTop,
            sort: sort ?? self.sort, realNames: realNames)
    }
}
